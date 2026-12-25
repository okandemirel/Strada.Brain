// Cases of the check of the port: each one was answered differently before its repair.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-extensions/W7-EXT1/checker.ts \
//     rust/fixtures/sb-extensions/W7-EXT1/checker.json
import { Console } from "node:console";
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Writable } from "node:stream";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { readSkillConfig, setSkillEnabled } from "../../../../src/skills/skill-config.js";
import { checkGates } from "../../../../src/skills/skill-gating.js";
import { findOutsideImports } from "../../../../src/skills/skill-import-scan.js";
import type { Scenario } from "./scenarios.js";
import { run } from "./world.js";

const record = recorder("sb-extensions/W7-EXT1/checker");
const clean = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

// Names an object inherits, as variables and as steps of a config path.
process.env.SBT_SET = "1";
const config = { a: { b: 1 }, d: [false, { q: 0 }], s: "str", "": { "": 1 } };
const paths = [
  "d.map", "d.at", "d.with.name", "d.length", "d.0", "d.1.q", "d.1.toString", "d.nope", "d.__proto__", "d.__proto__.length", "d.__proto__.map",
  "d.__proto__.nope", "d.__proto__.__proto__", "d.__proto__.__proto__.toString", "d.__proto__.__proto__.map", "d.__proto__.__proto__.__proto__",
  "a.__proto__", "a.__proto__.toString", "a.__proto__.nope", "a.__proto__.__proto__", "a.__proto__.__proto__.toString", "__proto__.valueOf", "s.length", "a.map",
];
const envs = ["toString", "constructor", "__proto__", "valueOf", "hasOwnProperty", "SBT_SET\0x", "SBT_NOT\0SBT_SET", "ToString", "", "=", "SBT_SET="];
for (const [i, requires] of [...paths.map((path) => ({ config: [path] })), ...envs.map((name) => ({ env: [name] }))].entries()) {
  await record.caseAsync(`gates-${i}`, "gates", { requires, config }, async () => clean(await checkGates(requires, config)));
}

// Skills switched off by an odd name, or in an odd file.
const LISTS = ["{\"entries\":[]}", "{\"entries\":[{\"env\":{\"A\":\"1\"}},[1,2],\"abc\",5]}", "{\"entries\":[[[],{\"enabled\":false}]],\"z\":1}"];
const configs: [string, string][] = [
  ["{\"entries\":{}}", "__proto__"], ["{}", "__proto__"], ["{\"entries\":{\"__proto__\":{\"q\":1}}}", "__proto__"],
  ["{\"entries\":{\"t\":[1,2]}}", "t"], ["{\"entries\":{\"t\":[[],{\"enabled\":7}]}}", "t"], ["{\"entries\":{\"t\":\"abc\"}}", "t"],
  ...LISTS.flatMap((text) => ["0", "1", "2", "3", "6", "01", "-1", "t", "length", "4294967294", "4294967295", "__proto__"].map((name): [string, string] => [text, name])),
];
for (const [i, [text, name]] of configs.entries()) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "sb-config-")));
  process.env.STRADA_HOME = home;
  writeFileSync(join(home, "skills.json"), text);
  await record.caseAsync(`config-${i}`, "config", { text, name }, async () => {
    const read = clean(await readSkillConfig());
    let written: string | null = null;
    let refused: string | null = null;
    try {
      await setSkillEnabled(name, false);
      written = readFileSync(join(home, "skills.json"), "utf8");
    } catch (error) {
      refused = (error as Error).message;
    }
    return { read, written, refused };
  });
  rmSync(home, { recursive: true, force: true });
}

// Findings that differ in a lone surrogate alone are two findings.
for (const [i, source] of ["module.\\ud83d; module.\\ud83e; module.\\ud83e", "import.\\ud83d('x'); import.\\ud83e('x')", "import.\\ud83d(q); import.\\ud83e(q)", "module.\\ud83d\\ude00"].entries()) {
  record.case(`imports-${i}`, "imports", { from: "index.js", source, hashed: null }, () =>
    findOutsideImports("/s", "/s/index.js", source).map((found) => (found as unknown as { toWellFormed(): string }).toWellFormed()));
}

// What the registry says where there is no logger.
let printed = "";
const stream = new Writable({ write(chunk, _encoding, done) { printed += chunk; done(); } });
const plain = new Console(stream);
const caps = (n: number, of: (i: number) => unknown) => Array.from({ length: n }, (_, i) => of(i));
const lines: [string, unknown][][] = [
  ...[50, 57, 58, 59, 60, 70, 73, 74, 75, 80].map((n): [string, unknown][] => [["name", "n".repeat(n)]]),
  [["name", "a"], ["error", "Cannot find module './lib/x.js'\nRequire stack:\n- /tmp/skills/a/index.js\n- /tmp/skills/b/index.js"]],
  [["name", "a"], ["error", "one\ntwo"]],
  [["name", "file-utils"], ["version", "1.0.0"], ["capabilities", ["file.stats", "file.analyze"]]],
  [["name", "file-utils"], ["version", "1.0.0"], ["capabilities", ["file.stats", "file.analyze", "file.find", "file.search", "file.x"]]],
  ...[6, 7, 9, 20, 101, 102].map((n): [string, unknown][] => [["name", "a"], ["capabilities", caps(n, (i) => `cap.${i * 7}`)]]),
  [["capabilities", caps(12, (i) => i * i)]], [["capabilities", caps(8, (i) => "w".repeat(i * 5))]],
];
for (const [i, fields] of lines.entries()) {
  record.case(`console-${i}`, "console", fields, () => {
    printed = "";
    plain.info("m", Object.fromEntries(fields));
    return printed.slice(2, -1);
  });
}

