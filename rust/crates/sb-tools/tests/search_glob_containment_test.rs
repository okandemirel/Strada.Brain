//! `src/agents/tools/search-glob-containment.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use common::text;
use misc_support::{Reply, call, context, matches, project, write};
use sb_tools::agents::tools::search::{GlobSearchTool, GrepSearchTool, glob_inside_project};

const REFUSAL: &str = r"must not contain '\.\.' or absolute paths";

/// A project with siblings whose names must never come back.
struct World {
    _dir: sb_replay::TempDir,
    base: String,
    root: String,
}

fn world() -> World {
    let (dir, base) = project();
    let root = format!("{base}/project");
    write(&root, "Assets/Player.cs", "class Player {}\n");
    write(&root, "Assets/Shader.shader", "Shader \"x\" {}\n");
    write(&base, "outside-secret.cs", "class OutsideSecret {}\n");
    write(&base, "outside-data.bin", "OutsideSecret\n");
    World {
        _dir: dir,
        base,
        root,
    }
}

impl World {
    fn glob(&self, pattern: &str) -> Reply {
        let (input, context) = (vec![("pattern", text(pattern))], context(&self.root));
        sb_rt::run(async move { call(&GlobSearchTool, input, context).await }).unwrap()
    }

    fn grep(&self, pattern: &str, file_pattern: &str) -> Reply {
        let input = vec![
            ("pattern", text(pattern)),
            ("file_pattern", text(file_pattern)),
        ];
        let context = context(&self.root);
        sb_rt::run(async move { call(&GrepSearchTool::default(), input, context).await }).unwrap()
    }

    fn walk(&self, pattern: &str) -> Vec<String> {
        let (pattern, root) = (pattern.to_owned(), self.root.clone());
        sb_rt::run(async move { glob_inside_project(&pattern, &root).await })
            .unwrap()
            .unwrap()
    }
}

/// `glob_search refuses %j and returns nothing outside the root`
fn glob_search_refuses(pattern: &str) {
    let world = world();
    let result = world.glob(&pattern.replace("<base>", &world.base));
    assert!(matches(&result.content, REFUSAL), "{}", result.content);
    assert!(result.failed());
    assert!(!result.content.contains("outside-"));
}

#[test]
fn glob_search_refuses_dot_x_dot_y_star_and_returns_nothing_outside_the_root() {
    glob_search_refuses("{.,x}{.,y}/*");
}

#[test]
fn glob_search_refuses_dot_x_dot_y_star_cs_and_returns_nothing_outside_the_root() {
    glob_search_refuses("{.,x}{.,y}/*.cs");
}

#[test]
fn glob_search_refuses_base_x_star_and_returns_nothing_outside_the_root() {
    glob_search_refuses("{<base>,x}/*");
}

#[test]
fn an_absolute_brace_alternative_lists_no_system_files() {
    let result = world().glob("{/etc,x}/host*");
    assert!(matches(&result.content, REFUSAL));
    assert!(!matches(&result.content, "hosts|hostname"));
}

/// `grep_search file_pattern %j neither searches nor counts files outside the root`
fn grep_search_file_pattern(file_pattern: &str) {
    let world = world();
    let file_pattern = file_pattern.replace("<base>", &world.base);
    let result = world.grep("OutsideSecret", &file_pattern);
    assert!(matches(&result.content, REFUSAL), "{}", result.content);
    assert!(!result.content.contains("outside-"));
    assert!(!matches(&result.content, r"Found \d+ match"));
    // Files outside the root are not even counted as skipped.
    assert!(!matches(&result.content, "were NOT searched"));
}

#[test]
fn grep_search_file_pattern_dot_x_dot_y_star_neither_searches_nor_counts_files_outside_the_root() {
    grep_search_file_pattern("{.,x}{.,y}/*");
}

#[test]
fn grep_search_file_pattern_dot_x_dot_y_star_cs_neither_searches_nor_counts_files_outside_the_root()
{
    grep_search_file_pattern("{.,x}{.,y}/*.cs");
}

#[test]
fn grep_search_file_pattern_base_x_star_neither_searches_nor_counts_files_outside_the_root() {
    grep_search_file_pattern("{<base>,x}/*");
}

