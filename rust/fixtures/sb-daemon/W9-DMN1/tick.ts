// Records scripted tick sequences of the original heartbeat loop under a clock the script sets:
// what each step emitted, logged and submitted, and the daemon rows at the end.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { BudgetTracker } from "../../../../src/daemon/budget/budget-tracker.js";
import { DaemonStorage } from "../../../../src/daemon/daemon-storage.js";
import { TriggerDeduplicator } from "../../../../src/daemon/dedup/trigger-deduplicator.js";
import { HeartbeatLoop } from "../../../../src/daemon/heartbeat-loop.js";
import { ApprovalQueue } from "../../../../src/daemon/security/approval-queue.js";
import { DaemonSecurityPolicy } from "../../../../src/daemon/security/daemon-security-policy.js";
import { TriggerRegistry } from "../../../../src/daemon/trigger-registry.js";
import { ChecklistTrigger } from "../../../../src/daemon/triggers/checklist-trigger.js";
import { CronTrigger } from "../../../../src/daemon/triggers/cron-trigger.js";
import { WebhookTrigger } from "../../../../src/daemon/triggers/webhook-trigger.js";

const rec = recorder("W9-DMN1");

// Far in the future, so that a replay can move its clock forward to it.
const BASE = Date.UTC(2091, 2, 1, 8, 0, 0);
let clock = BASE;
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(clock);
    else super(...(args as [number]));
  }
  static now() { return clock; }
} as DateConstructor;

const flush = async () => { for (let i = 0; i < 40; i++) await null; };
const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g;
const mask = <T>(value: T): T => JSON.parse(JSON.stringify(value).replace(UUID, "<id>")) as T;

type Json = Record<string, any>;

function fakeTrigger(def: Json, flags: Json) {
  const metadata = { name: def.name, description: def.action, type: def.kind, cooldownSeconds: def.cooldown };
  return {
    metadata,
    shouldFire: () => {
      if (flags.throwShouldFire) throw new Error(flags.throwShouldFire);
      return flags.due ?? true;
    },
    onFired: () => { if (flags.throwOnFired) throw new Error(flags.throwOnFired); },
    onSubmitFailed: () => { if (flags.throwOnSubmitFailed) throw new Error(flags.throwOnSubmitFailed); },
    getNextRun: () => null,
    getState: () => (flags.disabled ? "disabled" : "active"),
  };
}

