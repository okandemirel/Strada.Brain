// What a copy does with a socket or a FIFO, whose the copy is, and a code index update that
// outlasts its writer. Linux, as root (the source of the owner case is given away).
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { execFileSync } from "node:child_process";
import { chmodSync, chownSync, copyFileSync, cpSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { indexChangedFiles, LEASE_SALVAGE } from "../../../../src/agents/multi/lease-code-index.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";

if (process.platform !== "linux" || process.geteuid!() !== 0) throw new Error("record on Linux as root");
const out = dirname(process.env["SB_REPLAY_OUT"]!);
const top = realpathSync(mkdtempSync(join(tmpdir(), "w12-ws-")));
createLogger("warn", join(top, "log"));

const copies = recorder("sb-goals W12-DATA1 special files");
for (const [name, kind, whole] of [["a fifo", "fifo", false], ["a socket", "socket", false], ["a folder holding a fifo", "fifo", true], ["a folder holding a socket", "socket", true]] as const) {
  await copies.caseAsync(name, "cp", { kind, whole }, async () => {
    const dir = mkdtempSync(join(top, "cp-"));
    const src = join(dir, "src");
    const dest = join(dir, "dest");
    mkdirSync(src);
    const special = join(src, "special");
    // A socket's name stays when the process that bound it ends.
    if (kind === "fifo") execFileSync("mkfifo", [special]);
    else execFileSync("python3", ["-I", "-c", "import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])", special]);
    try {
      // With a filter, as the lease sync calls it: the runtime then walks the tree itself.
      cpSync(whole ? src : special, dest, { recursive: true, force: true, verbatimSymlinks: true, filter: () => true });
      return { copied: (readdirSync(dir, { recursive: true }) as string[]).sort() };
    } catch (e) {
      const error = e as NodeJS.ErrnoException;
      return { code: error.code, message: error.message.replaceAll(dir, "$DIR") };
    }
  });
}
copies.write(join(out, "special-files.json"));

const owners = recorder("sb-goals W12-DATA1 copy owner");
await owners.caseAsync("another user's file", "copy", { uid: 1234, gid: 2345, mode: 0o4751 }, async () => {
  const dir = mkdtempSync(join(top, "own-"));
  const src = join(dir, "src");
  const dest = join(dir, "dest");
  writeFileSync(src, "text");
  chownSync(src, 1234, 2345);
  chmodSync(src, 0o4751);
  copyFileSync(src, dest);
  const made = statSync(dest);
  return { uid: made.uid, gid: made.gid, mode: made.mode & 0o7777 };
});
owners.write(join(out, "copy-owner.json"));

const waits = recorder("sb-goals W12-DATA1 index wait");
await waits.caseAsync("an update that outlasts the wait", "wait", { waitMs: 40 }, async () => {
  const dir = mkdtempSync(join(top, "idx-"));
  writeFileSync(join(dir, "A.cs"), "class A {}\n");
  let release: () => void = () => {};
  const held = new Promise<void>((resolve) => { release = resolve; });
  const calls: string[] = [];
  const index = {
    indexFile: async (file: string) => { calls.push(`index ${file.slice(dir.length + 1)}`); await held; calls.push("indexed"); },
    removeFile: async () => {},
  };
  // The wait's own timer holds no process open.
  const alive = setInterval(() => {}, 1000);
  const before = getLogRingBuffer().length;
  await indexChangedFiles(index as any, dir, ["A.cs"], LEASE_SALVAGE, 40);
  const atReturn = [...calls];
  const logged = getLogRingBuffer().slice(before).map((e) => ({ level: e.level, message: e.message, meta: JSON.parse(JSON.stringify(e.meta).replaceAll(dir, "$DIR")) }));
  release();
  await new Promise((resolve) => setTimeout(resolve, 20));
  clearInterval(alive);
  return { atReturn, logged, after: calls };
});
waits.write(join(out, "index-wait.json"));
rmSync(top, { recursive: true, force: true });
process.exit(0);
