//! Names, a milestone's rendered acceptance file, its assembly definition and the folder's bytes.

use sb_codeintel::agents::tools::unity::meta_file_utils::{
    generate_folder_meta_content, generate_meta_content,
};
use sb_js::{JsString, json, number::number_to_string, sort_by};

use crate::campaign::acceptance_constructs::constructs_named_by;
use crate::campaign::scope_types::{
    ACCEPTANCE_TEST_CATEGORY, ACCEPTANCE_TEST_NAMESPACE, AcceptanceCheckBody, AcceptanceRefusal,
    AcceptanceRefusalKind, AcceptanceSource, AcceptanceTestRef, RequirementBounds, RequirementRow,
};

use super::csharp::lexer::{
    comment_safe, cs_double, cs_string, indent_part, scan_csharp, split_cs_lines, trimmed_end,
    units,
};
use super::csharp::{check_body_sha, system_asserts_row};
use super::harness::{acceptance_fixture_source, sha256, sha256_prefix};
use super::unity_project::{
    AssemblyRef, ExcludedAssembly, project_packages, resolve_root, scan_assemblies,
};
use super::{
    ACCEPTANCE_ASMDEF_PATH, ACCEPTANCE_ASSEMBLY_NAME, ACCEPTANCE_DIR, ACCEPTANCE_FIXTURE_PATH,
    ACCEPTANCE_TEST_TIMEOUT_MS, AcceptanceFilesError,
};

/// A milestone id as a C# identifier. A lowercase system id only gains a capital; any other
/// spelling gets a hash of the original, so two ids never share a namespace.
pub fn acceptance_ident(milestone_id: &str) -> String {
    let parts: Vec<&str> = milestone_id
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
        .collect();
    let mut ident = parts.join("_");
    if ident.is_empty() {
        ident.push('M');
    }
    ident = match ident.chars().next() {
        Some(first) if first.is_ascii_digit() => format!("M_{ident}"),
        Some(first) => std::iter::once(first.to_ascii_uppercase())
            .chain(ident.chars().skip(1))
            .collect(),
        None => ident,
    };
    let plain = milestone_id.starts_with(|c: char| c.is_ascii_lowercase())
        && milestone_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if plain {
        return ident;
    }
    format!("{ident}_{}", sha256_prefix(&units(milestone_id), 6))
}

/// Where a milestone's acceptance file lives (project-relative).
pub fn acceptance_file_path(milestone_id: &str) -> String {
    format!(
        "{ACCEPTANCE_DIR}/Acceptance_{}.cs",
        acceptance_ident(milestone_id)
    )
}

/// `R<ordinal>_<fingerprint>` from the row id, so the name survives rows being added or
/// reordered around it. `wide` takes the whole fingerprint.
fn test_method_name(rid: &str, wide: bool) -> Result<String, AcceptanceFilesError> {
    let found = re!(r"^req-(\d+)-([0-9a-f]+)$", "i").exec(rid)?;
    let group = |i| found.as_ref().and_then(|m| crate::re::group(m, i));
    let ordinal = group(1).unwrap_or_else(|| "0".to_owned());
    let fingerprint = group(2)
        .unwrap_or_else(|| sha256(&units(rid)))
        .to_ascii_lowercase();
    let cut = if wide { 32 } else { 6 };
    let fingerprint: String = fingerprint.chars().take(cut).collect();
    Ok(format!("R{ordinal:0>3}_{fingerprint}"))
}

/// The system's own lines name the framework from the root, so no type a worker declares can
/// judge a row.
const NUNIT: &str = "global::NUnit.Framework";

/// What a check may name bare besides its own locals: the harness's protected members.
pub const ACCEPTANCE_HARNESS_MEMBERS: [&str; 18] = [
    "Boot",
    "Frames",
    "Seconds",
    "Until",
    "Driver",
    "PlaythroughView",
    "StartSessionForSetup",
    "Service",
    "AnyAudioPlaying",
    "ActiveScreens",
    "InputInjectable",
    "TapViewport",
    "TapScreen",
    "TapObject",
    "Drag",
    "Press",
    "BootSeconds",
    "SessionStartSeconds",
];

