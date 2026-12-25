//! `agents/tools/file-read.test.ts`.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::vault::vault_interface::*;
use sb_js::json::Value;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_tools::agents::tools::file_read::FileReadTool;
use support::*;

fn fixtures() -> TempDir {
    let dir = TempDir::new("file-read-test-");
    write(&dir.join(&["hello.txt"]), "Hello\nWorld\nFoo\nBar\nBaz\n");
    write(
        &dir.join(&["five-lines.txt"]),
        "line1\nline2\nline3\nline4\nline5",
    );
    mkdir(&dir.join(&["subdir"]));
    dir
}

/// One read in the project `project`.
fn read_in(project: &str, members: Vec<(&'static str, Value)>) -> ToolExecutionResult {
    let project = project.to_owned();
    sb_rt::run(async move { call(&FileReadTool, &members, &context(&project)).await }).unwrap()
}

fn read_fixture(members: Vec<(&'static str, Value)>) -> ToolExecutionResult {
    let dir = fixtures();
    read_in(&dir.0, members)
}

#[test]
fn reads_a_normal_file_and_returns_content_with_line_numbers() {
    let result = read_fixture(vec![("path", text("hello.txt"))]);
    assert_eq!(result.is_error, None);
    assert!(has(&result, "hello.txt"));
    assert!(has(&result, "Hello"));
    assert!(has(&result, "World"));
    // Should have line-number formatting with " | "
    assert!(matches(&content(&result), r"\d+ \| Hello", ""));
    assert!(matches(&content(&result), r"\d+ \| World", ""));
}

#[test]
fn returns_is_error_when_file_is_not_found() {
    let result = read_fixture(vec![("path", text("nonexistent.txt"))]);
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "file not found"));
}

#[test]
fn returns_error_when_target_is_a_directory() {
    let result = read_fixture(vec![("path", text("subdir"))]);
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "not a file"));
}

#[test]
fn respects_offset_and_limit_parameters() {
    let result = read_fixture(vec![
        ("path", text("five-lines.txt")),
        ("offset", Value::Number(2.0)),
        ("limit", Value::Number(2.0)),
    ]);
    assert_eq!(result.is_error, None);
    assert!(has(&result, "line2"));
    assert!(has(&result, "line3"));
    // Should not contain lines outside the slice
    assert!(!matches(&content(&result), r"\| line1$", "m"));
    assert!(!matches(&content(&result), r"\| line4$", "m"));
    assert!(has(&result, "showing 2-3"));
}

#[test]
fn returns_error_when_path_is_empty() {
    let result = read_fixture(vec![("path", text(""))]);
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "required"));
}

#[test]
fn returns_error_for_files_larger_than_512kb() {
    let dir = fixtures();
    write(&dir.join(&["large-file.txt"]), &"x".repeat(512 * 1024 + 1));
    let result = read_in(&dir.0, vec![("path", text("large-file.txt"))]);
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "too large"));
}

#[test]
fn uses_default_offset_of_1_and_default_limit_of_2000() {
    let result = read_fixture(vec![("path", text("five-lines.txt"))]);
    assert_eq!(result.is_error, None);
    assert!(has(&result, "line1"));
    assert!(has(&result, "line5"));
    assert!(has(&result, "showing 1-5"));
}

#[test]
fn right_pads_line_numbers_to_5_characters() {
    let result = read_fixture(vec![("path", text("five-lines.txt"))]);
    assert_eq!(result.is_error, None);
    assert!(has(&result, "    1 | line1"));
    assert!(has(&result, "    2 | line2"));
}

/// `process.cwd()`.
fn cwd() -> String {
    std::env::current_dir()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
}

#[test]
fn reports_a_missing_file_as_a_missing_file() {
    let result = read_in(
        &cwd(),
        vec![("path", text("Assets/Nowhere/Deeper/Thing.cs"))],
    );
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "file not found"));
    assert!(has(&result, "Assets/Nowhere/Deeper/Thing.cs"));
    assert!(!has(&result, "Parent directory"));
}

#[test]
fn leaves_the_confinement_refusal_saying_what_it_means() {
    let result = read_in(&cwd(), vec![("path", text("../../../etc/hosts"))]);
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "outside the project directory"));
}

#[test]
fn names_what_the_directory_actually_holds() {
    let root = TempDir::new("strada-read-");
    write(&root.join(&["docs", "orchard-survey-overview.md"]), "x");
    write(&root.join(&["docs", "orchard-survey-checklist.md"]), "x");

    let result = read_in(&root.0, vec![("path", text("docs/orchard-brief.md"))]);

    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "file not found"));
    assert!(has(&result, "orchard-survey-overview.md"));
}

