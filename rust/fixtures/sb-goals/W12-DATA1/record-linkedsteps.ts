// What chokidar reports of files with several names, step by step. Linux: on macOS the system's
// notice differs.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { watch } from "chokidar";
import { chmodSync, linkSync, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";

const record = recorder("sb-goals W12-DATA1 linked steps");
type Step = [string, string, string?];
const CASES: Array<[string, Step[], Step[]]> = [
  ["two watched names", [["write", "outer.cs"], ["link", "outer.cs", "root/a.cs"], ["link", "outer.cs", "root/b.cs"]], [["write", "outer.cs"], ["write", "root/a.cs"], ["unlink", "root/a.cs"], ["write", "outer.cs"], ["unlink", "root/b.cs"], ["write", "outer.cs"]]],
  ["the outer name goes", [["write", "outer.cs"], ["link", "outer.cs", "root/a.cs"]], [["unlink", "outer.cs"], ["write", "root/a.cs"]]],
  ["the outer name moves", [["write", "outer.cs"], ["link", "outer.cs", "root/a.cs"]], [["rename", "outer.cs", "other.cs"], ["write", "other.cs"]]],
  ["the outer name's mode", [["write", "outer.cs"], ["link", "outer.cs", "root/a.cs"]], [["chmod", "outer.cs"], ["write", "outer.cs"]]],
  ["another file takes the name", [["write", "outer.cs"], ["link", "outer.cs", "root/a.cs"]], [["write", "new.cs"], ["rename", "new.cs", "root/a.cs"], ["write", "outer.cs"], ["write", "root/a.cs"]]],
  ["another linked file takes the name", [["write", "outer.cs"], ["link", "outer.cs", "root/a.cs"], ["write", "two.cs"], ["link", "two.cs", "three.cs"]], [["rename", "three.cs", "root/a.cs"], ["write", "outer.cs"], ["write", "two.cs"]]],
  ["renamed inside the folder", [["write", "outer.cs"], ["link", "outer.cs", "root/a.cs"]], [["rename", "root/a.cs", "root/b.cs"], ["write", "outer.cs"]]],
  ["in two folders", [["write", "outer.cs"], ["mkdir", "root/one"], ["mkdir", "root/two"], ["link", "outer.cs", "root/one/a.cs"], ["link", "outer.cs", "root/two/b.cs"]], [["write", "outer.cs"], ["rmdir", "root/one"], ["write", "outer.cs"]]],
  ["gone and linked again", [["write", "outer.cs"], ["link", "outer.cs", "root/a.cs"]], [["unlink", "root/a.cs"], ["link", "outer.cs", "root/a.cs"], ["write", "outer.cs"]]],
  ["followed links to one file", [["mkdir", "far"], ["write", "outer.cs"], ["link", "outer.cs", "far/c.cs"], ["symlink", "outer.cs", "root/a.cs"], ["symlink", "outer.cs", "root/b.cs"]], [["write", "far/c.cs"], ["unlink", "root/a.cs"], ["write", "far/c.cs"]]],
];

for (const [name, before, steps] of CASES) {
  await record.caseAsync(name, "steps", { before, steps }, async () => {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "w12-steps-")));
    const root = join(dir, "root");
    mkdirSync(root);
    let written = 0;
    const act = ([what, a, b]: Step) => {
      const at = join(dir, a);
      if (what === "write") writeFileSync(at, "x".repeat(++written));
      else if (what === "link") linkSync(at, join(dir, b!));
      else if (what === "symlink") symlinkSync(at, join(dir, b!));
      else if (what === "rename") renameSync(at, join(dir, b!));
      else if (what === "unlink") unlinkSync(at);
      else if (what === "mkdir") mkdirSync(at);
      else if (what === "rmdir") rmSync(at, { recursive: true });
      else chmodSync(at, 0o600);
    };
    before.forEach(act);
    const events: string[] = [];
    const watcher = watch(root, { ignoreInitial: true });
    watcher.on("all", (event, path) => events.push(`${event} ${relative(root, path)}`));
    try {
      await new Promise<void>((resolve) => watcher.once("ready", () => resolve()));
      const heard: string[][] = [];
      for (const step of steps) {
        act(step);
        // Long enough for the slowest notice; a step may bring none.
        await new Promise((r) => setTimeout(r, 1000));
        heard.push(events.splice(0).sort());
      }
      return heard;
    } finally {
      await watcher.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
record.write();
