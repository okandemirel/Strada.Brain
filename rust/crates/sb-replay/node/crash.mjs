// The crash points of the original, preloaded so that no source of it changes: each SQL
// statement of better-sqlite3 (`before sql <text>`, `after sql <text>`) and each write, rename,
// link and unlink of a file, synchronous or promised (`before fs rename <name>`, ...). `point` is
// for a script that names its own. The protocol is that of `sb_replay::crash`.
import fs from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { basename } from "node:path";

const at = process.env.SB_CRASH_AT;
const count = process.env.SB_CRASH_NTH ?? "1";
// A run stopped somewhere else would still look like a result.
if (at !== undefined && !(/^[0-9]+$/.test(count) && Number(count) > 0)) {
  throw new Error(`sb-replay: SB_CRASH_NTH is not a count: ${JSON.stringify(count)}`);
}
const nth = Number(count);
const announce = process.env.SB_CRASH_ANNOUNCE;
const trace = process.env.SB_CRASH_TRACE;
const { writeFileSync, renameSync, openSync, writeSync } = fs;
const traced = trace === undefined ? undefined : openSync(trace, "a");
let seen = 0;

export function point(name) {
  if (traced !== undefined) writeSync(traced, `${name.replaceAll("\n", " ")}\n`);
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

/** The name of a file without what is drawn for each run, so that a later run has it too. */
function named(path) {
  return basename(String(path))
    .replace(/[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/^[0-9a-f]{16}\./, "<hash>.")
    .replace(/^[0-9a-f]{8}$/, "<hash>")
    // A delegate's note: what was asked, and a hash that holds the time.
    .replace(/-[0-9a-f]{8}(?=\.md$)/, "-<hash>")
    .replace(/^(strada-.*-)[A-Za-z0-9]{6}$/, "$1<drawn>")
    .replace(/^task-[0-9a-f]{8}-/, "task-<id>-")
    .replace(/(\.\d+)+(\.[0-9a-f]{8})?\.tmp$/, ".<drawn>.tmp")
    .replace(/\.abandoned\.\d+\.[0-9a-f]+$/, ".abandoned.<drawn>");
}

/** Whether `open` with these flags makes a file or empties one. */
const makes = (flags) => typeof flags === "number"
  ? (flags & (fs.constants.O_TRUNC | fs.constants.O_EXCL)) !== 0
  : /[wx]/.test(String(flags ?? "r"));

// Every point is raised, whatever the prefix asked for reads like: `""` and `"before"` are
// prefixes of them too.
if (at !== undefined || trace !== undefined) {
  // The name of the file that changes: the destination, where there are two.
  const files = {
    writeFile: ["write", 0], copyFile: ["write", 1], rename: ["rename", 1], link: ["link", 1],
    unlink: ["unlink", 0], rm: ["unlink", 0],
  };
  const opened = (target, method) => {
    const plain = target[method];
    around(target, method, (path) => `fs write ${named(path)}`);
    const pointed = target[method];
    target[method] = function (path, flags, ...rest) {
      return (makes(flags) ? pointed : plain).call(this, path, flags, ...rest);
    };
  };
  for (const [method, [verb, which]] of Object.entries(files)) {
    const name = (...args) => `fs ${verb} ${named(args[which])}`;
    around(fs, `${method}Sync`, name);
    around(fs.promises, method, name);
  }
  opened(fs, "openSync");
  opened(fs.promises, "open");
  syncBuiltinESMExports();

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