async function run(world: Json) {
  clock = world.start;
  ProviderHealthRegistry.resetInstance();
  const folder = mkdtempSync(join(tmpdir(), "sb-dmn-"));
  const storage = new DaemonStorage(join(folder, "daemon.db"));
  storage.initialize();

  let trace: Json = { events: [], logs: [], submits: [] };
  const listeners = new Map<string, Set<(id: string) => void>>();
  const bus = {
    emit: (name: string, payload: Json) => { trace.events.push({ name, payload }); },
    on: () => {}, off: () => {},
  };
  const logger: any = {};
  for (const level of ["debug", "info", "warn", "error"]) {
    // The log file sorts a line's keys, so they are recorded sorted.
    logger[level] = (message: string, meta?: Json) => { trace.logs.push(Object.fromEntries(Object.entries({ level, message, ...(meta ?? {}) }).sort(([a], [b]) => (a < b ? -1 : 1)))); };
  }
  const tasks = new Map<string, Json>();
  let submitMode = "ok";
  let foreground = false;
  let made = 0;
  const taskManager: any = {
    submit(chatId: string, channelType: string, prompt: string, options: Json) {
      trace.submits.push({ chatId, channelType, prompt, origin: options.origin, triggerName: options.triggerName });
      if (submitMode === "throw") throw new Error("the queue is closed");
      const task = { id: `task_${++made}`, status: submitMode === "failed" ? "failed" : "pending", origin: options.origin };
      tasks.set(task.id, task);
      return task;
    },
    getStatus: (id: string) => tasks.get(id) ?? null,
    hasActiveForegroundTasks: () => foreground,
    on: (event: string, listener: (id: string) => void) => {
      (listeners.get(event) ?? listeners.set(event, new Set()).get(event)!).add(listener);
    },
    off: (event: string, listener: (id: string) => void) => { listeners.get(event)?.delete(listener); },
  };

  const config: any = {
    heartbeat: { intervalMs: 2_000_000_000, heartbeatFile: "HEARTBEAT.md", idlePause: world.idlePause },
    security: { approvalTimeoutMin: world.approvalTimeoutMin, autoApproveTools: [] },
    budget: { dailyBudgetUsd: world.dailyBudgetUsd, warnPct: world.warnPct },
    backoff: { baseCooldownMs: world.baseCooldownMs, maxCooldownMs: world.maxCooldownMs, failureThreshold: world.failureThreshold },
    timezone: world.timezone,
    triggers: {},
    triggerFireRetentionDays: world.retentionDays,
  };
  const registry = new TriggerRegistry();
  const flags = new Map<string, Json>();
  const webhooks = new Map<string, WebhookTrigger>();
  for (const def of world.triggers as Json[]) {
    if (def.type === "cron") {
      registry.register(new CronTrigger({ name: def.name, description: def.action, type: "cron", cooldownSeconds: def.cooldown }, def.cron, world.timezone));
    } else if (def.type === "checklist") {
      registry.register(new ChecklistTrigger(def as any, world.timezone));
    } else if (def.type === "webhook") {
      const hook = new WebhookTrigger(def.name, def.action, def.cooldown);
      webhooks.set(def.name, hook);
      registry.register(hook);
    } else {
      const own: Json = { ...(def.flags ?? {}) };
      flags.set(def.name, own);
      registry.register(fakeTrigger(def, own) as any);
    }
  }

  const budget = new BudgetTracker(storage, config.budget);
  const queue = new ApprovalQueue(storage, config.security.approvalTimeoutMin, bus as any);
  const policy = new DaemonSecurityPolicy(() => ({ readOnly: false }), queue, new Set(), false);
  const dedup = new TriggerDeduplicator(world.dedupWindowMs);
  const loop = new HeartbeatLoop(registry, taskManager, budget, policy, queue, storage, { recordActivity: () => trace.logs.push({ level: "activity" }) }, bus as any, config, logger, dedup);

  const out: Json[] = [];
  for (const step of world.steps as Json[]) {
    trace = { events: [], logs: [], submits: [] };
    switch (step.op) {
      case "start": loop.start(); break;
      case "stop": loop.stop(); break;
      case "shutdown": await loop.shutdown(); break;
      case "at": clock = step.t; break;
      case "tick": await loop.tick(); break;
      case "fire": trace.outcome = loop.fireNow(step.name); break;
      case "settle": {
        const task = tasks.get(step.task);
        if (task) task.status = step.event;
        for (const listener of listeners.get(`task:${step.event}`) ?? []) listener(step.task);
        break;
      }
      case "push": webhooks.get(step.name)!.pushEvent(step.action, step.source); break;
      case "flag": flags.get(step.name)![step.flag] = step.value; break;
      case "foreground": foreground = step.value; break;
      case "submitMode": submitMode = step.value; break;
      case "spend": budget.recordCost(step.usd, { triggerName: step.name }); break;
      case "providers": {
        const health = ProviderHealthRegistry.getInstance();
        for (let i = 0; i < 10; i++) {
          if (step.down) health.recordFailure("alpha", "quota");
          else health.recordSuccess("alpha");
        }
        break;
      }
      case "approve": {
        const pending = queue.getPending();
        if (pending[step.index]) {
          const decide = step.deny ? queue.deny : queue.approve;
          trace.outcome = decide.call(queue, pending[step.index]!.id, "operator");
        }
        break;
      }
      case "enqueue": policy.requestApproval(step.tool, step.params, step.trigger); break;
      case "status": trace.outcome = loop.getDaemonStatus(); trace.outcome.lastTick = trace.outcome.lastTick?.getTime() ?? null; break;
    }
    await flush();
    out.push(mask(trace));
  }
  loop.stop();
  storage.close();

  const db = new Database(join(folder, "daemon.db"), { readonly: true });
  const rows: Json = {
    circuit: db.prepare("SELECT * FROM circuit_breaker_state ORDER BY trigger_name").all(),
    state: db.prepare("SELECT * FROM daemon_state ORDER BY key").all(),
    fires: db.prepare("SELECT * FROM trigger_fire_history ORDER BY id").all(),
    approvals: db.prepare("SELECT tool_name, params, trigger_name, status, created_at, decided_at, decided_by, expires_at FROM approval_queue ORDER BY created_at, tool_name").all(),
    audit: db.prepare("SELECT tool_name, params_summary, decision, decided_by, trigger_name, timestamp FROM audit_log ORDER BY id").all(),
  };
  db.close();
  rmSync(folder, { recursive: true, force: true });
  return { steps: out, rows: mask(rows) };
}

