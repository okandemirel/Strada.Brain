//! `src/file-size-ratchet.test.ts` over the Rust tree. Contract: docs/contracts/file-size.md,
//! rule no-file-grows-past-the-limit. The commit layer's cases run the gate
//! `cargo xtask test-integrity`, which reads the original's SIZE_BASELINE.

#![allow(clippy::unwrap_used)]

mod checks_common;
mod common;

use common::World;
use xtask::ratchets::file_size::{self, LIMIT, SIZE_BASELINE, SLACK};
use xtask::test_integrity::{self as integrity, PinValue};

fn lines() -> Vec<(String, usize)> {
    file_size::measure(&checks_common::repository())
}

#[test]
fn no_file_outside_the_baseline_is_over_1000_lines() {
    assert_eq!(LIMIT, 1000);
    assert_eq!(
        file_size::over(&lines(), SIZE_BASELINE),
        Vec::<String>::new(),
        "split it: a new module beside the file, not more lines in it"
    );
}

#[test]
fn no_baselined_file_grew() {
    assert_eq!(
        file_size::grown(&lines(), SIZE_BASELINE),
        Vec::<String>::new(),
        "move the new code into a module of its own, or take as many lines out as you add"
    );
}

#[test]
fn a_baselined_file_that_shrank_by_100_lines_has_its_line_lowered() {
    assert_eq!(SLACK, 100);
    assert_eq!(
        file_size::stale(&lines(), SIZE_BASELINE),
        Vec::<String>::new(),
        "lower these lines in SIZE_BASELINE (delete at or under the limit)"
    );
}

#[test]
fn a_planted_long_file_is_found() {
    let world = World::new();
    world.write("rust/crates/sb-x/src/lib.rs", &lines_of(1001));
    world.write("rust/crates/sb-x/tests/long_test.rs", &lines_of(2000));
    world.write("rust/crates/sb-x/src/held.rs", &lines_of(1200));
    // The helpers of `src/tests/` are sources there, and here.
    world.write(
        "rust/crates/sb-testkit/src/tests/helpers/long.rs",
        &lines_of(1002),
    );
    let measured = file_size::measure(&world.root);
    let baseline: &[(&str, usize)] = &[("rust/crates/sb-x/src/held.rs", 1199)];
    assert_eq!(
        file_size::over(&measured, baseline),
        [
            "rust/crates/sb-testkit/src/tests/helpers/long.rs: 1002",
            "rust/crates/sb-x/src/lib.rs: 1001"
        ]
    );
    assert_eq!(
        file_size::grown(&measured, baseline),
        ["rust/crates/sb-x/src/held.rs: 1199 -> 1200"]
    );
    assert_eq!(
        file_size::stale(
            &measured,
            &[("rust/crates/sb-x/src/held.rs", 1300), ("gone.rs", 1100)]
        ),
        [
            "rust/crates/sb-x/src/held.rs: baseline 1300, now 1200",
            "gone.rs: baseline 1100, now gone"
        ]
    );
}

fn lines_of(n: usize) -> String {
    (0..n)
        .map(|i| format!("pub const V{i}: u32 = {i};\n"))
        .collect()
}

#[test]
fn counts_lines_the_way_this_file_measures_them() {
    assert_eq!(integrity::count_lines(&lines_of(3)), 3);
    let big = "rust/crates/sb-contracts/src/lib.rs";
    let text = std::fs::read_to_string(checks_common::repository().join(big)).unwrap();
    let measured = lines().into_iter().find(|(f, _)| f == big).unwrap().1;
    assert_eq!(integrity::count_lines(&text), measured);
}

#[test]
fn names_a_baselined_file_that_is_one_line_longer_under_its_line_and_no_file_that_shrank_or_vanished()
 {
    let baseline = PinValue::Record(vec![
        ("src/big.ts".to_owned(), 1650.0),
        ("src/small.ts".to_owned(), 1200.0),
        ("src/gone.ts".to_owned(), 1100.0),
    ]);
    let before = |f: &str| match f {
        "src/big.ts" => Some(lines_of(1631)),
        "src/small.ts" => Some(lines_of(1100)),
        "src/gone.ts" => Some(lines_of(1090)),
        _ => None,
    };
    let after = |f: &str| match f {
        "src/big.ts" => Some(lines_of(1632)),
        "src/small.ts" => Some(lines_of(1099)),
        _ => None,
    };
    assert_eq!(
        integrity::baseline_growth(Some(&baseline), before, after),
        [("src/big.ts".to_owned(), 1631, 1632)]
    );
    assert!(
        integrity::baseline_growth(None, |_| Some(String::new()), |_| Some("x\n".to_owned()))
            .is_empty()
    );
}

#[test]
fn still_names_a_raised_or_added_size_baseline_line_as_a_loosened_pin() {
    let pin = integrity::size_pin();
    let at = format!("{} {}", pin.file, pin.name);
    let record = |lines: &[(&str, f64)]| {
        PinValue::Record(lines.iter().map(|(f, n)| ((*f).to_owned(), *n)).collect())
    };
    assert_eq!(
        integrity::pin_loosening(
            &pin,
            Some(&record(&[("src/big.ts", 1650.0)])),
            Some(&record(&[("src/big.ts", 1651.0), ("src/new.ts", 1001.0)])),
        ),
        [
            format!("{at} src/big.ts 1650 -> 1651"),
            format!("{at} gained src/new.ts (1001)")
        ]
    );
    assert!(
        integrity::pin_loosening(
            &pin,
            Some(&record(&[("src/big.ts", 1650.0)])),
            Some(&record(&[("src/big.ts", 1640.0)])),
        )
        .is_empty()
    );
}

