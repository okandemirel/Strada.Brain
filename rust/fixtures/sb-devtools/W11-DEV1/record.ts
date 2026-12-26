// Records the original developer checks: node rust/crates/sb-replay/node/record.mjs
//   rust/fixtures/sb-devtools/W11-DEV1/record.ts rust/fixtures/sb-devtools/W11-DEV1/cases.json
// Every script runs as a copy inside an invented world, so nothing is written into the checkout.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../../../..");
const out = process.env.SB_REPLAY_OUT!;
const PYTHON = readFileSync(path.join(here, "worlds/python"), "utf8");

const SCRIPTS = ["ci/live-verify-providers.mjs", "ci/live-verify-weights.mjs", "bench/make-corpus.mjs", "bench/retrieval-quality.mjs", "memory-index.mjs"];

interface Case {
  name: string;
  argv?: string[];
  env?: Record<string, string>;
  files?: Record<string, string>;
  dirs?: string[];
  /** dist files that are absent. */
  nodist?: string[];
  /** paths of the world whose text (or listing) is part of the result. */
  look?: string[];
  /** the folder of a corpus whose digest is part of the result. */
  digest?: string;
  /** a corpus to generate, with the original script, before the run. */
  corpus?: boolean;
}

function put(root: string, rel: string, text: string) {
  mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
  writeFileSync(path.join(root, rel), text);
}

const PACKAGE = `${JSON.stringify({ name: "strada-brain", version: "1.2.3", type: "module" })}\n`;

function makeWorld(recipe: Case): string {
  const root = realpathSync(mkdtempSync(path.join(os.tmpdir(), "dev1-")));
  put(root, "package.json", PACKAGE);
  for (const dir of ["tmp", "home"]) mkdirSync(path.join(root, dir));
  for (const script of SCRIPTS) {
    mkdirSync(path.dirname(path.join(root, "scripts", script)), { recursive: true });
    copyFileSync(path.join(repo, "scripts", script), path.join(root, "scripts", script));
  }
  symlinkSync(path.join(repo, "node_modules"), path.join(root, "node_modules"), "dir");
  if (!recipe.nodist) symlinkSync(path.join(repo, "dist"), path.join(root, "dist"), "dir");
  for (const [rel, text] of Object.entries(recipe.files ?? {})) {
    const python = /^@python:(.*)$/.exec(text);
    put(root, rel, python ? PYTHON.replace("MODE=__MODE__", `MODE=${python[1]}`) : text.replaceAll("<ROOT>", root));
    if (python) chmodSync(path.join(root, rel), 0o755);
  }
  for (const dir of recipe.dirs ?? []) mkdirSync(path.join(root, dir), { recursive: true });
  return root;
}

function run(root: string, script: string, argv: string[], env: Record<string, string>): Promise<{ code: number | null; out: string; err: string }> {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [path.join(root, "scripts", script), ...argv.map((a) => a.replaceAll("<ROOT>", root))], {
      cwd: root,
      env: {
        PATH: `${root}/bin:${path.dirname(process.execPath)}:/usr/bin:/bin`,
        HOME: `${root}/home`,
        TMPDIR: `${root}/tmp`,
        TZ: "UTC",
        NODE_OPTIONS: `--import=${pathToFileURL(path.join(here, "worlds/loopback.mjs")).href}`,
        LANG: "en_US.UTF-8",
        ...Object.fromEntries(Object.entries(env).map(([k, v]) => [k, v.replaceAll("<ROOT>", root)])),
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (c) => { stdout += c; });
    child.stderr.on("data", (c) => { stderr += c; });
    child.on("close", (code) => resolve({ code, out: stdout, err: stderr }));
  });
}

function mask(text: string, root: string): string {
  return text
    .replaceAll(root, "<ROOT>")
    .replace(/(strada-(?:retr|live-weights|live-providers)-)[A-Za-z0-9]{6}/g, "$1XXXXXX")
    .replace(/ in \d+ s\b/g, " in N s")
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<TIME>")
    .replace(/\d{4}-\d\d-\d\d \d\d:\d\d:\d\d/g, "<TIME>");
}

function walk(dir: string, prefix = ""): string[] {
  return readdirSync(dir).flatMap((name) => {
    const full = path.join(dir, name);
    return statSync(full).isDirectory() ? walk(full, `${prefix}${name}/`) : [`${prefix}${name}`];
  });
}

const sha = (data: string | Buffer) => createHash("sha256").update(data).digest("hex");

/** Count of a folder's files and one hash over every name and content. */
function digest(dir: string) {
  if (!existsSync(dir)) return null;
  const rels = walk(dir).sort();
  return { files: rels.length, sha256: sha(rels.map((rel) => `${rel}\0${sha(readFileSync(path.join(dir, rel)))}\n`).join("")) };
}

/** What a script that did not catch an error prints of it, without the stack. */
const errorLine = (stderr: string) => stderr.split("\n").find((l) => /^\w*Error\b.*: /.test(l));

