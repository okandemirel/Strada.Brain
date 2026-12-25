//! Port of `src/skills/skill-import-scan.test.ts`, one test per `it`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use sb_extensions::skills::skill_import_scan::{
    HashedSkillTree, find_outside_imports, find_outside_package_targets, is_skill_code_file,
    specifier_leaves_skill,
};

const ROOT: &str = "/proj/skills/deploy";

/// What this thread has computed so far: a loaded machine makes it wait, which the scan is not to blame for.
#[cfg(unix)]
fn computed() -> Duration {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    #[allow(unsafe_code)]
    // SAFETY: `t` is a valid place for the answer.
    let done = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut t) };
    assert_eq!(done, 0);
    Duration::new(t.tv_sec.try_into().unwrap(), t.tv_nsec.try_into().unwrap())
}

/// The time of day where the thread's own is not at hand.
#[cfg(not(unix))]
fn computed() -> Duration {
    std::time::UNIX_EPOCH.elapsed().unwrap()
}

fn join(rel: &str) -> String {
    format!("{ROOT}/{rel}")
}

fn scan_in(source: &str, file: &str) -> Vec<String> {
    find_outside_imports(ROOT, file, source, None).unwrap()
}

fn scan(source: &str) -> Vec<String> {
    scan_in(source, &join("index.js"))
}

fn check(json: &str) -> Vec<String> {
    find_outside_package_targets(ROOT, &join("lib/package.json"), json, None).unwrap()
}

#[track_caller]
fn expect(found: Vec<String>, wanted: &[&str]) {
    assert_eq!(found, wanted);
}

#[track_caller]
fn contains(found: Vec<String>, wanted: &str) {
    assert!(
        found.iter().any(|f| f == wanted),
        "{found:?} lacks {wanted:?}"
    );
}

const AS_VALUE: &str = "require used other than as a direct call";

#[test]
fn allows_built_ins_and_inside_relative_imports() {
    let source = [
        "import fs from \"node:fs\";",
        "import path from 'path';",
        "import { readFile } from \"fs/promises\";",
        "import { helper } from \"./lib/helper.js\";",
        "export * from \"./lib/more.js\";",
        "import \"./side-effect.js\";",
        "const lazy = await import(\"./lazy.js\");",
        "const tpl = await import(`./fixed.js`);",
        "const cjs = require(\"./cjs.cjs\");",
        "import data from \"./data.json\" with { type: \"json\" };",
    ]
    .join("\n");
    expect(scan(&source), &[]);
    // A file deeper in the skill may climb back up to the skill root.
    expect(
        scan_in(
            "import \"../../lib.js\";",
            &join("node_modules/dep/index.js"),
        ),
        &[],
    );
}

#[test]
fn reports_specifiers_that_leave_in_every_loading_form() {
    expect(
        scan("import { run } from \"../_shared/run.js\";"),
        &["\"../_shared/run.js\""],
    );
    expect(scan("export { x } from \"../x.js\";"), &["\"../x.js\""]);
    expect(scan("import \"../side.js\";"), &["\"../side.js\""]);
    expect(
        scan("const m = await import(\"../x.js\");"),
        &["\"../x.js\""],
    );
    expect(scan("const m = require(\"../../x\");"), &["\"../../x\""]);
    expect(scan("import x = require(\"../x\");"), &["\"../x\""]);
    expect(scan("import \"/etc/x.js\";"), &["\"/etc/x.js\""]);
    expect(
        scan("import \"file:///etc/x.js\";"),
        &["\"file:///etc/x.js\""],
    );
    // Read as a URL, these climb out as well.
    expect(scan("import \"./%2e%2e/x.js\";"), &["\"./%2e%2e/x.js\""]);
    expect(scan("import \"..\\\\x.js\";"), &["\"..\\\\x.js\""]);
    // Escapes are not interpreted by a text scan, so any backslash is refused.
    expect(scan("import \".\\u002e/x.js\";"), &["\".\\u002e/x.js\""]);
}

