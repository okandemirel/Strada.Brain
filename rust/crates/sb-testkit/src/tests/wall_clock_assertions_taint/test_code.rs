//! Which code of a file is test code.

use proc_macro2::{TokenStream, TokenTree};

pub(super) fn is_test_attribute(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        let last = a.path().segments.last().map(|s| s.ident.to_string());
        if last.as_deref() == Some("test") {
            return true;
        }
        last.as_deref() == Some("cfg")
            && matches!(&a.meta, syn::Meta::List(l) if names_test(l.tokens.clone()))
    })
}

/// A `cfg` predicate that names `test` outside a `not(…)`.
fn names_test(predicate: TokenStream) -> bool {
    let mut negated = false;
    predicate.into_iter().any(|token| match token {
        TokenTree::Ident(i) => {
            negated = i == "not";
            i == "test"
        }
        TokenTree::Group(g) => !std::mem::take(&mut negated) && names_test(g.stream()),
        _ => false,
    })
}

/// A test file as a whole: under a `tests/` directory, or named as one.
pub(super) fn whole_file_is_test(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    rel.starts_with("tests/")
        || rel.contains("/tests/")
        // The folder or file of a `#[cfg(test)] mod tests_x;`.
        || rel.split('/').any(|part| part.starts_with("tests_"))
        || name.ends_with("_test.rs")
        || name.ends_with("_tests.rs")
        || name == "tests.rs"
}
