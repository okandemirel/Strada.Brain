// A stand-in program for the shadow run's own proof: one of every effect the driver compares.
// `PLANT` names the one a run does differently. Every value is invented.
import { execFileSync, spawn } from "node:child_process";
import dns from "node:dns";
import fs from "node:fs";
import net from "node:net";
import Database from "better-sqlite3";

const plant = process.env.PLANT ?? "";
const home = process.env.HOME;
const input = fs.readFileSync(0, "utf8");

fs.writeFileSync(`${home}/out.txt`, `answer: ${plant === "content" ? 43 : 42}\n`);
fs.chmodSync(`${home}/out.txt`, plant === "mode" ? 0o600 : 0o644);
if (plant !== "missing") fs.writeFileSync("here.txt", input);
if (plant === "extra") fs.writeFileSync(`${home}/stray`, "");
if (plant === "kind") fs.writeFileSync(`${home}/made`, "");
else fs.mkdirSync(`${home}/made`);
fs.symlinkSync(plant === "link" ? "elsewhere" : "out.txt", `${home}/link`);
fs.writeFileSync(`${home}/kept`, "kept\n");
(plant === "hardlink" ? fs.linkSync : fs.copyFileSync)(`${home}/kept`, `${home}/again`);
fs.writeFileSync(`${home}/lock`, JSON.stringify({ pid: process.pid, owner: "stand-in" }));

const db = new Database(`${home}/store.db`);
db.pragma("journal_mode = WAL");
db.exec("CREATE TABLE t (k TEXT, v INTEGER)");
db.prepare("INSERT INTO t VALUES (?, ?)").run("a", plant === "row" ? 2 : 1);
if (plant === "index") db.exec("CREATE INDEX extra ON t (k)");
// A pid where a column or a text says it is one.
db.exec("CREATE TABLE held (pid INTEGER, owner_pid INTEGER, note TEXT)");
db.prepare("INSERT INTO held VALUES (?, ?, ?)").run(
  process.pid,
  process.pid,
  JSON.stringify({ pid: process.pid }),
);
db.close();

if (process.env.SB_SINK_ORIGIN) {
  const ask = () =>
    fetch(`${process.env.SB_SINK_ORIGIN}/v1/ask`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: `Bearer ${["sk", "invented"].join("-")}`,
        "x-try": plant === "header" ? "2" : "1",
      },
      body: JSON.stringify({ pid: process.pid, question: plant === "body" ? "other" : input }),
    });
  process.stdout.write(`${await (await ask()).text()}\n`);
  if (plant === "again") await ask();
}

if (plant === "network") {
  // Neither the internet nor another port of this machine.
  for (const url of ["http://192.0.2.1/", "http://127.0.0.1:9/"]) {
    await fetch(url).catch((error) => console.error(error.message));
  }
  try {
    net.connect({ host: "127.0.0.1", port: 9 });
  } catch (error) {
    console.error(error.message);
  }
  // Nor through a resolver of its own, nor from a Node process it starts.
  for (const { Resolver } of [dns, dns.promises]) {
    try {
      const resolver = new Resolver({ timeout: 100, tries: 1 });
      resolver.setServers(["127.0.0.1:9"]);
      await (resolver.resolve4.length > 1
        ? new Promise((done, failed) => {
            resolver.resolve4("invented.test", (error) => (error ? failed(error) : done()));
          })
        : resolver.resolve4("invented.test"));
    } catch (error) {
      console.error(error.message);
    }
  }
  const child = `require("node:net").connect(9, "127.0.0.1").on("error", (e) => console.error(e.message));`;
  try {
    execFileSync(process.execPath, ["-e", child], { stdio: ["ignore", "ignore", "pipe"] });
  } catch (error) {
    process.stderr.write(error.stderr);
  }
}
// A child that would write after the program has ended.
if (plant === "outlives") {
  const late = `setTimeout(() => require("node:fs").writeFileSync(${JSON.stringify(`${home}/late`)}, ""), 4000);`;
  // Node on Windows ends a child that is not detached with its parent.
  const detached = process.platform === "win32";
  spawn(process.execPath, ["-e", late], { stdio: "ignore", detached }).unref();
}
// A file nobody may read, and a folder nobody may write to.
if (plant === "locked") {
  fs.writeFileSync(`${home}/secret`, "invented\n", { mode: 0 });
  fs.mkdirSync(`${home}/shut`);
  fs.writeFileSync(`${home}/shut/inside`, "");
  fs.chmodSync(`${home}/shut`, 0o500);
}

console.log(plant === "stdout" ? "done." : "done");
console.error(`${plant === "stderr" ? "a warning" : "a note"} from pid ${process.pid}`);
if (plant === "signal") process.kill(process.pid, "SIGTERM");
if (plant === "hang") setInterval(() => {}, 1000);
process.exitCode = plant === "exit" ? 3 : 0;