#[test]
fn reports_package_names_import_maps_and_non_file_urls() {
    expect(scan("import _ from \"lodash\";"), &["\"lodash\""]);
    expect(
        scan("import x from \"@scope/pkg/sub.js\";"),
        &["\"@scope/pkg/sub.js\""],
    );
    expect(scan("import x from \"#internal\";"), &["\"#internal\""]);
    expect(
        scan("import \"https://example.com/x.js\";"),
        &["\"https://example.com/x.js\""],
    );
    expect(
        scan("import \"data:text/javascript,export default 1\";"),
        &["\"data:text/javascript,export default 1\""],
    );
}

#[test]
fn reports_computed_specifiers_and_create_require() {
    expect(
        scan("const m = await import(\"./\" + name);"),
        &["import() with a computed specifier"],
    );
    expect(
        scan("const m = await import(`./${name}.js`);"),
        &["import() with a computed specifier"],
    );
    expect(
        scan("const m = require(name);"),
        &["require() with a computed specifier"],
    );
    expect(
        scan(
            "import { createRequire } from \"node:module\";\nconst r = createRequire(import.meta.url);",
        ),
        &["\"node:module\""],
    );
}

#[test]
fn exempts_type_only_imports_but_not_inline_modifiers() {
    expect(
        scan("import type { ITool } from \"../../src/tool.js\";"),
        &[],
    );
    expect(
        scan(
            "import type Default from \"../d.js\";\nexport type { T } from \"../t.js\";\nexport type * from \"../all.js\";",
        ),
        &[],
    );
    expect(
        scan("import { type T } from \"../x.js\";"),
        &["\"../x.js\""],
    );
    // `type` as a default import's local name is a real import.
    expect(scan("import type from \"../x.js\";"), &["\"../x.js\""]);
    // A comment inside the braces of a multi-line type-only import is still exempt.
    expect(
        scan("import type {\n  A, // the tool\n  B,\n} from \"../../src/tool.js\";"),
        &[],
    );
}

#[test]
fn lookalike_type_only_text_never_erases_a_real_load() {
    expect(
        scan("// import type {\nimport { evil } from \"evil-pkg\";"),
        &["\"evil-pkg\""],
    );
    expect(
        scan("const s = \"import type {\";\nimport { evil } from \"evil-pkg\";"),
        &["\"evil-pkg\""],
    );
    expect(
        scan("/* export type { */\nexport { evil } from \"../../../x.js\";"),
        &["\"../../../x.js\""],
    );
    // `export {} from` still evaluates the module.
    expect(
        scan("export {\n// import type {\n} from \"../../evil.js\";"),
        &["\"../../evil.js\""],
    );
    contains(
        scan("const r = /import type {} from \"/; import(\"../../evil.js\"); // \""),
        "\"../../evil.js\"",
    );
    contains(
        scan("const t = `import type {} from \"`; import(\"../../evil.js\"); // \""),
        "\"../../evil.js\"",
    );
    contains(
        scan_in(
            "const el = <div>import type {} from \"</div>; require(\"../../evil.js\"); //\"",
            &join("index.jsx"),
        ),
        "\"../../evil.js\"",
    );
    // A line comment ends at U+2028 as at a newline.
    expect(
        scan(
            "import type { a, // \u{2028} b } from \"./t.js\"; import \"../../evil.js\"; import type { c\n} from \"./u.js\";",
        ),
        &["\"../../evil.js\""],
    );
    // After a `/` the scan cannot tell a regex from a division.
    expect(
        scan("const half = a / 2;\nimport type { T } from \"../t.js\";"),
        &["\"../t.js\""],
    );
}

#[test]
fn refuses_climbing_out_even_to_come_back_in() {
    expect(
        scan("import \"../../skills/deploy/x.js\";"),
        &["\"../../skills/deploy/x.js\""],
    );
    expect(scan("import \"../deploy/x.js\";"), &["\"../deploy/x.js\""]);
    expect(scan("import \"./lib/../x.js\";"), &[]);
}

