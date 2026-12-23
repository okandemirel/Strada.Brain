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
        PathBuf::from("src/memory.c"),
    ];
    // Where the `tree-sitter` crate keeps `tree_sitter/api.h`.
    let library = env::var_os("DEP_TREE_SITTER_INCLUDE").expect("set by the tree-sitter crate");
    // What the sources include from their own packages.
    let headers = [&csharp, &typescript].into_iter().flat_map(|src| {
        ["parser.h", "array.h", "alloc.h"].map(|header| src.join("tree_sitter").join(header))
    });
    let included = [
        csharp.join("scanner.c"),
        typescript.join("scanner.c"),
        common,
        PathBuf::from("src/wasm_ctype.h"),
        PathBuf::from("build.rs"),
    ];
    let headers: Vec<PathBuf> = headers.collect();
    for file in compiled.iter().chain(&included).chain(&headers) {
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
        .include(library)
        // The scanners allocate through tree-sitter's hooks, so that `memory.c` counts them.
        .define("TREE_SITTER_REUSE_ALLOCATOR", None)
        .files(compiled)
        .warnings(false);
    if env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        build.flag("-utf-8");
    }
    build.compile("sb_grammars");
}
