// Writes `legacy.db`: a checkpoint database as the store of 5ba7b1ea wrote it (April 2026, no
// `user_id` column), by running that revision's own code over invented checkpoints.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-records/record-legacy.ts \
//     rust/fixtures/sb-records/legacy.db
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const revision = "5ba7b1ea";
const source = execFileSync("git", ["show", `${revision}:src/tasks/task-checkpoint-store.ts`], {
  encoding: "utf8",
});
const work = mkdtempSync(join(tmpdir(), "sb-legacy-"));
try {
  symlinkSync(resolve("node_modules"), join(work, "node_modules"));
  writeFileSync(join(work, "package.json"), '{"type":"module"}');
  writeFileSync(
    join(work, "store.ts"),
    source.replace(
      "../memory/unified/sqlite-pragmas.js",
      pathToFileURL(resolve("src/memory/unified/sqlite-pragmas.ts")).href,
    ),
  );
  const { TaskCheckpointStore } = await import(pathToFileURL(join(work, "store.ts")).href);
  const store = new TaskCheckpointStore(join(work, "legacy.db"));
  store.initialize();
  const base = 1_776_000_000_000;
  const rows = [
    ["legacy-1", "chat-1", base, "budget_exceeded", "port the inventory screen", ["a.cs"]],
    ["legacy-2", "chat-1", base + 1_000, "provider_failed", "add the pause menu 🎮", []],
    ["legacy-3", "chat-2", base + 0.5, "manual_pause", "fix the jump", ["b.cs", "c.cs"]],
  ] as const;
  for (const [taskId, chatId, timestamp, stage, lastUserMessage, touchedFiles] of rows) {
    await store.save({ taskId, chatId, timestamp, stage, lastUserMessage, touchedFiles });
  }
  store.close();
  copyFileSync(join(work, "legacy.db"), process.env.SB_REPLAY_OUT!);
  console.log(`sb-replay: ${rows.length} checkpoints of ${revision}`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
