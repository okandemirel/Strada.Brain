//! One file, and a whole project.

use std::fs;
use std::future::{Ready, ready};
use std::io::Read;
use std::path::Path;

use sb_js::glob::{Glob, Ignore, glob};
use sb_js::number::{round, to_fixed};
use sb_js::{JsString, path};
use sb_log::logger::get_logger;
use sb_log::node_fs;

use super::report::{
    FileMetrics, FileQualityReport, IssueCategory, IssueSeverity, ProjectQualityReport,
    QualityError, QualitySummary, SkippedFile, WorstFile,
};
use super::rules::{self, Checked};
use crate::agents::tools::unity::meta_file_utils::cwd;
use crate::intelligence::csharp_deep_parser::{
    NotParsed, get_classes, get_constructors, get_dependencies, get_fields, get_methods,
    get_structs, parse_deep,
};

fn describe(not_parsed: NotParsed) -> Result<String, QualityError> {
    let mb = |n: usize| to_fixed(n as f64 / (1024.0 * 1024.0), 2).map(|n| format!("{n}MB"));
    Ok(format!(
        "exceeds the {} ({} bytes) parser limit at {}; no rules or metrics were computed",
        mb(not_parsed.limit)?,
        not_parsed.limit,
        mb(not_parsed.content_length)?
    ))
}

/// Analyzes one C# file.
///
/// # Errors
///
/// [`QualityError::NotAnalyzed`] for a file over the parser's limit, and the `RangeError` of a
/// source or a line that runs out of stack.
pub fn analyze_file(
    content: &JsString,
    file_path: &str,
) -> Result<FileQualityReport, QualityError> {
    let ast = parse_deep(content.units(), file_path)?;
    if let Some(not_parsed) = ast.not_parsed {
        return Err(QualityError::NotAnalyzed {
            file_path: file_path.to_owned(),
            reason: describe(not_parsed)?,
        });
    }
    let lines: Vec<&[u16]> = content.units().split(|&u| u == u16::from(b'\n')).collect();
    let classes = get_classes(&ast);
    let mut checked = Checked {
        ast: &ast,
        classes: &classes,
        content: content.units(),
        lines: &lines,
        file_path,
        issues: Vec::new(),
    };
    rules::run(&mut checked)?;
    let issues = checked.issues;

    let methods = || classes.iter().flat_map(|c| get_methods(*c));
    let constructors = || classes.iter().flat_map(|c| get_constructors(*c));
    let metrics = FileMetrics {
        line_count: lines.len(),
        class_count: classes.len() + get_structs(&ast).len(),
        method_count: methods().count(),
        field_count: classes.iter().map(|c| get_fields(*c).len()).sum(),
        max_method_body_lines: methods().map(|m| m.body_line_count).max().unwrap_or(0),
        max_constructor_params: constructors()
            .map(|c| c.parameters.len())
            .max()
            .unwrap_or(0),
        dependency_count: classes.iter().map(|c| get_dependencies(*c).len()).sum(),
        inheritance_depth: 0,
    };
    let penalty: i64 = issues.iter().map(|i| i.severity.penalty()).sum();
    Ok(FileQualityReport {
        file_path: file_path.to_owned(),
        score: (100 - penalty).clamp(0, 100),
        issues,
        metrics,
    })
}

/// The longest string V8 makes.
const MAX_STRING_LENGTH: usize = 0x1fff_ffe8;

/// `await readFile(file, "utf-8")`. The `fs/promises` calls are ready at once until `sb_rt` can
/// run them off the spine.
fn read_file(file: &str) -> Ready<Result<JsString, String>> {
    let failed = |e: std::io::Error, at: &str| format!("{}, {at}", node_fs::reason(&e));
    let read = || {
        let mut opened = fs::File::open(file).map_err(|e| failed(e, &format!("open '{file}'")))?;
        let size = opened.metadata().map_or(0, |m| m.len());
        if size > 1 << 31 {
            return Err(format!("File size ({size}) is greater than 2 GiB"));
        }
        let mut bytes = Vec::new();
        opened
            .read_to_end(&mut bytes)
            .map_err(|e| failed(e, "read"))?;
        let text: Vec<u16> = String::from_utf8_lossy(&bytes).encode_utf16().collect();
        if text.len() > MAX_STRING_LENGTH {
            return Err("Cannot create a string longer than 0x1fffffe8 characters".to_owned());
        }
        Ok(JsString::from_units(text))
    };
    ready(read())
}

