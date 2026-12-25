// The Node half of `sb-records/tests/rec2_interop.rs`: opens with the original classes the files
// the port wrote, reads them, and writes into them.
import { createInterface } from "node:readline";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";
import { chatWorkStore } from "../../../../src/tasks/chat-work-store.js";
import { MetricsStorage } from "../../../../src/metrics/metrics-storage.js";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";
import Database from "better-sqlite3";

const whole = (file: string) => {
  const db = new Database(file);
  try { return dump(db); } finally { db.close(); }
};
const plain = (value: unknown) =>
  JSON.parse(JSON.stringify(value, function (this: any, key, v) {
    return this[key] instanceof Uint8Array ? [...this[key]] : v;
  }));

const lines = createInterface({ input: process.stdin });
for await (const line of lines) {
  const [tasks, metrics] = JSON.parse(line) as [string, string];
  let reply: unknown;
  try {
    const storage = new TaskStorage(tasks);
    storage.initialize();
    const numbers = new MetricsStorage(metrics);
    numbers.initialize();
    const chat = chatWorkStore();
    const read = plain({
      tasks: [storage.load("t2"), storage.load("t1")],
      lineage: chat.lineageOf("t2"),
      trust: chat.trustOf("ann"),
      ledger: chat.read("t1").ledger,
      aggregation: numbers.getAggregation({}),
      retrievals: numbers.getRetrievalMetrics(),
      leaderboard: numbers.getInstinctLeaderboard(),
    });
    const before = [whole(tasks), whole(metrics)];
    storage.save({ id: "t3", chatId: "c", channelType: "web", title: "by node", status: "pending", prompt: "p", progress: [],
      createdAt: 30, updatedAt: 30, parentId: "t1", attachments: [{ type: "file", name: "n", data: Buffer.from([9, 8, 7, 6]) }] } as any);
    storage.addProgress("t3", "node was here");
    storage.updateResult("t3", "done by node");
    chat.use("t3", "/p", "ann", "large-change", true, ["x"]);
    chat.settle("t3", "completed");
    numbers.recordTaskMetric({ id: "by-node", sessionId: "s", taskType: "interactive", taskDescription: "n", completionStatus: "failure",
      paorIterations: 1, toolCallCount: 2, instinctIds: ["i1"], instinctCount: 1, startedAt: Date.now() - 5, completedAt: Date.now(), durationMs: 5 });
    storage.close();
    numbers.close();
    reply = { ok: { read, before } };
  } catch (error: any) {
    reply = { err: String(error?.stack ?? error) };
  }
  console.log(JSON.stringify(reply));
}
