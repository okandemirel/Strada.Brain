// Records what sb-sqlite has to do the same: how better-sqlite3 opens, binds, reads and fails,
// `memory/unified/sqlite-pragmas.ts` and the maintenance lock of `core/database-backup.ts`.
// `$T` stands for a case's own folder and `$PID` for the recording process.
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { acquireMaintenanceExclusion, assertNoMaintenanceExclusion } from "../../../src/core/database-backup.js";
import { configureSqlitePragmas, validateAndRepairSqlite } from "../../../src/memory/unified/sqlite-pragmas.js";
import { encode, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-sqlite");
const roots: string[] = [];
const folder = () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-sq-")));
  roots.push(root);
  process.env.STRADA_HOME = join(root, "home");
  return root;
};
const clean = (text: string, root: string) =>
  text.replaceAll(root, "$T").replaceAll(`pid ${process.pid}`, "pid $PID");
const attempt = (root: string, call: () => unknown): any => {
  try {
    return { ok: encode(call()) };
  } catch (error: any) {
    return { err: { name: error.name, message: clean(String(error.message), root), code: error.code ?? null } };
  }
};
const plain = (value: any): any =>
  Buffer.isBuffer(value) ? value.toJSON()
  : Array.isArray(value) ? value.map(plain)
  : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).map(([k, v]) => [k, plain(v)]))
  : value;
const add = (name: string, op: string, input: unknown[], call: (root: string) => unknown) => {
  const root = folder();
  record.case(name, op, input, () => call(root));
};

// What a connection has before anybody configures it: the flags better-sqlite3 is built with.
const BARE = [
  "PRAGMA cache_size", "PRAGMA synchronous", "PRAGMA foreign_keys", "PRAGMA busy_timeout",
  "PRAGMA journal_mode = WAL", "PRAGMA synchronous", 'SELECT "nope" AS v', "SELECT x'61' LIKE 'a' AS v",
  "PRAGMA writable_schema = ON", "UPDATE sqlite_master SET sql = sql", "SELECT sqlite_version() AS v",
  "CREATE TABLE p (id INTEGER PRIMARY KEY)", "CREATE TABLE c (p REFERENCES p(id))", "INSERT INTO c VALUES (1)",
  "PRAGMA page_size", "PRAGMA wal_autocheckpoint", "PRAGMA mmap_size", "PRAGMA secure_delete", "PRAGMA auto_vacuum",
  "PRAGMA trusted_schema", "PRAGMA legacy_alter_table", "PRAGMA temp_store", "PRAGMA locking_mode",
  "SELECT sqrt(16) AS s, pow(2, 10) AS p, floor(1.5) AS f", "SELECT median(column1) AS m FROM (VALUES (1), (2), (9))",
  "CREATE VIRTUAL TABLE f4 USING fts4(x)", "CREATE VIRTUAL TABLE g USING geopoly()", "SELECT $a::b(c) AS v",
];
add("a bare connection", "statements", [BARE], (root) => {
  const db = new Database(join(root, "x.db"));
  const out = BARE.map((sql) => attempt(root, () => db.prepare(sql).reader ? db.prepare(sql).all() : void db.exec(sql)));
  db.close();
  return out;
});

const PRAGMAS = ["journal_mode", "synchronous", "cache_size", "temp_store", "busy_timeout", "foreign_keys"];
for (const profile of ["memory", "learning", "tasks", "preferences", "identity", "daemon", "balanced"] as const) {
  for (const target of [":memory:", "file"]) {
    add(`profile ${profile} ${target}`, "profile", [profile, target], (root) => {
      const db = new Database(target === "file" ? join(root, "x.db") : target);
      configureSqlitePragmas(db, profile);
      const out = PRAGMAS.map((name) => db.pragma(name, { simple: true }));
      db.close();
      return out;
    });
  }
}

// A value bound as JavaScript hands it over, into every column affinity.
const values: unknown[] = [null, undefined, 0, -0, 1, 5.0, -7, 1.5, 0.1, 1e15, 1e16, 1e21, 1e300, -1e-7, 2 ** 53, 2 ** 53 + 2,
  NaN, Infinity, -Infinity, 1_780_000_000_000, 1_780_000_000_000.25, "", "a", "5", "5.0", " 7 ", "1e3", "0x10", "é🎮",
  "a\ud800b", "\udc00", "a\u0000b", true, {}, [], [1], [1, 2]];
