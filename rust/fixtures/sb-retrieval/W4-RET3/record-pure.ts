// Records the pure functions of `src/vault`.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-retrieval/W4-RET3/record-pure.ts \
//     rust/fixtures/sb-retrieval/W4-RET3/pure.json
import "./pin-home.ts";
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import { xxhash64Hex, chunkIdFor } from "../../../../src/vault/hash.js";
import { chunkFile } from "../../../../src/vault/chunker.js";
import { compilePathGlob } from "../../../../src/vault/glob-match.js";
import { escapeFtsQuery, compoundVariants } from "../../../../src/vault/fts-query.js";
import { runPpr } from "../../../../src/vault/ppr.js";
import { rrfFuse, candidateFetchK, packByBudget } from "../../../../src/vault/query-pipeline.js";
import { buildCanvas } from "../../../../src/vault/canvas-generator.js";
import { parsePositiveIntEnv } from "../../../../src/vault/env-helpers.js";
import * as policy from "../../../../src/vault/path-policy.js";
import { isUnderUnreadable } from "../../../../src/vault/discovery.js";

const seed = Number(process.env.SB_SEED ?? 1);
const rnd = random(seed);
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const some = <T>(max: number, make: () => T): T[] => Array.from({ length: int(max + 1) }, make);
const rec = recorder("W4-RET3");

const atoms = ["a", "B", "x1", "_", "-", ".", "/", "\\", "*", "**", "**/", "?", "{", "}", "[", "]", ",", "(", ")", '"', "'", " ", "\t", "\n",
  "é", "İ", "Σ", "ß", "😀", "\ud800", "\udc00", "\u00a0", "\u2028", "\ufeff", "Player", "HealthSystem", "get_value", "XMLParser",
  "AND", "OR", "NOT", "NEAR", ":", "^", "+", "src", ".ts", ".cs", ".md", "~", "$", "|", "0", "42"];
const text = (max = 8) => some(max, () => pick(atoms)).join("");

// hash ------------------------------------------------------------------------
for (const n of [0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 31, 32, 33, 39, 40, 63, 64, 65, 96, 127, 1000]) {
  const s = Array.from({ length: n }, () => String.fromCharCode(33 + int(90))).join("");
  rec.case(`xxh-len-${n}`, "xxhash", { s }, () => xxhash64Hex(s));
}
for (let i = 0; i < 40; i++) {
  const s = text(30);
  rec.case(`xxh-${i}`, "xxhash", { s }, () => xxhash64Hex(s));
  const path = text(4);
  const offset = pick([0, 1, 17, 4096, 1e21, -1, 1.5]);
  const body = text(12);
  rec.case(`chunk-id-${i}`, "chunkId", { path, offset, body }, () => chunkIdFor(path, offset, body));
}

// glob ------------------------------------------------------------------------
const segs = ["src", "a", "b.ts", "c.cs", "Ünit", "x y", ".hidden", "node", "😀", "A"];
const path = () => Array.from({ length: 1 + int(4) }, () => pick(segs)).join("/");
const globAtoms = ["src", "a", "b", ".ts", ".cs", "/", "/", "*", "*", "**", "?", "{", "}", ",", "[", "]", "\\", "A", "Ün", "😀", "."];
for (let i = 0; i < 250; i++) {
  const glob = some(7, () => pick(globAtoms)).join("");
  const paths = [path(), path(), path()];
  rec.case(`glob-${i}`, "glob", { glob, paths }, () => {
    const m = compilePathGlob(glob);
    return paths.map(m);
  });
}
for (const n of [255, 256, 257]) {
  rec.case(`glob-long-${n}`, "glob", { glob: "a".repeat(n), paths: ["a"] }, () => ["a"].map(compilePathGlob("a".repeat(n))));
}

// fts -------------------------------------------------------------------------
for (let i = 0; i < 200; i++) {
  const q = text(9);
  rec.case(`fts-${i}`, "fts", { q }, () => escapeFtsQuery(q));
  const tokens = some(5, () => text(3));
  rec.case(`variants-${i}`, "variants", { tokens }, () => compoundVariants(tokens));
}

