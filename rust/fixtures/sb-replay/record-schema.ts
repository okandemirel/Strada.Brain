// What `node/schema.mjs` says of databases made from these scripts; `sb-replay/tests/schema.rs`
// makes the same databases and has `sb_replay::schema::dump` say the same.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-replay/record-schema.ts \
//     rust/fixtures/sb-replay/schema.json
import { join } from "node:path";
import Database from "better-sqlite3";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { dump } from "../../crates/sb-replay/node/schema.mjs";

const scripts: Record<string, string> = {
  "an empty database": "",
  "a table named __proto__": `CREATE TABLE "__proto__" (a); INSERT INTO "__proto__" VALUES (1);`,
  "a column named __proto__": `CREATE TABLE t ("__proto__" TEXT); INSERT INTO t VALUES ('x');`,
  "tables named as an object's own parts": `CREATE TABLE constructor (a); CREATE TABLE toString (a); CREATE TABLE "2" (a); CREATE TABLE "1" (a);`,
  "names that need quoting": `CREATE TABLE "a""b c" ("d""e" INTEGER, "ğ 😀" TEXT); INSERT INTO "a""b c" VALUES (1, 'ü');`,
  "every type of value": `CREATE TABLE t (a, b, c, d, e);
    INSERT INTO t VALUES (NULL, 9223372036854775807, -0.0, 'a' || char(0) || 'b', x'00ff');
    INSERT INTO t VALUES (NULL, -9223372036854775808, 1.5000000000000002, 'a' || char(0) || 'a', x'');
    INSERT INTO t VALUES (1, 1e999, -1e999, '1', 1.0);`,
  "a full-text table, its shadows and what hangs on a table": `PRAGMA user_version = 3;
    CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT DEFAULT 'x');
    CREATE TABLE links (a TEXT, b TEXT, PRIMARY KEY (a, b)) WITHOUT ROWID;
    CREATE VIRTUAL TABLE notes_fts USING fts5(body);
    CREATE INDEX notes_body ON notes (body);
    CREATE VIEW short AS SELECT id FROM notes WHERE length(body) < 4;
    CREATE TRIGGER indexed AFTER INSERT ON notes BEGIN
      INSERT INTO notes_fts (rowid, body) VALUES (new.id, new.body);
    END;
    INSERT INTO notes (body) VALUES ('first note'), (NULL);
    INSERT INTO links VALUES ('x', 'y');`,
  "a generated column": `CREATE TABLE t (a INTEGER, b INTEGER GENERATED ALWAYS AS (a * 2) STORED); INSERT INTO t (a) VALUES (2);`,
  "settings of the file": `PRAGMA page_size = 8192; PRAGMA auto_vacuum = FULL; PRAGMA application_id = 5; PRAGMA encoding = 'UTF-16le';
    CREATE TABLE t (a, b); INSERT INTO t VALUES ('é', 12);`,
};

const record = recorder("sb-replay-schema");
let n = 0;
for (const [name, sql] of Object.entries(scripts)) {
  const db = new Database(join(process.env.HOME!, `${n++}.db`));
  db.exec(sql);
  record.case(name, "dump", { sql }, () => dump(db));
  db.close();
}
record.write();
