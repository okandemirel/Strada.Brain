// Records the three programs of backup and restore as processes of the original:
// `src/core/database-backup.ts`, `scripts/restore.mjs` and `src/core/backup-roots.ts`, each with
// its exit code, what it writes to either stream and the files it leaves. The replay is
// rust/crates/sb-app/tests/w12_back1_commands.rs, which runs the native program over the same
// worlds.
import Database from "better-sqlite3";
import { spawnSync } from "node:child_process";
import {
  existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync,
  symlinkSync, writeFileSync,
} from "node:fs";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const repository = fileURLToPath(new URL("../../../../", import.meta.url));
const sandbox = pathToFileURL(join(repository, "rust/crates/sb-replay/node/sandbox.mjs")).href;
const record = recorder("sb-app/W12-BACK1");
const PROGRAMS = {
  backup: "src/core/database-backup.ts",
  restore: "scripts/restore.mjs",
  roots: "src/core/backup-roots.ts",
} as const;

type Step =
  | ["dir", string]
  | ["file", string, string]
  | ["link", string, string]
  | ["db", string, string[]]
  | ["sidecars", string]
  | ["run", keyof typeof PROGRAMS, string[]]
  // What `backup.sh` leaves: the backup folder as `<archive>`, and its sidecar.
  | ["tar", string, string];
interface Line { program: keyof typeof PROGRAMS; argv: string[]; env?: Record<string, string>; cwd?: string }

const CLEAN: [RegExp, string][] = [
  [/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "$$ISO"],
  [/(\.pre-restore-|\.restore-)[0-9a-z]+-[0-9a-f]{8}/g, "$1$$STAMP"],
  [/\S*strada-restore-[A-Za-z0-9]{6}/g, "$$WORK"],
  [/restore: using \S+/g, "restore: using $$SOURCE"],
  [/hashes [0-9a-f]{64}, its \.sha256 says [0-9a-f]{64}/g, "hashes $$DIGEST, its .sha256 says $$DIGEST"],
];

function world(steps: Step[], lines: Line[]) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "w12-")));
  const real = (s: string) => s.replaceAll("$T", root);
  const clean = (s: string) => CLEAN.reduce((t, [p, w]) => t.replace(p, w), s.replaceAll(root, "$T"));
  for (const dir of ["cwd", "user", "tmp"]) mkdirSync(join(root, dir));
  const child = (line: Line) =>
    spawnSync(
      process.execPath,
      ["--import", pathToFileURL(join(repository, "node_modules/tsx/dist/loader.mjs")).href, "--import", sandbox,
        join(repository, PROGRAMS[line.program]), ...line.argv.map(real)],
      {
        cwd: real(line.cwd ?? "$T/cwd"),
        encoding: "utf8",
        env: {
          PATH: process.env.PATH!, HOME: join(root, "user"), TMPDIR: join(root, "tmp"), TZ: "UTC",
          TSX_DISABLE_CACHE: "1", NODE_NO_WARNINGS: "1",
          ...Object.fromEntries(Object.entries(line.env ?? {}).map(([k, v]) => [k, real(v)])),
        },
      },
    );
  for (const step of steps) {
    if (step[0] === "sidecars") {
      const walk = (dir: string): void => {
        for (const e of readdirSync(dir, { withFileTypes: true })) {
          const file = join(dir, e.name);
          if (e.isDirectory()) walk(file);
          else if (!e.name.endsWith(".sha256"))
            writeFileSync(`${file}.sha256`, `${createHash("sha256").update(readFileSync(file)).digest("hex")}  ${e.name}\n`);
        }
      };
      walk(real(step[1]));
      continue;
    }
    if (step[0] === "tar") {
      const [, dir, archive] = step;
      const made = spawnSync("tar", ["-czf", real(archive), "-C", dirname(real(dir)), basename(real(dir))]);
      if (made.status !== 0) throw new Error(`tar: ${made.stderr}`);
      const digest = createHash("sha256").update(readFileSync(real(archive))).digest("hex");
      writeFileSync(`${real(archive)}.sha256`, `${digest}  ${basename(real(archive))}\n`);
      continue;
    }
    if (step[0] === "run") {
      const made = child({ program: step[1], argv: step[2] });
      if (made.status !== 0) throw new Error(`${step[1]}: ${made.stderr}`);
      continue;
    }
    const target = real(step[1]);
    mkdirSync(dirname(target), { recursive: true });
    if (step[0] === "dir") mkdirSync(target, { recursive: true });
    else if (step[0] === "file") writeFileSync(target, real(step[2]));
    else if (step[0] === "link") symlinkSync(real(step[2]), target);
    else {
      const db = new Database(target);
      for (const sql of step[2]) db.exec(real(sql));
      db.close();
    }
  }
  const results = lines.map((line) => {
    const ran = child(line);
    return { code: ran.status, out: clean(ran.stdout), err: clean(ran.stderr) };
  });
  // Every file below $T, by name; a database with its rows.
  const files: unknown[] = [];
  const walk = (dir: string): void => {
    for (const e of readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
      const file = join(dir, e.name);
      if (dir === root && (e.name === "tmp" || e.name === "user" && !existsSync(join(file, ".strada")))) continue;
      if (/-(wal|shm)$/.test(e.name)) continue;
      const name = clean(file);
      if (e.isSymbolicLink()) files.push([name, "link"]);
      else if (e.isDirectory()) walk(file);
      else if (readFileSync(file).subarray(0, 15).toString() === "SQLite format 3") {
        try {
          const db = new Database(file, { readonly: true });
          const tables = db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name").pluck().all() as string[];
          files.push([name, tables.map((t) => [t, db.prepare(`SELECT * FROM "${t}"`).raw().all()])]);
          db.close();
        } catch {
          files.push([name, "unreadable"]);
        }
      } else files.push([name, /\.(sha256|json|gz)$/.test(e.name) ? "" : clean(readFileSync(file, "utf8"))]);
    }
  };
  walk(root);
  const left = readdirSync(join(root, "tmp")).filter((n) => n.startsWith("strada-restore-")).length;
  rmSync(root, { recursive: true, force: true });
  return { results, files, workDirsLeft: left };
}