fn list(project_path: &str) -> Ready<Result<Vec<String>, sb_js::JsError>> {
    let mut options = Glob::new(Path::new(project_path));
    options.absolute = true;
    options.ignore = Ignore::Patterns(&[
        "**/node_modules/**",
        "**/Library/**",
        "**/Temp/**",
        "**/obj/**",
        "**/bin/**",
    ]);
    ready(glob(&["**/*.cs"], &options))
}

/// Analyzes every C# file of a project.
///
/// # Errors
///
/// A logger that was never made, and what the glob or a log call throws. A file that cannot be
/// read or analyzed is listed as skipped instead.
pub async fn analyze_project(project_path: &str) -> Result<ProjectQualityReport, QualityError> {
    let logger = get_logger()?;
    let mut meta = sb_log::logger::Meta::new();
    meta.insert("projectPath", project_path);
    logger.info("Starting code quality analysis", Some(meta))?;

    let files = list(project_path).await?;
    let mut file_reports = Vec::new();
    let mut skipped_files = Vec::new();
    for file_path in &files {
        let relative = path::relative(project_path, file_path, cwd);
        let failed = |why: &str| format!("read/parse failed: {why}");
        let reason = match read_file(file_path).await {
            Err(why) => failed(&why),
            Ok(content) => match analyze_file(&content, &relative) {
                Ok(report) => {
                    file_reports.push(report);
                    continue;
                }
                Err(QualityError::NotAnalyzed { reason, .. }) => reason,
                Err(other) => failed(&other.to_string()),
            },
        };
        logger.debug(format!("Not analyzed: {file_path} — {reason}"), None)?;
        skipped_files.push(SkippedFile {
            file_path: relative,
            reason,
        });
    }
    Ok(aggregate(file_reports, skipped_files))
}

fn aggregate(
    mut file_reports: Vec<FileQualityReport>,
    skipped_files: Vec<SkippedFile>,
) -> ProjectQualityReport {
    // In the glob's order, before the reports are sorted.
    let all: Vec<_> = file_reports.iter().flat_map(|r| r.issues.clone()).collect();
    let count = |severity| all.iter().filter(|i| i.severity == severity).count();
    let mut category_breakdown: Vec<(IssueCategory, usize)> = Vec::new();
    for issue in &all {
        match category_breakdown
            .iter_mut()
            .find(|(c, _)| *c == issue.category)
        {
            Some((_, n)) => *n += 1,
            None => category_breakdown.push((issue.category, 1)),
        }
    }
    let total: i64 = file_reports.iter().map(|r| r.score).sum();
    let overall_score =
        (!file_reports.is_empty()).then(|| round(total as f64 / file_reports.len() as f64));
    file_reports.sort_by_key(|r| r.score);
    let worst_files = file_reports
        .iter()
        .take(5)
        .map(|r| WorstFile {
            file_path: r.file_path.clone(),
            score: r.score,
        })
        .collect();
    let summary = QualitySummary {
        total_files: file_reports.len(),
        total_issues: all.len(),
        error_count: count(IssueSeverity::Error),
        warning_count: count(IssueSeverity::Warning),
        info_count: count(IssueSeverity::Info),
        category_breakdown,
        worst_files,
        skipped_files,
    };
    let top_issues = all
        .into_iter()
        .filter(|i| i.severity != IssueSeverity::Info)
        .take(20)
        .collect();
    ProjectQualityReport {
        overall_score,
        file_reports,
        summary,
        top_issues,
    }
}
