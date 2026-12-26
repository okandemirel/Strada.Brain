// The original's side of `sb-daemon/tests/crash.rs`: a heartbeat loop and its approval queue over
// one daemon.db, told what to do a line at a time.
import { createRequire, syncBuiltinESMExports } from "node:module";
import { createInterface } from "node:readline";
import { BudgetTracker } from "../../../../src/daemon/budget/budget-tracker.js";
import { DaemonStorage } from "../../../../src/daemon/daemon-storage.js";
import { TriggerDeduplicator } from "../../../../src/daemon/dedup/trigger-deduplicator.js";
import { HeartbeatLoop } from "../../../../src/daemon/heartbeat-loop.js";
import { ApprovalQueue } from "../../../../src/daemon/security/approval-queue.js";
import { DaemonSecurityPolicy } from "../../../../src/daemon/security/daemon-security-policy.js";
import { TriggerRegistry } from "../../../../src/daemon/trigger-registry.js";
import { ChecklistTrigger } from "../../../../src/daemon/triggers/checklist-trigger.js";
import { CronTrigger } from "../../../../src/daemon/triggers/cron-trigger.js";

let clock = Date.UTC(2091, 2, 1, 8, 0, 0);
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(clock);
    else super(...(args as [number]));
  }
  static now() { return clock; }
} as DateConstructor;

const silent: any = { debug() {}, info() {}, warn() {}, error() {} };
let loop: HeartbeatLoop;
let queue: ApprovalQueue;
let policy: DaemonSecurityPolicy;
let submitMode = "ok";
let made = 0;
let settle: (id: string, event: string) => void;

function init(path: string) {
  const storage = new DaemonStorage(path);
  storage.initialize();
  const tasks = new Map<string, any>();
  const listeners = new Map<string, (id: string) => void>();
  settle = (id: string, event: string) => {
    tasks.get(id).status = event;
    listeners.get(`task:${event}`)?.(id);
  };
  const taskManager: any = {
    on: (event: string, listener: (id: string) => void) => { listeners.set(event, listener); },
    submit: () => {
      const task = { id: `task_${++made}`, status: submitMode === "failed" ? "failed" : "pending", origin: "daemon" };
      tasks.set(task.id, task);
      return task;
    },
    getStatus: (id: string) => tasks.get(id) ?? null,
    hasActiveForegroundTasks: () => false,
  };
  const bus: any = { emit() {} };
  const config: any = {
    heartbeat: { intervalMs: 2_000_000_000, idlePause: false },
    security: { approvalTimeoutMin: 10, autoApproveTools: [] },
    budget: { dailyBudgetUsd: 10, warnPct: 0.8 },
    backoff: { baseCooldownMs: 300_000, maxCooldownMs: 3_600_000, failureThreshold: 2 },
    triggerFireRetentionDays: 30,
  };
  const registry = new TriggerRegistry();
  registry.register(new CronTrigger({ name: "minutely", description: "run minutely", type: "cron" }, "* * * * *", "UTC"));
  registry.register(new ChecklistTrigger({ type: "checklist", name: "chores", action: "do the chores", items: [{ text: "water", priority: "high", checked: false }] } as any, "UTC"));
  queue = new ApprovalQueue(storage, config.security.approvalTimeoutMin, bus);
  policy = new DaemonSecurityPolicy(() => ({ readOnly: false }), queue, new Set(), false);
  loop = new HeartbeatLoop(registry, taskManager, new BudgetTracker(storage, config.budget), policy, queue, storage, undefined, bus, config, silent, new TriggerDeduplicator(0));
}

for await (const line of createInterface({ input: process.stdin })) {
  const [op, arg] = JSON.parse(line) as [string, any];
  let reply: unknown = null;
  switch (op) {
    case "init": init(arg); break;
    case "at": clock = Date.UTC(2091, 2, 1, 8, 0, 0) + arg; break;
    case "start": loop!.start(); break;
    case "tick": await loop!.tick(); break;
    case "mode": submitMode = arg; break;
    case "settle": settle!(arg, "failed"); break;
    case "enqueue": policy!.requestApproval(arg, { command: "make" }, "nightly"); break;
    case "approve": {
      const first = queue!.getPending()[0];
      reply = first ? queue!.approve(first.id, "operator") : "none";
      break;
    }
  }
  process.stdout.write(`${JSON.stringify({ ok: reply })}\n`);
}
process.exit(0);
