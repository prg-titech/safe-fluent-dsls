use log::debug;
use std::{
    collections::LinkedList,
    fmt::{Debug, Display},
    ops::{Deref, DerefMut},
};
use texter::{core::text::Text, tree_sitter::Tree};
use tower_lsp_server::ls_types::{DidChangeTextDocumentParams, TextDocumentItem, Uri};

use crate::{
    document::{lang_id::LangId, virtual_document::VirtualDocument},
    ls_util::ls_to_lsp::convert_change_event,
};

pub mod lang_id;
pub mod virtual_document;

#[derive(Debug, Clone, Copy)]
pub enum PositionEncoding {
    Utf8,
    Utf16,
    Utf32,
}

impl PositionEncoding {
    pub fn encode(self, text: String) -> Text {
        match self {
            Self::Utf8 => Text::new(text),
            Self::Utf16 => Text::new_utf16(text),
            Self::Utf32 => Text::new_utf32(text),
        }
    }
}

#[derive(Debug)]
pub enum Error {
    TexterError(texter::error::Error),
    VersionOutOfSyncError { old: i32, new: i32 },
}

impl Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TexterError(e) => write!(f, "{e}"),
            Self::VersionOutOfSyncError { old, new } => {
                write!(f, "Document version out of sync. Expected >{new} got {old}")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<texter::error::Error> for Error {
    fn from(value: texter::error::Error) -> Self {
        Self::TexterError(value)
    }
}

pub struct Document<L> {
    pub uri: Uri,
    pub language_id: L,
    pub version: i32,
    pub encoding: PositionEncoding,
    pub text: Text,
}

impl<L> Document<L> {
    pub fn new(uri: Uri, language_id: L, encoding: PositionEncoding, text: Text) -> Self {
        Self {
            uri,
            language_id,
            version: 0,
            encoding,
            text,
        }
    }
}

pub struct TextDocument<L> {
    inner: Document<L>,
    ast: Option<Tree>,
    virtual_documents: LinkedList<VirtualDocument<L>>,
}

impl<L> TextDocument<L> {
    pub fn parts_mut<'a>(
        &'a mut self,
    ) -> (
        &'a mut Document<L>,
        Option<&'a mut Tree>,
        &'a mut LinkedList<VirtualDocument<L>>,
    ) {
        let Self {
            inner,
            ast,
            virtual_documents,
        } = self;
        (inner, ast.as_mut(), virtual_documents)
    }

    pub fn from_ls_document(
        value: TextDocumentItem,
        encoding: PositionEncoding,
    ) -> Result<Self, L::Err>
    where
        L: LangId,
        L::Err: Debug,
    {
        let TextDocumentItem {
            uri,
            language_id,
            version,
            text,
        } = value;
        let language_id: L = str::parse(&language_id)?;
        let ast = language_id.parse(&text, None);
        Ok(Self {
            inner: Document {
                uri,
                language_id,
                version,
                encoding,
                text: encoding.encode(text),
            },
            ast,
            virtual_documents: LinkedList::new(),
        })
    }

    pub fn update(&mut self, updates: DidChangeTextDocumentParams) -> Result<(), Error>
    where
        L: LangId,
    {
        if self.version >= updates.text_document.version {
            return Err(Error::VersionOutOfSyncError {
                old: updates.text_document.version,
                new: self.version,
            });
        }
        for change in updates.content_changes {
            let change = convert_change_event(change);
            let (document, ast, _) = self.parts_mut();
            if let Some(ast) = ast {
                document.text.update(change, ast)?;
                *ast = document
                    .language_id
                    .parse(&document.text.text, Some(ast))
                    .unwrap();
                debug!(
                    "File: {}, AST: {}",
                    document.uri.as_str(),
                    ast.root_node().to_sexp()
                )
            } else {
                document.text.update(change, &mut ())?;
            }
        }
        self.version = updates.text_document.version;

        Ok(())
    }
}

impl<L> Deref for TextDocument<L> {
    type Target = Document<L>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<L> DerefMut for TextDocument<L> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<L, T> AsRef<T> for TextDocument<L>
where
    T: ?Sized,
    <TextDocument<L> as Deref>::Target: AsRef<T>,
{
    fn as_ref(&self) -> &T {
        self.deref().as_ref()
    }
}

impl<L, T> AsMut<T> for TextDocument<L>
where
    T: ?Sized,
    <TextDocument<L> as Deref>::Target: AsMut<T>,
{
    fn as_mut(&mut self) -> &mut T {
        self.deref_mut().as_mut()
    }
}
