use auto_lsp_codegen::generate;
use std::{fs, path::PathBuf};

fn main() {
    if std::env::var("AST_GEN").unwrap_or("0".to_string()) == "0" {
        return;
    }

    let output_path = PathBuf::from("./src/java/ast/generated.rs");
    let generated = generate(
        tree_sitter_java::NODE_TYPES,
        &tree_sitter_java::LANGUAGE.into(),
        None,
    );
    let parsed = syn::parse2(generated).expect("Unable to parse generated file");
    let result = prettyplease::unparse(&parsed);

    fs::write(output_path, result).unwrap();
}
