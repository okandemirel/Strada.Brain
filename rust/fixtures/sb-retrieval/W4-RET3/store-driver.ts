// Runs a list of store operations on the original's `SqliteVaultStore`.
// From the replay test: store-driver.ts <db file> <ops.json> <out.json>
import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import Database from "better-sqlite3";
import { encode } from "../../../crates/sb-replay/node/recorder.mjs";
import { SqliteVaultStore, ftsText, unresolvedTailName } from "../../../../src/vault/sqlite-vault-store.js";

/** `$js` numbers of the operations, as the recorder wrote them. */
export function revive(value: any): any {
  if (Array.isArray(value)) return value.map(revive);
  if (value === null || typeof value !== "object") return value;
  if (typeof value.$js === "string") {
    return { NaN: NaN, Infinity: Infinity, "-Infinity": -Infinity, "-0": -0, undefined: undefined }[value.$js as string];
  }
  const out = {};
  for (const [key, item] of Object.entries(value)) {
    Object.defineProperty(out, key, { value: revive(item), enumerable: true, writable: true, configurable: true });
  }
  return out;
}

export function run(dbPath: string, ops: any[]): unknown[] {
  let store: SqliteVaultStore | null = null;
  const results = ops.map((raw) => {
    const [name, ...args] = revive(raw) as [string, ...any[]];
    try {
      if (name === "open") {
        store = new SqliteVaultStore(dbPath);
        return { ok: null };
      }
      if (name === "sql") {
        const db = new Database(dbPath);
        try {
          for (const statement of args[0] as string[]) db.prepare(statement).run();
        } finally {
          db.close();
        }
        return { ok: null };
      }
      if (name === "ftsText") return { ok: ftsText(args[0]) };
      if (name === "tail") return { ok: unresolvedTailName(args[0]) };
      const call = (store as any)[name] as (...a: any[]) => unknown;
      const value = call.apply(store, args);
      return { ok: value === undefined ? null : encode(value) };
    } catch (error: any) {
      return { err: { name: String(error?.name), message: String(error?.message) } };
    }
  });
  (store as SqliteVaultStore | null)?.close();
  return results;
}

/** The schema and every row, in the order stored. */
export function dump(dbPath: string): unknown {
  const db = new Database(dbPath);
  try {
    const schema = db.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name").all();
    const rows: Record<string, unknown> = {};
    for (const table of ["vault_files", "vault_chunks", "vault_chunks_fts", "vault_embeddings", "vault_meta",
      "vault_symbols", "vault_edges", "vault_wikilinks", "vault_frontmatter", "vault_tags"]) {
      if (schema.some((s: any) => s.name === table)) {
        rows[table] = db.prepare(`SELECT * FROM ${table} ORDER BY rowid`).all();
      }
    }
    return { schema, rows, userVersion: db.pragma("user_version", { simple: true }) };
  } finally {
    db.close();
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [dbPath, opsFile, out] = process.argv.slice(2) as [string, string, string];
  const results = run(dbPath, JSON.parse(readFileSync(opsFile, "utf8")));
  writeFileSync(out, JSON.stringify(encode({ results, dump: dump(dbPath) })));
}
