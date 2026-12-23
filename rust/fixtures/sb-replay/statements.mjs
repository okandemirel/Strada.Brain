// Runs the statements given on stdin, one `[operation, text]` a line, and goes on past one that
// fails. `sb-replay/tests/points.rs` does the same with the port's SQLite.
import fs from "node:fs";
import Database from "better-sqlite3";

const db = new Database(`${process.env.HOME}/db`);
for (const line of fs.readFileSync(0, "utf8").split("\n").filter(Boolean)) {
  const [operation, text] = JSON.parse(line);
  try {
    if (operation === "exec") db.exec(text);
    else if (operation === "pragma") db.pragma(text);
    else db.prepare(text)[operation]();
  } catch (error) {
    console.error(error.message);
  }
}
db.close();
