// Held-out cases of the source-tree checks, written by hand by the unit's checker: term lists and
// quotes at their edges, files that cannot be read, map lines of every shape and the doctor's
// command line. Recorded like record.ts, into heldout.json.
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import zlib from "node:zlib";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const REPO = process.cwd();
const load = async (file: string): Promise<any> => import(pathToFileURL(join(REPO, file)).href);
const scan = await load("src/tests/helpers/universality-scan.ts");
const files = await load("src/tests/helpers/publishable-files.ts");
const clock = await load("src/tests/wall-clock-assertions-taint.ts");
const doctor = await load("scripts/repo-map-doctor.mjs");
const record = recorder("xtask/W11-GATE3-heldout");
let count = 0;
const one = (op: string, input: unknown, call: () => unknown) => record.case(`${op}-${++count}`, op, input, call);

/* ---- universality -------------------------------------------------------- */

const TEXTS = [
  "", "\n", "a", "A", "aB", "ABc", "ABC", "a1B", "1Ab", "éA", "aÉ", "foo__bar", "foo_-_bar", "foo -(- bar", "foo . bar", ". .foo",
  "\ufefffoo Bar", "foo\u2028Bar", "foo\u3000Bar", "foo\u00a0Bar", "foo\u0085Bar", "x\ud800Y", "😀Foo", "ŞehirAdı", "²A", "ⅣB",
  "  * * // # foo", "--- foo", "-- foo", "- foo", "*/ foo", "/** foo */ bar", "////foo", ">>> foo", "foo // bar", "#foo\n#bar",
  '"a" + "b"', '"a",\n"b"', "'a'  \"b\"", '"a" ++ "b"', '"" ""', "`a`\u2028`b`", "a\\nb", "a\\\\nb", "a\\\r\nb", "a\\\nb", "a\\tb\\rc", "a\\ b",
  "foo\r\nbar\rbaz", "HTTPServer2Go", "iOS", "XMLHttpRequest", "fooBARBaz",
];
for (const text of TEXTS) {
  for (const mode of ["alnum", "prose", "words"]) {
    one("project", { text, mode }, () => {
      const out = scan.project(text, mode);
      return { codes: Array.from(out.codes), origin: Array.from(out.origin) };
    });
  }
}
for (const [text, offset] of [["\n\n", 0], ["\n\n", 1], ["\n\n", 2], ["a\r\nb", 2], ["a\nb", 99]] as const) {
  one("line_at", { text, offset }, () => scan.lineAt(text, offset));
}
const LISTS = [
  "zed fen", "zed-fen", "zed_fen", "zed - _fen", "\\bzed fen\\b", "zed  fen", "zed ?fen", "zed +fen", "zed {2}fen", "zed *fen", "zed fen+",
  "(?<=fen)$", "$", "^", "\\b", "x*", "(?!)", "fen$", "^zed", "z.d fen", "[z-]ed fen", "zed\tfen", "  zed fen  \r", "#zed\n# fen", " # zed",
  "zed|fen quill", "(zed) (fen) \\1", "(?<a>zed) fen\n(?<a>fen)", "[", "a{2,1}", "zed fen\n(", "\\u{7a}ed", "\\p{L}ed", "ZED FEN", "é t", "straße fen", "ﬀ n",
  "zed\\sfen", "zed\\.fen", "zed.fen", "Kelvin", "ſed",
];
const BODIES = [
  "", "zed fen", "a\nzed fen", "a\nb ZedFen\n", "zed\nfen", "zed\n\n\nfen", "zed.\nfen", "/* zed\n * fen */", '"zed " +\n "fen"', "zed_fen-zed", "_zed_fen_",
  "zed--fen", "zed - fen", "zed  fen", "ZEDFEN", "zedFENCE", "zéd fen", "x\r\nzed\r\n  fen\r\n", "\u212aelvin ſed", "STRASSE fen STRAßE FEN", "zed\\.fen zed.fen", "z\\u{7a}ed",
];
for (const list of LISTS) {
  for (const text of BODIES) {
    one("term_lines", { list, text }, () => {
      const terms = scan.compileTerms(list);
      return terms === undefined ? null : scan.termLines(text, terms);
    });
  }
}
const PASSAGE = "the grafting knives of the north wall are oiled twice";
const QUOTES: [string[], string][] = [
  [[PASSAGE], PASSAGE],
  [[PASSAGE.slice(0, 36)], `x\n${PASSAGE.slice(0, 36)}`],
  [[PASSAGE.slice(0, 35)], PASSAGE],
  [[PASSAGE], `x\n${PASSAGE.slice(3, 38)}\n`],
  [[PASSAGE], `x\n${PASSAGE.slice(3, 39)}\n`],
  [["one verylongidentifierwithnospacesatall1234567890"], "one verylongidentifierwithnospacesatall1234567890"],
  [["a b verylongidentifierwithnospacesatall1234567890"], "z\na b verylongidentifierwithnospacesatall1234567890"],
  [["a\u2028b verylongidentifierwithnospacesatall1234567890"], "a\u2028b verylongidentifierwithnospacesatall1234567890"],
  [[" \u3000 verylongidentifierwithnospacesatall1234567890"], " \u3000 verylongidentifierwithnospacesatall1234567890"],
  [[PASSAGE, PASSAGE], `${PASSAGE}\n${PASSAGE}`],
  [[PASSAGE], `${PASSAGE.slice(0, 20)}\n\n\n   * ${PASSAGE.slice(20)}`],
  [[PASSAGE.toUpperCase()], `\n\n# ${PASSAGE.split(" ").join("\n# ")}`],
  [["", "short"], PASSAGE],
  [[PASSAGE], PASSAGE.split(" ").join('",\n"')],
  [["é".repeat(20) + " " + "É".repeat(20) + " ß"], "é".repeat(20) + " " + "É".repeat(20) + " ß"],
];
for (const [documents, text] of QUOTES) one("quoted_lines", { documents, text }, () => scan.quotedLines(text, scan.quoteIndex(documents)));