/// A throwaway repository whose SIZE_BASELINE pins src/big.ts at 1650 while it holds 1631 lines.
struct History {
    world: World,
    base: String,
}

impl History {
    fn new() -> History {
        let world = World::new();
        world.git(&["init", "-q", "-b", "trunk"]);
        let mut history = History {
            world,
            base: String::new(),
        };
        history.base = history.commit(
            "base",
            &[
                (integrity::size_pin().file, &pins(1650)),
                ("src/big.ts", &lines_of(1631)),
            ],
        );
        history
    }

    fn commit(&self, message: &str, files: &[(&str, &str)]) -> String {
        for (file, text) in files {
            self.world.write(file, text);
            self.world.git(&["add", "--", file]);
        }
        self.world.git(&["commit", "-q", "-m", message]);
        self.world.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn judge(&self, head: &str, from: Option<&str>) -> common::Said {
        let from = from.unwrap_or(&self.base);
        self.world
            .run(&["test-integrity", "--base", from, "--head", head])
    }
}

fn pins(big: usize) -> String {
    format!(
        "const {} = {{\n  \"src/big.ts\": {big},\n}};\n",
        integrity::size_pin().name
    )
}

#[test]
fn does_not_count_a_shrink_on_main_after_the_branch_left_it_as_the_branchs_growth() {
    let h = History::new();
    h.world.git(&["checkout", "-q", "-b", "main-line"]);
    let main = h.commit(
        "refactor: extract on main",
        &[
            ("src/big.ts", &lines_of(1620)),
            ("src/big-part.ts", &lines_of(11)),
        ],
    );
    h.world.git(&["checkout", "-q", "-b", "branch", &h.base]);
    let branch = h.commit("feat: elsewhere", &[("src/other.ts", &lines_of(5))]);
    let green = h.judge(&branch, Some(&main));
    assert_eq!(green.status, 0, "{green:?}");
    assert!(
        green.stdout.contains("0 baselined file(s) grew"),
        "{green:?}"
    );
}

#[test]
fn does_not_take_a_test_weakened_line_on_a_commit_that_leaves_the_grown_file_alone_as_its_reason() {
    let h = History::new();
    h.commit(
        "test: drop a dead case\n\nTest-Weakened: the helper it covered is gone from the codebase.",
        &[("src/other.ts", &lines_of(5))],
    );
    let head = h.commit("feat: one more line", &[("src/big.ts", &lines_of(1632))]);
    let red = h.judge(&head, None);
    let out = format!("{}{}", red.stdout, red.stderr);
    assert_eq!(red.status, 1, "{out}");
    assert!(
        out.contains("baselined file grew: src/big.ts 1631 -> 1632"),
        "{out}"
    );
    assert!(
        out.contains("1 baselined file(s) grew (0 justified)"),
        "{out}"
    );
}

#[test]
fn refuses_one_line_added_to_a_baselined_file_under_its_line_and_passes_it_with_a_test_weakened_line()
 {
    let h = History::new();
    let grew = h.commit("feat: one more line", &[("src/big.ts", &lines_of(1632))]);
    let red = h.judge(&grew, None);
    let out = format!("{}{}", red.stdout, red.stderr);
    assert_eq!(red.status, 1, "{out}");
    assert!(
        out.contains("baselined file grew: src/big.ts 1631 -> 1632"),
        "{out}"
    );
    let said = h.commit(
        "feat: two more lines\n\nTest-Weakened: the hook must sit in the loop it guards, nowhere else.",
        &[("src/big.ts", &lines_of(1633))],
    );
    let justified = h.judge(&said, None);
    assert_eq!(justified.status, 0, "{justified:?}");
    assert!(
        justified
            .stdout
            .contains("1 baselined file(s) grew (1 justified)"),
        "{justified:?}"
    );
}

#[test]
fn passes_an_extraction_and_a_later_addition_that_leave_the_file_no_longer_than_it_began() {
    let h = History::new();
    h.commit(
        "refactor: extract a module",
        &[
            ("src/big.ts", &lines_of(1620)),
            ("src/big-part.ts", &lines_of(11)),
        ],
    );
    let head = h.commit("feat: the call", &[("src/big.ts", &lines_of(1631))]);
    let green = h.judge(&head, None);
    assert_eq!(green.status, 0, "{green:?}");
    assert!(
        green.stdout.contains("0 baselined file(s) grew"),
        "{green:?}"
    );
}

#[test]
fn still_refuses_a_raised_size_baseline_line_that_has_no_test_weakened_line() {
    let h = History::new();
    let file = integrity::size_pin().file.to_owned();
    let raised = h.commit("chore: room", &[(&file, &pins(1700))]);
    let red = h.judge(&raised, None);
    let out = format!("{}{}", red.stdout, red.stderr);
    assert_eq!(red.status, 1, "{out}");
    let pin = integrity::size_pin();
    assert!(
        out.contains(&format!(
            "{} {} src/big.ts 1650 -> 1700",
            pin.file, pin.name
        )),
        "{out}"
    );
}
