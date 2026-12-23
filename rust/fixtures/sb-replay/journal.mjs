// A stand-in program for the crash run's own proof: `write` keeps a state file and two rows,
// `recover` says what it finds and drops what was half done. With `PLANT=early` the writer
// claims to be done before the state is in place.
import fs from "node:fs";
import Database from "better-sqlite3";

const home = process.env.HOME;
const at = (name) => `${home}/${name}`;

if (process.argv[2] === "write") {
  fs.writeFileSync(at("state.tmp"), "the new state\n");
  if (process.env.PLANT === "early") fs.writeFileSync(at("done"), "");
  fs.renameSync(at("state.tmp"), at("state"));
  const db = new Database(at("store.db"));
  db.pragma("journal_mode = WAL");
  db.exec("CREATE TABLE t (n INTEGER)");
  const insert = db.prepare("INSERT INTO t VALUES (?)");
  insert.run(1);
  insert.run(2);
  db.close();
  fs.writeFileSync(at("done"), "");
} else {
  console.log(`state ${fs.existsSync(at("state"))}, done ${fs.existsSync(at("done"))}`);
  fs.rmSync(at("state.tmp"), { force: true });
  if (fs.existsSync(at("store.db"))) {
    const db = new Database(at("store.db"));
    console.log(`rows ${db.prepare("SELECT COUNT(*) AS n FROM t").get().n}`);
    db.close();
  }
}
