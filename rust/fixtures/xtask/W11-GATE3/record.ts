// Records what the original of the source-tree checks says: the universality scan, the
// publishable-file list, the repo map doctor, the clock ratchet's verdicts, and what the checks
// find on the TypeScript tree.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/xtask/W11-GATE3/record.ts \
//     rust/fixtures/xtask/W11-GATE3/cases.json
//
// SB_SEED draws other inputs. Needs a Node with zstd (26.15.0).
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import zlib from "node:zlib";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { windowsGit } from "../windows.ts";

const REPO = process.cwd();
const load = async (file: string): Promise<any> => import(pathToFileURL(join(REPO, file)).href);
const scan = await load("src/tests/helpers/universality-scan.ts");
const files = await load("src/tests/helpers/publishable-files.ts");
const clock = await load("src/tests/wall-clock-assertions-taint.ts");
const doctor = await load("scripts/repo-map-doctor.mjs");

const record = recorder("xtask/W11-GATE3");
const rand = random(Number(process.env["SB_SEED"] ?? 20270101));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const chance = (p: number) => rand() < p;
const many = <T>(n: number, make: () => T): T[] => Array.from({ length: n }, make);
const upTo = (n: number) => Math.floor(rand() * n);
let count = 0;
const one = (op: string, input: unknown, call: () => unknown) => record.case(`${op}-${++count}`, op, input, call);

/* ---- universality -------------------------------------------------------- */

const PIECES = [
  "quill", "Quill", "QUILL", "bright", "Bright", "marrow", "Fen", "salt", "wake", "HTTPServer",
  "foo2Bar", "é", "É", "ß", "İ", "ǅ", "ꭰ", "Ა", "😀", "\u00a0", "\u2028", "\u3000", "\ud800",
  " ", " ", " ", "  ", "\t", "\n", "\n", "\r\n", "_", "-", "--", "- ", "*", " * ", "/**", "*/",
  "//", "# ", "> ", '"', "'", "`", " +", ",", "\\", "\\n", "\\\n", ".", "(", ")", ";", "=",
  "cedar oil before the frost", "every grafting knife is wiped with ", "1", "42",
];
const soup = (n: number) => many(n, () => pick(PIECES)).join("");
const DOCUMENT =
  "# Orchard rules\n\nEvery grafting knife is wiped with cedar oil before the second frost reaches the upper terraces.\n" +
  "A path/like/this/with/no/spaces/at/all/is/not/a/passage/ofthedocument.\n";

for (const mode of ["alnum", "prose", "words"]) {
  for (let i = 0; i < 25; i++) {
    const text = soup(1 + upTo(30));
    one("project", { text, mode }, () => {
      const out = scan.project(text, mode);
      return { codes: Array.from(out.codes), origin: Array.from(out.origin) };
    });
  }
}
for (let i = 0; i < 30; i++) {
  const text = soup(upTo(12));
  const offset = upTo(text.length + 3);
  one("line_at", { text, offset }, () => scan.lineAt(text, offset));
}
const wrap = [" ", "\n * ", "\n// ", "\n# ", '" +\n  "', '",\n  "', " \\\n", "\\n", "  \t", "\n> ", "\n-- ", "` +\n`", "_", "-", ". "];
for (let i = 0; i < 40; i++) {
  const words = DOCUMENT.split("\n")[2]!.split(" ");
  const from = upTo(words.length - 3);
  const quoted = words.slice(from, from + 3 + upTo(10)).map((w) => (chance(0.1) ? w.toUpperCase() : w));
  const text = soup(upTo(4)) + quoted.reduce((a, w) => a + pick(wrap) + w) + soup(upTo(4));
  const documents = chance(0.1) ? [] : chance(0.2) ? [DOCUMENT, text.slice(0, 35)] : [DOCUMENT];
  one("quoted_lines", { documents, text }, () => scan.quotedLines(text, scan.quoteIndex(documents)));
}
const TERMS = [
  "quill bright", "\\bmarrowfen\\b", "\\bsalt (wake|reach)\\b", "foo_bar", "a-b c", "[a-z]+ fen", "quill +?bright",
  "salt +wake", "élan vital", "x{2} y", "# a comment", "", "   ", "(", "straße", "İx", "\\bfoo2 bar\\b",
];
for (let i = 0; i < 60; i++) {
  const list = many(upTo(4), () => pick(TERMS)).join(pick(["\n", "\r\n"]));
  const text = many(1 + upTo(8), () => pick([...PIECES, "Marrow_Fen", "SaltReach", "salt-wake", "quill\n * bright", "Quill \" +\n \"Bright", "Élan-Vital", "xx y", "STRAẞE", "i̇x", "abc", "a_b-c", "zed fen"])).join(pick(["", " "]));
  one("term_lines", { list, text }, () => {
    const terms = scan.compileTerms(list);
    return terms === undefined ? null : scan.termLines(text, terms);
  });
}

