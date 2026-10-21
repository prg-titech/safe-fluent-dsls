use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::Arc,
};

use texter::core::text::Text;
use tower_lsp_server::ls_types::Uri;

use crate::{
    document::{Document, TextDocument},
    java::string::{JavaStr, convert::UnknownEscapeSequenceError},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TokenType {
    Quote,
    JavaString,
    Replace(Arc<str>),
}

#[derive(Debug, Clone)]
pub struct Token {
    pub delta_line: u32,
    pub delta_char: u32,
    pub length: u32,
    pub token_type: TokenType,
}

pub struct VirtualDocument<L> {
    pub inner: Document<L>,
    pub tokens: Vec<Token>,
}

impl<L> VirtualDocument<L> {
    pub(crate) fn from_document(
        document: &TextDocument<L>,
        id: String,
        tokens: Vec<Token>,
        language_id: L,
    ) -> Self {
        let path: PathBuf = document.uri.path().to_string().into();
        let uri = Uri::from_file_path(path.join(id)).unwrap();
        let mut text_builder = String::new();
        let mut row = 0usize;
        let mut col = 0usize;
        for token in tokens.iter() {
            if token.delta_line > 0 {
                row += token.delta_line as usize;
                col = token.delta_char as usize;
            } else {
                col += token.delta_char as usize;
            }
            match token.token_type.clone() {
                TokenType::Quote => {
                    text_builder += document
                        .text
                        .get_row(row)
                        .map(|row| &row[col..col + token.length as usize])
                        .unwrap();
                }
                TokenType::JavaString => {
                    text_builder += &document
                        .text
                        .get_row(row)
                        .map(|row| &row[col..col + token.length as usize])
                        .ok_or(UnknownEscapeSequenceError { raw_char: 0 })
                        .and_then(|s| JavaStr::from_inner(s).try_to_string())
                        .unwrap();
                }
                TokenType::Replace(ref replacement) => {
                    text_builder += replacement;
                }
            }
            col += token.length as usize;
        }

        Self {
            tokens,
            inner: Document {
                uri,
                language_id,
                text: Text::new(text_builder),
                version: 0,
                encoding: super::PositionEncoding::Utf8,
            },
        }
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
