// A throwaway installation and the steps a scenario takes in it, against the original: what the
// recorder and the interop driver share. `sb-backup/tests/common` is the port's copy of this.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync,
  realpathSync, rmSync, symlinkSync, truncateSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createRequire } from "node:module";
import Database from "better-sqlite3";
import { listRuntimeDatabases, runBackupCli } from "../../../src/core/database-backup.js";

export type Step = [string, ...any[]];

const repository = fileURLToPath(new URL("../../../", import.meta.url));
const script = join(repository, "scripts/restore.mjs");
const tsx = pathToFileURL(createRequire(import.meta.url).resolve("tsx")).href;
// Node says the loader hook of `--import tsx` is deprecated, later than at load: not a line of the
// original's, which `backup` would catch.
process.removeAllListeners("warning");

export function world() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-bk-")));
  mkdirSync(join(root, "tmp"));
  const held = new Map<string, Database.Database>();
  const at = (rel: string) => resolve(root, rel);
  // `/` separates on Windows too, and a `\\` put into a JSON text would not read back.
  const real = (text: string) => text.replaceAll("$T", process.platform === "win32" ? root.replaceAll("\\", "/") : root).replaceAll("$PID", String(process.pid));
  // Windows writes `\\`, doubled inside JSON: one spelling is kept, as `tests/common/mod.rs` reads.
  const slashes = (text: string) =>
    process.platform === "win32"
      ? text.replaceAll("\\\\", "/").replaceAll("\\", "/").replaceAll("/x00", "\\x00")
      : text;
  const clean = (text: string) =>
    slashes(text)
      .replaceAll(slashes(root), "$T")
      .replaceAll(`pid ${process.pid}`, "pid $PID")
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "$ISO")
      .replace(/(\.pre-restore-|\.restore-)[0-9a-z]+-[0-9a-f]{8}/g, "$1$$STAMP")
      .replace(/\S*strada-restore-[A-Za-z0-9]{6}/g, "$$WORK")
      .replace(/strada-case-probe-[0-9a-f]{12}/g, "strada-case-probe-$$HEX")
      .replace(/its \.sha256 says [0-9a-f]{64}/g, "its .sha256 says $$DIGEST")
      .replace(/restore: using \S+/g, "restore: using $$SOURCE")
      // These files hold the scenario's own paths and times.
      .replace(/(\.json|\.tar\.gz) hashes [0-9a-f]{64}/g, "$1 hashes $$DIGEST");
  const make = (rel: string) => mkdirSync(dirname(at(rel)), { recursive: true });
  const rows = (db: Database.Database) =>
    (db.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY name").all() as any[]).map((o) =>
      o.type === "table"
        ? [o.name, o.sql, db.prepare(`SELECT * FROM "${o.name}" ORDER BY rowid`).raw().all()]
        : [o.name, o.sql],
    );
  /** What a path holds. A database is read from a copy, so that reading makes no sidecar. */
  const content = (file: string): unknown => {
    const bytes = readFileSync(file);
    if (bytes.subarray(0, 15).toString() === "SQLite format 3") {
      const copy = join(root, "tmp", "peek.db");
      for (const suffix of ["", "-wal", "-shm"]) rmSync(copy + suffix, { force: true });
      for (const suffix of ["", "-wal"]) {
        if (existsSync(file + suffix)) writeFileSync(copy + suffix, readFileSync(file + suffix));
      }
      try {
        const db = new Database(copy);
        try {
          return { db: JSON.parse(clean(JSON.stringify(rows(db)))) };
        } finally {
          db.close();
        }
      } catch (error) {
        return { broken: (error as Error).message };
      }
    }
    if (/\.sha256$/.test(file)) return { sidecar: true };
    return bytes.length > 4000 && !file.endsWith(".json")
      ? { sha256: createHash("sha256").update(bytes).digest("hex") }
      : { text: clean(bytes.toString()) };
  };
  const tree = (rel: string): unknown[] => {
    const out: unknown[] = [];
    const walk = (dir: string) => {
      for (const name of readdirSync(dir).sort()) {
        const full = join(dir, name);
        // A live database's sidecars come and go with its readers.
        if (/-shm$/.test(name)) continue;
        const stat = lstatSync(full);
        const shown = clean(full.slice(root.length + 1));
        if (stat.isSymbolicLink()) out.push([shown, "link", clean(readlinkSync(full))]);
        else if (stat.isDirectory()) {
          out.push([shown, "dir", (stat.mode & 0o777).toString(8)]);
          walk(full);
        } else out.push([shown, (stat.mode & 0o777).toString(8), content(full)]);
      }
    };
    if (existsSync(at(rel))) walk(at(rel));
    return out;
  };
  const listed = (backupDir: string): string[] => {
    const manifest = JSON.parse(readFileSync(join(backupDir, "databases.manifest.json"), "utf8"));
    return [...manifest.databases, ...(manifest.blobs ?? [])].map((e: any) => e.backup);
  };
  const sidecar = (file: string) => {
    if (!existsSync(file)) return;
    const digest = createHash("sha256").update(readFileSync(file)).digest("hex");
    writeFileSync(`${file}.sha256`, `${digest}  ${file}\n`);
  };

  const steps: Record<string, (...args: any[]) => unknown> = {
    umask: (mask: number) => void process.umask(mask),
    dir: (rel: string) => void mkdirSync(at(rel), { recursive: true }),
    file: (rel: string, text: string) => {
      make(rel);
      writeFileSync(at(rel), real(text));
    },
    big: (rel: string, size: number) => {
      make(rel);
      writeFileSync(at(rel), "");
      truncateSync(at(rel), size);
    },
    db: (rel: string, statements: string[], mode = "wal") => {
      make(rel);
      const db = new Database(at(rel));
      db.pragma(`journal_mode = ${mode}`);
      for (const sql of statements) db.exec(real(sql));
      db.close();
    },
    link: (rel: string, to: string) => {
      make(rel);
      symlinkSync(at(to), at(rel));
    },
    rm: (rel: string) => rmSync(at(rel), { recursive: true, force: true }),
    truncate: (rel: string, size: number) => truncateSync(at(rel), size),
    chmod: (rel: string, mode: number) => chmodSync(at(rel), mode),
    /** Sets, or with no value removes, one place of a backup's manifest. */
    edit: (rel: string, path: (string | number)[], ...value: unknown[]) => {
      const file = join(at(rel), "databases.manifest.json");
      const manifest = JSON.parse(readFileSync(file, "utf8"));
      let node = manifest;
      for (const key of path.slice(0, -1)) node = node[key];
      const last = path[path.length - 1]!;
      if (value.length === 0) delete node[last];
      else {
        const given = JSON.parse(real(JSON.stringify(value[0])));
        Object.defineProperty(node, last, { value: given, enumerable: true, writable: true, configurable: true });
      }
      writeFileSync(file, JSON.stringify(manifest));
    },
    /** The `.sha256` files `backup.sh` leaves. */
    sidecars: (rel: string) => {
      for (const member of listed(at(rel))) sidecar(join(at(rel), member));
      sidecar(join(at(rel), "databases.manifest.json"));
    },
    sidecar: (rel: string) => sidecar(at(rel)),
    tar: (rel: string, archive: string) => {
      make(archive);
      const run = spawnSync("tar", ["-czf", at(archive), "-C", dirname(at(rel)), rel.split("/").pop()!]);
      if (run.status !== 0) throw new Error("tar failed");
    },
    hold: (rel: string) => {
      const db = new Database(at(rel));
      db.prepare("SELECT COUNT(*) FROM sqlite_master").get();
      held.set(rel, db);
    },
    release: (rel: string) => {
      held.get(rel)?.close();
      held.delete(rel);
    },
    list: (rel: string, known: string[], directories: string[]) =>
      listRuntimeDatabases(at(rel), known, directories).map(clean),
    backup: async (argv: string[]) => {
      const written = { out: "", err: "" };
      const originals = [process.stdout.write, process.stderr.write] as const;
      process.stdout.write = ((t: string) => ((written.out += t), true)) as never;
      process.stderr.write = ((t: string) => ((written.err += t), true)) as never;
      let code: number;
      try {
        code = await runBackupCli(argv.map(real));
      } finally {
        [process.stdout.write, process.stderr.write] = originals;
      }
      return { code, out: clean(written.out), err: clean(written.err) };
    },
    restore: (argv: string[]) => {
      const run = spawnSync(process.execPath, ["--import", tsx, script, ...argv.map(real)], {
        cwd: root,
        encoding: "utf8",
        env: { ...process.env, TSX_DISABLE_CACHE: "1", NODE_NO_WARNINGS: "1", TMPDIR: join(root, "tmp"), STRADA_HOME: join(root, "home") },
      });
      return { code: run.status, out: clean(run.stdout), err: clean(run.stderr) };
    },
    tree,
  };
  return {
    root,
    async step([name, ...args]: Step, later: readonly unknown[][] = []) {
      // Windows settles at the making of a link whether it is one to a folder, so a folder that a
      // later step writes into is made before the link to it, as `tests/scenario_replay.rs` does.
      if (process.platform === "win32" && name === "link" && later.some((next) => typeof next[1] === "string" && next[1].startsWith(`${args[1]}/`))) {
        mkdirSync(at(args[1] as string), { recursive: true });
      }
      return await steps[name]!(...args);
    },
    end() {
      for (const db of held.values()) db.close();
      process.umask(0o022);
      rmSync(root, { recursive: true, force: true });
    },
  };
}