// ppr, rrf, packing -----------------------------------------------------------
const ids = ["a", "b", "c", "d", "e", "f", "__proto__", "Z", "é"];
for (let i = 0; i < 80; i++) {
  const edges = some(12, () => ({ fromSymbol: pick(ids), toSymbol: pick(ids), kind: "calls", atLine: 1 }));
  const seeds = some(3, () => pick(ids));
  const opts: Record<string, number> = {};
  if (rnd() < 0.3) opts.damping = rnd();
  if (rnd() < 0.3) opts.iterations = int(30);
  if (rnd() < 0.3) opts.epsilon = rnd() * 0.01;
  rec.case(`ppr-${i}`, "ppr", { edges, seeds, opts }, () => [...runPpr(edges as never, seeds, opts)]);
}
for (let i = 0; i < 80; i++) {
  const list = () => some(8, () => ({ chunkId: pick(ids), score: pick([0, 1, 0.5, rnd(), -rnd()]) }));
  const fts = list();
  const hnsw = list();
  const k = pick([60, 0, 1, 10, -1]);
  rec.case(`rrf-${i}`, "rrf", { fts, hnsw, k }, () => rrfFuse(fts, hnsw, k));
  const topK = pick([0, 1, 5, 20, 100, -3, 2.5]);
  const q = { langFilter: rnd() < 0.5 ? some(2, () => "csharp") : undefined, pathGlob: rnd() < 0.5 ? pick(["", "src/**"]) : undefined };
  rec.case(`fetchk-${i}`, "fetchK", { topK, langs: q.langFilter?.length ?? 0, glob: Boolean(q.pathGlob) }, () => candidateFetchK(topK, q));
  const items = some(8, () => ({ tokenCount: pick([0, 1, 5, 50, 300, int(40)]) }));
  const budget = pick([0, 1, 10, 60, 1000, -1]);
  rec.case(`pack-${i}`, "pack", { items, budget }, () => packByBudget(items, budget));
}

// chunker ---------------------------------------------------------------------
const line = () =>
  pick(["", "   ", "# Title", "## Sub 😀", "### deep", "#nospace", "plain words here", "```", "```cs", "class Foo {", "  void Run() {",
    "  }", "}", "export function go() {", "export default class X {", "const a = 1;", "interface I {", "namespace N.M {", "public struct S",
    "enum E {", "func x() {", "def y():", "type T = {", "async function z() {", "x".repeat(100 + int(3000)), "😀".repeat(int(900)), "  indented", "\u2028", "tab\there", "\r"]);
for (let i = 0; i < 160; i++) {
  const eol = rnd() < 0.2 ? "\r\n" : "\n";
  const content = some(i % 8 === 0 ? 200 : 30, line).join(eol);
  const lang = pick(["markdown", "typescript", "csharp", "json", "hlsl", "unknown"]);
  const p = pick(["a.ts", "docs/é.md", "S.cs"]);
  rec.case(`chunker-${i}`, "chunker", { path: p, content, lang }, () => chunkFile({ path: p, content, lang }));
}

// canvas ----------------------------------------------------------------------
const files = ["a.cs", "src/b.ts", "docs/c.md", "d/e/f.json", "g.hlsl", "h", "constructor"];
const langs = ["csharp", "typescript", "markdown", "json", "hlsl", "unknown", "constructor", "odd"];
const symKinds = ["class", "method", "field", "namespace", "function", "interface", "note", "odd"];
const edgeKinds = ["calls", "references", "inherits", "implements", "imports", "embeds", "toString", "odd"];
for (let i = 0; i < 90; i++) {
  const many = i % 30 === 29;
  const count = many ? 501 + int(40) : int(14);
  const symbols = Array.from({ length: count }, (_, j) => ({
    symbolId: rnd() < 0.05 ? "dup" : `s${j}`, path: pick(files), kind: pick(symKinds), name: pick(["A", "b", "Σ", ""]),
    display: pick(["A", "A.b()", "long display name ".repeat(3), "😀😀"]), startLine: int(50), endLine: int(90),
  }));
  const end = () => (rnd() < 0.8 && count ? `s${int(count)}` : pick(["dup", "external::x", "unresolved::y", "nope"]));
  const edges = some(many ? 60 : 16, () => ({ fromSymbol: end(), toSymbol: end(), kind: pick(edgeKinds), atLine: int(9) }));
  const fileList = rnd() < 0.2 && !many ? [] : files.filter(() => rnd() < 0.7).map((p) => ({
    path: p, blobHash: "h", mtimeMs: 1, size: int(5000), lang: pick(langs), kind: "source", indexedAt: 2,
  }));
  const wikilinks = some(8, () => ({ fromNote: pick([...files, "s0"]), target: pick([...files, "s1", "gone"]), resolved: rnd() < 0.7 }));
  rec.case(`canvas-${i}`, "canvas", { symbols, edges, files: fileList, wikilinks }, () =>
    JSON.stringify(buildCanvas({ symbols: symbols as never, edges: edges as never, files: fileList as never, wikilinks })));
}

