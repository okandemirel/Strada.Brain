// Records scenarios on `SqliteVaultStore`: each a list of operations, what each gave and what the
// database then holds.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-retrieval/W4-RET3/record-store.ts \
//     rust/fixtures/sb-retrieval/W4-RET3/store.json
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import { run, dump } from "./store-driver.ts";

const seed = Number(process.env.SB_SEED ?? 1);
const rnd = random(seed + 1000);
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const some = <T>(max: number, make: () => T): T[] => Array.from({ length: int(max + 1) }, make);
const rec = recorder("W4-RET3");

const paths = ["a.ts", "src/b.cs", "docs/Ünit c.md"];
const names = ["helper", "run", "Foo", "UI", "<module>", "$x", "é"];
const targets = ["typescript::unresolved::helper", "typescript::unresolved::./a.js#helper", "typescript::unresolved::./a.js",
  "csharp::unresolved::UnityEngine.UI", "csharp::unresolved::IFoo<T>", "typescript::src/a.ts::helper", "sym:a.ts:run",
  "unresolved", "x::unresolved::", "x::unresolved::a#b.run", "x::unresolved::$x", "x::unresolved::é", "x::unresolved::1a"];
const words = ["UpdateBuff", "HTTPServer", "player health", "parseXMLDoc", "a1B2", "  ", "İstanbul", "naïve café", "running runs",
  "foo_bar", "\"quoted\"", "😀", "line\nbreak", "ABC", "x"];
const content = () => some(5, () => pick(words)).join(" ");
const symbolIds = () => paths.flatMap((p) => names.map((n) => `sym:${p}:${n}`));
const sid = () => pick(symbolIds());
const num = () => (rnd() < 0.04 ? NaN : rnd() < 0.05 ? 1.5 : rnd() < 0.04 ? -0 : int(2000));
const file = (path: string) => ({ path, blobHash: pick(["h1", "h2", ""]), mtimeMs: num(), size: int(100),
  lang: pick(["typescript", "csharp", "markdown", "unknown"]), kind: pick(["source", "doc", "config"]), indexedAt: int(9) });
const chunk = (path: string) => ({ chunkId: `c${int(12)}`, path, startLine: int(9), endLine: num(), content: content(), tokenCount: int(50) });
const symbol = (path: string) => {
  const name = pick(names);
  return { symbolId: `sym:${path}:${name}`, path, kind: pick(["function", "class", "note"]), name,
    display: `${name}()`, startLine: int(30), endLine: int(60), doc: pick([null, "", "docs 😀"]) };
};
const edge = () => ({ fromSymbol: sid(), toSymbol: rnd() < 0.7 ? pick(targets) : sid(), kind: pick(["calls", "imports"]), atLine: int(4) });
const link = (path: string) => ({ fromNote: path, target: pick(["B", "docs/Ünit c.md", "Other"]), resolved: rnd() < 0.3 });
const frontmatter = () => {
  if (rnd() < 0.4) return null;
  const out: Record<string, string> = {};
  for (const key of some(3, () => pick(["title", "10", "2", "tags", "__proto__", "a b", "Z"]))) {
    Object.defineProperty(out, key, { value: pick(["v", "", "😀"]), enumerable: true, configurable: true, writable: true });
  }
  return out;
};
const tags = () => (rnd() < 0.4 ? null : some(3, () => pick(["t1", "t2", "Ü"])));
const reindex = () => {
  const path = pick(paths);
  const symbols = some(3, () => symbol(path));
  const own = () => (symbols.length && rnd() < 0.95 ? { ...edge(), fromSymbol: pick(symbols).symbolId } : edge());
  return ["runReindexTxn", {
    path, file: file(rnd() < 0.05 ? pick(paths) : path), chunks: some(3, () => chunk(rnd() < 0.02 ? "gone.ts" : path)),
    symbols, edges: symbols.length || rnd() < 0.05 ? some(4, own) : [], wikilinks: some(2, () => link(path)),
    frontmatter: frontmatter(), tags: tags(),
  }];
};
const op = (): unknown[] => {
  const p = pick(paths);
  return pick<() => unknown[]>([
    () => ["upsertFile", file(p)],
    () => ["getFile", pick([p, "none"])],
    () => ["listFiles"],
    () => ["listFiles", { lang: some(2, () => pick(["typescript", "csharp", "markdown"])) }],
    () => ["upsertChunk", chunk(p)],
    () => ["getChunk", `c${int(13)}`],
    () => ["chunkCount"],
    () => ["symbolCount"],
    () => ["searchFts", pick(["update", "buff", "\"update buff\"", "http OR server", "run*", "xml", "café", "((", "", "content:run", "playe*"]), pick([1, 5, 0, -1])],
    () => ["listSymbolsForPath", p],
    () => ["findSymbolsByName", pick(names)],
    () => ["findSymbolsByName", pick(names), pick([0, 1, -1])],
    () => ["findCallersOf", rnd() < 0.7 ? sid() : pick(targets)],
    () => ["listEdges"],
    () => ["listWikilinks"],
    () => ["listWikilinksTo", pick(["B", "Other", "docs/Ünit c.md"])],
    () => ["updateWikilinkTarget", p, pick(["B", "Other"]), pick(["docs/Ünit c.md", "a.ts"]), pick(["B", "Other"])],
    () => ["upsertFrontmatter", p, pick(["title", "k"]), content()],
    () => ["deleteFrontmatterByPath", p],
    () => ["listFrontmatterByPath", p],
    () => ["upsertTag", p, pick(["t1", "t3"])],
    () => ["deleteTagsByPath", p],
    () => ["listTagsByPath", p],
    () => ["findPathsByTag", pick(["t1", "t2", "Ü"])],
    () => ["reconcileEmbeddingMode", rnd() < 0.5],
    () => ["getMeta", pick(["indexer_version", "embedding_mode", "edge_link_version", "none"])],
    () => ["upsertEmbedding", `c${int(12)}`, int(100), pick([8, 1536]), pick(["m", "é"])],
    () => ["listHnswIdsForPath", p],
    () => ["deleteFile", p],
    reindex, reindex, reindex, reindex, reindex, reindex,
  ])();
};

