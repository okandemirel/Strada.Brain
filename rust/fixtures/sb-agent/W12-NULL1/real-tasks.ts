// The chat commands over a real task manager and task storage: what is answered as tasks are
// looked at, paused, resumed and cancelled, and what the store then holds.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { CommandHandler } from "../../../../src/tasks/command-handler.js";
import { TaskManager } from "../../../../src/tasks/task-manager.js";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";

createLogger("error", join(tmpdir(), "sb-w12-real-tasks.log"));
const rec = recorder("W12-NULL1-real-tasks");
Date.now = () => 1_800_000_000_000;

const prompts = ["Add the inventory system", "Wire the save file", "Fix the lantern"];
// `$1` to `$3` stand for the ids of the tasks, in the order they were submitted.
const commands: [string, string[]][] = [
  ["tasks", []], ["status", []], ["status", ["$1"]], ["detail", ["$2"]], ["pause", ["$1"]], ["status", ["$1"]],
  ["resume", ["$1"]], ["cancel", ["$2"]], ["cancel", ["$2"]], ["status", ["$2"]], ["cancel", ["task_none"]],
  ["detail", []], ["pause", ["$2"]], ["resume", ["$3"]], ["tasks", []], ["goal", ["status"]], ["help", []],
];

await rec.caseAsync("commands over a real manager", "commands", { prompts, commands }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "sb-w12-tasks-"));
  const storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  const manager = new TaskManager(storage, { enqueue: () => {}, cancelTask: () => {} } as never);
  const ids = prompts.map((prompt) => manager.submit("c1", "cli", prompt).id);
  let said: string[][] = [];
  const masked = (text: string) => ids.reduce((t, id, i) => t.split(id).join(`$${i + 1}`), text);
  const channel = {
    sendText: async (chat: string, text: string) => void said.push(["text", chat, masked(text)]),
    sendMarkdown: async (chat: string, text: string) => void said.push(["markdown", chat, masked(text)]),
  };
  const handler = new CommandHandler(manager, channel as never);
  const answers = [];
  for (const [command, args] of commands) {
    said = [];
    await handler.handle("c1", command as never, args.map((a) => a.replace(/^\$(\d)$/, (_, n) => ids[n - 1]!)), undefined, "cli");
    answers.push(said);
  }
  const held = ids.map((id) => manager.getStatus(id)!).map((task) => [task.title, task.status]);
  storage.close();
  rmSync(dir, { recursive: true, force: true });
  return { answers, held };
});
rec.write();
process.exit(0);
