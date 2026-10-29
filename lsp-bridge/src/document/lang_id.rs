use std::str::FromStr;

use auto_lsp::tree_sitter::{Parser, Tree};

pub trait LangId: FromStr {
    fn is_parsable(&self) -> bool;

    fn initialize_parser(&self) -> Option<Parser>;

    fn parse(&self, source: impl AsRef<[u8]>, old: Option<&Tree>) -> Option<Tree> {
        let mut parser = self.initialize_parser()?;
        parser.parse(source, old)
    }
}
