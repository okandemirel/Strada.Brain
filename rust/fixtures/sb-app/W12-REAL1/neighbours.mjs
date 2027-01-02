// The original and the port beside real checkouts of Strada.Core, Strada.Modules and Strada.MCP:
// `strada sync` on each, then two daemon starts (the second after an edit of Core) with the
// snapshots each stored and the framework lines of its log. Nothing is asked of a network: the
// provider is a local sink and `git clone|fetch|...` is refused by a fake first on PATH.
//
//   node neighbours.mjs <dir with the three checkouts> <strada binary> [<result.json> [<keep dir>]]
//
// <keep dir> receives the original's framework database and the prompt section the original reads
// out of it, for the replay test to read the same database with the port.
//
// Exits 1 with the differences on stderr. The original's file search answers in another order on
// every call, so the lists of a snapshot are compared as sets.
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";

const [neighbours, named, out, keep] = process.argv.slice(2);
const binary = resolve(named);
const repository = realpathSync(join(import.meta.dirname, "..", "..", "..", ".."));
const checkouts = realpathSync(neighbours);
const base = realpathSync(mkdtempSync(join(tmpdir(), "w12n-")));
const home = join(base, "x");
const project = join(home, "InventedGame");

const sink = createServer((request, response) => {
  request.resume();
  request.on("end", () => {
    const message = { role: "assistant", content: "ok" };
    response.setHeader("content-type", "application/json");
    response.end(
      JSON.stringify(
        request.url.includes("chat")
          ? { id: "c", object: "chat.completion", model: "invented-model", choices: [{ index: 0, message, finish_reason: "stop" }], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 }, message, done: true }
          : { models: [{ name: "invented-model" }], data: [{ id: "invented-model" }] },
      ),
    );
  });
});
await new Promise((done) => sink.listen(0, "127.0.0.1", done));