/// The NUnit constraint for a row's bounds; the numbers come from the GDD, never from a model.
fn bounds_constraint(bounds: &RequirementBounds) -> Result<String, AcceptanceFilesError> {
    let refused = |text: String| Err(AcceptanceFilesError::Refused(text));
    match bounds {
        RequirementBounds::Exact {
            value, tolerance, ..
        } => Ok(format!(
            "{NUNIT}.Is.EqualTo({}).Within({})",
            cs_double(*value)?,
            cs_double(tolerance.abs())?
        )),
        RequirementBounds::Range {
            lo,
            hi,
            lo_exclusive,
            hi_exclusive,
            ..
        } => {
            let (lo, hi) = (*lo, *hi);
            let lo_exclusive = lo_exclusive.unwrap_or(false);
            let hi_exclusive = hi_exclusive.unwrap_or(false);
            if lo.is_none() && hi.is_none() {
                return refused("a range bound needs lo, hi or both".to_owned());
            }
            if let (Some(lo), Some(hi)) = (lo, hi) {
                if lo > hi {
                    return refused(format!(
                        "a range bound has lo {} above hi {}",
                        number_to_string(lo),
                        number_to_string(hi)
                    ));
                }
                if !lo_exclusive && !hi_exclusive {
                    return Ok(format!(
                        "{NUNIT}.Is.InRange({}, {})",
                        cs_double(lo)?,
                        cs_double(hi)?
                    ));
                }
            }
            let mut parts = Vec::new();
            if let Some(lo) = lo {
                let name = if lo_exclusive {
                    "GreaterThan"
                } else {
                    "GreaterThanOrEqualTo"
                };
                parts.push(format!("{name}({})", cs_double(lo)?));
            }
            if let Some(hi) = hi {
                let name = if hi_exclusive {
                    "LessThan"
                } else {
                    "LessThanOrEqualTo"
                };
                parts.push(format!("{name}({})", cs_double(hi)?));
            }
            Ok(format!("{NUNIT}.Is.{}", parts.join(".And.")))
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AcceptanceTestInput<'a> {
    pub row: &'a RequirementRow,
    pub check: &'a AcceptanceCheckBody,
}

/// A rendered acceptance file; the caller adds the writer and revision count to store it as an
/// `AcceptanceSource`.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderedAcceptanceFile {
    pub milestone_id: String,
    pub path: String,
    pub source: JsString,
    pub sha256: String,
    pub tests: Vec<AcceptanceTestRef>,
}

/// The file's one using. It brings in no type name, only LINQ's extension methods.
const FILE_USING: &str = "using static global::System.Linq.Enumerable;";

/// `!value?.trim()`, turned round: the text of a part that says something.
fn said(part: Option<&JsString>) -> Option<&[u16]> {
    part.map(JsString::units)
        .filter(|u| !sb_js::trim_units(u).is_empty())
}

/// One milestone's acceptance file. Tests are in GDD order; each boots the game, runs the
/// writer's statements, and, for a numeric row, asserts the observation against the row's own
/// bounds. What the render cannot make honest it refuses.
pub fn render_acceptance_file(
    milestone_id: &str,
    tests: &[AcceptanceTestInput<'_>],
) -> Result<RenderedAcceptanceFile, AcceptanceFilesError> {
    let ident = acceptance_ident(milestone_id);
    let class_name = format!("Acceptance_{ident}");
    let namespace = format!("{ACCEPTANCE_TEST_NAMESPACE}.{ident}");
    let refused = |text: String| Err(AcceptanceFilesError::Refused(text));
    let mut seen = std::collections::HashSet::new();
    for AcceptanceTestInput { row, check } in tests {
        if check.rid != row.rid {
            return refused(format!(
                "a check for rid {} was given for row {}",
                check.rid, row.rid
            ));
        }
        if !seen.insert(row.rid.as_str()) {
            return refused(format!("row {} was given twice", row.rid));
        }
        if system_asserts_row(row) && said(check.observe.as_ref()).is_none() {
            return refused(format!(
                "row {} has GDD bounds: its check must observe (an expression), not assert",
                row.rid
            ));
        }
        if !system_asserts_row(row) && said(check.body.as_ref()).is_none() {
            return refused(format!("row {} needs a body that asserts", row.rid));
        }
    }
    let mut ordered = tests.to_vec();
    sort_by(&mut ordered, |a, b| {
        let by_span = a.row.span.start - b.row.span.start;
        if by_span != 0.0 && !by_span.is_nan() {
            return by_span;
        }
        match sb_js::cmp16(&a.row.rid, &b.row.rid) {
            std::cmp::Ordering::Less => -1.0,
            std::cmp::Ordering::Greater => 1.0,
            std::cmp::Ordering::Equal => 0.0,
        }
    });
    let narrow = ordered
        .iter()
        .map(|t| test_method_name(&t.row.rid, false))
        .collect::<Result<Vec<_>, _>>()?;
    let mut methods = Vec::with_capacity(ordered.len());
    for (t, name) in ordered.iter().zip(&narrow) {
        methods.push(if narrow.iter().filter(|n| *n == name).count() > 1 {
            test_method_name(&t.row.rid, true)?
        } else {
            name.clone()
        });
    }

    let inner = "            ";
    let mut body: Vec<Vec<u16>> = Vec::new();
    for (i, (AcceptanceTestInput { row, check }, method)) in
        ordered.iter().zip(&methods).enumerate()
    {
        let text_lines: Vec<Vec<u16>> = split_cs_lines(row.text.units())
            .into_iter()
            .map(comment_safe)
            .collect();
        if i > 0 {
            body.push(Vec::new());
        }
        for (k, line) in text_lines.iter().enumerate() {
            let mut out = if k == 0 {
                units(&format!("        // REQ {} — ", row.rid))
            } else {
                units("        //     ")
            };
            out.extend_from_slice(line);
            out.truncate(trimmed_end(&out).len());
            body.push(out);
        }
        body.push(units(&format!(
            "        [global::UnityEngine.TestTools.UnityTest, {NUNIT}.Timeout({ACCEPTANCE_TEST_TIMEOUT_MS})]"
        )));
        body.push(units(&format!(
            "        public global::System.Collections.IEnumerator {method}()"
        )));
        body.push(units("        {"));
        body.push(units(&format!("{inner}yield return Boot();")));
        if let Some(setup) = said(check.setup.as_ref()) {
            body.extend(indent_part(setup, inner));
        }
        match &row.bounds {
            Some(bounds) if system_asserts_row(row) => {
                let observed = check.observe.as_ref().map_or(&[][..], JsString::units);
                let observe = indent_part(observed, "");
                // A comment ending the observation would swallow a `);` on its line.
                let last = observe.last().map_or(&[][..], Vec::as_slice);
                let code = scan_csharp(&observe.join(&u16::from(b'\n')), true)?.code;
                let last_code = code
                    .rsplit(|&u| u == u16::from(b'\n'))
                    .next()
                    .unwrap_or(&[]);
                let swallowed = trimmed_end(last_code).len() < trimmed_end(last).len();
                let close = if swallowed {
                    format!("\n{inner});")
                } else {
                    ");".to_owned()
                };
                // `double`, not `var`: a worker's `class var` would type a `var` local.
                let mut line = units(&format!("{inner}double observed = (double)("));
                line.extend(observe.join(units(&format!("\n{inner}    ")).as_slice()));
                line.extend(units(&close));
                body.push(line);
                let mut line = units(&format!(
                    "{inner}{NUNIT}.Assert.That(observed, {}, ",
                    bounds_constraint(bounds)?
                ));
                let mut message = units(&format!("{}: ", row.rid));
                message.extend_from_slice(row.text.units());
                line.extend(cs_string(&message));
                line.extend(units(");"));
                body.push(line);
            }
            _ => {
                if let Some(act) = said(check.act.as_ref()) {
                    body.extend(indent_part(act, inner));
                }
                let statements = check.body.as_ref().map_or(&[][..], JsString::units);
                body.extend(indent_part(statements, inner));
            }
        }
        body.push(units("        }"));
    }

    let quoted =
        json::stringify(&json::Value::String(milestone_id.into())).expect("a string is flat");
    let quoted = re!(r"\r\n|[\r\n\u0085\u2028\u2029]", "g").replace_u(&units(&quoted), " ")?;
    let mut title = units("// Strada acceptance checks for milestone ");
    title.extend(comment_safe(&quoted));
    title.extend(units("."));
    let category = String::from_utf16_lossy(&cs_string(&units(ACCEPTANCE_TEST_CATEGORY)));
    let mut lines = vec![title];
    lines.extend(
        [
            "// System-owned: Strada.Brain writes this file from the approved GDD and restores the".to_owned(),
            "// stored bytes before every commit and measurement. Edits are reverted and reported.".to_owned(),
            "// Every type is spelled from the root (global::); the file imports only LINQ's extension methods.".to_owned(),
            String::new(),
            format!("namespace {namespace}"),
            "{".to_owned(),
            format!("    {FILE_USING}"),
            String::new(),
            format!("    [{NUNIT}.TestFixture, {NUNIT}.Category({category})]"),
            format!("    public sealed class {class_name} : global::{ACCEPTANCE_TEST_NAMESPACE}.AcceptanceFixture"),
            "    {".to_owned(),
        ]
        .iter()
        .map(|l| units(l)),
    );
    lines.extend(body);
    lines.extend(["    }", "}", ""].map(units));
    let source = super::harness::stamp_csharp(&lines.join(&u16::from(b'\n')));

    let mut refs = Vec::with_capacity(ordered.len());
    for (AcceptanceTestInput { row, check }, method) in ordered.iter().zip(&methods) {
        refs.push(AcceptanceTestRef {
            rid: row.rid.clone(),
            test_name: format!("{namespace}.{class_name}.{method}"),
            body_sha: check_body_sha(check),
            // What the body itself names, so a row's construct is evidence rather than a claim.
            constructs: Some(constructs_named_by(check)?),
            writer: None,
            check: None,
        });
    }
    Ok(RenderedAcceptanceFile {
        milestone_id: milestone_id.to_owned(),
        path: acceptance_file_path(milestone_id),
        sha256: sha256(&source),
        source: JsString::from_units(source),
        tests: refs,
    })
}

/// The package each optional part of the harness needs, and the symbol its assembly defines when
/// the project has it, so the same bytes compile without audio, physics or uGUI.
const VERSION_DEFINES: [(&str, &str); 7] = [
    ("com.unity.inputsystem", "STRADA_ACCEPTANCE_INPUT_SYSTEM"),
    ("com.unity.ugui", "STRADA_ACCEPTANCE_UGUI"),
    ("com.unity.modules.ui", "STRADA_ACCEPTANCE_UI_MODULE"),
    (
        "com.unity.modules.uielements",
        "STRADA_ACCEPTANCE_UIELEMENTS",
    ),
    ("com.unity.modules.audio", "STRADA_ACCEPTANCE_AUDIO"),
    ("com.unity.modules.physics", "STRADA_ACCEPTANCE_PHYSICS"),
    ("com.unity.modules.physics2d", "STRADA_ACCEPTANCE_PHYSICS2D"),
];

fn text(value: &str) -> json::Value {
    json::Value::String(value.into())
}

fn object<const N: usize>(entries: [(&str, json::Value); N]) -> json::Value {
    let mut out = json::Object::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    json::Value::Object(out)
}

/// `Strada.Acceptance.asmdef` for these references; everything else in it is fixed.
pub fn render_acceptance_asmdef(references: &[JsString]) -> String {
    let empty = || json::Value::Array(Vec::new());
    let defines = VERSION_DEFINES.map(|(name, define)| {
        object([
            ("name", text(name)),
            ("expression", text("0.0.0")),
            ("define", text(define)),
        ])
    });
    let asmdef = object([
        ("name", text(ACCEPTANCE_ASSEMBLY_NAME)),
        ("rootNamespace", text(ACCEPTANCE_TEST_NAMESPACE)),
        (
            "references",
            json::Value::Array(
                references
                    .iter()
                    .map(|r| json::Value::String(r.clone()))
                    .collect(),
            ),
        ),
        ("includePlatforms", empty()),
        ("excludePlatforms", empty()),
        ("allowUnsafeCode", json::Value::Bool(false)),
        ("overrideReferences", json::Value::Bool(true)),
        (
            "precompiledReferences",
            json::Value::Array(vec![text("nunit.framework.dll")]),
        ),
        ("autoReferenced", json::Value::Bool(false)),
        (
            "defineConstraints",
            json::Value::Array(vec![text("UNITY_INCLUDE_TESTS")]),
        ),
        ("versionDefines", json::Value::Array(defines.into())),
        ("noEngineReferences", json::Value::Bool(false)),
    ]);
    let body = json::stringify_pretty(&asmdef, "    ").expect("a shallow object");
    format!("{body}\n")
}

/// An asmdef the system rendered for some set of references.
pub(super) fn is_rendered_asmdef(found: &str) -> bool {
    let Ok(parsed) = json::parse(found) else {
        return false;
    };
    let references = parsed
        .as_object()
        .and_then(|o| o.get("references"))
        .and_then(json::Value::as_array);
    let Some(references) = references else {
        return false;
    };
    references
        .iter()
        .map(|r| r.as_str().cloned())
        .collect::<Option<Vec<_>>>()
        .is_some_and(|r| render_acceptance_asmdef(&r) == found)
}

/// The acceptance assembly for a project.
#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceAssemblyPlan {
    /// The rendered `Strada.Acceptance.asmdef`.
    pub asmdef: String,
    pub references: Vec<JsString>,
    /// The game's runtime assemblies it references.
    pub runtime: Vec<AssemblyRef>,
    /// Assemblies left out, and why.
    pub excluded: Vec<ExcludedAssembly>,
    /// Set when no check could be built or observe the game here: the rows are unmeasurable,
    /// not red.
    pub refusal: Option<AcceptanceRefusal>,
}

/// The acceptance assembly for this project, from its asmdefs as they are now. It references the
/// game's runtime assemblies, never an Editor or test assembly, plus Strada.Core, the test
/// runner, and the Input System and uGUI when the project has them.
pub fn plan_acceptance_assembly(
    project_root: &str,
) -> Result<AcceptanceAssemblyPlan, AcceptanceFilesError> {
    let root = resolve_root(project_root);
    let scan = scan_assemblies(&root)?;
    let packages = project_packages(&root);
    let mut references: Vec<JsString> = vec!["Strada.Core".into(), "UnityEngine.TestRunner".into()];
    references.extend(scan.runtime.iter().map(|a| a.name.clone()));
    if packages.contains(&JsString::from("com.unity.inputsystem")) {
        references.push("Unity.InputSystem".into());
    }
    if packages.contains(&JsString::from("com.unity.ugui")) {
        references.push("UnityEngine.UI".into());
    }
    let detail = if !packages.contains(&JsString::from("com.strada.core"))
        && !scan.framework_in_assets
    {
        Some(
            "the project has no Strada.Core (no com.strada.core package and no Strada.Core asmdef under Assets/), which the acceptance harness reads the game through",
        )
    } else if scan.runtime.is_empty() {
        Some(
            "the game has no runtime assembly definition under Assets/ that a test assembly can reference (scripts in Assembly-CSharp cannot be referenced), so no acceptance check can observe it",
        )
    } else {
        None
    };
    Ok(AcceptanceAssemblyPlan {
        asmdef: render_acceptance_asmdef(&references),
        references,
        runtime: scan.runtime,
        excluded: scan.excluded,
        refusal: detail.map(|detail| AcceptanceRefusal {
            kind: AcceptanceRefusalKind::NoAssembly,
            detail: detail.into(),
        }),
    })
}

/// A `.meta` GUID that is the same on every machine and every write.
pub fn acceptance_guid(path: &str) -> String {
    sha256_prefix(&units(&format!("strada-acceptance:{path}")), 32)
}

/// Unity's own spelling of an asmdef's meta.
fn asmdef_meta(guid: &str) -> String {
    format!(
        "fileFormatVersion: 2\nguid: {guid}\nAssemblyDefinitionImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
    )
}

/// What the harness adds to the stored milestone files: its assembly and its fixture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AcceptanceHarness {
    /// Defaults to `plan_acceptance_assembly(project_root).asmdef`.
    pub asmdef: Option<String>,
    /// Defaults to `acceptance_fixture_source()`.
    pub fixture: Option<String>,
}

