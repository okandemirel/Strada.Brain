//! The cases of src/tests/fix-guarded.test.ts that run the printed rewrites in a shell. They need
//! git 2.44 or newer (`rebase --autosquash` without `-i`), as the original does: Apple's git and
//! Ubuntu 24.04's are older, and both the original and the port fail these three there.

#![allow(clippy::unwrap_used)]
#![cfg(unix)]

mod common;
mod fix_world;

use std::process::Command;

use fix_world::{Fixture, fixture, run_gate, test_of};

/// One remedy line exactly as the gate printed it, in a shell, with no editor.
fn shell(f: &Fixture, line: &str) {
    let run = Command::new("sh")
        .args(["-c", line])
        .current_dir(&f.world.root)
        .env_clear()
        .envs(&f.world.env)
        .env("GIT_EDITOR", "false")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{line}\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

fn lines(stderr: &str, start: &str) -> Vec<String> {
    stderr
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(start))
        .map(str::to_owned)
        .collect()
}

/// The printed remedies: the fixup line, and the amend! line pair joined into one command.
fn printed(stderr: &str) -> (String, String) {
    let all: Vec<&str> = stderr.lines().map(str::trim).collect();
    let fixup = lines(stderr, "git commit --fixup=").remove(0);
    let at = all
        .iter()
        .position(|l| l.starts_with("{ git log -1 --format='amend!"))
        .unwrap();
    let amend = format!("{} {}", all[at], all[at + 1]).replace(
        "<why>",
        "no machine here can tell the two apart, said for the fixture.",
    );
    (fixup, amend)
}

fn passes(f: &Fixture, base: &str, summary: &str) {
    let said = run_gate(f, base, "HEAD");
    assert_eq!(said.status, 0, "{}{}", said.stdout, said.stderr);
    assert!(said.stdout.contains(summary), "{}", said.stdout);
}

#[test]
fn judges_each_fix_commit_by_itself_a_test_in_a_later_commit_clears_nothing_and_the_rewrite_the_message_prints_does()
 {
    let f = fixture();
    let before = format!("{}~1", f.late_fix);
    let red = run_gate(&f, &before, &f.late_test);
    assert_eq!(red.status, 1);
    assert!(
        red.stderr
            .contains("changes src/late.ts and touches no test file")
    );
    assert!(
        red.stderr
            .contains("a test or a Fix-Unguarded: line in a later commit clears nothing")
    );
    assert!(!red.stderr.contains("in a new commit"));

    let (fixup, amend) = printed(&red.stderr);
    f.world
        .git(&["checkout", "-q", "-B", "with-test", &f.late_test]);
    f.world.git(&["reset", "-q", "--soft", "HEAD~1"]); // the test, staged
    shell(&f, &fixup);
    passes(&f, &before, "1 fix commit(s), 0 unguarded");

    f.world
        .git(&["checkout", "-q", "-B", "with-line", &f.late_test]);
    shell(&f, &amend);
    passes(&f, &before, "1 fix commit(s), 0 unguarded");
    let body = f.world.git(&["log", "-1", "--format=%B", "HEAD~1"]);
    assert!(body.starts_with("fix(late): late adds one\n"));
    assert!(body.contains("\nFix-Unguarded: no machine"), "{body}");
    f.world.git(&["checkout", "-q", "main"]);
}