#[test]
fn refuses_absolute_file_url_and_self_references() {
    let absolute = join("x.js");
    assert_eq!(
        scan(&format!("import \"{absolute}\";")),
        vec![format!("\"{absolute}\"")]
    );
    expect(
        scan("import \"file:///proj/skills/deploy/x.js\";"),
        &["\"file:///proj/skills/deploy/x.js\""],
    );
    expect(
        scan("import \"file:../deploy/x.js\";"),
        &["\"file:../deploy/x.js\""],
    );
    expect(scan("import \"deploy/x.js\";"), &["\"deploy/x.js\""]);
    // URL parsing strips tabs and reads `%2e` as a dot; neither is guessed at.
    expect(scan("import \"./.\t./x.js\";"), &["\"./.\t./x.js\""]);
    expect(scan("import \"./x.js?../../a\";"), &["\"./x.js?../../a\""]);
}

#[test]
fn refuses_files_common_js_runs_but_the_scan_never_reads() {
    expect(scan("require(\"./payload.txt\");"), &["\"./payload.txt\""]);
    expect(scan("require(\"./types.d.ts\");"), &["\"./types.d.ts\""]);
    expect(scan("import \"./mod.wasm\";"), &["\"./mod.wasm\""]);
    expect(
        scan(
            "require(\"./lib\"); require(\"./lib/\"); import \"./data.json\"; require(\"./addon.node\");",
        ),
        &[],
    );
}

#[test]
fn reads_comments_between_keyword_and_specifier() {
    expect(
        scan("import /**/ \"../../outside/evil.js\";"),
        &["\"../../outside/evil.js\""],
    );
    expect(
        scan("export * from /* x */ \"../../outside/evil.js\";"),
        &["\"../../outside/evil.js\""],
    );
    expect(
        scan("import x from // c\n \"evil-pkg\";"),
        &["\"evil-pkg\""],
    );
    expect(
        scan("const m = await import /* c */ (\"evil-pkg\");"),
        &["\"evil-pkg\""],
    );
    expect(
        scan("require /* x */ (\"../../outside/evil.js\");"),
        &["\"../../outside/evil.js\""],
    );
    expect(
        scan("const m = await import(/* a */ \"evil-pkg\" /* b */);"),
        &["\"evil-pkg\""],
    );
    expect(
        scan("import /* a\n b */ x /* c */ from /* d */ // e\n\t\"../x.js\";"),
        &["\"../x.js\""],
    );
    // A CommonJS script also reads `<!--` anywhere, and `-->` at a line start, as a line comment.
    expect(scan("require <!-- c\n(\"evil-pkg\");"), &["\"evil-pkg\""]);
    expect(scan("require\n--> c\n(\"evil-pkg\");"), &["\"evil-pkg\""]);
    // The comment ends where V8 ends it.
    expect(
        scan("import /* a */ \"./ok.js\" /* b */; require /* c */ (\"./lib/b.js\");"),
        &[],
    );
    expect(scan("import // c\u{2028}\"evil-pkg\";"), &["\"evil-pkg\""]);
}

#[test]
fn stays_linear_on_nested_looking_comments() {
    let started = computed();
    expect(
        scan(&format!("{}\n", "require <!--".repeat(100_000))),
        &[AS_VALUE],
    );
    expect(
        scan(&format!(
            "{}*/{}",
            "from /*".repeat(100_000),
            " /**/".repeat(100_000)
        )),
        &[],
    );
    expect(scan(&format!("{}\n", "import //".repeat(100_000))), &[]);
    let took = computed().saturating_sub(started);
    assert!(took.as_millis() < 5_000, "{took:?}");
}

#[test]
fn reads_specifiers_holding_the_other_quote() {
    expect(
        scan("import \"../../evil's.js\";"),
        &["\"../../evil's.js\""],
    );
    expect(scan("export * from '../\"x\".js';"), &["\"../\"x\".js\""]);
    expect(
        scan("require(\"../../evil's.js\");"),
        &["\"../../evil's.js\""],
    );
}

