//! `src/skills/project-files.test.ts`: project-confined, bounded file access for the bundled file
//! skills.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_extensions::skills::project_files::{
    LineMatch, ProjectFiles, ProjectPathResult, ProjectWalk, ProjectWalkLimits, SearchableText,
    resolve_project_path, search_lines_in_worker,
};
#[cfg(unix)]
use sb_extensions::skills::project_files::{RegularFileRead, read_regular_file};
use sb_replay::TempDir;

struct Project {
    _dir: TempDir,
    base: String,
    root: String,
}

impl Project {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let base = sb_log::node_fs::canonicalize(dir.path())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        // As `resolve_project_path` names it, with the system's separator.
        let root = sb_js::path::join(&[&base, "project"]);
        std::fs::create_dir(&root).unwrap();
        Project {
            _dir: dir,
            base,
            root,
        }
    }

    fn context(&self) -> ToolContext {
        ToolContext {
            project_path: self.root.clone(),
            working_directory: self.base.clone(),
            read_only: false,
            ..ToolContext::default()
        }
    }

    fn put(&self, rel: &str, content: &str) -> String {
        let full = format!("{}/{rel}", self.root);
        std::fs::create_dir_all(std::path::Path::new(&full).parent().unwrap()).unwrap();
        std::fs::write(&full, content).unwrap();
        full
    }
}

async fn walk_all(root: String, limits: Option<ProjectWalkLimits>) -> (Vec<String>, ProjectWalk) {
    let mut walk = ProjectWalk { truncated: false };
    let mut files = ProjectFiles::new(&root, limits);
    let mut found = Vec::new();
    while let Some(file) = files.next(&mut walk).await.unwrap() {
        found.push(file.rel_path);
    }
    found.sort();
    (found, walk)
}

#[cfg(unix)]
fn mkfifo(path: &str) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn resolves_relative_input_against_the_project_root_and_refuses_what_path_guard_refuses() {
    let p = Project::new();
    p.put("a.txt", "x");
    let (context, root) = (p.context(), p.root.clone());
    sb_rt::run(async move {
        let resolve = |input: &str| resolve_project_path(context.clone(), input.to_owned());
        assert_eq!(
            resolve("a.txt").await.unwrap(),
            ProjectPathResult::Ok {
                full_path: sb_js::path::join(&[&root, "a.txt"])
            }
        );
        assert_eq!(
            resolve(".").await.unwrap(),
            ProjectPathResult::Ok {
                full_path: root.clone()
            }
        );
        let refused = |result: ProjectPathResult, word: &str| match result {
            ProjectPathResult::Refused { error } => assert!(error.contains(word), "{error}"),
            ok => panic!("not refused: {ok:?}"),
        };
        refused(resolve("..").await.unwrap(), "outside the project");
        refused(resolve(".env").await.unwrap(), "sensitive");
        std::fs::create_dir(format!("{root}/.ssh")).unwrap();
        refused(resolve(".ssh").await.unwrap(), "sensitive");
        let mut none = context.clone();
        none.project_path = String::new();
        assert!(matches!(
            resolve_project_path(none, ".".to_owned()).await.unwrap(),
            ProjectPathResult::Refused { .. }
        ));
    })
    .unwrap();
}

// reason: needs a FIFO.
#[cfg(unix)]
#[test]
fn yields_regular_files_only_never_through_symlinks_never_sensitive_entries() {
    let p = Project::new();
    p.put("a.txt", "x");
    p.put("dir/b.cs", "x");
    p.put(".env", "x");
    p.put("dir/.ssh/id_ed25519", "x");
    p.put("node_modules/pkg/index.js", "x");
    std::os::unix::fs::symlink(format!("{}/a.txt", p.root), format!("{}/link.txt", p.root))
        .unwrap();
    std::os::unix::fs::symlink(format!("{}/dir", p.root), format!("{}/link-dir", p.root)).unwrap();
    mkfifo(&format!("{}/pipe", p.root));
    let root = p.root.clone();
    let files = sb_rt::run(async move { walk_all(root, None).await.0 }).unwrap();
    assert_eq!(files, ["a.txt", "dir/b.cs"]);
}

