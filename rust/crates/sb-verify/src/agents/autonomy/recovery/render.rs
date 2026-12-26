//! The analyses and the recovery context they carry.

use sb_contracts::learning::error_signature::ErrorSignature;
use sb_contracts::learning::types::ErrorCategory as LearningErrorCategory;
use sb_js::number::number_to_string;
use sb_js::{JsError, JsString};

use super::ErrorAnalysis;
use super::categories::ErrorCategory;
use super::parsers::{self, StructuredError};
use crate::agents::autonomy::review_text::{join, js};

pub(super) fn build(content: &JsString) -> Result<Option<ErrorAnalysis>, JsError> {
    Ok(structured(&parsers::build_errors(content)?))
}

pub(super) fn tests(content: &JsString) -> Result<Option<ErrorAnalysis>, JsError> {
    Ok(structured(&parsers::test_failures(content)?))
}

fn one_error(summary: JsString, category: LearningErrorCategory, text: JsString) -> ErrorAnalysis {
    ErrorAnalysis {
        has_errors: true,
        error_count: 1.0,
        summary,
        recovery_injection: text,
        learned_solutions: None,
        signature: Some(ErrorSignature {
            category,
            code: None,
            file: None,
            line: None,
        }),
    }
}

/// Runtime errors of shell output.
pub(super) fn shell(content: &JsString) -> Result<Option<ErrorAnalysis>, JsError> {
    Ok(parsers::runtime_error(content)?.map(|message| {
        let text = js!(
            "\n[ERROR RECOVERY]\nRuntime error: ",
            message,
            "\nFix: ",
            ErrorCategory::Runtime.recovery(),
            "\nThen re-run to verify.\n"
        );
        one_error("runtime error".into(), LearningErrorCategory::Runtime, text)
    }))
}

pub(super) fn generic(tool_name: &str, content: &JsString) -> ErrorAnalysis {
    let text = js!(
        "\n[ERROR RECOVERY: ",
        tool_name,
        "]\n",
        content.slice(0, Some(300)),
        "\nFix: Analyze the error and try an alternative approach.\n"
    );
    one_error(
        js!(tool_name, " failed"),
        LearningErrorCategory::Unknown,
        text,
    )
}

/// Grouped by file, the categories counted, both in the order first met.
fn structured(errors: &[StructuredError]) -> Option<ErrorAnalysis> {
    let first = errors.first()?;
    let mut by_file: Vec<(JsString, Vec<&StructuredError>)> = Vec::new();
    let mut categories: Vec<(ErrorCategory, u32)> = Vec::new();
    for error in errors {
        let key = if error.file.is_empty() {
            "(unknown)".into()
        } else {
            error.file.clone()
        };
        match by_file.iter_mut().find(|(file, _)| *file == key) {
            Some((_, held)) => held.push(error),
            None => by_file.push((key, vec![error])),
        }
        match categories.iter_mut().find(|(c, _)| *c == error.category) {
            Some((_, count)) => *count += 1,
            None => categories.push((error.category, 1)),
        }
    }
    let summary: Vec<String> = categories
        .iter()
        .map(|(category, count)| format!("{count} {}", category.as_str().replace('_', " ")))
        .collect();

    let mut lines: Vec<JsString> = vec!["\n[ERROR RECOVERY ANALYSIS]".into()];
    for (file, held) in &by_file {
        lines.push(js!("\nFile: ", file));
        for e in held {
            lines.push(js!(
                "  L",
                number_to_string(e.line),
                ": [",
                e.code,
                "] ",
                e.message
            ));
        }
    }
    lines.push("\n[RECOVERY STEPS]".into());
    for (step, (category, _)) in categories.iter().enumerate() {
        lines.push(js!(step + 1, ". ", category.recovery()));
    }
    lines.push(js!(
        categories.len() + 1,
        ". Run dotnet_build to verify fixes."
    ));

    Some(ErrorAnalysis {
        has_errors: true,
        error_count: errors.len() as f64,
        summary: summary.join(", ").into(),
        recovery_injection: join(&lines, "\n"),
        learned_solutions: None,
        // The first diagnostic classifies the failure.
        signature: Some(ErrorSignature {
            category: first.category.learning(),
            code: Some(first.code.clone()),
            file: Some(first.file.to_string_lossy()).filter(|f| !f.is_empty()),
            line: Some(first.line).filter(|l| *l > 0.0),
        }),
    })
}