const MIN = 60_000;
const HOUR = 60 * MIN;
const base = (over: Json): Json => ({
  start: BASE, timezone: "UTC", idlePause: false, approvalTimeoutMin: 30, dailyBudgetUsd: 10, warnPct: 0.8,
  baseCooldownMs: 5 * MIN, maxCooldownMs: 60 * MIN, failureThreshold: 2, retentionDays: 30, dedupWindowMs: 5 * MIN,
  triggers: [], steps: [], ...over,
});
const cron = (name: string, expr: string, action = `run ${name}`, cooldown?: number): Json => ({ type: "cron", name, cron: expr, action, ...(cooldown === undefined ? {} : { cooldown }) });
const fake = (name: string, kind: string, action = `do ${name}`, extra: Json = {}): Json => ({ type: "fake", name, kind, action, ...extra });
const at = (t: number) => ({ op: "at", t });
const tick = { op: "tick" };
const start = { op: "start" };

const worlds: Record<string, Json> = {
  "fires, settles, opens and closes the circuit": base({
    triggers: [cron("minutely", "* * * * *")],
    dedupWindowMs: 0,
    steps: [
      { op: "fire", name: "minutely" }, start, { op: "status" }, tick, at(BASE + MIN), tick, at(BASE + 2 * MIN), tick,
      { op: "settle", task: "task_1", event: "failed" }, at(BASE + 3 * MIN), tick, { op: "settle", task: "task_2", event: "failed" },
      at(BASE + 4 * MIN), tick, { op: "fire", name: "minutely" }, at(BASE + 12 * MIN), tick, { op: "settle", task: "task_3", event: "completed" },
      at(BASE + 13 * MIN), tick, { op: "settle", task: "task_4", event: "cancelled" }, at(BASE + 14 * MIN), tick,
      { op: "status" }, { op: "stop" }, { op: "stop" }, tick, { op: "fire", name: "minutely" }, { op: "fire", name: "nobody" }, start, at(BASE + 15 * MIN), tick,
      { op: "shutdown" }, { op: "settle", task: "task_6", event: "failed" },
    ],
  }),
  "submit failures and failing triggers": base({
    triggers: [fake("stubborn", "webhook"), fake("thrower", "file-watch"), fake("off", "cron", "never", { flags: { disabled: true } })],
    steps: [
      start, { op: "submitMode", value: "throw" }, tick, { op: "flag", name: "stubborn", flag: "throwOnSubmitFailed", value: "no way back" },
      at(BASE + MIN), tick, { op: "submitMode", value: "failed" }, at(BASE + 2 * MIN), tick,
      { op: "flag", name: "thrower", flag: "throwShouldFire", value: "disk is gone" }, at(BASE + 10 * MIN), tick, at(BASE + 11 * MIN), tick,
      { op: "fire", name: "thrower" }, { op: "fire", name: "off" }, { op: "submitMode", value: "ok" },
      { op: "flag", name: "thrower", flag: "throwShouldFire", value: "" }, { op: "flag", name: "thrower", flag: "throwOnFired", value: "bad drain" },
      at(BASE + 90 * MIN), tick, { op: "flag", name: "stubborn", flag: "due", value: false }, { op: "fire", name: "stubborn" },
      at(BASE + 200 * MIN), tick,
    ],
  }),
  "the daemon budget warns, stops and recovers": base({
    triggers: [fake("first", "cron"), fake("second", "cron")],
    dailyBudgetUsd: 1, dedupWindowMs: 0,
    steps: [
      start, { op: "spend", usd: 0.79, name: "first" }, tick, { op: "spend", usd: 0.02, name: "first" }, at(BASE + MIN), tick,
      at(BASE + 2 * MIN), tick, { op: "spend", usd: 0.5, name: "second" }, at(BASE + 3 * MIN), tick, { op: "fire", name: "second" },
      at(BASE + 4 * MIN), tick, at(BASE + 26 * HOUR), tick, { op: "spend", usd: 0.9, name: "first" }, at(BASE + 27 * HOUR), tick, { op: "status" },
    ],
  }),
  "no daily limit": base({
    dailyBudgetUsd: undefined, triggers: [cron("hourly", "@hourly")],
    steps: [start, { op: "spend", usd: 500 }, at(BASE + HOUR), tick, { op: "status" }],
  }),
  "idle pause and providers down": base({
    idlePause: true, triggers: [fake("first", "cron"), fake("second", "webhook")],
    steps: [
      start, { op: "foreground", value: true }, tick, { op: "fire", name: "first" }, { op: "foreground", value: false },
      { op: "providers", down: true }, at(BASE + MIN), tick, at(BASE + 2 * MIN), tick, { op: "fire", name: "first" },
      { op: "providers", down: false }, at(BASE + 3 * MIN), tick, { op: "providers", down: true }, at(BASE + 4 * MIN), tick,
    ],
  }),
  "duplicates and cooldowns": base({
    triggers: [
      fake("alpha", "cron", "tidy the desk"), fake("beta", "cron", "tidy the desk"), fake("slow", "cron", "water plants", { cooldown: 3600 }),
      fake("ship", "deploy", "Deployment readiness detection", { cooldown: 90 }),
    ],
    steps: [
      start, tick, { op: "settle", task: "task_1", event: "completed" }, { op: "settle", task: "task_2", event: "completed" },
      at(BASE + MIN), tick, { op: "fire", name: "slow" }, { op: "fire", name: "ship" }, at(BASE + 6 * MIN), tick,
      at(BASE + 2 * HOUR), tick,
    ],
  }),
  "approvals expire on a tick": base({
    approvalTimeoutMin: 10,
    steps: [
      start, { op: "enqueue", tool: "shell_exec", params: { command: "make", notes: "x".repeat(250) }, trigger: "nightly" },
      { op: "enqueue", tool: "file_write", params: { path: "notes.txt" } }, at(BASE + 5 * MIN), { op: "approve", index: 0 }, at(BASE + 20 * MIN), tick,
      { op: "approve", index: 0 }, tick,
    ],
  }),
  "a checklist and a webhook": base({
    timezone: "Europe/Istanbul",
    triggers: [
      { type: "checklist", name: "chores", action: "do the chores", items: [
        { text: "water the plants", priority: "high", checked: false },
        { text: "morning report", priority: "low", checked: false, schedule: "0 9 * * *" },
        { text: "done already", priority: "medium", checked: true },
      ] },
      { type: "webhook", name: "inbound", action: "handle the call" },
    ],
    steps: [
      start, tick, { op: "settle", task: "task_1", event: "completed" }, at(Date.UTC(2091, 2, 2, 6, 0, 30)), tick,
      { op: "push", name: "inbound", action: "build finished", source: "ci" }, { op: "push", name: "inbound", action: "second" },
      at(Date.UTC(2091, 2, 2, 7, 0, 0)), tick, { op: "submitMode", value: "throw" }, at(Date.UTC(2091, 2, 3, 6, 0, 5)), tick,
      { op: "submitMode", value: "ok" }, at(Date.UTC(2091, 2, 3, 6, 1, 5)), tick,
    ],
  }),
};

