//! `src/universality.test.ts`: Strada.Brain is public and serves any project; no publishable
//! file may carry a project's names or quote its confidential design documents. Neither is
//! written here: a checkout states them in the gitignored tests/fixtures/local/.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use sb_js::jsre;
use sb_testkit::tests::helpers::local_fixtures::{
    local_fixture_path, missing_local_fixture, repo_root,
};
use sb_testkit::tests::helpers::publishable_files::{publishable_files, read_publishable_text};
use sb_testkit::tests::helpers::universality_scan::{
    ProductTerms, compile_terms, quote_index, quoted_lines, term_lines,
};

/// The older name is still accepted so a checkout that has one keeps its coverage.
const TERMS_FILES: [&str; 2] = ["product-terms.txt", "vehicle-terms.txt"];

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn local_terms() -> Option<ProductTerms> {
    let path = TERMS_FILES
        .iter()
        .find_map(|name| local_fixture_path(name))?;
    compile_terms(&units(&std::fs::read_to_string(path).unwrap())).unwrap()
}

/// A recorded case is named `"<operation> <its number>"`: the number is a count, not a name. The
/// lines stay as they are.
fn without_case_numbers(file: &str, text: String) -> String {
    if !file.starts_with("rust/fixtures/") {
        return text;
    }
    let mut number = jsre::fixed(r#"(?<="name":"[A-Za-z]+ )\d+(?=")"#, "g");
    String::from_utf16(&jsre::replace(&units(&text), &mut number, &[])).unwrap()
}

/// `None` where git cannot list the files: both repository cases are then skipped.
fn hits(check: impl Fn(&[u16]) -> Vec<usize>) -> Option<BTreeSet<String>> {
    let root = repo_root();
    let mut out = BTreeSet::new();
    for file in publishable_files(&root)? {
        if let Some(text) = read_publishable_text(&file, &root).unwrap() {
            for line in check(&units(&without_case_numbers(&file, text))) {
                out.insert(format!("{file}:{line}"));
            }
        }
    }
    Some(out)
}

#[test]
fn no_publishable_file_names_a_product_listed_in_the_local_terms() {
    let Some(terms) = local_terms() else {
        println!(
            "{}",
            missing_local_fixture(TERMS_FILES[0], "the product names to scan for")
        );
        return;
    };
    let Some(found) = hits(|text| term_lines(text, &terms)) else {
        return;
    };
    assert!(
        found.is_empty(),
        "product names in publishable files:\n{found:?}"
    );
}

#[test]
fn no_publishable_file_quotes_a_confidential_design_document() {
    let Some(list) = local_fixture_path("confidential-documents.txt") else {
        println!(
            "{}",
            missing_local_fixture(
                "confidential-documents.txt",
                "the design documents to compare against"
            )
        );
        return;
    };
    let list = std::fs::read_to_string(list).unwrap();
    let paths: Vec<&str> = list
        .split('\n')
        .map(sb_js::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let documents: Vec<Vec<u16>> = paths
        .iter()
        .map(|p| {
            units(
                &std::fs::read_to_string(p)
                    .unwrap_or_else(|_| panic!("listed confidential document {p} is not there")),
            )
        })
        .collect();
    let index = quote_index(&documents);
    let Some(found) = hits(|text| quoted_lines(text, &index)) else {
        return;
    };
    // Locations only: the passage itself stays out of the test's output.
    assert!(
        found.is_empty(),
        "passages of a confidential document:\n{found:?}"
    );
}

fn orchard() -> sb_testkit::tests::helpers::universality_scan::QuoteIndex {
    quote_index(&[units(
        "# Orchard rules\n\nEvery grafting knife is wiped with cedar oil before the second frost reaches the upper terraces.\n",
    )])
}

#[test]
fn across_each_wrapping_form() {
    let forms = [
        (
            "a JSDoc block",
            "/**\n * Every grafting knife is wiped\n * with cedar oil before the frost\n */\n",
        ),
        (
            "line comments",
            "// Every grafting knife is wiped\n// with cedar oil before the frost\n",
        ),
        (
            "hash comments",
            "# Every grafting knife is wiped\n# with cedar oil before the frost\n",
        ),
        (
            "string concatenation",
            "const rule =\n  \"Every grafting knife is wiped \" +\n  \"with cedar oil before the frost\";\n",
        ),
        (
            "a list joined into one text",
            "const rule = [\n  \"Every grafting knife is wiped\",\n  \"with cedar oil before the frost\",\n].join(\" \");\n",
        ),
        (
            "joined template literals",
            "const rule = `Every grafting knife is wiped ` +\n  `with cedar oil before the frost`;\n",
        ),
        (
            "a newline escape",
            "{ \"note\": \"Every grafting knife is wiped\\nwith cedar oil before the frost\" }\n",
        ),
        (
            "a backslash line continuation",
            "echo \"Every grafting knife is wiped \\\nwith cedar oil before the frost\"\n",
        ),
    ];
    for (form, text) in forms {
        assert!(
            !quoted_lines(&units(text), &orchard()).is_empty(),
            "across {form}"
        );
    }
}

#[test]
fn names_the_line_the_passage_starts_on() {
    let text =
        units("/**\n * Every grafting knife is wiped\n * with cedar oil before the frost\n */\n");
    assert_eq!(quoted_lines(&text, &orchard()), [2]);
}

#[test]
fn does_not_join_the_same_words_in_another_order_into_the_passage() {
    let text = units(
        "const rule =\n  \"with cedar oil before the frost \" +\n  \"Every grafting knife is wiped\";\n",
    );
    assert!(quoted_lines(&text, &orchard()).is_empty());
}

fn invented() -> ProductTerms {
    compile_terms(&units(
        "# invented\nquill bright\n\\bmarrowfen\\b\n\\bsalt (wake|reach)\\b\n",
    ))
    .unwrap()
    .unwrap()
}

#[test]
fn a_local_term_is_found_in_every_spelling() {
    for name in [
        "QuillBright",
        "quillBright",
        "quill_bright",
        "QUILL_BRIGHT",
        "quill-bright",
        "quillbright",
        "the Quill Bright banner",
        "MarrowFen",
        "marrowFen",
        "Marrow_Fen",
        "MARROW_FEN",
        "marrow-fen",
        "SaltWake",
        "salt_reach",
        "saltwake",
    ] {
        let text = format!("const x = 1;\nexport const label = \"{name}\";\n");
        assert_eq!(term_lines(&units(&text), &invented()), [2], "{name}");
    }
}

#[test]
fn across_a_wrapped_comment_and_a_string_joint_on_the_line_the_name_starts() {
    let comment = units("/**\n * the Quill\n * Bright banner\n */\n");
    assert_eq!(term_lines(&comment, &invented()), [2]);
    let joint = units("const x = 1;\nconst title = \"Quill \" +\n  \"Bright\";\n");
    assert_eq!(term_lines(&joint, &invented()), [2]);
}

#[test]
fn not_in_text_that_only_looks_alike() {
    for text in [
        "the quill is bright",
        "const kind = \"quill\";\nbright = true;",
        "marrow fence",
        "Marrow_Fence",
        "marrowfens",
        "salt water",
        "SaltWater",
    ] {
        assert!(term_lines(&units(text), &invented()).is_empty(), "{text}");
    }
}
