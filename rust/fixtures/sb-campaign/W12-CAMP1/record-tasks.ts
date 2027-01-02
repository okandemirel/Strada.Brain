// Records what the campaign hears from and asks of the real TaskManager: the four settlement
// events as campaign-manager.ts listens to them, and each call it makes.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { TaskManager } from "../../../../src/tasks/task-manager.js";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-campaign/W12-CAMP1 (task adapter)");
createLogger("error", join(tmpdir(), "w12-tasks.log"));

type Step = [string, ...unknown[]];
const SCENARIOS: Record<string, Step[]> = {
  completed: [["submit", "sprint one"], ["complete", 0, "built the lamp"], ["status", 0]],
  failed: [["submit", "sprint two"], ["fail", 0, "the editor never answered"], ["status", 0], ["retry", 0], ["latest", 0], ["root", 1], ["in", 0, 1], ["live", 0], ["list", 10]],
  blocked: [["submit", "sprint three"], ["block", 0, "a scene is missing"], ["status", 0], ["stopped", 0], ["resume", 0]],
  cancelled: [["submit", "sprint four"], ["cancel", 0, "user"], ["status", 0], ["stopped", 0], ["live", 0], ["cancel", 0, null]],
  superseded: [["submit", "sprint five"], ["cancel", 0, "superseded"], ["stopped", 0], ["list", 1]],
  progress: [["submit", "sprint six"], ["progress", 0, "wrote LampController.cs"], ["summary", 0], ["off"], ["complete", 0, "unheard"]],
  missing: [["status", "task_none"], ["latest", "task_none"], ["root", "task_none"], ["in", "task_none", "task_other"], ["stopped", "task_none"], ["live", "task_none"], ["cancel", "task_none", null], ["resume", "task_none"], ["retry", "task_none"], ["summary", "task_none"]],
};

function play(steps: Step[]): unknown[] {
  const dir = mkdtempSync(join(tmpdir(), "w12-tasks-"));
  const storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  const manager = new TaskManager(storage, { enqueue() {}, pauseConversation() {}, resumeConversation() {}, isConversationPaused: () => false } as never);
  const ids: string[] = [];
  const id = (v: unknown) => (typeof v === "number" ? ids[v]! : (v as string));
  const named = (s: unknown) => ids.reduce((out, real, i) => out.split(real).join(`#${i}`), JSON.stringify(s ?? null));
  const task = (t: any) => {
    if (t && !ids.includes(t.id)) ids.push(t.id);
    return t ? [t.id, t.status, t.prompt, t.result ?? null, t.error ?? null, t.cancelReason ?? null, t.parentId ?? null] : null;
  };
  const heard: unknown[] = [];
  const listeners: [string, (...args: string[]) => void][] = (["completed", "failed", "blocked", "cancelled"] as const).map((status) => [
    `task:${status}`,
    (taskId: string, payload: string) => void heard.push([status, taskId, status === "cancelled" ? "" : payload]),
  ]);
  for (const [event, listener] of listeners) manager.on(event, listener);
  const out = steps.map(([op, a, b]) => {
    heard.length = 0;
    let result: unknown = null;
    try {
      if (op === "submit") result = task(manager.submit("c1", "telegram", a as string));
      else if (op === "complete") manager.complete(id(a) as never, b as string);
      else if (op === "fail") manager.fail(id(a) as never, b as string);
      else if (op === "block") manager.block(id(a) as never, b as string);
      else if (op === "status") result = task(manager.getStatus(id(a) as never));
      else if (op === "latest") result = task(manager.findLatestLineageTask(id(a) as never));
      else if (op === "root") result = manager.findLineageRootId(id(a) as never);
      else if (op === "in") result = manager.isInLineage(id(a) as never, id(b) as never);
      else if (op === "stopped") result = manager.lineageHasDeliberateStop(id(a) as never);
      else if (op === "live") result = manager.listLiveInLineage(id(a) as never).map(task);
      else if (op === "list") result = manager.listTasks("c1", a as number).map(task).sort((x, y) => ids.indexOf(x![0]) - ids.indexOf(y![0])); // two tasks of one millisecond have no order of their own
      else if (op === "cancel") result = manager.cancel(id(a) as never, b ? { reason: b as never } : {});
      else if (op === "resume") result = task(manager.resumeTask(id(a) as never));
      else if (op === "retry") result = task(manager.retryTask(id(a) as never));
      else if (op === "progress") manager.addProgress(id(a) as never, b as string);
      else if (op === "summary") result = manager.priorProgressSummary(id(a) as never);
      else if (op === "off") for (const [event, listener] of listeners) manager.off(event, listener);
    } catch (err) {
      result = { thrown: (err as Error).message };
    }
    return JSON.parse(named([result, heard]));
  });
  storage.close();
  rmSync(dir, { recursive: true, force: true });
  return out;
}

for (const [name, steps] of Object.entries(SCENARIOS)) record.case(name, "tasks", { steps }, () => play(steps));
record.write(process.argv[2]!);