#[test]
fn keeps_a_branch_that_merged_main_as_it_is_when_the_printed_rewrite_runs_mains_commits_are_not_copied_onto_it()
 {
    // The branch takes main by merge, so main moved on after the fix and came in by a merge.
    let f = fixture();
    let before = format!("{}~1", f.late_fix);
    f.world.git(&["checkout", "-q", "-B", "trunk", &before]);
    let trunk = f.world.commit(
        &[("docs/trunk.md", Some("# trunk moved on\n"))],
        "chore(trunk): main moves on",
    );
    f.world
        .git(&["checkout", "-q", "-B", "merged", &f.late_fix]);
    f.world.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge trunk into merged",
        &trunk,
    ]);
    let merged = f.world.git(&["rev-parse", "HEAD"]);
    let red = run_gate(&f, &trunk, &merged);
    assert_eq!(red.status, 1);
    assert!(
        red.stderr
            .contains("changes src/late.ts and touches no test file")
    );
    let (fixup, amend) = printed(&red.stderr);

    // Main stays merged into the branch, and the branch's own commits are the fix and the merge.
    let kept = || {
        let range = format!("{trunk}..HEAD");
        assert_eq!(f.world.git(&["merge-base", &trunk, "HEAD"]), trunk);
        assert_eq!(f.world.git(&["rev-list", "--count", &range]), "2");
        assert_eq!(
            f.world.git(&["log", "--no-merges", "--format=%s", &range]),
            "fix(late): late adds one"
        );
    };

    f.world
        .git(&["checkout", "-q", "-B", "merged-with-test", &merged]);
    f.world
        .git(&["checkout", &f.late_test, "--", "src/late.test.ts"]); // the test, staged
    shell(&f, &fixup);
    passes(&f, &trunk, "1 fix commit(s), 0 unguarded");
    kept();

    f.world
        .git(&["checkout", "-q", "-B", "merged-with-line", &merged]);
    shell(&f, &amend);
    passes(&f, &trunk, "1 fix commit(s), 0 unguarded");
    kept();
    f.world.git(&["checkout", "-q", "main"]);
}

#[test]
fn prints_the_rewrites_of_two_unguarded_fixes_newest_first_so_running_them_in_the_order_printed_clears_both()
 {
    let f = fixture();
    f.world.git(&["checkout", "-q", "-B", "two-fixes", "main"]);
    let number = |name: &str, n: u8| format!("export const {name} = (): number => {n};\n");
    let start = f.world.commit(
        &[
            ("src/one.ts", Some(&number("one", 0))),
            ("src/two.ts", Some(&number("two", 0))),
        ],
        "chore: one and two start wrong",
    );
    let first = f.world.commit(
        &[("src/one.ts", Some(&number("one", 1)))],
        "fix(one): one is one",
    );
    let second = f.world.commit(
        &[("src/two.ts", Some(&number("two", 2)))],
        "fix(two): two is two",
    );
    let red = run_gate(&f, &start, &second);
    assert_eq!(red.status, 1);
    assert!(
        red.stderr
            .contains("changes src/one.ts and touches no test file")
    );
    assert!(
        red.stderr
            .contains("changes src/two.ts and touches no test file")
    );

    let fixups = lines(&red.stderr, "git commit --fixup=");
    let amends = lines(&red.stderr, "{ git log -1 --format='amend!");
    let which = |line: &str| {
        if line.contains(first.get(..12).unwrap()) {
            "one"
        } else if line.contains(second.get(..12).unwrap()) {
            "two"
        } else {
            "?"
        }
    };
    let named = |lines: &[String]| lines.iter().map(|l| which(l)).collect::<Vec<_>>();
    assert_eq!(named(&fixups), ["two", "one"]);
    assert_eq!(named(&amends), ["two", "one"]);

    for line in &fixups {
        let name = which(line);
        let expected = if name == "one" { 1 } else { 2 };
        let file = format!("src/{name}.test.ts");
        f.world.write(
            &file,
            &test_of(&format!(
                "import {{ {name} }} from \"./{name}.js\";\nit(\"is {name}\", () => {{ expect({name}()).toBe({expected}); }});"
            )),
        );
        f.world.git(&["add", "--", &file]);
        shell(&f, line);
    }
    passes(&f, &start, "2 fix commit(s), 0 unguarded");
    assert_eq!(
        f.world
            .git(&["log", "--format=%s", &format!("{start}..HEAD")]),
        "fix(two): two is two\nfix(one): one is one"
    );
    f.world.git(&["checkout", "-q", "main"]);
}