const run = (name: string, steps: Step[], lines: Line[]) =>
  record.case(name, "world", { steps, lines }, () => world(steps, lines));

const table = (v: string) => ["CREATE TABLE t (v)", `INSERT INTO t VALUES (${v})`];
const install: Step[] = [
  ["db", "$T/memory/memory.db", table("'chat'")],
  ["db", "$T/memory/goals.db", table("2.5")],
  ["db", "$T/memory/agentdb/memory.db", table("'agent'")],
  ["db", "$T/home/hub-owners.db", table("1")],
  ["db", "$T/project/.strada/delivery-packages.db", table("'delivery'")],
];
const full = [
  "--source", "$T/memory", "--dest", "$T/out", "--strada-home", "$T/home", "--user-home", "$T/user",
];
const backup = (argv: string[], more: Partial<Line> = {}): Line => ({ program: "backup", argv, ...more });
const restore = (argv: string[], more: Partial<Line> = {}): Line => ({ program: "restore", argv, ...more });
const roots = (env: Record<string, string>, argv: string[] = []): Line =>
  ({ program: "roots", argv, env: { STRADA_SOURCE_CHECKOUT: "false", STRADA_HOME: "$T/home", ...env } });

run("backup usage", [], [
  backup([]), backup(["--source", "x"]), backup(["--dest=y"]), backup(["--source"]),
  backup(["--source", "--dest", "y"]), backup(["word", "--source=", "--dest="]),
]);
run("backup", install, [backup([...full, "--project-root", "$T/project", "--timestamp", "20260101_000000"])]);
run("backup, relative paths and equals", install, [
  backup(["--source=../memory", "--dest=../out", "--strada-home=../home", "--unknown", "kept"]),
]);
run("backup, strada home of the environment and not of a dotenv", [
  ...install, ["db", "$T/other/hub-owners.db", table("'dotenv'")], ["file", "$T/cwd/.env", "STRADA_HOME=$T/other\n"],
], [backup(["--source", "$T/memory", "--dest", "$T/out"], { env: { STRADA_HOME: "$T/home" } })]);
run("backup, default strada home", [...install, ["db", "$T/user/.strada/trusted-skills.db", table("3")]], [
  backup(["--source", "$T/memory", "--dest", "$T/out"]),
]);
run("backup of nothing", [["dir", "$T/memory"]], [backup(full)]);
run("backup into a file", [...install, ["file", "$T/out", "in the way"]], [backup(full)]);
run("backup of a damaged database", [...install, ["file", "$T/memory/tasks.db", "SQLite format 3\u0000 and nothing after it"]], [
  backup(full),
]);

