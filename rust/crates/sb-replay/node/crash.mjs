// The crash points of the original, preloaded so that no source of it changes: each SQL
// statement of better-sqlite3 (`before sql <text>`, `after sql <text>`) and each synchronous
// write, rename, link and unlink of a file (`before fs rename <name>`, ...). `point` is for a
// script that names its own. The protocol is that of `sb_replay::crash`.
import fs from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { basename } from "node:path";

const at = process.env.SB_CRASH_AT;
const nth = Number(process.env.SB_CRASH_NTH ?? 1);
const announce = process.env.SB_CRASH_ANNOUNCE;
const { writeFileSync, renameSync } = fs;
let seen = 0;

export function point(name) {
  if (at === undefined || !name.startsWith(at) || ++seen !== nth) return;
  writeFileSync(`${announce}.part`, name);
  renameSync(`${announce}.part`, announce);
  // Stops the thread here: nothing runs between this and the kill.
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0);
}

/** `target[method]` with a point on each side of it. */
function around(target, method, name) {
  const original = target[method];
  target[method] = function (...args) {
    const what = name.apply(this, args);
    point(`before ${what}`);
    const out = original.apply(this, args);
    point(`after ${what}`);
    return out;
  };
}

if (at !== undefined && / fs /.test(at)) {
  // The name of the file that changes: the destination, where there are two.
  const files = { writeFileSync: ["write", 0], renameSync: ["rename", 1], linkSync: ["link", 1], unlinkSync: ["unlink", 0] };
  for (const [method, [verb, which]] of Object.entries(files)) {
    around(fs, method, (...args) => `fs ${verb} ${basename(String(args[which]))}`);
  }
  syncBuiltinESMExports();
}

if (at !== undefined && / sql /.test(at)) {
  const require = createRequire(new URL("../../../../package.json", import.meta.url));
  const Database = require("better-sqlite3");
  const squash = (sql) => `sql ${String(sql).split(/\s+/).filter(Boolean).join(" ")}`;
  const probe = new Database(":memory:");
  const statement = Object.getPrototypeOf(probe.prepare("SELECT 1"));
  for (const method of ["run", "get", "all"]) {
    around(statement, method, function () {
      return squash(this.source);
    });
  }
  around(Database.prototype, "exec", (sql) => squash(sql));
  probe.close();
}