function world() {
  rmSync(home, { recursive: true, force: true });
  for (const dir of ["InventedGame/Assets", "InventedGame/ProjectSettings", "InventedGame/Packages", "fakes", "cwd"]) mkdirSync(join(home, dir), { recursive: true });
  writeFileSync(join(project, "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.1f1\n");
  writeFileSync(join(project, "Packages", "manifest.json"), '{"dependencies":{}}\n');
  for (const name of ["Strada.Core", "Strada.Modules"]) {
    // The `.git` comes along: a snapshot records the commit.
    cpSync(join(checkouts, name), join(project, "Packages", name), { recursive: true });
  }
  const fake = (name, body) => {
    writeFileSync(join(home, "fakes", name), `#!/bin/sh\n${body}\n`);
    chmodSync(join(home, "fakes", name), 0o755);
  };
  for (const name of ["claude", "codex", "gh", "dotnet"]) fake(name, "exit 1");
  fake("npm", '[ "$1" = --version ] && echo 11.0.0\nexit 0');
  fake("git", 'for w; do case "$w" in clone|fetch|pull|push|ls-remote|stash|reset|merge) echo "refused: git $w" >&2; exit 1;; esac; done\nPATH="${PATH#*:}" exec git "$@"');
}

function environment(engine) {
  const env = {
    PATH: `${join(home, "fakes")}${delimiter}${process.env.PATH}`,
    HOME: home,
    TMPDIR: base,
    LANG: "en_US.UTF-8",
    TZ: "UTC",
    UNITY_PROJECT_PATH: project,
    STRADA_MCP_PATH: join(checkouts, "Strada.MCP"),
    PROVIDER_CHAIN: "ollama",
    OLLAMA_BASE_URL: `http://127.0.0.1:${sink.address().port}`,
    OLLAMA_MODEL: "invented-model",
    EMBEDDING_PROVIDER: "ollama",
    RAG_ENABLED: "false",
    DASHBOARD_ENABLED: "false",
    STRADA_VAULT_SELF_ENABLED: "false",
    LOG_LEVEL: "debug",
    LOG_FILE: join(home, "strada.log"),
    MEMORY_DB_PATH: join(home, "memory"),
  };
  if (engine === "port") env.STRADA_ENGINE = "rust";
  return env;
}

function command(engine, args) {
  return engine === "port"
    ? [binary, args]
    : [process.execPath, ["--import", join(repository, "node_modules", "tsx", "dist", "loader.mjs"), join(repository, "src", "index.ts"), ...args]];
}

const plain = (text) => text.replace(/\x1b\[[0-9;]*m/g, "").replaceAll(home, "<run>").replaceAll(checkouts, "<checkouts>");

/** `strada sync`, as a user would run it. Not `async`-spawned: nothing else has to run meanwhile. */
function sync(engine, args) {
  const [program, argv] = command(engine, ["sync", ...args]);
  const done = spawnSync(program, argv, { cwd: join(home, "cwd"), env: environment(engine), encoding: "utf8", timeout: 300_000, maxBuffer: 1 << 26 });
  if (done.error) throw done.error;
  return {
    status: done.status,
    // The port's program stands where the launcher stands: without a `dist/` it says this first,
    // as `strada.js` does for the original.
    stdout: plain(done.stdout).replace(/^Preparing Strada build\.\.\.\n/, "").replace(/"validatedAt": "[^"]*"/g, '"validatedAt": "<time>"'),
    // Node's own warnings are the runtime's, not the command's.
    stderr: plain(done.stderr).replace(/^\((node:\d+|Use `node).*\n/gm, ""),
  };
}

/** One daemon start until the framework sync has handed its store on, then the log's lines. */
async function boot(engine) {
  rmSync(join(home, "strada.log"), { force: true });
  const [program, argv] = command(engine, ["start", "--channel", "cli", "--daemon"]);
  const child = spawn(program, argv, { cwd: join(home, "cwd"), env: environment(engine), stdio: ["pipe", "pipe", "pipe"] });
  // The logger writes to stdout. Node's warnings and the bridge's words go to stderr and would
  // land inside an entry wherever the two streams happen to meet.
  let printed = "";
  let beside = "";
  child.stdout.on("data", (chunk) => (printed += chunk));
  child.stderr.on("data", (chunk) => (beside += chunk));
  const ended = new Promise((done) => child.on("exit", done));
  const limit = Date.now() + 240_000;
  while (!/FrameworkPromptGenerator wired|Framework knowledge sync failed/.test(printed)) {
    if (Date.now() > limit || child.exitCode !== null) throw new Error(`${engine}: the sync did not settle\n${printed.slice(-4000)}\n${beside.slice(-2000)}`);
    await new Promise((done) => setTimeout(done, 100));
  }
  // A stop the way the terminal sends it; killed after a minute.
  child.kill("SIGINT");
  const killer = setTimeout(() => child.kill("SIGKILL"), 60_000);
  await ended;
  clearTimeout(killer);
  // One entry a timestamp; a drift report spans lines.
  return plain(printed)
    .split(/\n(?=\d{4}-\d\d-\d\d \d\d:\d\d:\d\d )/)
    // The stop's own words carry no timestamp and hang on the entry before them.
    .map((entry) => entry.replace(/^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d /, "").split("\n\nReceived SIGINT")[0].trimEnd())
    .filter((entry) => /Framework (sync|drift|knowledge|Knowledge|source)|Git fallback|FrameworkPromptGenerator/.test(entry))
    // The prompt section lists classes in the file order and cuts the lists, so both lengths move
    // with it (the section's text is compared over one database, in the replay test).
    .map((entry) => entry.replace(/clone-\d+-\d+/g, "clone-<n>").replace(/"(untrimmedChars|chars)":\d+/g, '"$1":<n>'));
}

/**
 * How often a source was stored and how many rows that left follow the file order (an unchanged
 * package is stored again when the order moved), so only each source's newest row is compared.
 */
function newest(rows) {
  const kept = new Map();
  for (const row of [...rows].sort((a, b) => a.extracted_at - b.extracted_at || a.id - b.id)) kept.set(`${row.package_id} ${row.source_path}`, row);
  return [...kept.values()].map(({ id, ...row }) => row);
}

/** Lists as sets, times and the run's own hashes of an ordered list left out. */
function settle(value, key) {
  if (["updated_at", "last_sync_at", "extracted_at", "extractedAt", "last_content_hash"].includes(key)) return "<t>";
  if (typeof value === "string" && /^[[{]/.test(value)) {
    try {
      return settle(JSON.parse(value), key);
    } catch {
      return value;
    }
  }
  if (Array.isArray(value)) return value.map((v) => settle(v)).sort((a, b) => (JSON.stringify(a) < JSON.stringify(b) ? -1 : JSON.stringify(a) > JSON.stringify(b) ? 1 : 0));
  if (value && typeof value === "object") return Object.fromEntries(Object.keys(value).sort().map((k) => [k, settle(value[k], k)]));
  return typeof value === "string" ? plain(value) : value;
}

function stored() {
  const db = new DatabaseSync(join(home, "memory", "framework-knowledge.db"), { readOnly: true });
  const result = {};
  for (const { name, sql } of db.prepare("select name, sql from sqlite_master order by name").all()) {
    result[`schema:${name}`] = sql;
    if (!sql?.startsWith("CREATE TABLE")) continue;
    const rows = db.prepare(`select * from "${name}"`).all();
    result[name] = settle(name === "framework_snapshots" ? newest(rows) : rows.map(({ sync_count, ...row }) => row));
  }
  db.close();
  return result;
}

/** Of the log, what does not depend on the file order: a second start re-stores or skips by it. */
const orderFree = (lines) => lines.filter((l) => !/skipped — version|stored \(|Knowledge Layer synced/.test(l));

async function run(engine) {
  world();
  const core = join(project, "Packages", "Strada.Core");
  const syncs = {};
  for (const [name, args] of Object.entries({
    "core, json": ["--core-path", join(checkouts, "Strada.Core"), "--dry-run", "--json"],
    "core, text": ["--core-path", join(checkouts, "Strada.Core")],
    "core, strict": ["--core-path", join(checkouts, "Strada.Core"), "--apply", "--max-drift-score", "0", "--fail-on-warnings"],
    // Another package in Core's place: the report has something to say.
    "modules as core": ["--core-path", join(checkouts, "Strada.Modules"), "--json", "--max-drift-score", "0"],
    "mcp as core": ["--core-path", join(checkouts, "Strada.MCP")],
  })) {
    syncs[name] = sync(engine, args);
  }
  const first = await boot(engine);
  const snapshots = stored();
  if (keep && engine === "original") {
    for (const suffix of ["", "-wal", "-shm"]) {
      const file = join(home, "memory", `framework-knowledge.db${suffix}`);
      if (existsSync(file)) cpSync(file, join(keep, `framework-knowledge.db${suffix}`));
    }
    const prompt = spawnSync(
      process.execPath,
      ["--import", join(repository, "node_modules", "tsx", "dist", "loader.mjs"), join(import.meta.dirname, "prompt.ts"), join(home, "memory", "framework-knowledge.db"), join(keep, "prompt.txt")],
      { cwd: join(home, "cwd"), env: environment(engine), stdio: "inherit" },
    );
    if (prompt.status !== 0) throw new Error("the original's prompt section was not read");
  }
  // An edit of the installed Core: one file gone, one type new.
  unlinkSync(join(core, "Runtime", "ECS", "World", "ECSBuilder.cs"));
  writeFileSync(join(core, "Runtime", "ECS", "World", "InventedLantern.cs"), "namespace Strada.Core.ECS.World\n{\n    public sealed class InventedLantern { public void Light() { } }\n}\n");
  const second = await boot(engine);
  return { syncs, first, snapshots, second: orderFree(second), after: stored() };
}

let failed = 0;
try {
  const original = await run("original");
  const port = await run("port");
  const differ = (what, a, b) => {
    const [x, y] = [JSON.stringify(a), JSON.stringify(b)];
    if (x === y) return;
    failed = 1;
    let at = 0;
    while (x[at] === y[at]) at += 1;
    process.stderr.write(`DIFF ${what}\n  original: ${x.slice(Math.max(0, at - 200), at + 300)}\n  port:     ${y.slice(Math.max(0, at - 200), at + 300)}\n`);
  };
  for (const name of Object.keys(original.syncs)) differ(`sync: ${name}`, original.syncs[name], port.syncs[name]);
  for (const part of ["first", "snapshots", "second", "after"]) {
    for (const key of new Set([...Object.keys(original[part]), ...Object.keys(port[part])])) differ(`${part} ${key}`, original[part][key], port[part][key]);
  }
  if (out) {
    const head = (dir) => spawnSync("git", ["-C", join(checkouts, dir), "rev-parse", "HEAD"], { encoding: "utf8" }).stdout.trim();
    const hash = (value) => createHash("sha256").update(JSON.stringify(value)).digest("hex");
    const packages = original.snapshots.framework_snapshots.map((row) => {
      const s = row.snapshot_json;
      const counts = Object.fromEntries(Object.entries(s).filter(([, v]) => v && typeof v === "object").map(([k, v]) => [k, Object.keys(v).length]));
      return { package: s.packageId, version: s.version, files: s.fileCount, counts };
    });
    packages.sort((a, b) => (a.package < b.package ? -1 : 1));
    writeFileSync(
      out,
      `${JSON.stringify(
        {
          commits: Object.fromEntries(["Strada.Core", "Strada.Modules", "Strada.MCP"].map((d) => [d, head(d)])),
          syncs: Object.fromEntries(Object.entries(original.syncs).map(([k, v]) => [k, { status: v.status, stdout: v.stdout.length > 600 ? `sha256 ${hash(v.stdout)}` : v.stdout }])),
          packages,
          secondBootLines: original.second.length,
        },
        null,
        1,
      )}\n`,
    );
  }
} finally {
  sink.close();
  rmSync(base, { recursive: true, force: true, maxRetries: 3 });
}
process.exit(failed);