fn is_stored_path(path: &str) -> bool {
    path.strip_prefix(ACCEPTANCE_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|name| name.strip_suffix(".cs"))
        .is_some_and(|stem| {
            !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// Every byte the acceptance folder may hold in this project, by project-relative path, metas
/// included, in the order they are written.
pub fn acceptance_file_set(
    project_root: &str,
    sources: &[AcceptanceSource],
    harness: &AcceptanceHarness,
) -> Result<Vec<(String, JsString)>, AcceptanceFilesError> {
    let mut files: Vec<(String, JsString)> = Vec::new();
    let mut set = |path: String, content: JsString| files.push((path, content));
    set(
        format!("{ACCEPTANCE_DIR}.meta"),
        generate_folder_meta_content(&acceptance_guid(ACCEPTANCE_DIR)).into(),
    );
    set(
        ACCEPTANCE_FIXTURE_PATH.to_owned(),
        harness
            .fixture
            .as_deref()
            .unwrap_or_else(|| acceptance_fixture_source())
            .into(),
    );
    set(
        format!("{ACCEPTANCE_FIXTURE_PATH}.meta"),
        generate_meta_content(&acceptance_guid(ACCEPTANCE_FIXTURE_PATH), ".cs").into(),
    );
    let asmdef = match &harness.asmdef {
        Some(asmdef) => asmdef.clone(),
        None => plan_acceptance_assembly(project_root)?.asmdef,
    };
    set(ACCEPTANCE_ASMDEF_PATH.to_owned(), asmdef.into());
    set(
        format!("{ACCEPTANCE_ASMDEF_PATH}.meta"),
        asmdef_meta(&acceptance_guid(ACCEPTANCE_ASMDEF_PATH)).into(),
    );
    for source in sources {
        let refused = |text: String| Err(AcceptanceFilesError::Refused(text));
        if !is_stored_path(&source.path) {
            let quoted = json::stringify(&json::Value::String(source.path.as_str().into()))
                .expect("a string is flat");
            return refused(format!(
                "stored acceptance file {quoted} is not a .cs file directly under {ACCEPTANCE_DIR}"
            ));
        }
        if files.iter().any(|(path, _)| *path == source.path) {
            return refused(format!(
                "stored acceptance file {} is stored twice, or overwrites the harness",
                source.path
            ));
        }
        if sha256(source.source.units()) != source.sha256 {
            return refused(format!(
                "stored acceptance file {} does not match its sha256: the stored bytes are damaged",
                source.path
            ));
        }
        files.push((source.path.clone(), source.source.clone()));
        files.push((
            format!("{}.meta", source.path),
            generate_meta_content(&acceptance_guid(&source.path), ".cs").into(),
        ));
    }
    Ok(files)
}
