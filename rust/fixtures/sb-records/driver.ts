// The Node half of `sb-records/tests/interop.rs`: the original store, told what to do one JSON
// line at a time, so that both processes work on one file.
import { createInterface } from "node:readline";
import { acquireMaintenanceExclusion } from "../../../src/core/database-backup.js";
import { TaskCheckpointStore } from "../../../src/tasks/task-checkpoint-store.js";
import { dump } from "../../crates/sb-replay/node/schema.mjs";

let store: TaskCheckpointStore;
let held: { release: () => void };
const connection = (): any => (store as any).db;
const written = (chat: string): number =>
  connection().prepare("SELECT COUNT(*) AS n FROM task_checkpoints WHERE chat_id = ?").get(chat).n;

const operations: Record<string, (...args: any[]) => unknown> = {
  init: (path: string) => {
    store = new TaskCheckpointStore(path);
    store.initialize();
  },
  close: () => store.close(),
  save: (checkpoints: any[]) => Promise.all(checkpoints.map((c) => store.save(c))).then(() => null),
  load: (taskId: string) => store.loadByTaskId(taskId),
  clearRun: (taskId: string) => store.clearRun(taskId),
  // Checkpoints nested too deep to send over the line.
  saveDeep: (taskId: string, depth: number) => {
    let deep: unknown = "leaf";
    for (let i = 0; i < depth; i++) deep = [deep];
    return store.save({ taskId, chatId: "deep", timestamp: 1, stage: "manual_pause", lastUserMessage: "m",
      touchedFiles: [], deep } as any);
  },
  loadDeep: async (taskId: string) => {
    const text = JSON.stringify(await store.loadByTaskId(taskId));
    return [text.length, text.slice(-60)];
  },
  // The process ends by itself, without `close`.
  leave: () => {
    lines.close();
  },
  exit: () => process.exit(0),
  dump: () => dump(connection()),
  // Writes `least` rows of its own, then keeps writing the row both sides share until it has seen
  // as many of the other side's, so that neither side can finish before the other wrote.
  burst: async (own: string, other: string, least: number) => {
    const row = { timestamp: 0, stage: "manual_pause", lastUserMessage: own, touchedFiles: [] };
    const deadline = Date.now() + 120_000;
    for (let i = 0; i < least || written(other) < least; i++) {
      if (Date.now() > deadline) throw new Error(`the other side never wrote ${least} rows`);
      if (i < least) await store.save({ ...row, timestamp: i, taskId: `${own}-${i}`, chatId: own } as any);
      await store.save({ ...row, taskId: "both", chatId: "shared" } as any);
    }
  },
  integrity: () => connection().pragma("integrity_check"),
  acquire: (home: string) => {
    held = acquireMaintenanceExclusion(home, "restore");
  },
  release: () => held.release(),
};

const lines = createInterface({ input: process.stdin });
for await (const line of lines) {
  const [operation, ...args] = JSON.parse(line);
  let reply: unknown;
  try {
    reply = { ok: (await operations[operation]!(...args)) ?? null };
  } catch (error: any) {
    reply = { err: `${error.name}: ${error.message}` };
  }
  process.stdout.write(`${JSON.stringify(reply)}\n`);
}