const md = (name: string, rest: string[] = []) => `---\n${[`name: ${name}`, "version: 1.0.0", "description: d", ...rest].join("\n")}\n---\nbody ${name}\n`;
const js = "// SPEC {\"tools\":[\"t\"]}\nexport const tools = [\"t\"].map((name) => ({ name, description: name, inputSchema: {}, execute: async () => ({ content: \"\" }) }));\n";
const skill = (dir: string, name: string, rest: string[] = []): Scenario["files"] => [[`${dir}/SKILL.md`, md(name, rest)], [`${dir}/index.js`, js]];
const needs = (...names: string[]) => ["requires:", `  skills: [${names.join(", ")}]`];
const env = (...keys: string[]) => keys.map((key) => ({ op: "env", key }));
const roots: Scenario["files"] = [["ws", null], ["home", null]];
const legacy = "{\"projects\":{}}";

const worlds: [string, Scenario][] = [
  // Two skills that need each other and something missing besides: the second reason builds on the first.
  ["cycle-and-missing", { files: [...roots, ...skill("home/skills/a", "a", needs("b", "zz")), ...skill("home/skills/b", "b", needs("a", "yy")), ...skill("home/skills/c", "c", needs("b", "a")), ...skill("home/skills/d", "d", needs("c", "ww"))],
    steps: [{ op: "loadAll", root: "ws", registrar: true }] }],
  ["variables-the-system-refuses", { files: [...roots, ...skill("home/skills/a", "a"), ...skill("home/skills/b", "b"),
    ["home/skills.json", JSON.stringify({ entries: { a: { env: { "": "e", "A=B": "1", SBQ: "n\0l", "SBZ\0x": "z", toString: "o", constructor: "c", __proto: "p" } }, b: { env: { SBQ: "2" } } } })]],
    steps: [{ op: "loadAll", root: "ws", registrar: true }, ...env("SBQ", "SBZ", "A=B", "", "toString", "constructor"), { op: "dispose" }, ...env("SBQ", "SBZ", "toString", "constructor")] }],
  // A hot-loaded name that is no text is a key of its own.
  ["hot-names", { files: [...roots, ...skill("ex/blank", ""), ...skill("ex/blank2", ""), ...skill("ex/list", "[a]"), ...skill("ex/a", "a"), ...skill("ex/five", "5"), ...skill("ex/text5", "\"5\""), ...skill("ex/true", "true"), ...skill("ex/word", "\"true\"")],
    steps: [...["blank", "blank2", "blank", "a", "list", "list", "five", "five", "text5", "text5", "true", "true", "word"].map((dir) => ({ op: "loadSingle", path: `ex/${dir}`, registrar: true })), { op: "entries" }] }],
  ...(["{\"pinnedSha\":\"abcdef0123456\",\"pinnedAtIso\":{\"toString\":1}}", "{\"pinnedSha\":\"abcdef0123456\",\"pinnedAtIso\":[1,[null,2]]}", "{\"pinnedSha\":\"abcdef0123456\",\"pinnedAtIso\":7}", "{\"pinnedSha\":\"1111111111111111111111111111111111111111\",\"pinnedAtIso\":{\"toString\":1}}"].map((pin, i): [string, Scenario] =>
    [`pin-${i}`, { files: [...roots, ...skill("home/skills/a", "a"), ["home/skills/a/.strada-skill-pin.json", pin], ...(i === 3 ? [["home/skills/a/HEAD", "1111111111111111111111111111111111111111\n"] as [string, string]] : [])],
      steps: [{ op: "readPin", dir: "home/skills/a" }, { op: "drift", dir: "home/skills/a", name: "a" }, { op: "loadAll", root: "ws" }] }])),
  // The import prepares its statements before it knows that there is nothing to import.
  ...["DROP TABLE trusted_skills; CREATE TABLE trusted_skills (project_id, skill_key, sha256)", "DROP TABLE trusted_skills; CREATE VIEW trusted_skills AS SELECT 1 AS project_id"].map((text, i): [string, Scenario] =>
    [`odd-table-${i}`, { files: [...roots, ...skill("ws/skills/a", "a")],
      steps: [{ op: "approve", dir: "ws/skills/a" }, { op: "sql", text }, { op: "rows" }, { op: "write", path: "home/trusted-skills.json", text: legacy }, { op: "rows" }, { op: "files", path: "home" }] }]),
  // One word of five million characters, alone, in a text and in a comment.
  ["long-words", { files: roots, steps: [{ op: "bytes", path: "ws/skills/a/index.js", hex: "61", times: 5_000_000 }, { op: "approve", dir: "ws/skills/a" }, { op: "assess", dir: "ws/skills/a", name: "a" }] }],
];
for (const [name, scenario] of worlds) await record.caseAsync(name, "scenario", scenario, () => run(scenario));
record.write();