async function record(script: string, recipe: Case) {
  const root = makeWorld(recipe);
  try {
    if (recipe.corpus) {
      const made = await run(root, "bench/make-corpus.mjs", [], {});
      if (made.code !== 0) throw new Error(made.err);
    }
    const ran = await run(root, script, recipe.argv ?? [], recipe.env ?? {});
    const uncaught = errorLine(ran.err);
    const after: Record<string, string | null> = {};
    for (const rel of recipe.look ?? []) {
      const full = path.join(root, rel);
      after[rel] = !existsSync(full) ? null : statSync(full).isDirectory() ? walk(full).sort().join("\n") : mask(readFileSync(full, "utf8"), root);
    }
    return {
      ...recipe,
      code: ran.code,
      stdout: mask(ran.out, root),
      ...(uncaught === undefined ? { stderr: mask(ran.err, root) } : { error: mask(uncaught, root) }),
      after,
      ...(recipe.digest ? { digested: digest(path.join(root, recipe.digest)) } : {}),
    };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

async function recordAll(script: string, cases: Case[]) {
  const done = [];
  for (const recipe of cases) done.push(await record(script, recipe));
  return done;
}

/* --- corpus ------------------------------------------------------------------ */

const OUT_S = "benchmarks/corpus/unity-synth-v1-s";
const MANIFEST = "benchmarks/corpus/manifest.json";
const repoManifest = readFileSync(path.join(repo, MANIFEST), "utf8");

const corpus: Case[] = [
  { name: "default", look: [MANIFEST], digest: OUT_S },
  { name: "small-letter", argv: ["--size", "s"], look: [MANIFEST], digest: OUT_S },
  { name: "medium", argv: ["--size", "M"], look: [MANIFEST], digest: "benchmarks/corpus/unity-synth-v1-m" },
  { name: "large", argv: ["--size", "L"], look: [MANIFEST], digest: "benchmarks/corpus/unity-synth-v1-l" },
  { name: "samples", look: [`${OUT_S}/Docs/doc-0.md`, `${OUT_S}/Docs/doc-24.md`, `${OUT_S}/Docs`] },
  { name: "unknown-size", argv: ["--size", "xl"] },
  { name: "size-without-value", argv: ["--size"] },
  { name: "out-relative", argv: ["--out", "elsewhere/c"], look: [MANIFEST], digest: "elsewhere/c" },
  { name: "out-absolute-kept-manifest", argv: ["--out", "<ROOT>/abs"], files: { [MANIFEST]: '{"M":{"files":1},"S":{"sha256":"old","x":1},"7":2}', "abs/stale.cs": "old" }, look: [MANIFEST, "abs/stale.cs"], digest: "abs" },
  { name: "out-without-value", argv: ["--out"] },
  { name: "manifest-null", files: { [MANIFEST]: "null" }, look: [MANIFEST] },
  { name: "manifest-number", files: { [MANIFEST]: "5" }, look: [MANIFEST] },
  { name: "manifest-string", files: { [MANIFEST]: '"abc"' }, look: [MANIFEST] },
  { name: "manifest-array", files: { [MANIFEST]: "[1]" }, look: [MANIFEST] },
  { name: "manifest-broken", files: { [MANIFEST]: "{" }, look: [MANIFEST] },
  { name: "check-without-manifest", argv: ["--check"] },
  { name: "check-repository-manifest-s", argv: ["--check"], files: { [MANIFEST]: repoManifest }, look: ["tmp"] },
  { name: "check-repository-manifest-m", argv: ["--check", "--size", "M"], files: { [MANIFEST]: repoManifest } },
  { name: "check-repository-manifest-l", argv: ["--check", "--size", "L"], files: { [MANIFEST]: repoManifest } },
  { name: "check-mismatch", argv: ["--check"], files: { [MANIFEST]: '{"S":{"sha256":"abc"}}' } },
  { name: "check-number-hash", argv: ["--check"], files: { [MANIFEST]: '{"S":{"sha256":5}}' } },
  { name: "check-list-hash", argv: ["--check"], files: { [MANIFEST]: '{"S":{"sha256":[1,null,"a"]}}' } },
  { name: "check-empty-hash", argv: ["--check"], files: { [MANIFEST]: '{"S":{"sha256":""}}' } },
  { name: "check-null-manifest", argv: ["--check"], files: { [MANIFEST]: "null" } },
];

/* --- memory index ------------------------------------------------------------ */

const TOPICS = "topics:\n  - id: testing\n    about: tests\n  - id: release-gates\n- id: unused\n";
const body = (rejected = "Nothing else was weighed at all, honestly.") => `\n## Context\nc\n\n## Decision\nd\n\n## Rejected alternatives\n${rejected}\n\n## Consequences\ne\n`;
const entry = (fields: Record<string, string>, text = body(), extra: string[] = []) => {
  const all = { id: "a", kind: "guideline", tier: "1", status: "active", topics: '["testing"]', paths: '["src/a"]', purpose: "Why.", summary: "What.", decided_on: "2026-01-02", ...fields };
  return `---\n${Object.entries(all).filter(([, v]) => v !== "-").map(([k, v]) => `${k}: ${v}`).concat(extra).join("\n")}\n---\n${text}`;
};
const DOCS = "docs/memory";
const memoryFiles = (entries: Record<string, string>, topics = TOPICS, more: Record<string, string> = {}) => ({
  [`${DOCS}/topics.yaml`]: topics,
  ...Object.fromEntries(Object.entries(entries).map(([name, text]) => [`${DOCS}/entries/${name}`, text])),
  ...more,
});
const LOOK = [`${DOCS}/CORE.md`, `${DOCS}/INDEX.md`];
const memory = (name: string, files: Record<string, string>, extra: Partial<Case> = {}): Case => ({ name, files, look: LOOK, ...extra });

const GOOD = {
  "2026-01-02-a.md": entry({ tier: "0", tier_reason: "core", topics: '["testing","release-gates"]' }),
  "2026-01-01-b.md": entry({ id: "b", tier: "0", tier_reason: "x", decided_on: "2026-01-01", summary: '"Quoted – summary"', paths: "[]" }),
  "2026-01-01-B2.md": entry({ id: "B2", decided_on: "2026-01-01", paths: '["x", null, 3, ["y","z"]]' }),
  "2026-03-01-c.md": entry({ id: "c", decided_on: "2026-03-01", status: "superseded", superseded_by: "a" }),
  "notes.txt": "ignored",
};

const memoryCases: Case[] = [
  memory("write", memoryFiles(GOOD)),
  memory("check-stale-missing", memoryFiles(GOOD), { argv: ["--check"] }),
  memory("check-stale-text", memoryFiles(GOOD, TOPICS, { [`${DOCS}/CORE.md`]: "old\n", [`${DOCS}/INDEX.md`]: "old\n" }), { argv: ["x", "--check"] }),
  memory("no-entries", memoryFiles({})),
  memory("no-topics-file", { [`${DOCS}/entries/2026-01-02-a.md`]: entry({}) }),
  memory("no-memory-dir", {}),
  memory("entries-is-a-file", { [`${DOCS}/topics.yaml`]: TOPICS, [`${DOCS}/entries`]: "x" }),
  memory("entry-is-a-folder", memoryFiles({}), { dirs: [`${DOCS}/entries/x.md`] }),
  memory("crlf-and-no-frontmatter", memoryFiles({ "2026-01-02-a.md": entry({}).replaceAll("\n", "\r\n"), "plain.md": "# nothing\r\n", "empty.md": "" })),
  memory("bad-lines", memoryFiles({ "2026-01-02-a.md": entry({ topics: "[oops", tier: "01" }, body(), ["Bad-Key: 1", "novalue", "   ", "nb:\u00a0 spaced \u00a0", "x_y:true"]) })),
  memory("missing-everything", memoryFiles({ "z.md": "---\nextra: 1\n---\nbody" })),
  memory("wrong-values", memoryFiles({ "wrong.md": entry({ id: "7", kind: "other", tier: "2", status: "superseded", topics: '["nope", 4, {"a":1}, ["testing"]]', decided_on: "2026" }, "## Context\n## Rejected alternatives\n  short  \n## Consequences") })),
  memory("tier-zero-without-reason", memoryFiles({ "2026-01-02-a.md": entry({ tier: "0" }) })),
  memory("rejected-empty-then-section", memoryFiles({ "2026-01-02-a.md": entry({}, "## Context\n## Decision\n## Rejected alternatives\n## Consequences\nxxxxxxxxxxxxxxxxxxxxxxxxxxxxx") })),
  memory("rejected-astral", memoryFiles({ "2026-01-02-a.md": entry({}, body("\u{1F600}".repeat(10))) })),
  memory("conflicts", memoryFiles({
    "2026-01-02-a.md": entry({ conflicts_with: '["b","c","zz", 5]', superseded_by: "gone" }),
    "2026-01-02-b.md": entry({ id: "b", conflicts_with: '["a"]' }),
    "2026-01-02-c.md": entry({ id: "c" }),
    "2026-01-02-5.md": entry({ id: "5", conflicts_with: '"xax"' }),
  })),
  memory("conflicts-not-a-list", memoryFiles({ "2026-01-02-a.md": entry({ conflicts_with: '["b"]' }), "2026-01-02-b.md": entry({ id: "b", conflicts_with: "3" }) })),
  memory("conflicts-with-string", memoryFiles({ "2026-01-02-a.md": entry({ conflicts_with: '"b"' }), "2026-01-02-b.md": entry({ id: "b" }) })),
  memory("duplicate-id-last-wins", memoryFiles({ "2026-01-01-a.md": entry({ decided_on: "2026-01-01", conflicts_with: '["a"]' }), "2026-01-02-a.md": entry({}) })),
  memory("topics-as-text", memoryFiles({ "2026-01-02-a.md": entry({ topics: '"release-gates and testing"' }) })),
  memory("topics-as-number", memoryFiles({ "2026-01-02-a.md": entry({ topics: "4" }) })),
  memory("paths-as-text", memoryFiles({ "2026-01-02-a.md": entry({ paths: "src/a" }) })),
  memory("object-values", memoryFiles({ "2026-01-02-a.md": entry({ summary: '{"a":1}', purpose: "[1,[2,null],true]" }) })),
  memory("to-string-key", memoryFiles({ "2026-01-02-a.md": entry({ id: '{"toString":1}' }) })),
  memory("lone-surrogate", memoryFiles({ "2026-01-02-a.md": entry({ tier: "0", tier_reason: "r", summary: '"bad \\ud800 half"' }) })),
  memory("lone-surrogate-checked", memoryFiles({ "2026-01-02-a.md": entry({ summary: '"bad \\ud800 half"' }) }, TOPICS, { [`${DOCS}/CORE.md`]: "x" }), { argv: ["--check"] }),
  memory("proto-object", memoryFiles({ "2026-01-02-a.md": "---\n__proto__: {\"id\":\"a\",\"kind\":\"spike\",\"tier\":1,\"status\":\"active\",\"topics\":[\"testing\"],\"paths\":[\"p\"],\"purpose\":\"P\",\"summary\":\"S\",\"decided_on\":\"2026-01-02\"}\nsummary: Own\n---\n" + body() })),
  memory("proto-null-then-object", memoryFiles({ "2026-01-02-a.md": entry({}, body(), ["__proto__: null", "__proto__: {\"tier_reason\":\"x\"}"]).replace("tier: 1", "tier: 0") })),
  memory("proto-kept-by-text", memoryFiles({ "2026-01-02-a.md": entry({}, body(), ["__proto__: {\"tier_reason\":\"x\"}", "__proto__: text"]).replace("tier: 1", "tier: 0") })),
  memory("order-by-date-and-name", memoryFiles({
    "b.md": entry({ id: "b", decided_on: "2026-01-10" }), "A.md": entry({ id: "A", decided_on: "2026-01-10" }), "aa.md": entry({ id: "aa", decided_on: "2026-01-10" }),
    "_.md": entry({ id: "_", decided_on: "2026-01-10" }), "é.md": entry({ id: "e", decided_on: "2026-01-10" }), "z.md": entry({ id: "z", decided_on: "2026-01-9" }),
    "n.md": entry({ id: "n", decided_on: "-" }), "m.md": entry({ id: "m", decided_on: "5" }),
  })),
  memory("core-over-the-limit", memoryFiles(Object.fromEntries(Array.from({ length: 36 }, (_, i) => [`2026-01-02-e${i}.md`, entry({ id: `e${i}`, tier: "0", tier_reason: "r" })])))),
  memory("core-at-the-limit", memoryFiles(Object.fromEntries(Array.from({ length: 35 }, (_, i) => [`2026-01-02-e${i}.md`, entry({ id: `e${i}`, tier: "0", tier_reason: "r" })])))),
  memory("topics-repeated", memoryFiles({ "2026-01-02-a.md": entry({}) }, "- id: testing\n-id:testing\n  - id:\n    other\n - idx: no\n")),
  memory("repository", Object.fromEntries(walk(path.join(repo, DOCS)).map((rel) => [`${DOCS}/${rel}`, readFileSync(path.join(repo, DOCS, rel), "utf8")])), { argv: ["--check"] }),
];

/* --- retrieval quality ------------------------------------------------------- */

const BASELINE = "benchmarks/retrieval-baseline.json";
const QUERIES = "benchmarks/retrieval-queries.json";
const C = OUT_S;
const method = (name: string, extra = "") => `        public void ${name}(int id, float delta) {\n            ${extra}\n        }\n`;
const cs = (names: string[], extra = "") => `using UnityEngine;\nnamespace N {\n    public class K {\n${names.map((n) => method(n, extra)).join("\n")}    }\n}\n`;

/** A fixed corpus of its own: names that sort apart by case, more than 60 of them, big files. */
function fixedCorpus(): Record<string, string> {
  const names = ["abc", "Abc", "aBc", "ABC", "b", "B", "ApplyBuff", "applyBuff", "ResetGrid2x", "UpdateHTTPPool", "x", "Xy"];
  for (let i = 0; i < 70; i++) names.push(`Make${String.fromCharCode(65 + (i % 26))}${"q".repeat(i % 4)}Thing`);
  const files: Record<string, string> = {};
  for (let f = 0; f < 12; f++) {
    files[`${C}/Assets/Scripts/F${f}.cs`] = cs(names.filter((_, i) => (i + f) % 3 === 0 || i % 11 === f), `// ${"pad é ".repeat(f * 9)}`);
  }
  files[`${C}/Assets/Scripts/Big.cs`] = cs(names.slice(0, 30), "y".repeat(400));
  files[`${C}/Docs/a.md`] = `# T\nApply Buff and abc\n## public void abc(int id, float delta)\nmore\n`;
  return files;
}

const tiny = { [`${C}/Assets/Scripts/A.cs`]: cs(["Go"]), [`${C}/Assets/Scripts/B.cs`]: cs(["Go", "Stop"]), [`${C}/Docs/a.md`]: "# nothing\n" };
const look = [BASELINE, QUERIES];
const rq = (name: string, argv: string[], extra: Partial<Case> = {}): Case => ({ name, argv, look, ...extra });

async function retrievalCases(): Promise<Case[]> {
  const recorded = await record("bench/retrieval-quality.mjs", { name: "record", argv: ["--record"], corpus: true, look });
  const base = recorded.after[BASELINE]!;
  const pins = recorded.after[QUERIES]!;
  const edit = (text: string, change: (v: any) => void) => {
    const value = JSON.parse(text);
    change(value);
    return JSON.stringify(value);
  };
  const checked = (name: string, baseline: string, queries: string, argv = ["--check"]): Case =>
    rq(name, argv, { corpus: true, files: { [BASELINE]: baseline, [QUERIES]: queries } });
  return [
    rq("print", [], { corpus: true, look: [...look, "tmp"] }),
    rq("record", ["--record"], { corpus: true }),
    rq("record-wins-over-check", ["--check", "--record"], { corpus: true }),
    rq("fixed-corpus", ["--record"], { files: fixedCorpus() }),
    rq("tiny-corpus", ["--record"], { files: tiny }),
    rq("no-queries", ["--record"], { files: { [`${C}/Assets/Scripts/A.cs`]: cs(["Go"]), [`${C}/Docs/a.md`]: "x\n" }, look: ["tmp"] }),
    rq("corpus-missing", []),
    rq("docs-missing", [], { files: { [`${C}/Assets/Scripts/A.cs`]: cs(["Go"]) } }),
    rq("check-without-baseline", ["--check"], { corpus: true }),
    rq("check-without-pins", ["--check"], { corpus: true, files: { [BASELINE]: base } }),
    checked("check-recorded", base, pins),
    checked("check-repository", readFileSync(path.join(repo, BASELINE), "utf8"), readFileSync(path.join(repo, QUERIES), "utf8"), ["--check", "--require-baseline", "--fail-on-missing-metric"]),
    checked("check-worse", edit(base, (b) => { b.families.exact.ndcg10 += 0.2; b.families.split.mrr += 0.0051; b.families.split.recall10 += 0.0049; b.families.exact.zeroHitQueries = -1; }), pins),
    checked("check-missing-metrics", edit(base, (b) => { delete b.families.exact.mrr; b.families.split.ndcg10 = "1"; delete b.families.split.zeroHitQueries; }), pins),
    checked("check-missing-metrics-fatal", edit(base, (b) => { delete b.families.exact.mrr; delete b.families.split.zeroHitQueries; }), pins, ["--check", "--fail-on-missing-metric"]),
    checked("check-missing-family", edit(base, (b) => { delete b.families.split; b.families.exact = 5; }), pins),
    checked("check-no-families", edit(base, (b) => { delete b.families; }), pins),
    checked("check-other-corpus", edit(base, (b) => { b.corpus = "other"; }), pins),
    checked("check-other-count", edit(base, (b) => { b.queries = "60"; }), pins),
    checked("check-null-baseline", "null", pins),
    checked("check-null-pins", base, "null"),
    checked("check-broken-baseline", "{", pins),
    checked("check-fewer-queries", base, edit(pins, (p) => { p.queries.pop(); })),
    checked("check-no-queries", base, "{}"),
    checked("check-queries-not-a-list", base, '{"queries":{}}'),
    checked("check-null-query", base, '{"queries":[null]}'),
    checked("check-moved-boundaries", base, edit(pins, (p) => { p.judgmentsHash = "0000"; })),
    checked("check-moved-counts", base, edit(pins, (p) => { p.judgmentsHash = null; p.queries[0].relevantChunks = 1; p.queries[3].relevantChunks = "x"; delete p.queries[5].relevantChunks; p.queries[70].relevantChunks = 0; })),
    checked("check-baseline-judgments", edit(base, (b) => { b.groundTruth.judgmentsHash = "beef"; }), pins),
    checked("check-baseline-without-judgments", edit(base, (b) => { delete b.groundTruth; }), pins),
    checked("check-baseline-empty-judgments", edit(base, (b) => { b.groundTruth = {}; }), pins),
  ];
}

/* --- live providers ---------------------------------------------------------- */

const KEY = ["ocz-live", "verify-TEST-4f9a1c2b7d3e8f60"].join("-");

interface Reply { status: number; type: string; body: string }
interface Seen { method?: string; url?: string; headers: Record<string, string | boolean>; body: string }

const json = (value: unknown, status = 200): Reply => ({ status, type: "application/json", body: JSON.stringify(value) });
const usage = { prompt_tokens: 12, completion_tokens: 3 };
const answer = (message: Record<string, unknown>, finish = "stop", extra: Record<string, unknown> = { usage }) =>
  json({ id: "stub", choices: [{ index: 0, message: { role: "assistant", ...message }, finish_reason: finish }], ...extra });
const events = (pieces: Array<Record<string, unknown>>, finish = "stop"): Reply => ({
  status: 200,
  type: "text/event-stream",
  body: pieces.map((delta) => `data: ${JSON.stringify({ choices: [{ index: 0, delta }] })}\n\n`).join("")
    + `data: ${JSON.stringify({ choices: [{ index: 0, delta: {}, finish_reason: finish }], usage })}\n\ndata: [DONE]\n\n`,
});
const call = (id: string, name = "get_verification_code", args = '{"label":"live-verify"}') => ({ id, type: "function", function: { name, arguments: args } });

interface Play { completion?: Reply; stream?: Reply; ask?: Reply; after?: Reply }
const GOODPLAY: Required<Play> = {
  completion: answer({ content: "pong" }),
  stream: events(["1", " 2", " 3", " 4", " 5"].map((content) => ({ content }))),
  ask: answer({ content: null, tool_calls: [call("call_1")] }, "tool_calls"),
  after: answer({ content: "The code is <CODE>." }),
};

const PLAYS: Array<{ name: string; play: Play; env?: Record<string, string> }> = [
  { name: "pass", play: {} },
  { name: "pass-actions", play: {}, env: { GITHUB_ACTIONS: "true", GITHUB_STEP_SUMMARY: "<ROOT>/summary.md", OPENCODE_DEFAULT_MODEL: " opencode/own-model " } },
  { name: "rejected", play: Object.fromEntries(["completion", "stream", "ask", "after"].map((k) => [k, json({ error: { message: `Invalid API key: ${KEY} (Bearer ${KEY}) ?key=${KEY}&x=1 | a\n b` } }, 401)])), env: { GITHUB_ACTIONS: "true", GITHUB_STEP_SUMMARY: "<ROOT>/summary.md" } },
  { name: "wrong-answers", play: {
    completion: answer({ content: `no ${"word ".repeat(15)}ab\u{1F600}cdefgh ${KEY}` }, "length", {}),
    stream: events([{ content: "one" }, { content: " two\n\nthree" }]),
    ask: answer({ content: "I would rather not." }),
  } },
  { name: "reasoning", play: {
    completion: answer({ content: "Pong.", reasoning_content: "thinking about it" }),
    stream: events([{ reasoning_content: "hm" }, { content: "1 2 3" }, { reasoning_content: "more" }, { content: " 4 5" }]),
    after: answer({ content: "<reasoning>\nit was <CODE>\n</reasoning>\n\n<CODE>", reasoning_content: "r" }),
  } },
  { name: "no-chunks", play: {
    completion: answer({ content: "<reasoning>pong</reasoning> nothing" }),
    stream: events([{ reasoning_content: "only thought" }], "length"),
    ask: answer({ content: null, tool_calls: [call("a", "other_tool", "{}"), call("b"), call("c")] }, "tool_calls"),
    after: answer({ content: "I do not know." }),
  } },
  { name: "bad-body", play: {
    completion: { status: 200, type: "application/json", body: "not json" },
    stream: json({ error: { message: "no streaming here" } }, 400),
    ask: answer({ content: null, tool_calls: [call("z", "get_verification_code", '{"label":"a b","n":[1,2.5]}')] }, "tool_calls"),
    after: json({ error: "gone" }, 404),
  } },
];

async function stub(play: Play) {
  const child = spawn(process.execPath, [path.join(here, "worlds/stub.mjs"), JSON.stringify({ ...GOODPLAY, ...play })], {
    env: { PATH: process.env.PATH! },
    stdio: ["ignore", "pipe", "inherit"],
  });
  let text = "";
  child.stdout!.setEncoding("utf8");
  const port = await new Promise<string>((resolve) => child.stdout!.on("data", (c) => {
    text += c;
    if (text.includes("\n")) resolve(text.split("\n")[0]!);
  }));
  const served = () => text.split("\n").slice(1).filter(Boolean).map((line) => JSON.parse(line));
  return {
    url: `http://127.0.0.1:${port}/v1`,
    seen: () => served().map((s) => s.seen as Seen),
    replies: () => served().map((s) => s.reply as Reply),
    close: () => new Promise((done) => { child.on("close", done); child.kill(); }),
  };
}

/** The per-run code of the tool check, wherever the output shows it. */
const maskCode = (text: string, seen: Seen[]) =>
  seen.some((s) => s.body.includes("<CODE>"))
    ? text.replace(/(value |\bis |answered "[^"]*?|replied "[^"]*?)\b\d{6}\b/g, "$1<CODE>").replace(/\b[1-9]\d{5}\b/g, "<CODE>")
    : text;

