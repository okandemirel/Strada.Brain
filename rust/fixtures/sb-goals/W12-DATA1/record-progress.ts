// A progress row that cannot be written: what the caller of the sink gets, and a run
// whose first signal is refused.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import Database from "better-sqlite3";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";
import { TaskManager } from "../../../../src/tasks/task-manager.js";
import { BackgroundExecutor } from "../../../../src/tasks/background-executor.js";
import { createLogger } from "../../../../src/utils/logger.js";

const record = recorder("sb-goals W12-DATA1 progress");
const logs = mkdtempSync(join(tmpdir(), "w12-progress-log-"));
createLogger("error", join(logs, "log"));
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

await record.caseAsync("sink with no progress table", "sink", {}, async () => {
  const dir = mkdtempSync(join(tmpdir(), "w12-progress-"));
  try {
    const path = join(dir, "tasks.db");
    const storage = new TaskStorage(path);
    storage.initialize();
    let sink: (update: string) => void = () => {};
    const manager = new TaskManager(storage, { enqueue: (_t: unknown, _s: unknown, on: typeof sink) => { sink = on; } } as any);
    const heard: string[] = [];
    manager.on("task:progress", () => heard.push("progress"));
    manager.submit("chat-1", "cli", "do it");
    const raw = new Database(path);
    raw.exec("DROP TABLE task_progress");
    raw.close();
    let thrown: string | null = null;
    try {
      sink("working");
    } catch (e) {
      thrown = message(e);
    }
    storage.close();
    return { thrown, heard };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

for (const [name, refusal] of [["a refused first signal", "disk is full"], ["a refused first signal with a token in it", "no room for token=abcdefghij1234567890"]] as const) {
  await record.caseAsync(name, "kickoff", { refusal }, async () => {
    const calls: unknown[] = [];
    const note = (method: string) => (_id: string, text?: unknown) => { calls.push([method, String(text)]); };
    const executor = new BackgroundExecutor({ orchestrator: {} as any });
    executor.setTaskManager({ updateStatus: note("updateStatus"), fail: note("fail"), complete: note("complete"), block: note("block"), touch: () => {} } as any);
    let failed: () => void = () => {};
    const done = new Promise<void>((resolve) => { failed = resolve; });
    executor.enqueue(
      { id: "task_1", chatId: "chat-1", channelType: "cli", title: "t", status: "pending", prompt: "do it", progress: [], createdAt: 1, updatedAt: 1 } as any,
      new AbortController().signal,
      () => { setImmediate(failed); throw new Error(refusal); },
    );
    await done;
    return { calls };
  });
}
record.write();
rmSync(logs, { recursive: true, force: true });
process.exit(0);