/* ---- publishable files --------------------------------------------------- */

const world = mkdtempSync(join(tmpdir(), "gate3-"));
const write = (rel: string, bytes: string | Buffer) => {
  mkdirSync(dirname(join(world, rel)), { recursive: true });
  writeFileSync(join(world, rel), bytes);
};
const git = (...args: string[]) => execFileSync("git", args, { cwd: world, stdio: "pipe" });
const WORLD = {
  tracked: { ".gitignore": "ignored.txt\nbuild/\n", "a.txt": "a\n", "dir/b é.txt": "b\n", "gone.txt": "g\n", "bin.dat": "a\u0000b" },
  untracked: { "new.txt": "n\n", "ignored.txt": "i\n", "build/out.txt": "o\n" },
  removed: ["gone.txt"],
  links: { "link.txt": "a.txt" },
  packed: { "cases.json.zst": "{\n\"k\": 1}\n", "nul.zst": "x\u0000" },
};
git("init", "-q");
windowsGit(git);
// Windows keeps `nul.zst` for its device, and git cannot add it.
if (process.platform === "win32") delete (WORLD.packed as Record<string, string>)["nul.zst"];
for (const [rel, text] of Object.entries(WORLD.tracked)) write(rel, text);
for (const [rel, text] of Object.entries(WORLD.packed)) write(rel, zlib.zstdCompressSync(Buffer.from(text)));
for (const [rel, to] of Object.entries(WORLD.links)) symlinkSync(to, join(world, rel));
git("add", "-A");
for (const [rel, text] of Object.entries(WORLD.untracked)) write(rel, text);
for (const rel of WORLD.removed) rmSync(join(world, rel));
one("publishable_files", WORLD, () => files.publishableFiles(world).sort());
for (const file of ["a.txt", "dir/b é.txt", "bin.dat", "cases.json.zst", "nul.zst"]) {
  one("read_publishable_text", { ...WORLD, file }, () => files.readPublishableText(file, world) ?? null);
}
rmSync(world, { recursive: true, force: true });

/* ---- clock ratchet verdicts ---------------------------------------------- */

for (let i = 0; i < 30; i++) {
  const names = ["a.test.ts", "b.test.ts", "c/d.test.ts", "e.test.ts"];
  const bounds = many(upTo(8), () => ({ file: pick(names), line: 1 + upTo(90), text: pick(["expect(ms).toBeLessThan(5)", "x"]), form: "target" }));
  const baseline = Object.fromEntries(names.filter(() => chance(0.5)).map((f) => [f, upTo(4)]));
  one("judge_bounds", { bounds, baseline: Object.entries(baseline) }, () => clock.judgeBounds(bounds, baseline));
  one("count_by_file", { bounds }, () => Object.entries(clock.countByFile(bounds)));
}

/* ---- repo map ------------------------------------------------------------ */

