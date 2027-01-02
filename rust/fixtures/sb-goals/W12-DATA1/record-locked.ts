// A folder that may be entered and written but not read: what the vault watcher's chokidar
// reports. Record as a user that is not root: root reads every folder.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { watch } from "chokidar";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";

if (process.geteuid!() === 0) throw new Error("record as a user that is not root");
const record = recorder("sb-goals W12-DATA1 locked folder");
const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));

await record.caseAsync("a folder that cannot be read beside one that can", "locked", {}, async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "w12-locked-")));
  mkdirSync(join(root, "readable"));
  mkdirSync(join(root, "locked"));
  writeFileSync(join(root, "locked", "inside.md"), "one");
  chmodSync(join(root, "locked"), 0o300);
  const events: string[] = [];
  const errors: unknown[] = [];
  const watcher = watch(root, { ignoreInitial: true, followSymlinks: false });
  watcher.on("all", (event, path) => events.push(`${event} ${relative(root, path)}`));
  watcher.on("error", (e) => {
    const error = e as NodeJS.ErrnoException;
    errors.push({ code: error.code, message: error.message.replace(root, "$ROOT") });
  });
  try {
    await new Promise<void>((resolve) => watcher.once("ready", () => resolve()));
    const settled = async () => {
      await pause(700);
      return events.splice(0).sort();
    };
    const atStart = await settled();
    writeFileSync(join(root, "readable", "a.md"), "a");
    writeFileSync(join(root, "locked", "b.md"), "b");
    writeFileSync(join(root, "locked", "inside.md"), "two, and longer");
    const written = await settled();
    chmodSync(join(root, "locked"), 0o755);
    const opened = await settled();
    writeFileSync(join(root, "locked", "c.md"), "c");
    writeFileSync(join(root, "readable", "d.md"), "d");
    const after = await settled();
    return { errors, atStart, written, opened, after };
  } finally {
    await watcher.close();
    chmodSync(join(root, "locked"), 0o755);
    rmSync(root, { recursive: true, force: true });
  }
});
record.write();