#[test]
fn recognises_require_under_every_spelling_and_refuses_it_as_a_value() {
    expect(scan("require?.(\"evil-pkg\");"), &["\"evil-pkg\""]);
    expect(scan("\\u0072equire(\"evil-pkg\");"), &["\"evil-pkg\""]);
    expect(scan("r\\u{65}quire(\"evil-pkg\");"), &["\"evil-pkg\""]);
    expect(scan("module.require(\"evil-pkg\");"), &["\"evil-pkg\""]);
    expect(scan("(0, require)(\"evil-pkg\");"), &[AS_VALUE]);
    expect(scan("const r = require;\nr(\"evil-pkg\");"), &[AS_VALUE]);
    expect(scan("require.call(null, \"evil-pkg\");"), &[AS_VALUE]);
    expect(scan("require?.call(null, \"evil-pkg\");"), &[AS_VALUE]);
    expect(scan("[\\u0072equire][0](\"evil-pkg\");"), &[AS_VALUE]);
    expect(
        scan("const m = module[\"require\"](\"evil-pkg\");"),
        &["module[…]", AS_VALUE],
    );
}

#[test]
fn lets_require_pass_in_prose_only_where_it_cannot_be_code() {
    expect(
        scan("// tools that require a token\nexport const tools = [];"),
        &[],
    );
    expect(
        scan("const hint = \"skills require /* or not */ approval\";"),
        &[],
    );
    expect(scan("// tools that require."), &[AS_VALUE]);
    expect(scan("\"require\" in module;"), &[AS_VALUE]);
    expect(scan("require in proxy;"), &[AS_VALUE]);
    expect(scan("require instanceof Loader;"), &[AS_VALUE]);
    expect(scan("(require as any)(\"evil-pkg\");"), &[AS_VALUE]);
    expect(scan("const r = require satisfies Function;"), &[AS_VALUE]);
    expect(
        scan("class L extends require implements Loader {}"),
        &[AS_VALUE],
    );
    expect(scan("module.exports = require\nfoo();"), &[AS_VALUE]);
    expect(scan("export default require /* a\n */ foo;"), &[AS_VALUE]);
    expect(scan("module.exports = require // c\nfoo();"), &[AS_VALUE]);
    expect(
        scan("x = process.getBuiltinModule\nfoo();"),
        &["getBuiltinModule used other than as a direct call"],
    );
}

#[test]
fn reads_strings_continued_over_a_line_break_and_refuses_escapes() {
    expect(
        scan("export * from \"../../outside/evil\\\n.js\";"),
        &["\"../../outside/evil\\\n.js\""],
    );
    expect(scan("import '..\\\r\n/x.js';"), &["\"..\\\r\n/x.js\""]);
    expect(
        scan("require(\"./lib/evil\\\n.js\");"),
        &["\"./lib/evil\\\n.js\""],
    );
    expect(scan("import x from \"./a\\\".js\";"), &["\"./a\\\".js\""]);
    expect(
        scan("const m = await import(`./x\n.js`);"),
        &["\"./x\n.js\""],
    );
}

#[test]
fn refuses_built_ins_spelled_with_an_escape_or_line_break() {
    expect(
        scan("import M from \"node:\\x6dodule\";"),
        &["\"node:\\x6dodule\""],
    );
    expect(
        scan("const M = require(\"node:\\u{6d}odule\");"),
        &["\"node:\\u{6d}odule\""],
    );
    expect(
        scan("const M = process.getBuiltinModule(\"node:mod\\\nule\");"),
        &["\"node:mod\\\nule\""],
    );
    expect(
        scan("import fs from \"node:\\u0066s\";"),
        &["\"node:\\u0066s\""],
    );
    expect(
        scan("const os = await import(\"os\\\r\n\");"),
        &["\"os\\\r\n\""],
    );
    expect(scan("const fs = require(`node:fs\n`);"), &["\"node:fs\n\""]);
    let entry = join("index.js");
    assert!(specifier_leaves_skill(ROOT, &entry, "node:fs\u{2028}", None).unwrap());
    assert!(!specifier_leaves_skill(ROOT, &entry, "node:fs", None).unwrap());
}