/** A store as an earlier release left it: no link columns, no original target, no version. */
const legacy = () => [
  "CREATE TABLE vault_files (path TEXT PRIMARY KEY, blob_hash TEXT NOT NULL, mtime_ms INTEGER NOT NULL, size INTEGER NOT NULL, lang TEXT NOT NULL, kind TEXT NOT NULL, indexed_at INTEGER NOT NULL)",
  "CREATE TABLE vault_chunks (chunk_id TEXT PRIMARY KEY, path TEXT NOT NULL REFERENCES vault_files(path) ON DELETE CASCADE, start_line INTEGER NOT NULL, end_line INTEGER NOT NULL, content TEXT NOT NULL, token_count INTEGER NOT NULL)",
  "CREATE VIRTUAL TABLE vault_chunks_fts USING fts5(content, chunk_id UNINDEXED, path UNINDEXED, tokenize = 'porter unicode61')",
  "CREATE TABLE vault_symbols (symbol_id TEXT PRIMARY KEY, path TEXT NOT NULL REFERENCES vault_files(path) ON DELETE CASCADE, kind TEXT NOT NULL, name TEXT NOT NULL, display TEXT NOT NULL, start_line INTEGER NOT NULL, end_line INTEGER NOT NULL, doc TEXT)",
  "CREATE TABLE vault_edges (from_symbol TEXT NOT NULL REFERENCES vault_symbols(symbol_id) ON DELETE CASCADE, to_symbol TEXT NOT NULL, kind TEXT NOT NULL, at_line INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (from_symbol, to_symbol, kind, at_line))",
  "CREATE TABLE vault_wikilinks (from_note TEXT NOT NULL, target TEXT NOT NULL, resolved INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (from_note, target))",
  "INSERT INTO vault_files VALUES ('a.ts','h',1,1,'typescript','source',1)",
  "INSERT INTO vault_chunks VALUES ('c1','a.ts',1,2,'UpdateBuff HTTPServer',3)",
  "INSERT INTO vault_chunks VALUES ('c2','a.ts',3,4,'plain words',2)",
  "INSERT INTO vault_chunks_fts VALUES ('UpdateBuff HTTPServer','c1','a.ts')",
  "INSERT INTO vault_symbols VALUES ('sym:a.ts:helper','a.ts','function','helper','helper()',1,2,NULL)",
  "INSERT INTO vault_symbols VALUES ('sym:a.ts:run','a.ts','function','run','run()',3,4,NULL)",
  "INSERT INTO vault_edges VALUES ('sym:a.ts:run','typescript::unresolved::helper','calls',3)",
  "INSERT INTO vault_edges VALUES ('sym:a.ts:run','typescript::unresolved::./a.js','imports',1)",
  "INSERT INTO vault_edges VALUES ('sym:a.ts:helper','sym:a.ts:run','calls',2)",
  "INSERT INTO vault_wikilinks VALUES ('a.ts','B',0)",
];

const work = mkdtempSync(join(tmpdir(), "w4ret3-store-"));
let n = 0;
const scenario = (name: string, ops: unknown[]) => {
  const db = join(work, `${n++}.db`);
  rec.case(name, "store", { ops }, () => ({ results: run(db, ops as never[]), dump: dump(db) }));
};

scenario("fresh", [["open"], ["migrate"], ["listFiles"], ["chunkCount"], ["getMeta", "indexer_version"]]);
scenario("before-migrate", [["open"], ["upsertFile", file("a.ts")], ["getFile", "a.ts"], ["listFiles"], ["upsertChunk", chunk("a.ts")],
  ["chunkCount"], ["symbolCount"], ["searchFts", "x", 3], ["listEdges"], ["getMeta", "k"], ["deleteFile", "a.ts"],
  ["runReindexTxn", reindex()[1]], ["listTagsByPath", "a.ts"], ["reconcileEmbeddingMode", true]]);
scenario("after-close", [["open"], ["migrate"], ["close"], ["close"], ["upsertFile", file("a.ts")], ["getFile", "a.ts"],
  ["listFiles", { lang: ["csharp"] }], ["listFiles"], ["searchFts", "x", 3], ["symbolCount"], ["getMeta", "k"],
  ["deleteFile", "a.ts"], ["runReindexTxn", reindex()[1]], ["reconcileEmbeddingMode", false], ["migrate"]]);
scenario("legacy", [["sql", legacy()], ["open"], ["migrate"], ["listEdges"], ["searchFts", "buff", 5], ["listWikilinks"],
  ["findCallersOf", "sym:a.ts:helper"], ["migrate"], ["close"], ["open"], ["migrate"], ["listEdges"]]);
scenario("text", [["open"], ["migrate"], ...words.map((w) => ["ftsText", w]), ["ftsText", "ABCDef XMLHttpRequest getID2Value"],
  ...targets.map((t) => ["tail", t])]);
for (let i = 0; i < 40; i++) {
  const ops: unknown[] = [["open"], ["migrate"]];
  for (let j = 0; j < 45; j++) {
    ops.push(op());
    if (rnd() < 0.02) ops.push(["close"], ["open"], ["migrate"]);
  }
  ops.push(["listEdges"], ["listFiles"]);
  scenario(`random-${i}`, ops);
}

rec.write();
rmSync(work, { recursive: true, force: true });
