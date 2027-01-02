//! W12-APP2: product code writes to the console through `sb_log::patient`. The print macros panic
//! where the stream is closed or does not block, which `console.log` of the original never does.

// Test code may unwrap and read sources.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::path::Path;

/// Developer programs and test support, which nothing of the product runs.
const NOT_PRODUCT: [&str; 4] = ["sb-devtools", "sb-replay", "sb-spike", "sb-testkit"];

fn scan(folder: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" {
                scan(&path, found);
            }
            continue;
        }
        if !name.ends_with(".rs") || name.contains("test") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // A unit-test module ends the product part of a file.
        let product = text.split("#[cfg(test)]\nmod ").next().unwrap();
        for (line, text) in product.lines().enumerate() {
            let code = text.trim_start();
            if !code.starts_with("//")
                && ["println!(", "print!("]
                    .iter()
                    .any(|call| code.contains(call))
            {
                found.push(format!("{}:{}", path.display(), line + 1));
            }
        }
    }
}

#[test]
fn no_product_source_prints_with_the_panicking_macros() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !NOT_PRODUCT.contains(&name.as_str()) && path.join("src").is_dir() {
            scan(&path.join("src"), &mut found);
        }
    }
    found.sort();
    assert!(found.is_empty(), "{found:#?}");
}