run("restore usage", [["dir", "$T/empty"], ["file", "$T/plain", "x"]], [
  restore([]), restore(["word"]), restore(["--help"]), restore(["--archive"]), restore(["--archive", "--dry-run"]),
  restore(["--what", "x"]), restore(["--archive=a", "--backup-dir=b"]), restore(["--archive", "../nothing.tar.gz"]),
  restore(["--backup-dir", "$T/plain"]), restore(["--backup-dir", "$T/nothing"]), restore(["--backup-dir", "$T/empty"]),
]);
const taken: Step[] = [...install, ["run", "backup", [...full, "--project-root", "$T/project"]], ["sidecars", "$T/out"]];
const elsewhere = [
  "--backup-dir", "$T/out", "--memory-root", "$T/new/memory", "--strada-home", "$T/new/home",
  "--user-home", "$T/new/user", "--project-root", "$T/new/project",
];
run("restore, planned", taken, [restore([...elsewhere, "--dry-run"])]);
run("restore elsewhere", taken, [restore(elsewhere)]);
run("restore over the installation", taken, [restore(["--backup-dir", "../out"])]);
run("restore without checksums", taken, [restore([...elsewhere, "--skip-checksums"])]);
run("restore of a changed manifest", [
  ...taken, ["file", "$T/out/databases.manifest.json", "{}\n"],
], [restore(elsewhere)]);
run("restore of a changed member", [...taken, ["file", "$T/out/memory/goals.db", "other bytes"]], [restore(elsewhere)]);
run("restore of a backup from before links and blobs", [
  ["db", "$T/out/memory/goals.db", table("'old'")],
  ["file", "$T/out/databases.manifest.json", JSON.stringify({
    version: 1, createdAtIso: "2025-03-01T00:00:00.000Z", roots: { memory: "$T/was" },
    databases: [{ backup: "memory/goals.db", root: "memory", relative: "goals.db", source: "$T/was/goals.db", bytes: 8192 }],
  })],
], [restore(["--backup-dir", "$T/out"])]);

const archived: Step[] = [...taken, ["tar", "$T/out", "$T/backup.tar.gz"]];
const packed = ["--archive", "$T/backup.tar.gz", ...elsewhere.slice(2)];
run("restore of an archive", archived, [restore(packed)]);
run("restore of an archive without its sidecar", [...archived, ["file", "$T/bare.tar.gz.note", "x"]], [
  restore(["--archive=../backup.tar.gz", ...elsewhere.slice(2), "--dry-run"]),
]);
run("restore of a changed archive", [...archived, ["file", "$T/backup.tar.gz", "cut short"]], [restore(packed)]);

run("roots usage", [], [roots({}, ["--help"])]);
run("roots without a memory folder", [["dir", "$T/home"]], [roots({})]);
run("roots of an empty memory folder", [["dir", "$T/home/.strada-memory"]], [roots({})]);
run("roots where the memory root is a file", [["dir", "$T/home"], ["file", "$T/file", "x"]], [
  roots({ MEMORY_DB_PATH: "$T/file" }), roots({ MEMORY_DB_PATH: "$T/file/below" }),
]);
run("roots through a link loop", [["dir", "$T/home"], ["link", "$T/loop", "$T/loop"]], [
  roots({ MEMORY_DB_PATH: "$T/loop" }),
]);
run("roots", [["db", "$T/home/.strada-memory/memory.db", table("1")]], [roots({})]);
run("roots of the dotenv", [
  ["db", "$T/home/kept/memory.db", table("1")], ["file", "$T/home/.env", "MEMORY_DB_PATH=kept\n"],
], [roots({})]);
run("roots of a relative strada home", [], [
  roots({ STRADA_HOME: "home" }), roots({ STRADA_HOME: "home", STRADA_LAUNCH_CWD: "$T/from" }),
]);
run("roots of a strada home relative to the launch folder", [
  ["db", "$T/from/home/.strada-memory/memory.db", table("1")],
], [roots({ STRADA_HOME: "home", STRADA_LAUNCH_CWD: "$T/from" })]);
record.write();