async function providerCases() {
  const played = [];
  for (const { name, play, env } of PLAYS) {
    const server = await stub(play);
    try {
      const done = await record("ci/live-verify-providers.mjs", {
        name,
        env: { OPENCODE_API_KEY: ` ${KEY} `, OPENCODE_BASE_URL: `${server.url}//`, ...env },
        look: ["summary.md", "tmp"],
      });
      const seen = server.seen();
      const clean = (t: string) => maskCode(t.replaceAll(server.url, "<STUB>"), seen);
      done.env!.OPENCODE_BASE_URL = "<STUB>//";
      done.stdout = clean(done.stdout);
      if (done.after["summary.md"]) done.after["summary.md"] = clean(done.after["summary.md"]);
      played.push({ ...done, requests: seen, replies: server.replies() });
    } finally {
      await server.close();
    }
  }
  const dist = (skip: string) => Object.fromEntries(
    ["agents/providers/provider-registry.js", "agents/providers/provider.interface.js", "agents/providers/model-intelligence.js", "utils/logger.js", "common/env-proxy.js"]
      .filter((rel) => rel !== skip).map((rel) => [`dist/${rel}`, "// unused\n"]));
  const alone = await recordAll("ci/live-verify-providers.mjs", [
    { name: "argument", argv: ["--model", "x"], env: { OPENCODE_API_KEY: KEY } },
    { name: "argument-is-the-key", argv: [KEY], env: { OPENCODE_API_KEY: KEY } },
    { name: "no-dist", nodist: [], files: dist("utils/logger.js"), env: { OPENCODE_API_KEY: KEY } },
    { name: "not-configured", env: { OPENCODE_API_KEY: "  ", GITHUB_ACTIONS: "true", GITHUB_STEP_SUMMARY: "<ROOT>/summary.md" }, files: { "summary.md": "before\n" }, look: ["summary.md"] },
    { name: "not-configured-outside-actions", env: { GITHUB_ACTIONS: "1" } },
    { name: "plain-http-remote", env: { OPENCODE_API_KEY: KEY, OPENCODE_BASE_URL: "http://opencode.example/v1" } },
    { name: "no-url", env: { OPENCODE_API_KEY: KEY, OPENCODE_BASE_URL: "not a url" } },
    { name: "summary-unwritable", env: { GITHUB_STEP_SUMMARY: "<ROOT>/no/such/summary.md" } },
  ]);
  return { played, alone };
}