// A week of invented schedules, ticked at uneven steps with outcomes that come back at random.
const zones = ["Europe/Istanbul", "America/New_York", "Australia/Lord_Howe", "Europe/London"];
const schedules = ["*/17 * * * *", "0 */3 * * *", "30 2 * * *", "15 9 * * MON-FRI", "0 0 * * 0", "45 23 L * *", "0 12 * * 3#1", "5,35 8-10 * * *"];
for (let seed = 1; seed <= 4; seed++) {
  const next = random(seed);
  const int = (low: number, high: number) => low + Math.floor(next() * (high - low + 1));
  // The week of one of the zone's clock changes.
  const from = [Date.UTC(2091, 2, 20), Date.UTC(2091, 2, 6), Date.UTC(2091, 8, 28), Date.UTC(2091, 9, 24)][seed - 1]!;
  const triggers = Array.from({ length: 5 }, (_, i) => cron(`job${i}`, schedules[int(0, schedules.length - 1)]!, `work ${int(0, 2)}`, next() < 0.3 ? int(1, 7200) : undefined));
  const steps: Json[] = [start];
  let t = from;
  let submitted = 0;
  while (t < from + 7 * 24 * HOUR) {
    t += next() < 0.9 ? int(20_000, 30 * MIN) : int(HOUR, 9 * HOUR);
    steps.push(at(t), tick);
    submitted += 1;
    if (next() < 0.5) steps.push({ op: "settle", task: `task_${int(1, submitted)}`, event: ["completed", "failed", "cancelled"][int(0, 2)]! });
    if (next() < 0.05) steps.push({ op: "submitMode", value: ["ok", "throw", "failed"][int(0, 2)]! });
  }
  worlds[`a week of invented schedules ${seed}`] = base({ start: from, timezone: zones[seed - 1], triggers, steps });
}

for (const [name, world] of Object.entries(worlds)) {
  const clean = JSON.parse(JSON.stringify(world));
  await rec.caseAsync(name, "world", clean, () => run(clean).then((r) => JSON.parse(JSON.stringify(r))));
}
rec.write();