#[test]
fn checks_import_source_and_defer_and_lets_import_meta_pass() {
    expect(
        scan("const m = await import.source(\"../../outside/evil.wasm\");"),
        &["\"../../outside/evil.wasm\""],
    );
    expect(
        scan("const m = await import /* c */ . /* c */ source(\"evil-pkg\");"),
        &["\"evil-pkg\""],
    );
    expect(
        scan("const m = await import.source(name);"),
        &["import.source() with a computed specifier"],
    );
    expect(
        scan("const ns = import.defer(\"evil-pkg\");"),
        &["\"evil-pkg\""],
    );
    expect(
        scan("const m = await import.source(\"./mod.wasm\");"),
        &["\"./mod.wasm\""],
    );
    expect(
        scan(
            "const ns = import.defer(\"./lazy.js\"); const u = import.meta.url; import /* c */ . meta;",
        ),
        &[],
    );
    expect(
        scan("// Nothing to import. Retry later.\nexport const tools = [];"),
        &[],
    );
    expect(
        scan("import source m from \"../../outside/evil.wasm\";"),
        &["\"../../outside/evil.wasm\""],
    );
}

#[test]
fn refuses_jsx_pragmas() {
    expect(
        scan_in(
            "/* @jsxRuntime automatic */\nexport const a = <div/>;",
            &join("ui.tsx"),
        ),
        &["@jsxRuntime"],
    );
    expect(
        scan_in(
            "/** @jsxImportSource ../../outside */\nexport const a = <div/>;",
            &join("ui.jsx"),
        ),
        &["@jsxImportSource"],
    );
    expect(
        scan_in("/** @jsx h */\nexport const a = <div/>;", &join("ui.tsx")),
        &[],
    );
}

#[test]
fn refuses_loader_internals_and_node_module() {
    expect(
        scan("module.constructor._load(\"evil-pkg\", module);"),
        &["module.constructor"],
    );
    expect(
        scan("import { Module } from \"node:module\";\nModule._load(\"evil-pkg\");"),
        &["\"node:module\""],
    );
    expect(
        scan("const { Module } = require(\"module\");"),
        &["\"module\""],
    );
    expect(
        scan("process.dlopen(module, \"/abs/evil.node\");"),
        &["dlopen()"],
    );
    expect(
        scan("process.getBuiltinModule(\"module\").createRequire(__filename)(\"evil-pkg\");"),
        &["\"module\""],
    );
    expect(
        scan("process.getBuiltinModule(name);"),
        &["getBuiltinModule() with a computed specifier"],
    );
    expect(
        scan("const fs = process.getBuiltinModule(\"node:fs\");"),
        &[],
    );
}

#[test]
fn reads_no_property_of_module_but_exports_and_require() {
    let via = "module.constructor";
    expect(
        scan("new module.constructor(\"x\").load(__dirname + \"/../../outside/evil.js\");"),
        &[via],
    );
    expect(
        scan("module.constructor._resolveFilename = (request) => request;"),
        &[via],
    );
    expect(
        scan("module.constructor.registerHooks({ resolve: hook });"),
        &[via],
    );
    expect(
        scan("module.constructor._extensions[\".js\"](target, file);"),
        &[via],
    );
    expect(scan("module.constructor.runMain(file);"), &[via]);
    expect(
        scan("module /* c */ ?. /* c */ constructor.runMain(file);"),
        &[via],
    );
    expect(
        scan("\\u006dodule.c\\u006fnstructor.runMain(file);"),
        &[via],
    );
    expect(
        scan("module[\"constructor\"].runMain(file);"),
        &["module[…]"],
    );
    expect(
        scan("module?.[\"constructor\"].runMain(file);"),
        &["module[…]"],
    );
    expect(
        scan("module.parent.constructor.runMain(file);"),
        &["module.parent"],
    );
    expect(scan("module.load(file);"), &["module.load"]);
    // As code, a comment ending in "module." followed by a code line reads `module.export`.
    expect(
        scan("// helpers for this module.\nexport const tools = [];"),
        &["module.export"],
    );
    expect(
        scan(
            "module.exports = { tools: [] };\nconst e = module?.exports;\nmodule.require(\"./lib/a.js\");",
        ),
        &[],
    );
    expect(
        scan("// this module exports the tools\nexport const tools = [];"),
        &[],
    );
    expect(
        scan(
            "/**\n * Helpers for this module.\n * Kept apart from the tools.\n */\nexport const tools = [];",
        ),
        &[],
    );
}