// env -------------------------------------------------------------------------
["", "1", "0", "-3", "42abc", "abc", " 7", "+9", "1e3", "3.9", "99999999999999999999999", "0x10", "\u00a05"].forEach((raw, i) => {
  rec.case(`env-${i}`, "env", { raw, fallback: 17 }, () => {
    process.env.SB_W4_RET3_N = raw;
    try {
      return parsePositiveIntEnv("SB_W4_RET3_N", 17);
    } finally {
      delete process.env.SB_W4_RET3_N;
    }
  });
});
rec.case("env-unset", "env", { raw: null, fallback: 5 }, () => parsePositiveIntEnv("SB_W4_RET3_UNSET", 5));

// path policy -----------------------------------------------------------------
const parts = ["src", "..", ".", "", "a.cs", "b.TS", "c.md", "d.json", "package.json", "package-lock.json", "secrets.json",
  "appsettings.Development.json", "credentials.JSON", "my-token.json", ".env", ".env.local", "id_rsa", "x.pem", "k.key", "node_modules",
  "Library", "library", ".git", ".strada", ".obsidian", "Temp", "obj", "bin", "Logs", "Assets", "İ.cs", "e.shader", "f.hlsl", "g.png",
  "noext", ".hidden.ts", "h.d.ts", "~", "C:", "with space.tsx", "i.js", "j.asmdef", "k.cginc", "a\0b"];
const rel = () => Array.from({ length: 1 + int(3) }, () => pick(parts)).join(pick(["/", "/", "\\"]));
for (let i = 0; i < 300; i++) {
  const p = (rnd() < 0.1 ? "/" : rnd() < 0.05 ? "./" : "") + rel();
  rec.case(`rel-${i}`, "relPath", { p }, () => ({
    normal: policy.normalizeVaultRelPath(p),
    ignored: policy.isIgnoredVaultPath(p),
    lang: policy.langForVaultPath(p) ?? null,
    secret: policy.isSecretLikeVaultPath(p),
    json: policy.isSecretLikeJson(p),
    potential: policy.isPotentiallyIndexableVaultPath(p),
    small: policy.isIndexableVaultPath(p, 10),
    big: policy.isIndexableVaultPath(p, 2 * 1024 * 1024 + 1),
  }));
  const bytes = pick([0, 10, 2 * 1024 * 1024, 2 * 1024 * 1024 + 1]);
  rec.case(`write-rel-${i}`, "writeRel", { p, bytes }, () => policy.validateSafeVaultWriteRelPath(p, bytes));
}
const roots = ["/w", "/w/proj", "/w/proj/sub", "/w/projx", "/w/proj/../other", "w/rel", "", "/"];
for (let i = 0; i < 40; i++) {
  const vault = pick(roots);
  const project = pick(roots);
  if (vault.startsWith("/") && project.startsWith("/")) {
    rec.case(`inside-${i}`, "inside", { vault, project }, () => policy.isVaultInsideProject({ rootPath: vault }, project));
  }
}
const places = ["/w/proj", "/w/proj/", "/home/someone", "/home/someone/x", "/Users/other/y", "/private/var/r", "/var/r", "C:\\Users\\n", "/tmp/t"];
for (let i = 0; i < 150; i++) {
  const root = pick(["/w/proj", "/w/proj/", "/var/r", "/home/someone", "", "/"]);
  const real = rnd() < 0.4 ? pick(["/private/var/r", "/w/proj", "/w/real"]) : undefined;
  const msg = some(5, () => pick([...places, "ENOENT: ", " open '", "'", ": ", "/a.ts", " and ", "/etc/x", "(", ")", "\n", "/home/", "file:///w/proj/a"])).join("");
  rec.case(`redact-${i}`, "redact", { msg, root, real: real ?? null }, () => policy.redactPathsInMessage(msg, root, real));
}
for (let i = 0; i < 40; i++) {
  const unreadable = some(3, () => pick(["", "src", "src/a", "b", "src/", "é"]));
  const p = pick(["src", "src/a/x.ts", "srcx/a", "b/c", "é/d", "a"]);
  rec.case(`unreadable-${i}`, "unreadable", { p, unreadable }, () => isUnderUnreadable(p, unreadable));
}

rec.write();