const COLUMNS = "a TEXT, b INTEGER, c REAL, d, e NUMERIC";
const SHOW = ["a", "b", "c", "d", "e"].map((c) => `typeof(${c}) || ':' || quote(${c}) || ':' || hex(${c}) AS ${c}`).join(", ");
values.forEach((value, i) => {
  add(`bind ${i}`, "bind", [value], (root) => {
    const db = new Database(":memory:");
    db.exec(`CREATE TABLE t (${COLUMNS})`);
    const out = [
      attempt(root, () => db.prepare("INSERT INTO t VALUES (?, ?, ?, ?, ?)").run(value, value, value, value, value).changes),
      attempt(root, () => db.prepare(`SELECT ${SHOW} FROM t`).all()),
      attempt(root, () => plain(db.prepare("SELECT ? AS v").get(value))),
    ];
    db.close();
    return out;
  });
});

const shapes: unknown[][] = [[], [1], [1, 2], [1, 2, 3], [[1, 2]], [[1], 2], [[[1]], 2], [{}, 1, 2], [{}, {}], [1, {}],
  [{ a: 1 }, 1, 2], [true, 1], [1, true], [1, 2, true], [[1, 2, 3]], [null, undefined]];
shapes.forEach((shape, i) => {
  add(`arguments ${i}`, "arguments", [shape], (root) => {
    const db = new Database(":memory:");
    const out = attempt(root, () => db.prepare("SELECT ? AS a, ? AS b").get(...shape));
    db.close();
    return out;
  });
});

const reads = [
  "SELECT 9007199254740993 AS v", "SELECT -9223372036854775808 AS v", "SELECT 1.5 AS v, 5.0 AS w, -0.0 AS z",
  "SELECT CAST(x'EDA080' AS TEXT) AS v", "SELECT CAST(x'F4908080C0AF61E282' AS TEXT) AS v",
  "SELECT CAST(x'610062' AS TEXT) AS v", "SELECT x'0001ff' AS v, x'' AS w", "SELECT NULL AS v",
  "SELECT 1 AS a, 2 AS b, 3 AS a", "SELECT 1 WHERE 0", "SELECT 9e999 AS v, -9e999 AS w",
];
for (const sql of reads) {
  add(`read ${sql}`, "read", [sql], (root) => {
    const db = new Database(":memory:");
    const out = attempt(root, () => plain(db.prepare(sql).all()));
    db.close();
    return out;
  });
}

// The statements that fail, and what they throw.
const SETUP = "CREATE TABLE t (a TEXT PRIMARY KEY, b INTEGER NOT NULL, c INTEGER CHECK (c > 0), u TEXT UNIQUE); INSERT INTO t VALUES ('k', 1, 1, 'u')";
const failing = [
  "INSERT INTO t VALUES ('k', 1, 1, 'v')", "INSERT INTO t VALUES ('l', NULL, 1, 'v')", "INSERT INTO t VALUES ('l', 1, 0, 'v')",
  "INSERT INTO t VALUES ('l', 1, 1, 'u')", "INSERT INTO t (rowid, a, b) VALUES (1, 'z', 1)", "SELECT * FROM nope",
  "SELEC 1", "SELECT nope FROM t", "SELECT", "SELECT 1; SELECT 2", "SELECT abs(-9223372036854775808)",
  "SELECT * FROM t LIMIT 1.5", "ALTER TABLE t ADD COLUMN a TEXT", "CREATE TABLE t (x)",
];
for (const sql of failing) {
  add(`fails ${sql}`, "fails", [SETUP, sql], (root) => {
    const db = new Database(":memory:");
    db.exec(SETUP);
    const out = attempt(root, () => db.prepare(sql).reader ? db.prepare(sql).all() : db.prepare(sql).run().changes);
    db.close();
    return out;
  });
}
add("fails busy", "busy", [], (root) => {
  const file = join(root, "x.db");
  const holder = new Database(file);
  holder.exec("CREATE TABLE t (x); BEGIN EXCLUSIVE");
  const other = new Database(file, { timeout: 0 });
  const out = attempt(root, () => other.prepare("INSERT INTO t VALUES (1)").run().changes);
  holder.exec("ROLLBACK");
  holder.close();
  other.close();
  return out;
});

// Opening: the name given, and what has to be there.
const names = ["$T/x.db", "  $T/y.db  ", "$T/no/such/x.db", "$T", "$T/plain", ":memory:", "  :memory:  ", "", "$T/a: b.db", "$T/dir/a: b", "file:$T/z.db"];
for (const name of names) {
  add(`open ${JSON.stringify(name)}`, "open", [name], (root) => {
    writeFileSync(join(root, "plain"), "not a database ".repeat(20));
    mkdirSync(join(root, "dir", "a: b"), { recursive: true });
    const given = name.replaceAll("$T", root);
    const opened = attempt(root, () => {
      const db = new Database(given);
      const shown = clean(db.name, root);
      db.close();
      return shown;
    });
    return [opened, readdirSync(root).sort()];
  });
}

