// A stand-in for the built program: `--version`, and `start` as a daemon with a /health answer.
// MODE is replaced by the world that installs it.
import { createServer } from "node:http";
import { mkdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const MODE = "__MODE__";
const here = path.dirname(fileURLToPath(import.meta.url));
const pkg = JSON.parse(readFileSync(path.join(here, "..", "package.json"), "utf8"));

if (process.argv.includes("--version")) {
  console.log(MODE === "wrong-version" ? "0.0.1" : `strada ${pkg.version}`);
  process.exit(MODE === "version-fails" ? 4 : 0);
}

console.log(`daemon: ${process.argv.slice(2).join(" ")} [${MODE}]`);
// Two pipes keep no order between them: what one says is read before the other speaks.
Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200);
console.error(`daemon: chain=${process.env.PROVIDER_CHAIN} level=${process.env.LOG_LEVEL} env=${process.env.NODE_ENV} ci=${process.env.CI}`);
Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200);
if (MODE === "exit-early") process.exit(3);
if (MODE === "kill-early") process.kill(process.pid, "SIGKILL");
if (MODE === "long-output") for (let i = 0; i < 400; i += 1) console.log(`line ${i} ${"é".repeat(20)}`);
// Leaves only when the pipe has taken it all.
if (MODE === "long-output") process.stdout.write("", () => process.exit(5));

const memory = process.env.MEMORY_DB_PATH;
if (memory && MODE !== "no-databases") {
  const { default: Database } = await import("better-sqlite3");
  mkdirSync(memory, { recursive: true });
  const names = pkg.version === "1.2.3" && MODE === "drops-a-database" ? [] : ["memory.db", "tasks.db"];
  for (const name of names) new Database(path.join(memory, name)).close();
  if (pkg.version === "1.2.3" && MODE === "drops-a-database") {
    const { rmSync } = await import("node:fs");
    rmSync(path.join(memory, "tasks.db"), { force: true });
  }
  if (pkg.version === "1.2.3" && MODE === "eats-the-sentinel") {
    const db = new Database(path.join(memory, "memory.db"));
    db.exec("DROP TABLE IF EXISTS strada_acceptance_sentinel; CREATE TABLE strada_acceptance_sentinel (id INTEGER PRIMARY KEY, note TEXT)");
    db.close();
  }
}

if (MODE !== "dies-of-signal") {
  process.on("SIGTERM", () => {
    if (MODE === "ignores-sigterm") return;
    process.exit(MODE === "bad-exit" ? 1 : 0);
  });
}
const server = createServer((req, res) => {
  if (req.url !== "/health") { res.writeHead(404); res.end(); return; }
  const body = MODE === "not-ok" ? { status: "starting" }
    : MODE === "bare-health" ? { status: "ok" }
    : MODE === "odd-health" ? { status: "ok", uptime: "7", clients: [1, 2] }
    : { status: "ok", uptime: 1.25, clients: 0 };
  res.writeHead(MODE === "health-500" ? 500 : 200, { "content-type": "application/json" });
  res.end(MODE === "not-json" ? "nope" : JSON.stringify(body));
});
server.listen(Number(process.env.WEB_CHANNEL_PORT), "127.0.0.1");
