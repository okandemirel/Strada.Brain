// The original's side of `sb-tasks/tests/executor_crash.rs`: the background executor behind its real
// task manager and stores, told what to do one JSON line at a time, with a runner that answers at
// once and a fake clock.
import { join, dirname } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createInterface } from "node:readline";
import { registerHooks } from "node:module";

const here = dirname(fileURLToPath(import.meta.url));
const stub = pathToFileURL(join(here, "runner-stub.ts")).href;
registerHooks({
  resolve(specifier, context, next) {
    if (specifier.endsWith("agent-core/runner/index.js") && context.parentURL?.endsWith("background-executor.ts")) {
      return { url: stub, shortCircuit: true };
    }
    return next(specifier, context);
  },
});

const START = Date.UTC(2091, 2, 1, 8, 0, 0);
let now = START;
let seq = 0;
const realImmediate = setImmediate;
const timers = new Map<any, { due: number; cb: () => void; seq: number; every?: number }>();
const arm = (cb: () => void, ms: number | undefined, every: boolean) => {
  const delay = Math.max(1, Math.trunc(ms ?? 1) || 1);
  const handle = { unref: () => handle, ref: () => handle };
  timers.set(handle, { due: now + delay, cb, seq: seq++, ...(every ? { every: delay } : {}) });
  return handle;
};
globalThis.setTimeout = ((cb: () => void, ms?: number) => arm(cb, ms, false)) as any;
globalThis.setInterval = ((cb: () => void, ms?: number) => arm(cb, ms, true)) as any;
globalThis.clearTimeout = ((handle: any) => void timers.delete(handle)) as any;
globalThis.clearInterval = globalThis.clearTimeout as any;
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(now);
    else super(...(args as [number]));
  }
  static now() { return now; }
} as DateConstructor;
const drain = async () => {
  for (let i = 0; i < 16; i++) await new Promise<void>((done) => realImmediate(done));
};
async function advance(ms: number) {
  const target = now + ms;
  for (;;) {
    await drain();
    let next: [any, { due: number; cb: () => void; seq: number; every?: number }] | undefined;
    for (const entry of timers) {
      if (entry[1].due > target) continue;
      if (!next || entry[1].due < next[1].due || (entry[1].due === next[1].due && entry[1].seq < next[1].seq)) next = entry;
    }
    if (!next) break;
    const [handle, timer] = next;
    now = timer.due;
    if (timer.every) {
      timer.due += timer.every;
      timer.seq = seq++;
    } else timers.delete(handle);
    timer.cb();
  }
  now = target;
  await drain();
}

const { createLogger } = await import("../../../../src/utils/logger.js");
const { TaskStorage } = await import("../../../../src/tasks/task-storage.js");
const { TaskManager } = await import("../../../../src/tasks/task-manager.js");
const { TaskCheckpointStore } = await import("../../../../src/tasks/task-checkpoint-store.js");
const { BackgroundExecutor } = await import("../../../../src/tasks/background-executor.js");
const { GoalStorage } = await import("../../../../src/goals/goal-storage.js");

let manager: any;
function boot(root: string) {
  // Outside the compared folders.
  createLogger("error", join(tmpdir(), `w8-crash-${process.pid}.log`));
  const storage = new TaskStorage(join(root, "tasks.db"));
  storage.initialize();
  const goals = new GoalStorage(join(root, "goals.db"));
  goals.initialize();
  const checkpoints = new TaskCheckpointStore(join(root, "checkpoints.db"));
  checkpoints.initialize();
  const orchestrator: any = {
    setLivenessCallback: () => {},
    __runner: () => ({
      run: async (request: any) => {
        const failed = request.prompt.includes("[c]");
        const text = failed ? "boom" : "done";
        return {
          status: failed ? "failed" : "completed", finalText: text, finalSummary: text,
          reason: failed ? "boom" : undefined, provider: "mock", catalogVersion: "v", assignmentVersion: 0,
          touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
        };
      },
    }),
    evaluateSupervisorAdmission: async (params: any) => {
      if (!params.prompt.includes("[g]")) return { path: "direct_worker", reason: "low_complexity" };
      params.onGoalDecomposed?.({
        rootId: "goal_r", sessionId: "session", taskDescription: "a goal", createdAt: START,
        nodes: new Map([["n1", { id: "n1", task: "first", depth: 0, dependsOn: [], status: "pending", createdAt: START, updatedAt: START }]]),
      });
      return {
        path: "supervisor", reason: "eligible",
        result: {
          success: true, partial: false, output: "built", totalNodes: 1, succeeded: 1, failed: 0, blocked: 0,
          skipped: 0, totalCost: 0, totalDuration: 0, nodeResults: [],
        },
      };
    },
  };
  const executor = new BackgroundExecutor({ orchestrator, goalStorage: goals });
  manager = new TaskManager(storage, executor, goals);
  executor.setTaskManager(manager);
  manager.setCheckpointStore(checkpoints);
}

for await (const line of createInterface({ input: process.stdin })) {
  const [op, arg] = JSON.parse(line) as [string, any];
  switch (op) {
    case "boot": boot(arg); break;
    case "submit": manager.submit("c1", "web", arg, { forceSharedPlanning: true }); break;
    case "recover": manager.recoverOnStartup(); break;
    case "advance": await advance(arg); break;
  }
  process.stdout.write(`${JSON.stringify({ ok: null })}\n`);
}