/* --- live weights ------------------------------------------------------------ */

const CATALOG = (await import(pathToFileURL(path.join(repo, "dist/assets-local/model-catalog.js")).href)).LOCAL_MODEL_CATALOG as any[];
const pipeline = CATALOG.find((m) => !m.weightFiles?.length)!;
const SHA = "0123456789abcdef0123456789abcdef01234567";
const OTHER = "89abcdef0123456789abcdef0123456789abcdef";
const python = (mode: string) => ({ "bin/python": `@python:${mode}` });
const PY = { LIVE_VERIFY_PYTHON: "<ROOT>/bin/python" };
const weights = (name: string, mode: string, extra: Partial<Case> = {}): Case => ({ name, files: python(mode), env: PY, look: ["tmp"], ...extra });

/** A cache as huggingface_hub lays it, under <ROOT>/install. */
function cache(spec: any, snapshots: Record<string, string[]>, refs?: string, lock?: string) {
  const base = `install/weights/hub/models--${spec.weightsRef.split("/").join("--")}`;
  const files: Record<string, string> = {};
  for (const [revision, names] of Object.entries(snapshots)) for (const name of names) files[`${base}/snapshots/${revision}/${name}`] = "weights\n";
  if (refs !== undefined) files[`${base}/refs/main`] = refs;
  if (lock !== undefined) files["install/models.lock.json"] = lock;
  return files;
}