/* ---- publishable files --------------------------------------------------- */

const world = mkdtempSync(join(tmpdir(), "gate3-held-"));
const BYTES: Record<string, Buffer> = {
  "bad-utf8.txt": Buffer.from([0x61, 0xff, 0xc3, 0x28, 0xe2, 0x82, 0x0a]),
  "bom.txt": Buffer.from("\ufeffa\n"),
  "empty.txt": Buffer.alloc(0),
  "two-frames.zst": Buffer.concat([zlib.zstdCompressSync(Buffer.from("a\n")), zlib.zstdCompressSync(Buffer.from("b\n"))]),
  "bad-utf8.zst": zlib.zstdCompressSync(Buffer.from([0x61, 0xff])),
  "upper.ZST": Buffer.from("plain"),
};
for (const [rel, bytes] of Object.entries(BYTES)) {
  writeFileSync(join(world, rel), bytes);
  one("read_bytes", { file: rel, hex: bytes.toString("hex") }, () => files.readPublishableText(rel, world) ?? null);
}
one("read_missing", { file: "gone.txt" }, () => {
  try {
    return files.readPublishableText("gone.txt", world);
  } catch (e) {
    return (e as Error).message.replace(join(world, "gone.txt"), "<file>");
  }
});
one("list_outside", {}, () => files.publishableFiles(world) ?? null);
rmSync(world, { recursive: true, force: true });

/* ---- clock ratchet verdicts ---------------------------------------------- */

const at = (file: string, line: number, text = `expect(ms).toBeLessThan(${line})`) => ({ file, line, text, form: "target" });
const VERDICTS: [ReturnType<typeof at>[], Record<string, number>][] = [
  [[], {}],
  [[], { "a.ts": 0, "b.ts": 1 }],
  [[at("b.ts", 9), at("a.ts", 3), at("b.ts", 2)], { "b.ts": 1 }],
  [[at("b.ts", 9), at("a.ts", 3), at("b.ts", 2)], { "b.ts": 3, "a.ts": 1 }],
  [[at("a.ts", 1)], { "a.ts": 1, "z.ts": 4, "c.ts": 2 }],
  [[at("a.ts", 1, 'expect("é😀").x')], { "a.ts": 0 }],
];
for (const [bounds, baseline] of VERDICTS) {
  one("judge_bounds", { bounds, baseline: Object.entries(baseline) }, () => clock.judgeBounds(bounds, baseline));
  one("count_by_file", { bounds }, () => Object.entries(clock.countByFile(bounds)));
}

/* ---- repo map ------------------------------------------------------------ */