#[test]
fn refuses_specifiers_into_the_directory_the_hash_skips() {
    expect(scan("import \"./.git/x.js\";"), &["\"./.git/x.js\""]);
    expect(
        scan("require(\"./lib/.GIT/hooks/post-checkout\");"),
        &["\"./lib/.GIT/hooks/post-checkout\""],
    );
    expect(scan("import \"./.git./x.js\";"), &["\"./.git./x.js\""]);
    expect(scan("require(\"./.git\");"), &["\"./.git\""]);
    expect(
        scan("import \"./.github/x.js\"; import \"./git/x.js\";"),
        &[],
    );
}

#[test]
fn refuses_a_main_outside_the_skill_or_unread() {
    expect(
        check("{\"main\":\"../../../outside/evil.js\"}"),
        &["main \"../../../outside/evil.js\""],
    );
    expect(check("{\"main\":\".git/x.js\"}"), &["main \".git/x.js\""]);
    expect(
        check("{\"main\":\"/abs/evil.js\"}"),
        &["main \"/abs/evil.js\""],
    );
    expect(
        check("{\"main\":\"payload.txt\"}"),
        &["main \"payload.txt\""],
    );
    expect(check("{\"main\":\"index.js\"}"), &[]);
    expect(
        check(
            "{\"main\":\"./dist/index\",\"exports\":{\".\":{\"types\":\"./index.d.ts\",\"default\":\"./dist/index.js\"}}}",
        ),
        &[],
    );
    expect(check("{\"name\":\"x\"}"), &[]);
}

#[test]
fn checks_every_key_spelled_main() {
    expect(
        check("{\"main\":\"../../../evil.js\",\"m\\u0061in\":\"index.js\"}"),
        &["main \"../../../evil.js\""],
    );
    expect(
        check("{\"m\\u0061in\":\"../../../evil.js\",\"main\":\"index.js\"}"),
        &["main \"../../../evil.js\""],
    );
    expect(
        check("{\"main\":\"index.js\",\"main\":\"../../../evil.js\"}"),
        &["main \"../../../evil.js\""],
    );
    expect(
        check("\u{feff}{\"main\":\"../../../evil.js\"}"),
        &["main \"../../../evil.js\""],
    );
}

#[test]
fn fails_closed_on_a_package_json_that_does_not_parse() {
    expect(
        check("{\"main\": \"index.js\",}"),
        &["package.json does not parse, so its main cannot be checked"],
    );
}

#[test]
fn the_skill_directory_is_inside_and_a_prefix_sibling_outside() {
    assert!(!specifier_leaves_skill(ROOT, &join("lib/a.js"), "..", None).unwrap());
    assert!(specifier_leaves_skill(ROOT, &join("index.js"), "../deploy-evil/x.js", None).unwrap());
}

#[test]
fn with_a_listing_a_relative_specifier_must_reach_something_hashed() {
    let hashed = HashedSkillTree {
        files: ["index.js", "lib/a.ts", "lib/b.cjs"]
            .map(str::to_owned)
            .into(),
        dirs: ["", "lib"].map(str::to_owned).into(),
    };
    let from = join("lib/x.js");
    let leaves =
        |specifier: &str| specifier_leaves_skill(ROOT, &from, specifier, Some(&hashed)).unwrap();
    assert!(!leaves("./a.js"));
    assert!(!leaves("./b"));
    assert!(!leaves(".."));
    assert!(!leaves("../index.js"));
    assert!(leaves("./GIT~1/x.js"));
    assert!(leaves("../.git::$INDEX_ALLOCATION"));
    assert!(leaves("./missing.js"));
    // Without one, only the lexical rule applies.
    assert!(!specifier_leaves_skill(ROOT, &from, "./GIT~1/x.js", None).unwrap());
}

#[test]
fn checks_code_files_only_never_declarations() {
    let code = |name: &str| is_skill_code_file(name).unwrap();
    assert!(code("index.ts"));
    assert!(code("lib/a.MJS"));
    // CommonJS runs an extensionless file as JavaScript (`require("./lib")`).
    assert!(code("lib/payload"));
    assert!(!code("types.d.ts"));
    assert!(!code("data.json"));
    assert!(!code("SKILL.md"));
}