const smallest = [...CATALOG].sort((a, b) => a.diskGb - b.diskGb || a.minRamGb - b.minRamGb)[0];
const FILES = smallest.weightFiles as string[];
const adopt = (name: string, files: Record<string, string>, extra: Partial<Case> = {}): Case => ({
  name, argv: ["--phase", "adopt", "--model", smallest.id], env: { STRADA_ASSETS_LOCAL_ROOT: "<ROOT>/install", HF_HUB_OFFLINE: "1" }, files, look: ["install/models.lock.json"], ...extra,
});

const weightCases: Case[] = [
  weights("pass", "ok"),
  weights("pass-kept-with-summary", "ok", { argv: ["--root", "install", "--keep"], env: { ...PY, GITHUB_STEP_SUMMARY: "<ROOT>/summary.md", HF_ENDPOINT: "http://127.0.0.1:9" }, look: ["summary.md", "install/models.lock.json"] }),
  weights("pipeline-model", "ok", { argv: ["--model", pipeline.id] }),
  weights("unknown-model", "ok", { argv: ["--model", "nothing"] }),
  weights("venv-fails", "venv-fails"),
  weights("pip-fails", "pip-fails"),
  weights("hub-fails", "hub-fails"),
  weights("fetch-fails", "fetch-fails"),
  weights("no-revision", "no-revision"),
  weights("no-snapshot", "no-snapshot"),
  weights("refs-differ", "refs-differ"),
  { name: "no-python", env: { LIVE_VERIFY_PYTHON: "<ROOT>/bin/none" }, look: ["tmp"] },
  weights("root-not-empty", "ok", { argv: ["--root", "bin"] }),
  weights("root-is-a-file", "ok", { argv: ["--root", "package.json"] }),
  { name: "bad-argument", argv: ["--keep", "--what"] },
  { name: "missing-value", argv: ["--model", "--keep"] },
  { name: "unknown-phase", argv: ["--phase", "download"] },
  { name: "no-dist", nodist: [], files: { "dist/assets-local/local-model-runner.js": "", "dist/assets-local/model-catalog.js": "" } },
  adopt("adopt-from-refs", cache(smallest, { [SHA]: FILES }, SHA)),
  adopt("adopt-one-complete", cache(smallest, { [SHA]: FILES, [OTHER]: FILES.slice(1) })),
  adopt("adopt-ambiguous", cache(smallest, { [SHA]: FILES, [OTHER]: FILES })),
  adopt("adopt-incomplete", cache(smallest, { [SHA]: FILES.slice(1) }, SHA)),
  adopt("adopt-nothing", {}),
  adopt("adopt-already-pinned", cache(smallest, { [SHA]: FILES }, SHA, JSON.stringify({ version: 1, models: { [smallest.id]: { weightsRef: "other/repo", revision: OTHER, recordedAt: "x" } } }))),
  adopt("adopt-lock-unreadable", cache(smallest, { [SHA]: FILES }, SHA, "{")),
  adopt("adopt-unknown-model", {}, { argv: ["--phase", "adopt", "--model", "nothing"] }),
  adopt("adopt-without-model", {}, { argv: ["--phase", "adopt"], env: {} }),
];