// The maintenance lock as an opener reads it.
const lock = (fields: string) => `{${fields}}`;
const locks: Array<string | null> = [
  null, "", "not json", "null", "true", "7", '"x"', "[]", "{}", "[1]",
  lock('"pid":$PID,"startedAtIso":"2026-01-02T03:04:05.000Z","purpose":"restore"') + "\n",
  lock('"pid":$PID'), lock('"pid":$PID,"purpose":"","startedAtIso":""'), lock('"pid":$PID,"purpose":0,"startedAtIso":null'),
  lock('"pid":$PID,"purpose":7.5,"startedAtIso":true'), lock('"pid":$PID,"purpose":[1,null,[2]],"startedAtIso":{}'),
  lock('"pid":$PID,"purpose":false,"startedAtIso":1e21'), lock('"pid":"$PID","purpose":"restore"'), lock('"pid":null'),
  lock('"pid":999999999,"purpose":"restore","startedAtIso":"2026-01-01T00:00:00.000Z"'), lock('"pid":999999999'),
  lock('"pid":2147483646'), lock('"pid":1'), lock('"pid":0'), lock('"pid":-1'), lock('"pid":1.5'), lock('"pid":4294967297'),
  lock('"pid":1e400'), "﻿" + lock('"pid":$PID'),
];
locks.forEach((content, i) => {
  add(`lock ${i}`, "lock", [content], (root) => {
    const home = join(root, "home");
    mkdirSync(home);
    if (content !== null) writeFileSync(join(home, "maintenance.lock"), content.replaceAll("$PID", String(process.pid)));
    return [
      attempt(root, () => assertNoMaintenanceExclusion(home, "open learning.db")),
      // A claim over whatever is there.
      attempt(root, () => acquireMaintenanceExclusion(home, "restore").release()),
      readdirSync(home).sort(),
    ];
  });
});

type Step = [string, ...unknown[]];
function sessionCase(name: string, steps: Step[]) {
  add(`exclusion ${name}`, "exclusion", [steps], (root) => {
    const held: Array<{ release: () => void }> = [];
    // The time of a claim made here differs from run to run.
    const timeless = (result: any) => {
      if (result.err) result.err.message = result.err.message.replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/, "$ISO");
      return result;
    };
    return steps.map(([op, ...args]) => {
      const a = args as string[];
      const at = (relative: string) => (relative === "" ? root : join(root, relative));
      return timeless(attempt(root, () => {
        switch (op) {
          case "acquire": {
            const exclusion = acquireMaintenanceExclusion(at(a[0]!), a[1]);
            held.push(exclusion);
            return clean(exclusion.path, root);
          }
          case "release": return held[Number(a[0])]!.release();
          case "assert": return assertNoMaintenanceExclusion(at(a[0]!), a[1]!);
          case "write": return writeFileSync(at(a[0]!), a[1]!.replaceAll("$PID", String(process.pid)));
          case "remove": return rmSync(at(a[0]!), { force: true });
          case "exists": return existsSync(at(a[0]!));
          case "list": return readdirSync(at(a[0]!)).sort();
          case "read": return readFileSync(at(a[0]!), "utf8").replace(String(process.pid), "$PID")
            .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/, "$ISO");
          default: throw new Error(`unknown step ${op}`);
        }
      }));
    });
  });
}
const L = "h/maintenance.lock";
sessionCase("held, seen, released", [
  ["acquire", "h"], ["read", L], ["list", "h"], ["assert", "h", "open a.db"], ["release", "0"], ["exists", L], ["release", "0"], ["assert", "h", "open a.db"],
]);
sessionCase("one process, one holder", [
  ["acquire", "h", "restore"], ["acquire", "h", "restore"], ["acquire", "h/../h", "x"], ["release", "0"], ["acquire", "h", "backup"], ["read", L], ["release", "1"], ["list", "h"],
]);
sessionCase("a lock it did not write", [
  ["acquire", "h"], ["write", L, '{"pid":999999999,"purpose":"restore"}'], ["release", "0"], ["read", L],
  ["acquire", "h"], ["remove", L], ["acquire", "h"], ["write", L, "junk"], ["release", "1"], ["exists", L],
]);
for (const [name, content] of [["null", "null"], ["number", "7"], ["array", "[]"], ["object", "{}"], ["string pid", '{"pid":"$PID"}'], ["ours again", '{"pid":$PID}']] as const) {
  sessionCase(`release over ${name}`, [["acquire", "h"], ["write", L, content], ["release", "0"], ["exists", L]]);
}
sessionCase("release when gone", [["acquire", "h"], ["remove", L], ["release", "0"], ["exists", L]]);
sessionCase("folder is a file", [["write", "plain", "x"], ["acquire", "plain"], ["acquire", "plain/below"]]);
sessionCase("lock is a folder", [["acquire", "h"], ["release", "0"], ["remove", "h/none"]]);
sessionCase("made on demand", [["assert", "not/yet", "open a.db"], ["acquire", "not/yet"], ["list", "not/yet"], ["release", "0"]]);