#[test]
fn prefers_the_names_that_start_like_the_one_asked_for() {
    let root = TempDir::new("strada-read-");
    // Uppercase so the directory's own byte order puts them ahead of the close match.
    for i in 0..8 {
        write(&root.join(&["docs", &format!("AAA-unrelated-{i}.md")]), "x");
    }
    write(&root.join(&["docs", "glacier-notes.md"]), "x");

    let result = read_in(&root.0, vec![("path", text("docs/glacier-missing.md"))]);

    // Position, not mere presence.
    let said = content(&result);
    let listed = said.split("that directory holds:").nth(1).unwrap_or("");
    assert_eq!(
        listed.find("glacier-notes.md"),
        Some(1),
        "the close match was not put first"
    );
}

#[test]
fn refuses_a_non_integer_offset_or_limit_instead_of_reading_nothing_under_a_nan_header_tls_17() {
    let dir = fixtures();
    let bad = read_in(
        &dir.0,
        vec![("path", text("hello.txt")), ("offset", text("x"))],
    );
    assert_eq!(bad.is_error, Some(true));
    assert!(has(&bad, "'offset' must be an integer"));
    let bad_limit = read_in(
        &dir.0,
        vec![("path", text("hello.txt")), ("limit", text("all"))],
    );
    assert_eq!(bad_limit.is_error, Some(true));
    let ok = read_in(
        &dir.0,
        vec![
            ("path", text("hello.txt")),
            ("offset", text("2")),
            ("limit", text("1")),
        ],
    );
    assert!(has(&ok, "showing 2-2"));
    assert!(has(&ok, "World"));
}

#[test]
fn says_nothing_extra_when_the_directory_is_not_there_either() {
    let root = TempDir::new("strada-read-");
    let result = read_in(&root.0, vec![("path", text("nowhere/at/all.md"))]);
    assert_eq!(result.is_error, Some(true));
    assert!(!has(&result, "that directory holds"));
}

/// `createFakeVault` with the `listFiles` and `readFile` of the case.
struct FakeVault {
    root: String,
    file: VaultFile,
    reads: RefCell<Vec<String>>,
}

#[async_trait::async_trait(?Send)]
impl IVault for FakeVault {
    fn id(&self) -> VaultId {
        "unity:test".into()
    }
    fn kind(&self) -> VaultKind {
        VaultKind::UnityProject
    }
    fn root_path(&self) -> String {
        self.root.clone()
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(vec![self.file.clone()])
    }
    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        self.reads.borrow_mut().push(path.to_owned());
        Ok("export const a = 1;\n".to_owned())
    }
    async fn init(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        unimplemented!()
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        unimplemented!()
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        unimplemented!()
    }
    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }
}

#[cfg(unix)]
#[test]
fn still_serves_the_read_from_the_vault_whichever_side_uses_the_alias() {
    let base = TempDir::new("file-read-alias-");
    let real = base.join(&["project"]);
    write(&join(&real, &["src", "a.ts"]), "export const a = 1;\n");
    let alias = base.join(&["alias"]);
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let st = std::fs::metadata(join(&real, &["src", "a.ts"])).unwrap();
    let mtime_ms = st
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        * 1e3;

    for (root_path, project_path) in [(&alias, &alias), (&alias, &real), (&real, &alias)] {
        let vault = Rc::new(FakeVault {
            root: root_path.clone(),
            file: VaultFile {
                path: "src/a.ts".to_owned(),
                blob_hash: "h".to_owned(),
                mtime_ms,
                size: st.len() as f64,
                lang: VaultFileLang::Typescript,
                kind: VaultFileKind::Source,
                indexed_at: 0.0,
            },
            reads: RefCell::default(),
        });
        let (registered, project) = (Rc::clone(&vault), project_path.clone());
        let result = sb_rt::run(async move {
            let registry = VaultRegistry::new();
            registry.register(registered, None).unwrap();
            let ctx = ToolContext {
                vault_registry: Some(Rc::new(registry)),
                ..context(&project)
            };
            call(&FileReadTool, &[("path", text("src/a.ts"))], &ctx).await
        })
        .unwrap();

        assert!(
            has(&result, "vault-cached"),
            "root {root_path}, project {project_path}"
        );
        assert!(vault.reads.borrow().iter().any(|p| p == "src/a.ts"));
    }
}
