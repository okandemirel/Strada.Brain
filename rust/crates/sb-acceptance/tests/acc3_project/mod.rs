//! What the ported `acceptance-files.test.ts` cases share: its rows, checks and throwaway
//! projects.

#![allow(dead_code, clippy::unwrap_used)]

use std::fs;

use sb_acceptance::campaign::acceptance_files::*;
use sb_acceptance::campaign::scope_types::*;
use sb_values::campaign::campaign_planner::requirement_tokens;
use sha2::{Digest as _, Sha256};

/// NUnit's and Strada.Core's names as a check spells them: from the root.
pub const NUNIT: &str = "global::NUnit.Framework";
pub const OUTCOME: &str = "global::Strada.Core.Play.PlaythroughOutcome";

/// The assertion a tamper test weakens.
pub fn won() -> String {
    format!("{NUNIT}.Is.EqualTo({OUTCOME}.Won)")
}

pub fn row() -> RequirementRow {
    let text = "The player must reach the exit within 90 seconds.";
    RequirementRow {
        rid: "req-007-a1b2c3d4e5f6".to_owned(),
        encoded: text.into(),
        label: None,
        text: text.into(),
        section: "Core loop".into(),
        section_path: None,
        section_number: None,
        line: 12.0,
        span: RowSpan {
            start: 100.0,
            end: 150.0,
        },
        kind: RequirementKind::Rule,
        source: RequirementSource::Extracted,
        bounds: None,
        owner: None,
        ownership: Vec::new(),
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: Vec::new(),
        last: None,
        gdd_sha256: "f".repeat(64),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

pub fn range(lo: Option<f64>, hi: Option<f64>, exclusive: bool) -> RequirementBounds {
    RequirementBounds::Range {
        lo,
        hi,
        lo_exclusive: exclusive.then_some(true),
        hi_exclusive: exclusive.then_some(true),
        unit: None,
        hi_first: false,
    }
}

pub fn constant_row() -> RequirementRow {
    RequirementRow {
        rid: "req-012-0123456789ab".to_owned(),
        text: "Coyote time is 0.14–0.22 s.".into(),
        kind: RequirementKind::Range,
        bounds: Some(RequirementBounds::Range {
            lo: Some(0.14),
            hi: Some(0.22),
            lo_exclusive: None,
            hi_exclusive: None,
            unit: Some("s".into()),
            hi_first: false,
        }),
        span: RowSpan {
            start: 300.0,
            end: 330.0,
        },
        ..row()
    }
}

pub fn observe(rid: &str, expression: &str) -> AcceptanceCheckBody {
    AcceptanceCheckBody {
        rid: rid.to_owned(),
        observe: Some(expression.into()),
        ..Default::default()
    }
}

pub fn body_check(rid: &str, body: &str) -> AcceptanceCheckBody {
    AcceptanceCheckBody {
        rid: rid.to_owned(),
        body: Some(body.into()),
        ..Default::default()
    }
}

pub fn good_rule_check() -> AcceptanceCheckBody {
    AcceptanceCheckBody {
        setup: Some("yield return StartSessionForSetup(1);".into()),
        ..body_check(
            "req-007-a1b2c3d4e5f6",
            &format!(
                "yield return Until(() => Driver.Outcome != {OUTCOME}.None, 95f);\n{NUNIT}.Assert.That(Driver.Outcome, {});",
                won()
            ),
        )
    }
}

pub fn render(
    milestone: &str,
    tests: &[(RequirementRow, AcceptanceCheckBody)],
) -> Result<RenderedAcceptanceFile, AcceptanceFilesError> {
    let tests: Vec<AcceptanceTestInput<'_>> = tests
        .iter()
        .map(|(row, check)| AcceptanceTestInput { row, check })
        .collect();
    render_acceptance_file(milestone, &tests)
}

pub fn sha256(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// C# bearing the stamp the system puts on what it writes.
pub fn stamped_like(body: &str) -> String {
    let stamp: String = sha256(body).chars().take(16).collect();
    format!("// strada-acceptance {stamp}\n{body}")
}

/// `/pattern/.test(text)`.
pub fn matches(text: &str, pattern: &str) -> bool {
    sb_js::Regex::new(pattern, "").unwrap().test(text).unwrap()
}

/// `/pattern/i.test(text)`.
pub fn matches_any_case(text: &str, pattern: &str) -> bool {
    sb_js::Regex::new(pattern, "i").unwrap().test(text).unwrap()
}

pub fn replace_all(text: &str, pattern: &str, flags: &str, with: &str) -> String {
    sb_js::Regex::new(pattern, flags)
        .unwrap()
        .replace(text, with)
        .unwrap()
}

/// A Unity project built on Strada.Core, with no game code yet.
pub struct Project {
    pub path: String,
    _dir: sb_replay::TempDir,
}

pub const BASE_MANIFEST: &str = r#"{"dependencies":{"com.strada.core":"file:Submodules/Strada.Core","com.unity.test-framework":"1.6.0"}}"#;

impl Project {
    pub fn new() -> Self {
        let dir = sb_replay::TempDir::new().unwrap();
        let project = Project {
            path: dir.path(),
            _dir: dir,
        };
        fs::create_dir_all(project.join("Assets")).unwrap();
        fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        project.put("Packages/manifest.json", BASE_MANIFEST);
        project
    }

    pub fn join(&self, rel: &str) -> String {
        format!("{}/{rel}", self.path)
    }

    pub fn put(&self, rel: &str, text: &str) {
        let path = self.join(rel);
        fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.join(rel)).unwrap()
    }

    pub fn exists(&self, rel: &str) -> bool {
        std::path::Path::new(&self.join(rel)).exists()
    }
}

/// `JSON.stringify({ name, references: ["Strada.Core"], includePlatforms: [], ...extra }, null, 4)`,
/// each of `extra` a list of strings.
pub fn asmdef(name: &str, extra: &[(&str, &[&str])]) -> String {
    use sb_js::json::{Object, Value, stringify_pretty};
    let list =
        |items: &[&str]| Value::Array(items.iter().map(|&i| Value::String(i.into())).collect());
    let mut out = Object::new();
    out.insert("name", Value::String(name.into()));
    out.insert("references", list(&["Strada.Core"]));
    out.insert("includePlatforms", list(&[]));
    for (key, items) in extra {
        out.insert(*key, list(items));
    }
    stringify_pretty(&Value::Object(out), "    ").unwrap()
}

pub fn digest(project: &Project, row_text: &str, cap: Option<usize>) -> String {
    public_surface_digest(&project.path, &requirement_tokens(row_text), cap).unwrap()
}

pub fn stored_source(
    milestone: &str,
    tests: &[(RequirementRow, AcceptanceCheckBody)],
) -> AcceptanceSource {
    let rendered = render(milestone, tests).unwrap();
    AcceptanceSource {
        milestone_id: milestone.to_owned(),
        path: rendered.path,
        sha256: rendered.sha256,
        source: rendered.source,
        writer: AcceptanceWriter {
            provider: "stub".to_owned(),
            model: "stub-1".to_owned(),
            independence: WriterIndependence::DifferentModel,
        },
        revisions: 1.0,
        tests: rendered.tests,
    }
}