// `validateAndRepairSqlite` over damaged files, which travel in the case as hex.
function seed(build: (db: Database.Database) => void, damage?: (bytes: Buffer) => void): string {
  const root = folder();
  const file = join(root, "x.db");
  const db = new Database(file);
  db.pragma("page_size = 512");
  build(db);
  db.close();
  const bytes = readFileSync(file);
  damage?.(bytes);
  return bytes.toString("hex");
}
const PAGE = 512;
const leaves = (bytes: Buffer, type: number) => {
  const out: number[] = [];
  for (let page = 1; page * PAGE < bytes.length; page++) if (bytes[page * PAGE] === type) out.push(page * PAGE);
  return out;
};
// Changes one byte of a key in a live cell of the first leaf of that page type.
const flip = (type: number, to: string) => (bytes: Buffer) => {
  for (const start of leaves(bytes, type)) {
    if (bytes.readUInt16BE(start + 3) === 0) continue;
    const cell = start + bytes.readUInt16BE(start + 8);
    const at = bytes.indexOf("row-", cell);
    if (at === -1 || at >= cell + 80) continue;
    bytes.write(to, at + 1);
    return;
  }
  throw new Error("no leaf with a key");
};
const table = (index: string) => (db: Database.Database) => {
  db.exec(`CREATE TABLE t (x TEXT); ${index}`);
  const insert = db.prepare("INSERT INTO t (x) VALUES (?)");
  db.transaction(() => {
    for (let i = 0; i < 40; i++) insert.run(`row-${String(i).padStart(2, "0")}-${"p".repeat(30)}`);
  })();
};
const zero = (type: number) => (bytes: Buffer) => {
  const [start] = leaves(bytes, type);
  bytes.fill(0, start, start! + PAGE);
};
const files: Array<[string, string]> = [
  ["healthy", seed(table("CREATE INDEX i ON t(x)"))],
  ["index differs from table", seed(table("CREATE INDEX i ON t(x)"), flip(0x0a, "x"))],
  ["index page zeroed", seed(table("CREATE INDEX i ON t(x)"), zero(0x0a))],
  ["table page zeroed", seed(table("CREATE INDEX i ON t(x)"), zero(0x0d))],
  ["duplicate under a unique index", seed((db) => {
    db.exec("CREATE TABLE t (x TEXT)");
    for (const x of ["row-1", "row-2", "row-3"]) db.prepare("INSERT INTO t VALUES (?)").run(x);
    db.exec("CREATE UNIQUE INDEX u ON t(x)");
  }, (bytes) => {
    for (const start of leaves(bytes, 0x0d)) {
      const at = bytes.indexOf("row-2", start);
      if (at !== -1) return void bytes.write("row-1", at);
    }
    throw new Error("no row to change");
  })],
  ["null under a not null", seed((db) => {
    db.exec("CREATE TABLE t (x TEXT); INSERT INTO t VALUES (NULL), (NULL), (NULL), (NULL), (NULL)");
    db.unsafeMode(true);
    db.pragma("writable_schema = ON");
    db.exec("UPDATE sqlite_master SET sql = 'CREATE TABLE t (x TEXT NOT NULL)' WHERE name = 't'");
  })],
  ["not a database", Buffer.from("plain text, not a database. ".repeat(40)).toString("hex")],
  ["empty", ""],
];
const warnings: string[] = [];
console.warn = (message: string) => void warnings.push(message);
for (const [name, hex] of files) {
  add(`repair ${name}`, "repair", [hex, name === "healthy" ? "memory" : "learning"], (root) => {
    const file = join(root, "x.db");
    writeFileSync(file, Buffer.from(hex, "hex"));
    const db = new Database(file);
    warnings.length = 0;
    const verdict = attempt(root, () => validateAndRepairSqlite(db, name === "healthy" ? "memory" : "learning"));
    const after = attempt(root, () => db.pragma("integrity_check"));
    db.close();
    return [verdict, [...warnings], after];
  });
}

// What an independent check of the port found.

