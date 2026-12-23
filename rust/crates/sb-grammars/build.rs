//! Compiles the grammars from the npm packages the TypeScript original loads them from.

use std::env;
use std::path::PathBuf;

fn main() {
    let modules = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../node_modules");
    let csharp = modules.join("tree-sitter-c-sharp/src");
    let typescript = modules.join("tree-sitter-typescript/typescript/src");
    let common = modules.join("tree-sitter-typescript/common/scanner.h");

    // The scanners are compiled through wrappers in `src`, which include them from the packages.
    let compiled = [
        csharp.join("parser.c"),
        typescript.join("parser.c"),
        PathBuf::from("src/csharp_scanner.c"),
        PathBuf::from("src/typescript_scanner.c"),
        PathBuf::from("src/wasm_ctype.c"),
    ];
    let included = [
        csharp.join("scanner.c"),
        typescript.join("scanner.c"),
        common,
        PathBuf::from("src/wasm_ctype.h"),
        PathBuf::from("build.rs"),
    ];
    for file in compiled.iter().chain(&included) {
        assert!(
            file.is_file(),
            "{} is missing: run `npm ci` in the repository root first",
            file.display()
        );
        println!("cargo::rerun-if-changed={}", file.display());
    }

    let mut build = cc::Build::new();
    build
        .std("c11")
        .include(&modules)
        // `common/scanner.h` has no `tree_sitter/parser.h` beside it, as the other sources do.
        .include(&typescript)
        .files(compiled)
        .warnings(false);
    if env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        build.flag("-utf-8");
    }
    build.compile("sb_grammars");
}
