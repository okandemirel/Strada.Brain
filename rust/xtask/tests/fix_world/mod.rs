//! The fixture repository of the fix-guarded cases.

#![allow(dead_code, clippy::unwrap_used)]

use xtask::fix_guarded::{Judge, VITEST_TIMEOUT, Verdict, run_vitest};

use crate::common::{self, Said, World};

pub fn test_of(body: &str) -> String {
    format!("import {{ expect, it }} from \"vitest\";\n{body}\n")
}

/// The commits, by what each is a case of.
pub struct Fixture {
    pub world: World,
    pub guarded: String,
    pub test_not_on_fix: String,
    pub one_of_two: String,
    pub no_test: String,
    pub red_with_fix: String,
    pub type_only: String,
    pub docs_only: String,
    pub config_only: String,
    pub test_only: String,
    pub said_why: String,
    pub said_a_word: String,
    pub wrapped_word: String,
    pub not_fix: String,
    pub late_fix: String,
    pub late_test: String,
}

fn add(body: &str) -> String {
    format!("export const add = (a: number, b: number): number => {body};\n")
}

fn shout(body: &str) -> String {
    format!("export const shout = (s: string): string => {body};\n")
}

fn test_file(module: &str, name: &str, assertion: &str) -> String {
    test_of(&format!(
        "import {{ {module} }} from \"./{module}.js\";\nit(\"{name}\", () => {{ {assertion} }});"
    ))
}

pub fn fixture() -> Fixture {
    let world = World::new();
    world.init();
    world.write(".gitignore", "node_modules\n");
    world.link_modules();
    let commit = |files: &[(&str, &str)], message: &str| {
        let files: Vec<(&str, Option<&str>)> = files.iter().map(|(f, t)| (*f, Some(*t))).collect();
        world.commit(&files, message)
    };
    let identity = "export const left = (s: string): string => s;\n";
    commit(
        &[
            ("package.json", "{ \"type\": \"module\" }\n"),
            ("src/add.ts", &add("a - b")),
            ("src/shout.ts", &shout("s")),
            ("src/left.ts", identity),
            ("src/right.ts", &identity.replace("left", "right")),
            (
                "src/broken.ts",
                "export const half = (n: number): number => n;\n",
            ),
            (
                "src/late.ts",
                "export const late = (n: number): number => n;\n",
            ),
        ],
        "chore: the buggy start",
    );
    let guarded = commit(
        &[
            ("src/add.ts", &add("a + b")),
            (
                "src/add.test.ts",
                &test_file("add", "adds", "expect(add(2, 3)).toBe(5);"),
            ),
        ],
        "fix(add): add adds",
    );
    // #38: the test the fix came with passes on the old code as well.
    let test_not_on_fix = commit(
        &[
            ("src/shout.ts", &shout("s.toUpperCase()")),
            (
                "src/shout.test.ts",
                &test_file(
                    "shout",
                    "exists",
                    "expect(typeof shout).toBe(\"function\");",
                ),
            ),
        ],
        "fix(shout): shout upper-cases",
    );
    // #56: two files fixed, one tested.
    let one_of_two = commit(
        &[
            (
                "src/left.ts",
                "export const left = (s: string): string => `<${s}`;\n",
            ),
            (
                "src/right.ts",
                "export const right = (s: string): string => `${s}>`;\n",
            ),
            (
                "src/left.test.ts",
                &test_file(
                    "left",
                    "marks the left",
                    "expect(left(\"a\")).toBe(\"<a\");",
                ),
            ),
        ],
        "fix(sides): both sides are marked",
    );
    let no_test = commit(&[("src/add.ts", &add("b + a"))], "fix: add is symmetric");
    let red_with_fix = commit(
        &[
            (
                "src/broken.ts",
                "export const half = (n: number): number => n / 3;\n",
            ),
            (
                "src/broken.test.ts",
                &test_of(
                    "import { half } from \"./broken.js\";\nit(\"halves\", () => { expect(half(4)).toBe(2); });",
                ),
            ),
        ],
        "fix(broken): half halves",
    );
    let type_only = commit(
        &[(
            "src/add.ts",
            &format!("/** Sum. */\n{}export type Sum = number;\n", add("b + a")),
        )],
        "fix(types): add names its result",
    );
    let docs_only = commit(
        &[("docs/notes.md", "# notes\n")],
        "fix(docs): the notes say what add does",
    );
    let config_only = commit(&[("settings.json", "{}\n")], "fix(config): settings exist");
    let zero = test_of(
        "import { add } from \"./add.js\";\nit(\"adds\", () => { expect(add(2, 3)).toBe(5); });\nit(\"adds zero\", () => { expect(add(2, 0)).toBe(2); });",
    );
    let test_only = commit(
        &[("src/add.test.ts", &zero)],
        "fix(test): add has a zero case",
    );
    let said_why = commit(
        &[("src/shout.ts", &shout("s.toLocaleUpperCase()"))],
        "fix(shout): locale-aware\n\nFix-Unguarded: the test machine runs one locale, where both spellings give the same text.\n",
    );
    let said_a_word = commit(
        &[("src/shout.ts", &shout("s.toUpperCase()"))],
        "fix(shout): back to plain\n\nFix-Unguarded: ok\n",
    );
    // Board task #83: a wrapped body line began with the word, and the gate read it as the exemption.
    let wrapped_word = commit(
        &[("src/shout.ts", &shout("s.toUpperCase() + \"!\""))],
        "fix(shout): shout ends loud\n\nThe gate prints how to put the\nFix-Unguarded: line into the fix commit itself, and this body only quotes it.\n\nCo-Authored-By: fixture <fixture@example.invalid>\n",
    );
    let not_fix = commit(
        &[("src/add.ts", &add("a + b"))],
        "feat(add): add is plain again",
    );
    // A fix with no test, then the test in a commit of its own: the fix commit is judged alone.
    let late_fix = commit(
        &[(
            "src/late.ts",
            "export const late = (n: number): number => n + 1;\n",
        )],
        "fix(late): late adds one",
    );
    let late_test = commit(
        &[(
            "src/late.test.ts",
            &test_file("late", "adds one", "expect(late(1)).toBe(2);"),
        )],
        "test(late): late adds one",
    );
    Fixture {
        world,
        guarded,
        test_not_on_fix,
        one_of_two,
        no_test,
        red_with_fix,
        type_only,
        docs_only,
        config_only,
        test_only,
        said_why,
        said_a_word,
        wrapped_word,
        not_fix,
        late_fix,
        late_test,
    }
}

pub fn judge(f: &Fixture, sha: &str) -> Verdict {
    let repository = common::repository();
    let env = f.world.env.clone();
    Judge {
        root: &repository,
        repo: &f.world.root,
        env: &env,
        node_modules: repository.join("node_modules"),
    }
    .judge(
        sha,
        &mut |dir, tests, modules| run_vitest(&env, dir, tests, modules, VITEST_TIMEOUT),
        &mut |_| {},
    )
    .unwrap()
}

/// The gate's command over `base..head` in the fixture.
pub fn run_gate(f: &Fixture, base: &str, head: &str) -> Said {
    f.world
        .binary(&["fix-guarded", "--base", base, "--head", head])
}
