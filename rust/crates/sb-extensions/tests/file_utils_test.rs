//! `skills/bundled/file-utils/file-utils.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod ext2;

use std::cell::Cell;
use std::rc::Rc;

use ext2::{Project, call, file_tool, on_runtime, strings_input};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::Value;

/// Root reads what mode 000 denies, so the two cases about that ran as an ordinary user do not
/// run as root, as in the original.
#[cfg(unix)]
fn can_deny_read(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::File::open(path).is_err()
}

#[cfg(unix)]
fn allow_read(path: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

async fn stats(input: &[(&str, &str)], context: ToolContext) -> (String, bool) {
    call(&file_tool("file_stats"), strings_input(input), context).await
}

async fn search(world: &Project, directory: &str, pattern: &str) -> (String, bool) {
    let input = strings_input(&[("directory", directory), ("pattern", pattern)]);
    call(&file_tool("file_line_search"), input, world.context()).await
}

async fn find_large(world: &Project, directory: &str, min_kb: Option<f64>) -> (String, bool) {
    let mut input = strings_input(&[("directory", directory)]);
    if let Some(min_kb) = min_kb {
        input.insert("minSizeKb", Value::Number(min_kb));
    }
    let (content, error) = call(&file_tool("file_find_large"), input, world.context()).await;
    // `path.relative` gives `\\` on Windows; the list is compared with `/`.
    if cfg!(windows) {
        return (content.replace('\\', "/"), error);
    }
    (content, error)
}

#[test]
fn returns_file_statistics_for_a_file_resolved_against_the_project_root() {
    on_runtime(async {
        let world = Project::default();
        let full = world.put("test.txt", "hello world\nfoo bar baz\n");
        let (content, _) = stats(&[("path", "test.txt")], world.context()).await;
        for part in [
            format!("File: {full}"),
            "Lines: 3".into(),
            "Words: 5".into(),
            "Characters: 24".into(),
            "Size: 24 B".into(),
        ] {
            assert!(content.contains(&part), "{content}");
        }
        // An absolute path inside the project is accepted too.
        let (content, _) = stats(&[("path", &full)], world.context()).await;
        assert!(content.contains("Lines: 3"));
    });
}

#[test]
fn returns_error_when_path_parameter_is_missing() {
    on_runtime(async {
        let (content, error) = stats(&[], Project::default().context()).await;
        assert!(content.contains("Error") && content.contains("required") && error);
    });
}

#[test]
fn returns_error_when_path_is_not_a_file() {
    on_runtime(async {
        let world = Project::default();
        std::fs::create_dir(format!("{}/somedir", world.dir)).unwrap();
        let (content, error) = stats(&[("path", "somedir")], world.context()).await;
        assert!(content.contains("Error") && content.contains("not a file") && error);
    });
}

#[test]
fn returns_error_when_file_does_not_exist() {
    on_runtime(async {
        let world = Project::default();
        let (content, error) = stats(&[("path", "missing.txt")], world.context()).await;
        assert!(content.contains("Error") && content.contains("ENOENT") && error);
    });
}

#[test]
fn rejects_path_with_null_byte() {
    on_runtime(async {
        let world = Project::default();
        let (content, error) = stats(&[("path", "evil\0file.txt")], world.context()).await;
        assert!(content.contains("Error") && content.contains("invalid characters") && error);
    });
}

#[test]
fn refuses_paths_outside_the_project_and_sensitive_files_inside_it() {
    on_runtime(async {
        let world = Project::default();
        let secret = world.put_at(&world.outside, "secret.txt", "TOKEN=outside");
        world.put(".env", "TOKEN=inside");
        world.link(&secret, "link.txt");
        for path in [&secret, "../outside/secret.txt", "link.txt", "/etc/passwd"] {
            let (content, error) = stats(&[("path", path)], world.context()).await;
            assert!(content.contains("outside the project directory"), "{path}");
            assert!(error, "{path}");
        }
        let (content, error) = stats(&[("path", ".env")], world.context()).await;
        assert!(content.contains("sensitive files is not permitted") && error);
    });
}

#[test]
fn refuses_without_a_project_directory() {
    on_runtime(async {
        let context = ToolContext {
            project_path: String::new(),
            ..Project::default().context()
        };
        let (content, error) = stats(&[("path", "test.txt")], context).await;
        assert!(content.contains("No project directory") && error);
    });
}

#[test]
fn returns_error_when_directory_parameter_is_missing() {
    on_runtime(async {
        let world = Project::default();
        let tool = file_tool("file_find_large");
        let (content, error) = call(&tool, strings_input(&[]), world.context()).await;
        assert!(content.contains("Error") && content.contains("required") && error);
    });
}

#[test]
fn finds_large_files_sorted_by_size_descending() {
    on_runtime(async {
        let world = Project::default();
        world.put("big.bin", vec![0; 3 * 1024]);
        world.put("small.txt", vec![0; 100]);
        world.put("nested/medium.log", vec![0; 2 * 1024]);
        let (content, _) = find_large(&world, ".", Some(1.0)).await;
        assert!(content.contains("Found 2 file(s)") && content.contains("big.bin"));
        assert!(content.contains("nested/medium.log") && !content.contains("small.txt"));
        assert!(content.find("big.bin") < content.find("medium.log"));
    });
}

#[test]
fn uses_default_min_size_kb_of_1024_when_not_specified() {
    on_runtime(async {
        let world = Project::default();
        world.put("large.bin", vec![0; 500 * 1024]);
        let (content, _) = find_large(&world, ".", None).await;
        assert!(content.contains("No files larger than"));
    });
}

#[test]
fn limits_results_to_20_files() {
    on_runtime(async {
        let world = Project::default();
        for i in 0..25 {
            world.put(&format!("file{i}.bin"), vec![0; 2 * 1024]);
        }
        let (content, _) = find_large(&world, ".", Some(1.0)).await;
        assert!(content.contains("Found 25 file(s)"));
        let listed = content.split('\n').filter(|l| l.ends_with(".bin")).count();
        assert_eq!(listed, 20);
    });
}

#[test]
fn rejects_directories_outside_the_project_and_null_bytes() {
    on_runtime(async {
        let world = Project::default();
        let (content, error) = find_large(&world, &world.outside, None).await;
        assert!(content.contains("outside the project directory") && error);
        let (content, error) = find_large(&world, "sub\0evil", None).await;
        assert!(content.contains("invalid characters") && error);
    });
}

#[test]
fn does_not_follow_symlinks_out_of_the_project() {
    on_runtime(async {
        let world = Project::default();
        let huge = world.put_at(&world.outside, "huge.bin", vec![0; 4 * 1024]);
        world.link(&world.outside, "linked-dir");
        world.link(&huge, "linked.bin");
        let (content, _) = find_large(&world, ".", Some(1.0)).await;
        assert!(content.contains("No files larger than"));
    });
}

#[test]
fn search_returns_error_when_directory_parameter_is_missing() {
    on_runtime(async {
        let tool = file_tool("file_line_search");
        let input = strings_input(&[("pattern", "test")]);
        let (content, error) = call(&tool, input, Project::default().context()).await;
        assert!(content.contains("Error") && content.contains("required") && error);
    });
}

#[test]
fn returns_error_when_pattern_parameter_is_missing() {
    on_runtime(async {
        let tool = file_tool("file_line_search");
        let input = strings_input(&[("directory", ".")]);
        let (content, error) = call(&tool, input, Project::default().context()).await;
        assert!(content.contains("Error") && content.contains("required") && error);
    });
}

#[test]
fn finds_matching_lines_in_files() {
    on_runtime(async {
        let world = Project::default();
        world.put(
            "app.ts",
            "import express from 'express';\nconst TODO = 'fix this';\nexport default app;",
        );
        world.put("readme.md", "# README\nThis is a TODO item\n");
        let (content, _) = search(&world, ".", "TODO").await;
        assert!(content.contains("Found 2 match(es)"));
        assert!(content.contains("app.ts:2:") && content.contains("readme.md:2:"));
    });
}

#[test]
fn supports_regex_patterns() {
    on_runtime(async {
        let world = Project::default();
        world.put(
            "code.ts",
            "const x = 42;\nfunction hello() {}\nconst y = 99;\n",
        );
        let (content, _) = search(&world, ".", "^const\\s+\\w+\\s*=").await;
        assert!(content.contains("Found 2 match(es)"));
        assert!(content.contains("code.ts:1:") && content.contains("code.ts:3:"));
    });
}

#[test]
fn returns_error_for_invalid_regex() {
    on_runtime(async {
        let (content, error) = search(&Project::default(), ".", "[invalid").await;
        assert!(content.contains("Error") && content.contains("Invalid regex") && error);
    });
}

#[test]
fn returns_no_matches_message_when_nothing_found() {
    on_runtime(async {
        let world = Project::default();
        world.put("empty.txt", "nothing here\n");
        let (content, _) = search(&world, ".", "MISSING").await;
        assert!(content.contains("No matches found"));
    });
}

#[test]
fn limits_results_to_50_matches() {
    on_runtime(async {
        let world = Project::default();
        let lines: Vec<String> = (0..60).map(|i| format!("line {i} MATCH")).collect();
        world.put("big.txt", lines.join("\n"));
        let (content, _) = search(&world, ".", "MATCH").await;
        assert!(content.contains("Found 50 match(es)"));
        assert!(content.contains("Results limited to 50"));
    });
}

// reason: needs mode 000.
#[cfg(unix)]
#[test]
fn names_the_files_it_could_not_read_or_that_were_over_the_size_limit() {
    on_runtime(async {
        let world = Project::default();
        world.put("ok.txt", "nothing here\n");
        let locked = world.put("Assets/locked.txt", "TODO hidden\n");
        if !can_deny_read(&locked) {
            return;
        }
        world.put(
            "Assets/big.unity",
            format!("TODO\n{}", "x".repeat(1024 * 1024)),
        );
        let (content, _) = search(&world, ".", "TODO").await;
        allow_read(&locked);
        assert!(
            content.starts_with("No matches found for pattern \"TODO\" in the 1 file(s) searched")
        );
        assert!(
            content
                .contains("1 file(s) could not be read and were NOT searched: Assets/locked.txt")
        );
        assert!(content.contains("1 file(s) over 1.0 MB were NOT searched: Assets/big.unity"));
    });
}

// reason: needs mode 000.
#[cfg(unix)]
#[test]
fn says_no_file_was_searched_when_every_file_was_skipped() {
    on_runtime(async {
        let world = Project::default();
        let locked = world.put("locked.txt", "TODO hidden\n");
        if !can_deny_read(&locked) {
            return;
        }
        let (content, _) = search(&world, ".", "TODO").await;
        allow_read(&locked);
        assert!(content.starts_with("No files were searched for pattern \"TODO\""));
        assert!(content.contains("locked.txt"));
    });
}

#[test]
fn rejects_over_long_patterns() {
    on_runtime(async {
        let (content, _) = search(&Project::default(), ".", &"a".repeat(501)).await;
        assert!(content.contains("pattern too long"));
    });
}

#[test]
fn stops_a_catastrophically_backtracking_pattern_without_blocking_the_event_loop() {
    on_runtime(async {
        let world = Project::default();
        world.put("uniform.txt", format!("{}\n", "x".repeat(40)));
        let ticks = Rc::new(Cell::new(0));
        let counter = ticks.clone();
        let interval = sb_rt::set_interval(20.0, move || counter.set(counter.get() + 1));
        let started = std::time::Instant::now();
        let (content, _) = search(&world, ".", "(x+x+)+y").await;
        interval.clear();
        assert!(content.contains("took too long"));
        assert!(started.elapsed().as_secs() < 10);
        // The logic thread kept running timers while the pattern ran.
        assert!(ticks.get() > 10);
    });
}

#[test]
fn searching_dot_sees_only_the_project_never_sensitive_files_or_anything_outside_it() {
    on_runtime(async {
        let world = Project::default();
        world.put("notes.txt", "TOKEN=visible-project-line\n");
        world.put(".env", "TOKEN=project-dotenv\n");
        world.put("config/.env.production", "TOKEN=project-dotenv-prod\n");
        world.put("sub/.ssh/id_rsa", "TOKEN=project-ssh-key\n");
        world.put("sub/.ssh/config", "TOKEN=project-ssh-config\n");
        world.put_at(&world.outside, ".env", "TOKEN=outside-dotenv\n");
        let secret = world.put_at(&world.outside, "secret.txt", "TOKEN=outside-file\n");
        world.link(&secret, "linked-secret.txt");
        world.link(&world.outside, "linked-dir");

        for directory in [".", world.dir.as_str()] {
            let (content, _) = search(&world, directory, "TOKEN|SECRET|PASSWORD").await;
            assert!(content.contains("Found 1 match(es)"));
            assert!(content.contains("notes.txt:1: TOKEN=visible-project-line"));
            for hidden in ["project-dotenv", "project-ssh", "outside-"] {
                assert!(!content.contains(hidden), "{content}");
            }
        }
        let linked = format!("{}/linked-dir", world.dir);
        for directory in ["..", &world.outside, &linked, "/"] {
            let (content, _) = search(&world, directory, "TOKEN").await;
            assert!(
                content.contains("outside the project directory"),
                "{directory}"
            );
        }
        let (content, _) = search(&world, "sub/.ssh", "TOKEN").await;
        assert!(content.contains("sensitive files is not permitted"));
    });
}

// reason: needs a FIFO.
#[cfg(unix)]
#[test]
fn never_opens_a_fifo_in_the_project() {
    on_runtime(async {
        let world = Project::default();
        world.put("notes.txt", "TOKEN=visible\n");
        let fifo = format!("{}/pipe", world.dir);
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.unwrap().success());
        let tool = file_tool("file_line_search");
        let input = strings_input(&[("directory", "."), ("pattern", "TOKEN")]);
        let context = world.context();
        let running = sb_rt::start(async move { call(&tool, input, context).await });
        let late = sb_rt::start(async {
            sb_rt::sleep(5000.0).await;
            ("file_line_search blocked on a FIFO".to_owned(), true)
        });
        let (content, _) = sb_rt::race(vec![running, late]).await.value;
        assert!(content.contains("Found 1 match(es)"), "{content}");
    });
}

/// `big.` is a folder of its own to Node; the system alone looks into `big`.
#[cfg(windows)]
#[test]
fn finds_a_large_file_under_the_name_node_gives_it() {
    on_runtime(async {
        let world = Project::default();
        let kept = world.put("plain.txt", "x");
        let folder = format!("{}\\big.", sb_js::path::dirname(&kept));
        std::fs::create_dir(sb_js::path::named(&folder)).unwrap();
        let file = format!("{folder}\\a.bin");
        std::fs::write(sb_js::path::named(&file), vec![0; 4096]).unwrap();
        let (content, error) = find_large(&world, ".", Some(2.0)).await;
        assert!(!error && content.contains("big./a.bin"), "{content}");
    });
}
