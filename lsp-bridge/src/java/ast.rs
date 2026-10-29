pub mod generated;

use std::{
    ops::{Deref, DerefMut},
    sync::LazyLock,
};

use auto_lsp::tree_sitter::{
    Node, Query, QueryCursor, StreamingIterator, StreamingIteratorMut, TextProvider, Tree,
};

use crate::{
    document::virtual_document::{Token, TokenRange},
    java::string::convert::{UnknownEscapeSequenceError, decode_java_string_into_tokens},
};

static STRING_LITERAL_QUERY: LazyLock<Query> = LazyLock::new(|| {
    Query::new(&tree_sitter_java::LANGUAGE.into(), "(string_literal) @a").unwrap()
});

pub struct JavaAst {
    inner: Tree,
}

impl Deref for JavaAst {
    type Target = Tree;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for JavaAst {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

pub fn iter_string_literals<'node: 'cursor, 'cursor, I: AsRef<[u8]>>(
    cursor: &'cursor mut QueryCursor,
    node: Node<'node>,
    text_provider: impl TextProvider<I>,
) -> impl StreamingIterator<Item = Node<'cursor>> {
    let matches = cursor
        .matches(&STRING_LITERAL_QUERY, node, text_provider)
        .filter_map(|m| {
            println!("{m:?}");
            if m.captures.is_empty() {
                None
            } else {
                Some(m.captures[0].node)
            }
        });
    matches
}

pub fn java_string_to_tokens(
    node: Node<'_>,
    text: &str,
) -> Result<TokenRange, UnknownEscapeSequenceError> {
    let mut tokens = TokenRange::default();
    decode_java_string_into_tokens(
        &mut tokens,
        &text[node.start_byte()+1..node.end_byte()-1],
        node.start_position().row as u32,
        node.start_position().column as u32 + 1,
    )?;
    Ok(tokens)
}

#[cfg(test)]
mod test {
    use auto_lsp::tree_sitter::{QueryCursor, StreamingIterator};

    use crate::{
        bridge::java_json::server::LanguageId,
        document::lang_id::LangId,
        java::ast::{iter_string_literals, java_string_to_tokens},
    };

    static JAVA_EXAMPLE_A: &'static str = include_str!("../testbed/A.java");

    #[test]
    fn extract_java_strings() {
        let ast = LanguageId::Java.parse(JAVA_EXAMPLE_A, None).unwrap();
        println!("{}", ast.root_node().to_sexp());
        let mut cursor = QueryCursor::new();
        let token_ranges: Vec<_> =
            iter_string_literals(&mut cursor, ast.root_node(), JAVA_EXAMPLE_A.as_bytes())
                .fold(vec![], |mut x, y| {
                    x.push(java_string_to_tokens(*y, JAVA_EXAMPLE_A).unwrap());
                    x
                })
                .into_iter()
                .map(|t| t.capture(JAVA_EXAMPLE_A).unwrap())
                .collect();
        for string in token_ranges {
            println!("{string:?}");
        }
    }
}
