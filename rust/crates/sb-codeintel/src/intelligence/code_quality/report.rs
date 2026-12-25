//! What the analyzer reports, and the report as text.

use sb_js::{JsError, JsString};
use sb_log::logger::NotInitialized;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueSeverity {
    Error,
    Warning,
    Info,
}

impl IssueSeverity {
    pub fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }

    /// What one issue takes off the score.
    pub(super) fn penalty(self) -> i64 {
        match self {
            Self::Error => 10,
            Self::Warning => 4,
            Self::Info => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueCategory {
    AntiPattern,
    StradaSpecific,
    Complexity,
    Naming,
    Architecture,
}

impl IssueCategory {
    pub fn name(self) -> &'static str {
        match self {
            Self::AntiPattern => "anti-pattern",
            Self::StradaSpecific => "strada-specific",
            Self::Complexity => "complexity",
            Self::Naming => "naming",
            Self::Architecture => "architecture",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QualityIssue {
    pub severity: IssueSeverity,
    pub category: IssueCategory,
    pub rule: &'static str,
    pub message: JsString,
    pub file_path: String,
    pub line: usize,
    pub suggestion: Option<JsString>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileMetrics {
    pub line_count: usize,
    pub class_count: usize,
    pub method_count: usize,
    pub field_count: usize,
    pub max_method_body_lines: usize,
    pub max_constructor_params: usize,
    pub dependency_count: usize,
    pub inheritance_depth: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileQualityReport {
    pub file_path: String,
    /// 0 to 100.
    pub score: i64,
    pub issues: Vec<QualityIssue>,
    pub metrics: FileMetrics,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorstFile {
    pub file_path: String,
    pub score: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedFile {
    pub file_path: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QualitySummary {
    pub total_files: usize,
    pub total_issues: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub info_count: usize,
    /// Issues per category, in the order the categories were first met.
    pub category_breakdown: Vec<(IssueCategory, usize)>,
    pub worst_files: Vec<WorstFile>,
    /// Files found and not analyzed, with the reason.
    pub skipped_files: Vec<SkippedFile>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectQualityReport {
    /// The average over analyzed files; `None` when none was analyzed.
    pub overall_score: Option<f64>,
    pub file_reports: Vec<FileQualityReport>,
    pub summary: QualitySummary,
    pub top_issues: Vec<QualityIssue>,
}

#[derive(Debug, thiserror::Error)]
pub enum QualityError {
    /// The parser did not read the file, so it has no score (`FileNotAnalyzedError`).
    #[error("{file_path} not analyzed: {reason}")]
    NotAnalyzed { file_path: String, reason: String },
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    #[error(transparent)]
    Logger(#[from] NotInitialized),
}

/// A project report as text for a message.
pub fn format_quality_report(report: &ProjectQualityReport) -> JsString {
    let summary = &report.summary;
    let mut lines: Vec<JsString> = Vec::new();
    let mut line = |text: String| lines.push(JsString::from(text));

    line("Code Quality Analysis".to_owned());
    line("━".repeat(40));
    line(match report.overall_score {
        None => format!(
            "Overall Score: not measured ({} files analyzed)",
            summary.total_files
        ),
        Some(score) => format!(
            "Overall Score: {}/100",
            sb_js::number::number_to_string(score)
        ),
    });
    line(format!("Files Analyzed: {}", summary.total_files));
    let skipped = &summary.skipped_files;
    if !skipped.is_empty() {
        line(format!("Files Skipped (not analyzed): {}", skipped.len()));
        for s in skipped.iter().take(10) {
            line(format!("  {} — {}", s.file_path, s.reason));
        }
        if skipped.len() > 10 {
            line(format!("  ... and {} more", skipped.len() - 10));
        }
    }
    line(format!(
        "Issues: {} errors, {} warnings, {} info",
        summary.error_count, summary.warning_count, summary.info_count
    ));

    if !summary.worst_files.is_empty() {
        line("\nFiles Needing Attention:".to_owned());
        for f in &summary.worst_files {
            line(format!("  {} — score: {}/100", f.file_path, f.score));
        }
    }

    if !report.top_issues.is_empty() {
        lines.push(JsString::from("\nTop Issues:"));
        for issue in report.top_issues.iter().take(10) {
            let icon = match issue.severity {
                IssueSeverity::Error => "!!",
                IssueSeverity::Warning => "!",
                IssueSeverity::Info => "i",
            };
            let mut text = JsString::from(format!("  [{icon}] "));
            text.push(&issue.message);
            lines.push(text);
            lines.push(JsString::from(format!(
                "      {}:{}",
                issue.file_path, issue.line
            )));
            if let Some(suggestion) = issue.suggestion.as_ref().filter(|s| !s.is_empty()) {
                let mut text = JsString::from("      → ");
                text.push(suggestion);
                lines.push(text);
            }
        }
    }

    if !summary.category_breakdown.is_empty() {
        lines.push(JsString::from("\nIssue Categories:"));
        for (category, count) in &summary.category_breakdown {
            lines.push(JsString::from(format!("  {}: {count}", category.name())));
        }
    }

    let mut out = JsString::new();
    for (i, text) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str("\n");
        }
        out.push(text);
    }
    out
}
