// A stand-in program for the shadow run's own proof: one of every effect the driver compares.
// `PLANT` names the one a run does differently. Every value is invented.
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
fs.writeFileSync(`${home}/lock`, JSON.stringify({ pid: process.pid, owner: "stand-in" }));

const db = new Database(`${home}/store.db`);
db.pragma("journal_mode = WAL");
db.exec("CREATE TABLE t (k TEXT, v INTEGER)");
db.prepare("INSERT INTO t VALUES (?, ?)").run("a", plant === "row" ? 2 : 1);
if (plant === "index") db.exec("CREATE INDEX extra ON t (k)");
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
      body: JSON.stringify({ question: plant === "body" ? "other" : input }),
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
}

console.log(plant === "stdout" ? "done." : "done");
console.error(`${plant === "stderr" ? "a warning" : "a note"} from pid ${process.pid}`);
if (plant === "signal") process.kill(process.pid, "SIGTERM");
if (plant === "hang") setInterval(() => {}, 1000);
process.exitCode = plant === "exit" ? 3 : 0;
