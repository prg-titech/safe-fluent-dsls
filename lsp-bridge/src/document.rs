use std::fmt::{Debug, Display};
use texter::core::text::Text;
use tower_lsp_server::ls_types::{DidChangeTextDocumentParams, TextDocumentItem, Uri};

use crate::ls_util::ls_to_lsp::convert_change_event;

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

pub struct TextDocument<L> {
    pub uri: Uri,
    pub language_id: L,
    pub version: i32,
    pub text: Text,
}

impl<L> TextDocument<L> {
    pub fn from_ls_document(
        value: TextDocumentItem,
        encoding: PositionEncoding,
    ) -> Result<Self, L::Error>
    where
        L: TryFrom<String>,
        L::Error: Debug,
    {
        let TextDocumentItem {
            uri,
            language_id,
            version,
            text,
        } = value;
        Ok(Self {
            uri,
            language_id: L::try_from(language_id)?,
            version,
            text: encoding.encode(text),
        })
    }

    pub fn update(&mut self, updates: DidChangeTextDocumentParams) -> Result<(), Error> {
        if self.version >= updates.text_document.version {
            return Err(Error::VersionOutOfSyncError {
                old: updates.text_document.version,
                new: self.version,
            });
        }
        for change in updates.content_changes {
            self.text.update(convert_change_event(change), &mut ())?;
        }
        self.version = updates.text_document.version;

        Ok(())
    }
}