const NAMES = ["alpha", "beta", "gamma", "delta", "agent-core", "core", "omega", "10"];
const LINES = [
  "version: 1", "nodes:", "# note", "", "  alpha:", "  beta:", "  gamma:", "  agent-core:", "  core:", "  10:", "  constructor:",
  '    purpose: "The module."', "    purpose: bare words", '    entrypoints: ["src/alpha/a.ts"]', "    entrypoints: []",
  '    depends_on: ["beta"]', '    depends_on: ["beta", "beta"]', "    depends_on:", '    contracts: ["some-rule"]', "    contracts: [1]",
  "    read_when:", '      - "working on memories"', '      - "the SQLite store"', '      - "C# and F#"', '      - "x → beta"',
  "    skip_when:", '      - "elsewhere → nowhere"', "    centers:", '      sub/path: "the middle"', "    violations:",
  '      beta: "why. Follow-up: #7."', '      gamma: "no ticket"', '    note: "a note"', "    note: 3", '    owner: "x"', "  bad line", "other: 1", "   odd:",
];
const FOUNDATION = ["beta", "gamma"];
const someMap = () => {
  if (chance(0.25)) return many(upTo(30), () => pick(LINES)).join(pick(["\n", "\r\n"]));
  const cards = NAMES.filter(() => chance(0.4)).map((name) =>
    [
      `  ${name}:`,
      `    purpose: "The ${name} module for ${pick(["leases", "caches", "the SQLite store", "memory", "C# parsing", "TypedEventBus"])}."`,
      `    entrypoints: ["src/${name}/${pick(["a", "lease-keeper", "HNSWIndex"])}.ts"]`,
      `    depends_on: ${JSON.stringify(NAMES.filter(() => chance(0.2)))}`,
      '    contracts: ["some-rule"]',
      "    read_when:",
      `      - "${pick(["working on processes", "a worker's queue", "policies and phases", "configuration", "the cache size", "statuses"])}"`,
      ...many(upTo(3), () => pick(LINES.slice(11))),
    ].join("\n"),
  );
  return `# m\nversion: 1\n\nnodes:\n${cards.join("\n\n")}\n`;
};
const someScan = () => {
  const modules = NAMES.filter((n) => n !== "omega" && chance(0.6)).sort();
  const edges = Object.fromEntries(
    modules.map((m) => [m, Object.fromEntries(modules.filter((t) => t !== m && chance(0.3)).map((t) => [t, `src/${m}/a.ts imports "../${t}"`]))]),
  );
  return { modules, edges };
};
const pairs = (s: { modules: string[]; edges: Record<string, Record<string, string>> }) => ({
  modules: s.modules,
  edges: Object.entries(s.edges).map(([m, e]) => [m, Object.entries(e)]),
});
const QUERY = [
  "alpha", "beta's", "agent-core", "agent core", "core", "memories", "memory", "caches", "cache", "leases", "processes", "statuses",
  "sizes", "SQLite", "sqlite", "C#", "f#", "c", "TypedEventBus", "typedeventbus", "LeaseKeeper", "HNSWIndex", "config", "auto",
  "the", "fix the bug", "don't touch it isn’t", "Agent'S lease", "module", "src ts", "über İ straße", "",
];
for (let i = 0; i < 60; i++) {
  const map = someMap();
  one("parse_map", { map }, () => {
    const { nodes, problems } = doctor.parseMap(map);
    return { nodes: Object.entries(nodes), problems };
  });
  const words = many(upTo(4), () => pick(QUERY));
  one("route", { map, words }, () => doctor.route(doctor.parseMap(map).nodes, words).map((r: any) => [r.name, r.score]));
  one("format_card", { map }, () => Object.entries(doctor.parseMap(map).nodes).map(([n, c]) => doctor.formatCard(n, c)));
  const found = someScan();
  one("write_depends_on", { map, scan: pairs(found) }, () => doctor.writeDependsOn(map, found));
  const root = mkdtempSync(join(tmpdir(), "gate3-map-"));
  const there = ["docs/contracts/some-rule.md", ...NAMES.filter(() => chance(0.7)).map((n) => `src/${n}/a.ts`)];
  for (const rel of there) {
    mkdirSync(dirname(join(root, rel)), { recursive: true });
    writeFileSync(join(root, rel), "");
  }
  one("check_map", { map, scan: pairs(found), there }, () => doctor.checkMap(doctor.parseMap(map).nodes, found, root, FOUNDATION));
  rmSync(root, { recursive: true, force: true });
}
for (const q of QUERY) one("terms_of", { words: [q] }, () => doctor.termsOf([q]));
for (const w of ["memories", "ties", "processes", "bus", "status", "caches", "boxes", "analysis", "as", "is", "gas", "😀s", "éies"]) {
  one("singulars", { word: w }, () => doctor.singulars(w));
}

/* ---- the findings on the TypeScript tree --------------------------------- */

const tree = files.publishableFiles(REPO) as string[];
const lines = (f: string) => readFileSync(join(REPO, f), "utf8").split("\n").length - 1;
const found = (name: string, call: () => unknown) => record.case(`tree-${name}`, "tree", { check: name }, call);
found("file-size", () => tree.filter((f) => /^(src|scripts)\/.*\.(ts|mjs)$/.test(f) && lines(f) > 1000).length);
found("repo-map", () => {
  const { nodes, problems } = doctor.parseMap(readFileSync(join(REPO, doctor.MAP_PATH), "utf8"));
  const s = doctor.scanImports(REPO);
  return { problems: [...problems, ...doctor.checkMap(nodes, s, REPO)], modules: s.modules.length };
});
found("wall-clock", () => {
  const tests = tree.filter((f) => /^(src|web-portal\/src)\/.*\.test\.tsx?$/.test(f));
  const m = clock.measureWallClock(REPO, tests);
  return { files: Object.keys(clock.countByFile(m.bounds)).length, bounds: m.bounds.length, marked: m.marked.length, stray: m.stray.length };
});
found("contracts", () => readdirSync(join(REPO, "docs/contracts")).filter((n) => n.endsWith(".md") && n !== "README.md").length);

record.write();
