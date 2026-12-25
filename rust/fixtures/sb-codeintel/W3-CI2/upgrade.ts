// Records what `initialize` makes of older knowledge databases: the SQL builds the old database,
// the outcome is its tables afterwards, or what was thrown.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { FrameworkKnowledgeStore } from "../../../../src/intelligence/framework/framework-knowledge-store.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-codeintel/W3-CI2/upgrade");

const snapshots = (key: string) => `CREATE TABLE framework_snapshots (package_id TEXT NOT NULL, package_name TEXT NOT NULL, version TEXT, git_hash TEXT, snapshot_json TEXT NOT NULL, extracted_at INTEGER NOT NULL, source_path TEXT NOT NULL, source_origin TEXT NOT NULL, source_language TEXT NOT NULL, file_count INTEGER NOT NULL, schema_version INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (${key}));`;
const OLD_KEY = snapshots("package_id, extracted_at");
const NEW_KEY = snapshots("package_id, source_path, extracted_at");
const OLD_META = "CREATE TABLE framework_metadata (package_id TEXT PRIMARY KEY, last_sync_at INTEGER, last_version TEXT, last_git_hash TEXT, sync_count INTEGER DEFAULT 0);";
const META = "CREATE TABLE framework_metadata (package_id TEXT PRIMARY KEY, last_sync_at INTEGER, last_version TEXT, last_git_hash TEXT, last_content_hash TEXT, sync_count INTEGER DEFAULT 0);";
const SOURCE_META = "CREATE TABLE framework_source_metadata (package_id TEXT NOT NULL, source_path TEXT NOT NULL, source_origin TEXT NOT NULL DEFAULT 'local', last_sync_at INTEGER, last_version TEXT, last_git_hash TEXT, last_content_hash TEXT, sync_count INTEGER DEFAULT 0, PRIMARY KEY (package_id, source_path));";
const snap = (pkg: string, at: number, path: string, origin: string) => `INSERT INTO framework_snapshots VALUES ('${pkg}', 'Strada.${pkg}', '1.0', NULL, '{"packageName":"Strada.${pkg}"}', ${at}, '${path}', '${origin}', 'csharp', 2, 1);`;
const meta = (pkg: string, at: number | null, count: number | null) => `INSERT INTO framework_metadata (package_id, last_sync_at, last_version, last_git_hash, sync_count) VALUES ('${pkg}', ${at ?? "NULL"}, '1.0', 'abc', ${count ?? "NULL"});`;

const rows = [snap("core", 100, "/a", "local"), snap("core", 200, "/b", "git-clone"), snap("modules", 300, "/m", "local"), snap("mcp", 400, "/c", "cached"), meta("core", 200, 3), meta("modules", null, null), meta("mcp", 400, 1)].join("\n");
const cases: Record<string, string> = {
  empty: "",
  "old key and old metadata": `${OLD_KEY}\n${OLD_META}\n${rows}`,
  "old key only": `${OLD_KEY}\n${META}\n${rows}`,
  "old metadata only": `${NEW_KEY}\n${OLD_META}\n${rows}`,
  "tie on the latest time": `${NEW_KEY}\n${META}\n${snap("core", 100, "/a", "local")}\n${snap("core", 100, "/b", "local")}\n${meta("core", 100, 2)}`,
  "source metadata already there": `${NEW_KEY}\n${META}\n${SOURCE_META}\nINSERT INTO framework_source_metadata (package_id, source_path, source_origin) VALUES ('core', '/kept', 'cached');\n${rows}`,
  "snapshots without metadata": `${NEW_KEY}\n${rows.split("\n").slice(0, 4).join("\n")}`,
  "metadata without snapshots": `${META}\n${meta("core", 100, 2)}`,
  "a table of another shape": "CREATE TABLE framework_snapshots (x TEXT);",
  "a view in the way": "CREATE VIEW framework_snapshots AS SELECT 1 AS package_id;",
};

const TABLES = ["framework_snapshots", "framework_metadata", "framework_source_metadata", "framework_live_source", "framework_project_source"];

for (const [name, sql] of Object.entries(cases)) {
  record.case(name, "upgrade", { sql }, () => {
    const root = mkdtempSync(join(tmpdir(), "u-"));
    const path = join(root, "k.db");
    const old = new Database(path);
    old.exec(sql);
    old.close();
    let thrown: string | null = null;
    const store = new FrameworkKnowledgeStore(path);
    try {
      store.initialize();
      store.initialize();
    } catch (e) {
      thrown = (e as Error).message;
    }
    store.close();
    const db = new Database(path);
    const schema = db.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY name").all();
    const has = new Set((schema as { type: string; name: string }[]).filter((s) => s.type === "table").map((s) => s.name));
    const tables = TABLES.filter((t) => has.has(t)).map((t) => [t, (db.prepare(`SELECT * FROM ${t} ORDER BY rowid`).all() as Record<string, unknown>[]).map((r) => Object.fromEntries(Object.entries(r).map(([k, v]) => [k, typeof v === "number" && v > 1.5e12 ? "$NOW" : v])))]);
    db.close();
    rmSync(root, { recursive: true, force: true });
    return { thrown, schema, tables };
  });
}
record.write();