#[test]
fn stops_at_the_entry_and_depth_limits_and_says_so() {
    let p = Project::new();
    for i in 0..5 {
        p.put(&format!("f{i}.txt"), "x");
    }
    let limits = |max_depth, max_entries| {
        Some(ProjectWalkLimits {
            max_depth,
            max_entries,
        })
    };
    let root = p.root.clone();
    sb_rt::run(async move {
        let (files, walk) = walk_all(root.clone(), limits(20.0, 3.0)).await;
        assert_eq!(files.len(), 3);
        assert!(walk.truncated);
        assert!(!walk_all(root.clone(), limits(20.0, 5.0)).await.1.truncated);

        std::fs::create_dir_all(format!("{root}/d1/d2")).unwrap();
        std::fs::write(format!("{root}/d1/d2/deep.txt"), "x").unwrap();
        let d1 = format!("{root}/d1");
        let (files, walk) = walk_all(d1.clone(), limits(0.0, 100.0)).await;
        assert!(files.is_empty());
        assert!(walk.truncated);
        assert_eq!(
            walk_all(d1, limits(1.0, 100.0)).await.0,
            [sb_js::path::join(&["d2/deep.txt"])]
        );
    })
    .unwrap();
}

// reason: needs a FIFO.
#[cfg(unix)]
#[test]
fn reads_a_regular_file_up_to_the_limit_and_refuses_anything_else() {
    let p = Project::new();
    let small = p.put("small.txt", "hello");
    let root = p.root.clone();
    sb_rt::run(async move {
        assert_eq!(
            read_regular_file(small.clone(), 5.0).await,
            RegularFileRead::Text {
                text: "hello".to_owned(),
                size: 5
            }
        );
        assert_eq!(
            read_regular_file(small.clone(), 4.0).await,
            RegularFileRead::TooLarge { size: 5 }
        );
        assert_eq!(
            read_regular_file(root.clone(), 100.0).await,
            RegularFileRead::NotAFile
        );
        assert!(matches!(
            read_regular_file(format!("{root}/missing"), 100.0).await,
            RegularFileRead::Error { .. }
        ));
        std::os::unix::fs::symlink(&small, format!("{root}/link.txt")).unwrap();
        assert!(matches!(
            read_regular_file(format!("{root}/link.txt"), 100.0).await,
            RegularFileRead::Error { .. }
        ));
        let pipe = format!("{root}/pipe");
        mkfifo(&pipe);
        assert_eq!(
            read_regular_file(pipe, 100.0).await,
            RegularFileRead::NotAFile
        );
    })
    .unwrap();
}

fn text(file: &str, content: &str) -> SearchableText {
    SearchableText {
        file: file.to_owned(),
        text: content.to_owned(),
    }
}

#[test]
fn returns_line_matches_capped() {
    sb_rt::run(async {
        let files = vec![text("a.txt", "one\nTWO\nthree TWO"), text("b.txt", "TWO")];
        let hit = |file: &str, line, content: &str| LineMatch {
            file: file.to_owned(),
            line,
            text: content.into(),
        };
        let found = search_lines_in_worker("TWO".to_owned(), files.clone(), 10.0, None)
            .await
            .unwrap();
        assert_eq!(
            found,
            Some(vec![
                hit("a.txt", 2, "TWO"),
                hit("a.txt", 3, "three TWO"),
                hit("b.txt", 1, "TWO"),
            ])
        );
        let capped = search_lines_in_worker("TWO".to_owned(), files, 2.0, None)
            .await
            .unwrap();
        assert_eq!(capped.unwrap().len(), 2);
    })
    .unwrap();
}

#[test]
fn abandons_a_pattern_that_runs_past_the_timeout_without_blocking_this_thread() {
    sb_rt::run(async {
        let ticks = Rc::new(Cell::new(0));
        let counted = ticks.clone();
        let interval = sb_rt::set_interval(10.0, move || counted.set(counted.get() + 1));
        let started = Instant::now();
        let found = search_lines_in_worker(
            "(x+x+)+y".to_owned(),
            vec![text("a", &"x".repeat(40))],
            10.0,
            Some(300.0),
        )
        .await;
        interval.clear();
        assert_eq!(found.unwrap(), None);
        assert!(started.elapsed().as_millis() < 5_000);
        assert!(ticks.get() > 5, "{}", ticks.get());
    })
    .unwrap();
}