/// `glob itself keeps %j inside the root`
fn glob_itself_keeps(pattern: &str) {
    let world = world();
    let pattern = pattern.replace("<base>", &world.base);
    assert_eq!(world.walk(&pattern), Vec::<String>::new());
}

#[test]
fn glob_itself_keeps_dot_x_dot_y_star_inside_the_root() {
    glob_itself_keeps("{.,x}{.,y}/*");
}

#[test]
fn glob_itself_keeps_dot_x_dot_y_star_cs_inside_the_root() {
    glob_itself_keeps("{.,x}{.,y}/*.cs");
}

#[test]
fn glob_itself_keeps_base_x_star_inside_the_root() {
    glob_itself_keeps("{<base>,x}/*");
}

#[test]
fn glob_itself_keeps_etc_x_host_star_inside_the_root() {
    glob_itself_keeps("{/etc,x}/host*");
}

#[test]
fn glob_itself_keeps_escaped_dot_star_inside_the_root() {
    glob_itself_keeps(r".\./*");
}

/// `glob reads %j as a '..', and the tools refuse it`
fn glob_reads_as_parent(pattern: &str) {
    let world = world();
    assert_eq!(world.walk(pattern), ["Assets/Player.cs"]);
    let globbed = world.glob(pattern);
    assert!(matches(&globbed.content, REFUSAL), "{}", globbed.content);
    let grepped = world.grep("class", pattern);
    assert!(matches(&grepped.content, REFUSAL), "{}", grepped.content);
}

#[test]
fn glob_reads_escaped_dot_dot_segment_as_a_parent_and_the_tools_refuse_it() {
    glob_reads_as_parent(r"Assets/.\./Assets/*.cs");
}

#[test]
fn glob_reads_class_dot_dot_segment_as_a_parent_and_the_tools_refuse_it() {
    glob_reads_as_parent("Assets/[.]./Assets/*.cs");
}

#[test]
fn glob_reads_escaped_class_dot_dot_segment_as_a_parent_and_the_tools_refuse_it() {
    glob_reads_as_parent(r"Assets/[\.]./Assets/*.cs");
}

#[test]
fn glob_reads_two_dot_classes_as_a_parent_and_the_tools_refuse_it() {
    glob_reads_as_parent("Assets/[.][.]/Assets/*.cs");
}

#[test]
fn glob_reads_a_dot_range_and_dot_as_a_parent_and_the_tools_refuse_it() {
    glob_reads_as_parent("Assets/[.-.]./Assets/*.cs");
}

#[test]
fn refuses_every_spelling_of_dot_dot_that_glob_walks_to_the_parent() {
    let dots = [".", r"\.", "[.]", r"[\.]", "[.-.]", r"[\.-\.]"];
    let world = world();
    let mut walked = Vec::new();
    for first in dots {
        for second in dots {
            for pattern in [
                format!("Assets/{first}{second}/Assets/*.cs"),
                format!("Assets/{{{first}{second},x}}/Assets/*.cs"),
            ] {
                if world
                    .walk(&pattern)
                    .contains(&"Assets/Player.cs".to_owned())
                {
                    walked.push(pattern);
                }
            }
        }
    }
    assert!(walked.contains(&r"Assets/[\.]./Assets/*.cs".to_owned()));
    assert!(walked.contains(&"Assets/[.][.]/Assets/*.cs".to_owned()));
    assert!(walked.len() >= dots.len().pow(2), "{}", walked.len());

    let mut accepted = Vec::new();
    for pattern in &walked {
        let globbed = world.glob(pattern);
        let grepped = world.grep("class", pattern);
        if !matches(&globbed.content, REFUSAL) || !matches(&grepped.content, REFUSAL) {
            accepted.push(pattern);
        }
    }
    assert!(accepted.is_empty(), "{accepted:?}");
}

#[test]
fn glob_reads_an_extglob_literally() {
    let world = world();
    write(&world.root, "Assets/+(Player).cs", "class Literal {}\n");
    assert_eq!(world.walk("Assets/+(Player).cs"), ["Assets/+(Player).cs"]);
}

#[test]
fn braces_that_stay_inside_the_project_still_work() {
    let result = world().glob("Assets/*.{cs,shader}");
    assert!(result.content.contains("Found 2 file(s)"));
    assert!(result.content.contains("Player.cs"));
    assert!(result.content.contains("Shader.shader"));
}