const card = (...lines: string[]) => ["nodes:", "  alpha:", ...lines.map((l) => `    ${l}`), ""].join("\n");
const WHOLE = ['purpose: "The module."', 'entrypoints: ["src/alpha/a.ts"]', 'depends_on: ["beta"]', 'contracts: ["some-rule"]', 'read_when: ["reading"]'];
const MAPS = [
  "", "\n", "nodes:", "nodes: ", "nodes: {}\n  alpha:\n", "nodes:\n  alpha: x\n", "nodes:\n  alpha:   \n    note:\n", " nodes:\n  alpha:\n", "nodes:\n alpha:\n", "nodes:\n   alpha:\n",
  "nodes:\n  Alpha:\n  -a:\n  a-:\n  1:\n  01:\n  10:\n  2:\n  4294967295:\n  4294967294:\n", "nodes:\n  alpha:\n  alpha:\n    note: 1\n", "nodes:\n  constructor:\n    constructor: 1\n    __proto__: 2\n",
  "nodes:\n\talpha:\n", "nodes:\r\n  alpha:\r\n    note: \"x\"\r\n", "nodes:\n  alpha:\r    note: 1\n", "nodes:\n  alpha:\n# c\nversion: 1\n  beta:\n", "nodes:\n  alpha:\nother:\n  beta:\nnodes:\n  gamma:\n",
  card(...WHOLE),
  card(...WHOLE, "skip_when:", "  - bare", "  - \"x\"", "  - 3", '  - "go → beta"', '  - "go → gone "', '  - "→beta"', '  - "go → Beta"', "  - bare"),
  card(...WHOLE, "depends_on:", "  - bare", '  - "beta"', "  - null", "  - 1", "  - -0", "  - 0", "  - [1]", "  - [1]", "  - {}", "  - bare"),
  card(...WHOLE.slice(0, 3), 'read_when: ["r", "r", " "]', "contracts:", '  - "/some-rule"', '  - "../contracts/some-rule"', '  - "gone/../some-rule"', "  - bare", "  - {}", '  - ""', '  - "some-rule.md"'),
  card(...WHOLE.slice(2), 'purpose: " \u00a0"', "entrypoints:", '  - "src/alpha/gone/../a.ts"', '  - "src/alpha/"', '  - "src/alpha"', '  - "src/alpha/a.ts/"', '  - "src/beta/a.ts"', "  - 1"),
  card(...WHOLE.slice(2), "purpose: bare", "entrypoints: bare", "centers: bare", "note: bare", "violations: bare"),
  card(...WHOLE, "centers: null", "note: null", "violations: null"),
  card(...WHOLE, 'centers: "abc"', 'violations: "xy"', 'note: ""'),
  card(...WHOLE, "centers: [1, 2]", "violations: [1]", "note: {}"),
  card(...WHOLE, "centers:", '  a/b*: "x"', '  *a: "x"', '  10: "ten"', '  2: "two"', "  a/b*: bare", '  __proto__: "p"', '  k:"v"', "  k:  {\"a\": [1, null]}"),
  card(...WHOLE, "violations:", '  beta: "see #12"', '  beta: "see # 12"', '  gamma: "see #1"', "  delta: 1", '  constructor: "#1"'),
  card("purpose:", '  - "a"', '  b: "c"', "read_when:", '  b: "c"', '  - "a"', "note:", "  -x", "  - ", "   - 1", "     - 1"),
  card('purpose: "a"', 'purpose: "b"', "owner:", "Owner: 1", "own-er: 1", 'note:"x"', "note :1"),
  card('purpose: {"b": 1, "a": {"2": 0, "1": 0}}', "entrypoints: [1, null, [2, [3]], {}]", "contracts: [null, true]", 'depends_on: ["a", null]', "read_when: [1.50, 1e21, \"😀\"]", "centers: {\"2\": [1], \"1\": null}", "note: [0]", "violations: {\"a\": {}}"),
  `\ufeff${card(...WHOLE)}`, card(...WHOLE).replace("nodes:", "nodes:\u00a0"), card(...WHOLE).replace("alpha:", "alpha:\u3000"),
];
const SCANS = [
  { modules: [], edges: {} },
  { modules: ["alpha", "beta"], edges: { alpha: { beta: 'src/alpha/a.ts imports "../beta"' }, beta: {} } },
  { modules: ["alpha", "beta", "constructor", "delta"], edges: { alpha: { delta: "src/alpha/a.ts imports d", beta: "b" }, beta: { alpha: "a" }, constructor: {}, delta: {} } },
] as { modules: string[]; edges: Record<string, Record<string, string>> }[];
const pairs = (s: (typeof SCANS)[number]) => ({ modules: s.modules, edges: Object.entries(s.edges).map(([m, e]) => [m, Object.entries(e)]) });
const THERE = ["docs/contracts/some-rule.md", "docs/contracts/.md", "src/alpha/a.ts", "src/beta/a.ts"];
const LAYER = ["beta", "gamma", "alpha"];
const QUERIES = [["alpha"], ["a"], ["the"], ["module"], ["read"], ["10"], ["two", "b"], ["abc"], ["ALPHA's"], ["alphas", "alpha"], ["#"], ["c#"], ["xC#"], ["C#D"], ["can’t alpha"], ["object"]];
const plant = (root: string, rels: readonly string[]) => {
  for (const rel of rels) {
    mkdirSync(dirname(join(root, rel)), { recursive: true });
    writeFileSync(join(root, rel), "");
  }
};
for (const map of MAPS) {
  one("parse_map", { map }, () => {
    const { nodes, problems } = doctor.parseMap(map);
    return { nodes: Object.entries(nodes), problems };
  });
  one("format_card", { map }, () => Object.entries(doctor.parseMap(map).nodes).map(([n, c]) => doctor.formatCard(n, c)));
  for (const words of QUERIES) one("route", { map, words }, () => doctor.route(doctor.parseMap(map).nodes, words).map((r: any) => [r.name, r.score]));
  for (const s of SCANS) {
    one("write_depends_on", { map, scan: pairs(s) }, () => doctor.writeDependsOn(map, s));
    const root = mkdtempSync(join(tmpdir(), "gate3-held-"));
    plant(root, THERE);
    one("check_map", { map, scan: pairs(s), there: THERE, foundation: LAYER }, () => doctor.checkMap(doctor.parseMap(map).nodes, s, root, LAYER));
    rmSync(root, { recursive: true, force: true });
  }
}
const WRITES = [
  "version: 2\n", "x\n\n\n", "version: 1\nnodes: {}\n", "nodes:\n  alpha:\n    depends_on:\n      - \"x\"\n      - \"y\"\n    note: 1\n",
  "nodes:\n  alpha:\n    depends_on: [\"x\"]\n\n      deep\n  # c\nnext: 1\n  beta:\n    depends_on: []\n", "nodes:\n  beta:\n  alpha:", "nodes:\n  delta:\n    note: 1\n\n\n",
  "nodes:\n  alpha:\n    depends_on: 1\n    depends_on: 2\n  alpha:\n", "nodes:\r\n  beta:\r\n", "# top\nnodes:\n# c\n  zed:\n",
];
for (const map of WRITES) for (const s of SCANS) one("write_depends_on", { map, scan: pairs(s) }, () => doctor.writeDependsOn(map, s));
for (const word of ["", "s", "es", "ies", "dies", "flies", "buses", "ses", "axes", "fizzes", "churches", "ashes", "this", "plus", "glass", "iss", "abs", "ABs", "1s", "a1s", "é", "ñes"]) {
  one("singulars", { word }, () => doctor.singulars(word));
}
for (const words of [
  ["fooBar2Baz"], ["ABCDef"], ["aBC"], ["A1B"], ["C#"], ["xc#"], ["c##"], ["é#"], ["éc#"], ["don't"], ["n't"], ["can't've"], ["it's"], ["d'art"], ["x’ll-be"], ["I'M"], ["dogs'"], ["a_b.c/d"],
  ["constructor"], ["İstanbul"], ["ΑΒΓ"], [" "], [], ["fix", "me please"], ["JSON.stringify"], ["SRC"], ["Js"],
]) one("terms_of", { words }, () => doctor.termsOf(words));

