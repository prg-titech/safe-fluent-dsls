use std::{
    error::Error,
    fmt::Display,
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::Arc,
};

use futures::Sink;
use texter::core::text::Text;
use tower::Service;
use tower_lsp_server::{
    LanguageServer, Loopback,
    jsonrpc::{self, Request, Response},
    ls_types::{
        Diagnostic, DidCloseTextDocumentParams, DidOpenTextDocumentParams, Position, Range,
        TextDocumentIdentifier, TextDocumentItem, Uri,
    },
};

use crate::{
    bridge::{error::ExitedError, java_json::server::JdtlsJsonServer},
    document::{Document, TextDocument, lang_id::LangId},
    java::{
        document::JavaDocument,
        string::convert::{UnknownEscapeSequenceError, decode_java_string_into_tokens},
    },
};

#[derive(Debug, Clone)]
pub struct Token {
    pub delta_line: u32,
    pub delta_char: u32,
    pub length: u32,
    pub replacement: Option<Arc<str>>,
}

impl Token {
    pub fn new(
        delta_line: u32,
        delta_char: u32,
        length: u32,
        replacement: Option<Arc<str>>,
    ) -> Self {
        Self {
            delta_line,
            delta_char,
            length,
            replacement,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TokenRange(Vec<Token>);

impl TokenRange {
    pub fn add_java_string(
        &mut self,
        raw_string: &str,
        delta_line: u32,
        delta_char: u32,
    ) -> Result<(), UnknownEscapeSequenceError> {
        decode_java_string_into_tokens(self, raw_string, delta_line, delta_char)
    }

    fn compute_ranges(&self) -> Vec<Range> {
        let mut current_position = Position {
            line: 0,
            character: 0,
        };
        let mut result = vec![];
        for token in self.0.iter() {
            current_position.line += token.delta_line;
            current_position.character += token.delta_char;
            let mut end = current_position.clone();
            end.character += token.length;
            result.push(Range {
                start: current_position.clone(),
                end: end.clone(),
            });
            current_position = end;
        }
        result
    }

    pub fn convert_position(&self, position: Position) -> Position {
        let converted_line = self.0.first().unwrap().delta_line;
        let mut converted_char = self.0.first().unwrap().delta_char;
        let mut remaining_chars = position.character;
        for token in self.0.iter() {
            if let Some(replacement) = token.replacement.clone() {
                if (remaining_chars as usize) <= replacement.len() {
                    return Position {
                        line: converted_line,
                        character: converted_char + token.length,
                    };
                }
                remaining_chars -= replacement.len() as u32;
                converted_char += token.delta_char + token.length;
            } else {
                if remaining_chars <= token.length {
                    return Position {
                        line: converted_line,
                        character: converted_char + remaining_chars,
                    };
                }
                remaining_chars -= token.length;
                converted_char += token.delta_char + token.length;
            }
        }
        unreachable!()
    }

    pub fn necessary_capacity(&self) -> usize {
        self.0
            .iter()
            .map(|t| {
                if let Some(replacement) = &t.replacement {
                    replacement.len()
                } else {
                    t.length as usize
                }
            })
            .sum()
    }

    pub fn capture(&self, s: &str) -> Option<String> {
        let mut result = String::with_capacity(self.necessary_capacity());
        let mut rows = s.lines();
        let mut current_row = rows.next()?;
        let mut current_char = 0usize;
        for token in self.0.iter() {
            for _ in 0..token.delta_line {
                current_row = rows.next()?;
                current_char = 0;
            }
            current_char += token.delta_char as usize;
            if let Some(replacement) = &token.replacement {
                result += replacement;
            } else {
                let end_char = current_char + (token.length as usize);
                if end_char > current_row.len() {
                    if current_char >= current_row.len() {
                        result += "\n";
                    } else {
                        result += &current_row[current_char..];
                        result += "\n";
                    }
                } else {
                    result += &current_row[current_char..end_char];
                }
            }
            current_char += token.length as usize;
        }
        Some(result)
    }
}

impl Deref for TokenRange {
    type Target = Vec<Token>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for TokenRange {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T> AsRef<T> for TokenRange
where
    T: ?Sized,
    <Self as Deref>::Target: AsRef<T>,
{
    fn as_ref(&self) -> &T {
        self.deref().as_ref()
    }
}

impl<T> AsMut<T> for TokenRange
where
    T: ?Sized,
    <Self as Deref>::Target: AsMut<T>,
{
    fn as_mut(&mut self) -> &mut T {
        self.deref_mut().as_mut()
    }
}

pub struct VirtualDocument<L> {
    pub inner: Document<L>,
    pub tokens: TokenRange,
}

impl<L> VirtualDocument<L> {
    pub(crate) fn from_document(
        document: &Document<L>,
        id: String,
        tokens: TokenRange,
        language_id: L,
    ) -> Self {
        let path: PathBuf = document.uri.path().to_string().into();
        let uri = Uri::from_file_path(path.join(id)).unwrap();
        let text = Text::new(tokens.capture(&document.text.text).unwrap());

        Self {
            tokens,
            inner: Document {
                uri,
                language_id,
                version: 0,
                encoding: super::PositionEncoding::Utf8,
                text,
            },
        }
    }

    pub(crate) fn from_text_document(
        document: &TextDocument<L>,
        id: String,
        tokens: TokenRange,
        language_id: L,
    ) -> Self {
        let path: PathBuf = document.uri.path().to_string().into();
        let uri = Uri::from_file_path(path.join(id)).unwrap();
        let text = Text::new(tokens.capture(&document.text.text).unwrap());

        Self {
            tokens,
            inner: Document {
                uri,
                language_id,
                text,
                version: 0,
                encoding: super::PositionEncoding::Utf8,
            },
        }
    }

    fn translate_position(&self, position: Position) -> Position {
        self.tokens.convert_position(position)
    }

    fn translate_range(&self, range: Range) -> Range {
        let Range { start, end } = range;
        let start = self.translate_position(start);
        let end = self.translate_position(end);
        Range { start, end }
    }

    pub(crate) fn translate_diagnostic(&self, diagnostic: Diagnostic) -> Diagnostic {
        let Diagnostic {
            range,
            severity,
            code,
            code_description,
            source,
            message,
            related_information,
            tags,
            data,
        } = diagnostic;
        let range = self.translate_range(range);
        Diagnostic {
            range,
            severity,
            code,
            code_description,
            source,
            message,
            related_information,
            tags,
            data,
        }
    }

    pub async fn did_open<S, M>(&self, server: JdtlsJsonServer<S, M>)
    where
        L: LangId,
        S: Service<Request, Response = Option<Response>> + Send + Sync + Clone + 'static,
        S::Error: Into<Box<dyn std::error::Error + Send + Sync>>
            + Into<ExitedError>
            + Display
            + Into<jsonrpc::Error>
            + Send,
        S::Future: Send + 'static,
        M: Loopback + Send + Sync + 'static,
        M::ResponseSink: Send,
        M::RequestStream: Send,
        <M::ResponseSink as Sink<Response>>::Error: Error,
    {
        server
            .jsonls()
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: self.uri.clone(),
                    language_id: self.language_id.to_string(),
                    version: self.version,
                    text: self.text.text.clone(),
                },
            })
            .await;
    }

    pub async fn did_close<S, M>(&self, server: JdtlsJsonServer<S, M>)
    where
        L: LangId,
        S: Service<Request, Response = Option<Response>> + Send + Sync + Clone + 'static,
        S::Error: Into<Box<dyn std::error::Error + Send + Sync>>
            + Into<ExitedError>
            + Display
            + Into<jsonrpc::Error>
            + Send,
        S::Future: Send + 'static,
        M: Loopback + Send + Sync + 'static,
        M::ResponseSink: Send,
        M::RequestStream: Send,
        <M::ResponseSink as Sink<Response>>::Error: Error,
    {
        server
            .jsonls()
            .did_close(DidCloseTextDocumentParams {
                text_document: TextDocumentIdentifier {
                    uri: self.uri.clone(),
                },
            })
            .await;
    }
}

impl<L> Deref for VirtualDocument<L> {
    type Target = Document<L>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<L> DerefMut for VirtualDocument<L> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<L, T> AsRef<T> for VirtualDocument<L>
where
    T: ?Sized,
    <VirtualDocument<L> as Deref>::Target: AsRef<T>,
{
    fn as_ref(&self) -> &T {
        self.deref().as_ref()
    }
}

impl<L, T> AsMut<T> for VirtualDocument<L>
where
    T: ?Sized,
    <TextDocument<L> as Deref>::Target: AsMut<T>,
{
    fn as_mut(&mut self) -> &mut T {
        self.deref_mut().as_mut()
    }
}