/* --- pure functions ---------------------------------------------------------- */

const providersModule: any = await import(pathToFileURL(path.join(repo, "scripts/ci/live-verify-providers.mjs")).href);
const weightsModule: any = await import(pathToFileURL(path.join(repo, "scripts/ci/live-verify-weights.mjs")).href);
const outcome = (run: () => unknown) => {
  try {
    return { value: run() ?? null };
  } catch (err) {
    return { error: (err as Error).message };
  }
};

function functions() {
  const secrets = [KEY, "a b/c?d=e", "short", "sixsix", KEY, "pässwörd✓", "sixsix-and-more"];
  const texts = [
    `key ${KEY} here`, `q=${encodeURIComponent(KEY)} ${encodeURIComponent("a b/c?d=e")} a b/c?d=e`, "sixsix-and-more sixsix short", "pässwörd✓ p%C3%A4ssw%C3%B6rd%E2%9C%93",
    "Authorization: Bearer abc.def-123 basic QWxhZGRpbg== BEARER\u00a0\u00a0x~y+z/", "x-api-key: someothervalue, API-KEY='v1';x-goog-api-key = v2}", '{"authorization":"tok_123456","proxy-authorization": "Basic zz"}',
    "authorization: Bearerx y; authorization=Bearer", "GET /v1/models?key=AIzaSomething&x=1&API_KEY=1 apikey=2 ?apikey=3&token=4'5 ?Key=", "ſ x-apı-key: K  token=1", "",
  ];
  const models = (list: Array<[string, string, number | null, number | null, boolean?, boolean?]>) =>
    list.map(([id, provider, input, output, tools = true, streaming = true]) => ({ id, provider, supportsToolCalling: tools, supportsStreaming: streaming, ...(input === null ? {} : { inputPricePerMillion: input }), ...(output === null ? {} : { outputPricePerMillion: output }) }));
  const catalogs = [
    models([["opencode/dear", "opencode", 2, 3], ["opencode/b", "opencode", 0.1, 0.2], ["c", "opencode", 0.15, 0.15], ["opencode/free-no-tools", "opencode", 0, 0, false], ["d", "other", 0, 0], ["e", "opencode", 0, null], ["f", "opencode", 0, 0, true, false]]),
    models([["opencode/x", "opencode", 1e-7, 1e21]]),
    models([["g", "other", 1, 1]]),
  ];
  const presets = [undefined, { defaultModel: "preset-model", baseUrl: "https://preset.example/v1" }, { defaultModel: "", baseUrl: "" }];
  const chosen = [{}, { OPENCODE_DEFAULT_MODEL: "\u00a0 own " }, { OPENCODE_DEFAULT_MODEL: " " }].flatMap((env) =>
    catalogs.flatMap((catalog) => presets.map((preset) => ({ env, catalog, preset: preset ?? null, ...outcome(() => providersModule.chooseModel(env, catalog, preset)) }))));
  const urls = ["https://opencode.ai/zen/go/v1///", "http://127.0.0.1:4010/v1", "http://LOCALHOST/v1", "http://[::1]:1/", "http://[0:0:0:0:0:0:0:1]/", "http://127.1/x", "http://2130706433/", "http://127.0.0.2/", "http://localhost./", "ftp://localhost/", "HTTPS://Example.COM/a b", "https://", "opencode.ai/zen", "mailto:a@b", "file:///x", " https://spaced.example/ ", "https://u:p@h.example/?q=1/", ""];
  const resolved = urls.flatMap((url) => presets.map((preset) => ({ env: { OPENCODE_BASE_URL: url }, preset: preset ?? null, ...outcome(() => providersModule.resolveBaseUrl({ OPENCODE_BASE_URL: url }, preset)) })));
  const states = [["pass", "pass", "pass"], ["pass", "fail", "pass"], ["fail", "fail", "not-run"], ["pass", "pass", "not-run"], ["skipped", "pass", "pass"]];
  const runs = states.flatMap((list) => [true, false].map((configured) => ({
    configured, model: "glm-5.1", modelSource: `source ${KEY}`, baseUrl: "https://opencode.example/v1|x", ...(list[1] === "fail" ? { maxTokens: 12 } : {}),
    checks: providersModule.PROVIDER_CHECKS.map((check: any, i: number) => ({ ...check, state: list[i], ...(i === 2 ? {} : { detail: i === 0 ? `  a | b\n  c ${KEY} \r\n\nd  ` : "" }) })),
  })));
  const reports = runs.map((run) => ({ run, summary: providersModule.summarizeRun(run), exit: providersModule.exitCodeForRun(run), annotations: providersModule.annotationsFor(run), report: providersModule.formatReport(run, [KEY]), step: providersModule.formatStepSummary(run, [KEY]) }));

  const catalog = [[5, 12], [5, 8], [5, 8], [9, 1], [4.5, 30]];
  const smallestOf = [catalog, catalog.slice(0, 4), []].map((sizes) => ({ sizes, index: (() => {
    const found = weightsModule.smallestModel(sizes.map(([diskGb, minRamGb], i) => ({ id: i, diskGb, minRamGb })));
    return found ? found.id : null;
  })() }));
  const spec = { id: "m", weightsRef: "org/repo" };
  const pin = { weightsRef: "org/repo", revision: SHA, recordedAt: "t", origin: "download" };
  const locks: unknown[] = [
    null, {}, { version: "1" }, { version: 2 }, { version: [1, { a: "b" }] }, { version: 1 }, { version: 1, models: {} }, { version: 1, models: "m" }, { version: 1, models: { m: 0 } }, { version: 1, models: { m: 5 } },
    ...[{}, { revision: "main" }, { revision: SHA.toUpperCase() }, { revision: `${SHA}\n` }, { revision: 5 }, { origin: "disk" }, { origin: undefined }, { weightsRef: "other/x" }, { weightsRef: null }, { revision: OTHER, origin: "disk" }].map((over) => ({ version: 1, models: { m: { ...pin, ...over } } })),
    { version: 1, models: { m: pin } },
  ];
  const pins = locks.map((lock) => ({ lock: JSON.stringify(lock), ...outcome(() => weightsModule.evaluateDownloadPin(lock, spec)) }));
  const disk = { version: 1, models: { m: { ...pin, origin: "disk" } } };
  const good = { offline: "1", guardSelfTest: { fetch: true, dns: true }, attempts: [], outcome: "adopted", outcomeDetail: "from refs/main", readyAfter: true };
  const children: unknown[] = [null, 0, {}, good, { ...good, outcomeDetail: undefined }, { ...good, outcomeDetail: null }, { ...good, outcomeDetail: "" }, { ...good, attempts: ["dns.lookup", null, "fetch"] }, { ...good, attempts: "abc" }, { ...good, attempts: null },
    { ...good, guardSelfTest: { fetch: false, dns: 1, x: true } }, { ...good, guardSelfTest: {} }, { ...good, guardSelfTest: null }, { ...good, guardSelfTest: [true] }, { ...good, offline: 1 }, { ...good, error: "boom" }, { ...good, outcome: "ambiguous", outcomeDetail: "2 snapshots" }, { ...good, outcome: undefined }, { ...good, outcome: null }, { ...good, readyAfter: "true" }];
  const adoptions = [
    ...children.map((child) => ({ child, lock: disk as unknown })),
    ...[undefined, {}, { models: {} }, locks.at(-1), { models: { m: { ...pin, origin: "disk", revision: OTHER, weightsRef: "x" } } }].map((lock) => ({ child: good as unknown, lock })),
  ].map(({ child, lock }) => ({ child: JSON.stringify(child), lock: lock === undefined ? null : JSON.stringify(lock), ...outcome(() => weightsModule.evaluateAdoption({ spec, downloaded: SHA, lock, child })) }));
  const checkStates = [["pass", "pass", "pass", "pass", "pass", "pass"], ["pass", "pass", "fail", "not-run", "not-run", "not-run"], ["fail", "fail", "pass", "pass", "pass", "pass"], ["pass", "pass", "pass", "pass", "pass", "not-run"], ["pass", "odd", "pass", "pass", "pass", "pass"]];
  const tables = checkStates.flatMap((list) => [undefined, "triposr | x\ny"].map((model) => {
    const checks = weightsModule.WEIGHTS_CHECKS.map((check: any, i: number) => ({ ...check, state: list[i], ...(i === 3 ? {} : { detail: i === 1 ? " a | b \n\n c " : i === 2 ? "" : `${check.id} detail` }) }));
    return { checks, model: model ?? null, summary: weightsModule.summarizeChecks(checks), exit: weightsModule.exitCodeForChecks(checks), report: weightsModule.formatWeightsReport(checks, { model }), step: weightsModule.formatWeightsStepSummary(checks, { model }) };
  }));
  const args = [[], ["--model", "sd15", "--keep"], ["--phase", "adopt"], ["--phase", "download"], ["--model"], ["--model", "--keep"], ["--json", "x"], ["--root", "rel/./a/..", "--root", "/abs/b/"], ["--keep", "--keep", "extra"], ["--model", "-x"], ["--model", ""]]
    .map((argv) => ({ argv, ...outcome(() => {
      const flags = weightsModule.parseWeightsArgs(argv);
      return { ...flags, root: flags.root === null ? null : path.relative(process.cwd(), flags.root) };
    }) }));
  return {
    secrets,
    redactions: texts.map((text) => ({ text, redacted: providersModule.redactText(text, secrets), bare: providersModule.redactText(text) })),
    chosen,
    resolved,
    reports,
    notConfigured: providersModule.notConfiguredRun(),
    smallestOf,
    packages: [undefined, [], ["a"]].map((weightFiles) => ({ weightFiles: weightFiles ?? null, packages: weightsModule.fetchPackagesFor({ weightFiles }) })),
    pins,
    adoptions,
    tables,
    args,
  };
}

const result = {
  functions: functions(),
  corpus: await recordAll("bench/make-corpus.mjs", corpus),
  memory: await recordAll("memory-index.mjs", memoryCases),
  retrieval: await recordAll("bench/retrieval-quality.mjs", await retrievalCases()),
  providers: await providerCases(),
  weights: await recordAll("ci/live-verify-weights.mjs", weightCases),
};
writeFileSync(out, `${JSON.stringify(result, null, 1)}\n`);