/* ---- the doctor's command line ------------------------------------------- */

const CLEAN = ["nodes:", "  alpha:", ...WHOLE.map((l) => `    ${l}`), "  beta:", ...WHOLE.map((l) => `    ${l.replace("alpha/", "beta/").replace('["beta"]', "[]")}`), ""].join("\n");
const SOURCES: Record<string, string> = { "docs/contracts/some-rule.md": "", "src/alpha/a.ts": 'import "../beta/a.js";\n', "src/beta/a.ts": "" };
const RUNS: [string | null, string[]][] = [
  [CLEAN, []], [null, []], ["", []], [CLEAN.replace('["beta"]', "[]"), []], [`${CLEAN}bad line\n`, []], [CLEAN, ["--help"]], [CLEAN, ["--route", "--help"]],
  [CLEAN, ["--route"]], [CLEAN, ["--route", "the", "fix"]], [CLEAN, ["--route", "zebra crossing"]], [CLEAN, ["--route", "alpha"]], [CLEAN, ["--route", "module"]], [null, ["--route", "alpha"]],
  [CLEAN, ["--wat"]], [CLEAN, ["alpha", "--write"]], [CLEAN, ["--write", "extra"]], [null, ["--write"]], [CLEAN.replace('["beta"]', "[]"), ["--write"]],
];
for (const [map, args] of RUNS) {
  const root = mkdtempSync(join(tmpdir(), "gate3-held-"));
  const all = { ...SOURCES, ...(map === null ? {} : { [doctor.MAP_PATH]: map }) };
  for (const [rel, text] of Object.entries(all)) {
    mkdirSync(dirname(join(root, rel)), { recursive: true });
    writeFileSync(join(root, rel), text);
  }
  const found = doctor.scanImports(root);
  one("doctor", { files: all, args, scan: pairs(found) }, () => {
    const run = spawnSync(process.execPath, [join(REPO, "scripts/repo-map-doctor.mjs"), ...args, "--root", root], { encoding: "utf8" });
    return { status: run.status, stdout: run.stdout, stderr: run.stderr, map: existsSync(join(root, doctor.MAP_PATH)) ? readFileSync(join(root, doctor.MAP_PATH), "utf8") : null };
  });
  rmSync(root, { recursive: true, force: true });
}

record.write();
