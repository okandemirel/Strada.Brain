// The Node half of `sb-backup/tests/interop.rs`: holds what a running original holds (the
// maintenance exclusion, or a database connection) until its input ends.
import Database from "better-sqlite3";
import { acquireMaintenanceExclusion } from "../../../src/core/database-backup.js";

const [what, path] = process.argv.slice(2) as [string, string];
let done: () => void;
if (what === "exclusion") {
  const held = acquireMaintenanceExclusion(path);
  done = () => held.release();
} else {
  const db = new Database(path);
  db.prepare("SELECT COUNT(*) FROM sqlite_master").get();
  done = () => db.close();
}
process.stdout.write("held\n");
process.stdin.on("end", () => done()).resume();