// A NUL ends the name SQLite is given.
const nulNames = ["$T/x\u0000y.db", "$T/\u0000", ":memory:\u0000x", "\u0000", "  $T/z\u0000  ", "$T/no\u0000/x.db", "file:$T/w\u0000.db"];
for (const name of nulNames) {
  add(`open with nul ${JSON.stringify(name)}`, "open", [name], (root) => {
    writeFileSync(join(root, "plain"), "not a database ".repeat(20));
    mkdirSync(join(root, "dir", "a: b"), { recursive: true });
    const given = name.replaceAll("$T", root);
    const opened = attempt(root, () => {
      const db = new Database(given);
      const shown = clean(db.name, root);
      db.close();
      return shown;
    });
    return [opened, readdirSync(root).sort()];
  });
}
add("a directory with a nul", "refused_dir", ["no\u0000such"], (root) =>
  attempt(root, () => acquireMaintenanceExclusion("no\u0000such", "restore").release()));

const unshowable = [
  lock('"pid":$PID,"purpose":{"toString":1}'), lock('"pid":$PID,"purpose":{"toString":"x","valueOf":"y"}'),
  lock('"pid":$PID,"purpose":{"valueOf":1}'), lock('"pid":$PID,"purpose":[1,{"toString":null}]'),
  lock('"pid":$PID,"startedAtIso":{"toString":1}'), lock('"pid":999999999,"purpose":{"toString":1}'),
  lock('"pid":999999999,"startedAtIso":[{"toString":1}]'), lock('"pid":$PID,"purpose":{"__proto__":{"toString":1}}'),
];
const lockCase = (home: string, content: string, root: string) => {
  mkdirSync(home);
  writeFileSync(join(home, "maintenance.lock"), content.replaceAll("$PID", String(process.pid)));
  return [
    attempt(root, () => assertNoMaintenanceExclusion(home, "open learning.db")),
    attempt(root, () => acquireMaintenanceExclusion(home, "restore").release()),
    readdirSync(home).sort(),
  ];
};
unshowable.forEach((content, i) => {
  add(`lock unshowable ${i}`, "lock", [content], (root) => lockCase(join(root, "home"), content, root));
});
// Nesting too large to write into a case: in the words shown, and beside them.
for (const pid of ["$PID", "999999999"]) {
  for (const [field, depth] of [["purpose", 1], ["purpose", 1000], ["purpose", 3000], ["purpose", 100000], ["extra", 100000]] as const) {
    add(`lock deep ${field} ${depth} ${pid}`, "lock_deep", [pid, field, depth], (root) =>
      lockCase(join(root, "home"), lock(`"pid":${pid},"${field}":${"[".repeat(depth)}"w"${"]".repeat(depth)}`), root));
  }
}

// A statement kept while another connection changes the schema.
const KEPT = "CREATE TABLE t (a INTEGER, b TEXT, c REAL); INSERT INTO t VALUES (1, 'x', 0.5), (2, 'y', 1.5)";
const changes: Array<[string, string]> = [
  ["added", "ALTER TABLE t ADD COLUMN d TEXT DEFAULT 'n'"],
  ["dropped", "ALTER TABLE t DROP COLUMN b"],
  ["renamed", "ALTER TABLE t RENAME COLUMN b TO e"],
  ["reordered", "DROP TABLE t; CREATE TABLE t (c REAL, a INTEGER, b TEXT); INSERT INTO t VALUES (2.5, 3, 'z')"],
  ["emptied and reordered", "DROP TABLE t; CREATE TABLE t (b TEXT, a INTEGER)"],
  ["gone", "DROP TABLE t"],
];
for (const [name, change] of changes) {
  for (const sql of ["SELECT * FROM t WHERE a > 0", "SELECT a, b FROM t"]) {
    for (const [first, ranBefore] of [["get", false], ["all", false], ["get", true]] as const) {
      add(`changed ${name} ${sql} ${first} ${ranBefore}`, "changed", [KEPT, sql, change, first, ranBefore], (root) => {
        const file = join(root, "x.db");
        const db = new Database(file);
        db.exec(KEPT);
        const kept = db.prepare(sql);
        const out: unknown[] = ranBefore ? [attempt(root, () => kept.all())] : [];
        const other = new Database(file);
        other.exec(change);
        other.close();
        const get = () => attempt(root, () => kept.get());
        const all = () => attempt(root, () => kept.all());
        out.push(...(first === "get" ? [get(), all()] : [all(), get()]));
        out.push(attempt(root, () => db.pragma("table_info(t)")));
        db.close();
        return out;
      });
    }
  }
}

record.write();
for (const root of roots) rmSync(root, { recursive: true, force: true });
