// A watched file written through another name of it, outside the watched folder: what
// chokidar reports. Linux: on macOS the system's notice differs.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { watch } from "chokidar";
import { linkSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";

const record = recorder("sb-goals W12-DATA1 hard link");
const until = async (done: () => boolean) => {
  for (let i = 0; i < 6000 && !done(); i++) await new Promise((r) => setTimeout(r, 10));
};

for (const [name, linkedAtStart] of [["linked before the watch", true], ["linked and renamed into place while watched", false]] as const) {
  await record.caseAsync(name, "write-through", { linkedAtStart }, async () => {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "w12-link-")));
    const root = join(dir, "root");
    const outer = join(dir, "outer.cs");
    const inner = join(root, "inner.cs");
    mkdirSync(root);
    writeFileSync(outer, "one");
    if (linkedAtStart) linkSync(outer, inner);
    const events: string[] = [];
    const watcher = watch(root, { ignoreInitial: true });
    watcher.on("all", (event, path) => events.push(`${event} ${relative(root, path)}`));
    try {
      await new Promise<void>((resolve) => watcher.once("ready", () => resolve()));
      if (!linkedAtStart) {
        linkSync(outer, inner);
        await until(() => events.length > 0);
      }
      await new Promise((r) => setTimeout(r, 300));
      const before = events.splice(0);
      writeFileSync(outer, "two, and longer");
      await until(() => events.length > 0);
      await new Promise((r) => setTimeout(r, 500));
      return { before, after: events };
    } finally {
      await watcher.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
record.write();
