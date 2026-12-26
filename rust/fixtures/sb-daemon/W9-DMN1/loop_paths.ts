// Records random worlds of the original heartbeat loop: restarts on one database, consolidation,
// deployment checks after a settled task, the agent core, both budget walls, file bursts and
// failing writes. `SB_SEED` and `SB_COUNT` make other worlds.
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

import { FileWatchTrigger } from "../../../../src/daemon/triggers/file-watch-trigger.js";
import { UnifiedBudgetManager } from "../../../../src/budget/unified-budget-manager.js";
import * as logging from "../../../../src/utils/logger.js";
const rec = recorder("W9-DMN1");
const shared: any = logging.createLogger("debug", "/dev/null");
for (const t of shared.transports) t.silent = true;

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

let timers: { due: number; id: number; fn: () => void }[] = []; let tid = 0;
const realSet = globalThis.setTimeout;
(globalThis as any).setTimeout = (fn: () => void, ms: number) => { const id = ++tid; const d = Math.trunc(Number(ms)); timers.push({ due: clock + (d >= 1 && d <= 2147483647 ? d : 1), id, fn }); return { id, unref() { return this; }, ref() { return this; } }; };
(globalThis as any).clearTimeout = (h: any) => { timers = timers.filter((t) => t.id !== h?.id); };
const micro = async () => { for (let i = 0; i < 60; i++) await null; };
const flush = micro;
const advance = async (to: number) => { await micro(); const old = tid; for (;;) { const due = timers.filter((t) => t.due < to || (t.due === to && t.id <= old)).sort((a, b) => a.due - b.due || a.id - b.id)[0]; if (!due) break; timers = timers.filter((t) => t !== due); clock = Math.max(clock, due.due); due.fn(); await micro(); } clock = to; await micro(); };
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
    getState: () => (flags.disabled ? "disabled" : flags.paused ? "paused" : "active"),
    ...(flags.throwDispose !== undefined ? { dispose: async () => { if (flags.throwDispose) throw new Error(flags.throwDispose); } } : {}),
  };
}

async function run(world: Json) {
  clock = world.start; timers = [];
  ProviderHealthRegistry.resetInstance();
  const folder = mkdtempSync(join(tmpdir(), "sb-dmn-"));
  const storage = new DaemonStorage(join(folder, "daemon.db"));
  storage.initialize();

  let trace: Json = { events: [], logs: [], submits: [] };
  const memory: Json = { entries: [], config: { ...(world.unified ?? {}) }, held: [] };
  const out: Json[] = [];
  const watched: any[] = [];
  for (const life of world.lives as Json[]) {
  timers = [];
  const listeners = new Map<string, Set<(id: string) => void>>();
  const bus = {
    emit: (name: string, payload: Json) => { trace.events.push({ name, payload }); },
    on: () => {}, off: () => {},
  };
  const logger: any = shared;
  for (const level of ["debug", "info", "warn", "error"]) {
    // The log file sorts a line's keys, so they are recorded sorted.
    logger[level] = (message: string, meta?: Json) => { trace.logs.push(Object.fromEntries(Object.entries({ level, message, ...(meta ?? {}) }).sort(([a], [b]) => (a < b ? -1 : 1)))); return logger; };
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
    heartbeat: { intervalMs: world.intervalMs, heartbeatFile: "HEARTBEAT.md", idlePause: world.idlePause },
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
  const files = new Map<string, any>();
  for (const def of life.triggers as Json[]) {
    if (def.type === "cron") {
      registry.register(new CronTrigger({ name: def.name, description: def.action, type: "cron", cooldownSeconds: def.cooldown }, def.cron, world.timezone));
    } else if (def.type === "checklist") {
      registry.register(new ChecklistTrigger(def as any, world.timezone));
    } else if (def.type === "webhook") {
      const hook = new WebhookTrigger(def.name, def.action, def.cooldown);
      webhooks.set(def.name, hook);
      registry.register(hook);
    } else if (def.type === "watch") {
      const w: any = new FileWatchTrigger({ ...def, type: "file-watch", path: "/nowhere-at-all" } as any);
      watched.push(w.watcher.close.bind(w.watcher));
      w.watcher.close = async () => { logger.debug("<closed " + def.name + ">"); };
      files.set(def.name, w); registry.register(w);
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

  const say = (t: string) => { logger.debug("<" + t + ">"); };
  if (world.recorder) queue.setProjectHistoryRecorder(((input: Json) => { say("recorded " + JSON.stringify(input)); if (world.recorder === "throw") throw new Error("no history"); return undefined; }) as any);
  if (world.unified) {
    const sum = (since: number, f: (e: Json) => boolean = () => true) => memory.entries.filter((e: Json) => e.timestamp >= since && f(e)).reduce((a: number, e: Json) => a + e.costUsd, 0);
    const wallet: any = {
      insertBudgetEntry: (e: Json) => memory.entries.push(e), insertBudgetEntryWithAgent: (e: Json) => memory.entries.push(e), insertBudgetEntryWithSource: (e: Json) => memory.entries.push(e),
      sumBudgetSince: (s: number) => sum(s), sumBudgetForSource: (src: string, s: number) => sum(s, (e) => e.source === src), sumBudgetSinceForAgent: () => 0,
      sumBudgetBySource: (s: number) => { const o: Json = {}; for (const e of memory.entries) if (e.timestamp >= s) o[e.source] = (o[e.source] ?? 0) + e.costUsd; return o; },
      getDailyHistory: () => [], getBudgetConfig: (k: string) => memory.config[k], setBudgetConfig: (k: string, v: string) => { memory.config[k] = v; }, getAllBudgetConfig: () => ({ ...memory.config }),
      listBudgetReservations: () => memory.held,
    };
    const manager = new UnifiedBudgetManager(wallet, { emit: (name: string) => { trace.events.push({ name }); } } as any, {});
    loop.setUnifiedBudgetManager(manager);
    (life as any).manager = manager;
  }
  const modes: Json = { engine: "completed", core: "ok", deploy: "ready" };
  const gates: Json = {};
  const hang = (who: string) => new Promise<string>((done) => { gates[who] = done; });
  if (world.idleMinutes !== undefined) loop.setConsolidationEngine({ runCycle: async (signal: AbortSignal) => {
    say("engine"); let mode = modes.engine; if (mode === "hang") { mode = await hang("engine"); say("engine aborted " + signal.aborted); }
    if (mode === "throw") throw new Error("engine broke"); return { status: mode, processed: 3, remaining: 1, clustersFound: 2, costUsd: 0.25 };
  } }, { idleMinutes: world.idleMinutes });
  if (world.core) loop.setAgentCore({ tick: async () => { say("core"); let mode = modes.core; if (mode === "hang") mode = await hang("core"); if (mode === "throw") throw new Error("core broke"); }, onUserActivity: (c?: string) => say("core user " + c) } as any);
  if (world.deploy) loop.setDeployTrigger({ triggerReadinessCheck: async () => { say("deploy"); let mode = modes.deploy; if (mode === "hang") mode = await hang("deploy"); if (mode === "throw") throw new Error("deploy broke"); return { ready: mode === "ready" }; } });

  for (const step of life.steps as Json[]) {
    trace = { events: [], logs: [], submits: [] };
    try { switch (step.op) {
      case "wait": await advance(clock + step.ms); break;
      case "file": files.get(step.name)!.handleEvent(step.path, step.kind); break;
      case "fileError": files.get(step.name)!.watcher.emit("error", new Error(step.message)); break;
      case "states": trace.outcome = registry.getAll().map((t) => [t.metadata.name, t.getState(), t.metadata.description, t.metadata.cooldownSeconds ?? null, t.getNextRun()?.getTime() ?? null, loop.getCircuitBreaker(t.metadata.name)?.getState() ?? null]); break;
      case "reset": loop.getCircuitBreaker(step.name)?.reset(); break;
      case "mode": modes[step.who] = step.value; break;
      case "release": { const g = gates[step.who]; delete gates[step.who]; g?.(step.value); break; }
      case "user": loop.onUserActivity(step.chat); break;
      case "userTask": tasks.set(step.task, { id: step.task, status: "completed", origin: step.origin }); break;
      case "settled": loop.onTaskSettled(step.task); break;
      case "hold": memory.held.push({ id: "h" + memory.held.length, source: step.source, sourceId: null, estimateUsd: step.usd, chargedUsd: 0, ownerPid: 1, createdAt: clock, lastActivityAt: null, reconciledAt: null }); break;
      case "unhold": memory.held.length = 0; break;
      case "wallet": (life as any).manager?.recordCost(step.usd, step.source, {}); break;
      case "sql": { const side = new Database(join(folder, "daemon.db")); try { side.exec(step.sql); } finally { side.close(); } break; }
      case "decide": { const p = queue.getPending(); const id = p[step.index]?.id ?? "nobody"; trace.outcome = step.deny ? queue.deny(id, step.by) : queue.approve(id, step.by); break; }
      case "expire": queue.expireStale(); break;
      case "enqueueUrgent": queue.enqueue(step.tool, step.params, step.trigger, step.urgency); break;
      case "pending": trace.outcome = [queue.getPending(), queue.getAuditLog(step.limit)]; break;
      case "start": loop.start(); break;
      case "stop": loop.stop(); break;
      case "shutdown": await loop.shutdown(); break;
      case "at": await advance(step.t); break;
      case "tick": void loop.tick().catch((e: Error) => say("tick failed " + e.message)); break;
      case "fire": trace.outcome = loop.fireNow(step.name); break;
      case "settle": {
        if (step.task === "last") step.task = `task_${made}`;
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
    } } catch (error) { trace.thrown = (error as Error).message; }
    await flush();
    out.push(mask(trace));
  }
  try { loop.stop(); } catch {}
  if (life.end === "shutdown") await loop.shutdown().catch(() => {});
  }
  for (const close of watched) await close();
  storage.close();

  const db = new Database(join(folder, "daemon.db"), { readonly: true });
  const rows: Json = {
    circuit: db.prepare("SELECT * FROM circuit_breaker_state ORDER BY trigger_name").all(),
    state: db.prepare("SELECT * FROM daemon_state ORDER BY key").all(),
    fires: (() => { try { return db.prepare("SELECT * FROM trigger_fire_history ORDER BY id").all(); } catch { return []; } })(),
    approvals: db.prepare("SELECT tool_name, params, trigger_name, status, created_at, decided_at, decided_by, expires_at FROM approval_queue ORDER BY created_at, tool_name").all(),
    audit: db.prepare("SELECT tool_name, params_summary, decision, decided_by, trigger_name, timestamp FROM audit_log ORDER BY id").all(),
  };
  db.close();
  rmSync(folder, { recursive: true, force: true });
  return { steps: out, rows: mask(rows) };
}

const KEYS = ["dailyLimitUsd", "monthlyLimitUsd", "subLimits.daemonDailyUsd"];
const MIN = 60_000, HOUR = 60 * MIN;
const seed = Number(process.env.SB_SEED ?? 1);
const next = random(seed);
const int = (a: number, b: number) => a + Math.floor(next() * (b - a + 1));
const pick = <T>(l: T[]): T => l[int(0, l.length - 1)]!;
const maybe = (p: number) => next() < p;
const zones = ["UTC", "America/New_York", "Pacific/Chatham", "Asia/Kathmandu", "Africa/Cairo"];
const exprs = ["* * * * *", "*/5 * * * *", "0 * * * *", "30 9 * * *", "0 0 * * MON", "*/20 * * * * *", "0 2 * * SUN#2", "2091-03-01T10:00:00", "15,45 */2 * * *"];
const sqls = (() => { const out: string[] = []; for (const [t, w] of [["trigger_fire_history", "INSERT"], ["trigger_fire_history", "DELETE"], ["daemon_state", "INSERT"], ["daemon_state", "UPDATE"], ["circuit_breaker_state", "INSERT"], ["circuit_breaker_state", "UPDATE"], ["audit_log", "INSERT"], ["approval_queue", "UPDATE"], ["approval_queue", "DELETE"], ["budget_entries", "DELETE"], ["approval_queue", "INSERT"]]) out.push(`CREATE TRIGGER IF NOT EXISTS no_${t}_${w} BEFORE ${w} ON ${t} BEGIN SELECT RAISE(ABORT, 'no ${w} in ${t}'); END`); return out; })();
const undo = sqls.map((q) => `DROP TRIGGER IF EXISTS ${q.split(" ")[5]}`);
const other = [
  ...["[1,2]", "null", '"x"', "{bad", "{}", "", "7", '{"lastChecked":5}', '{"lastChecked":"-7"}', '{"lastChecked":"3822019200000.7"}', '{"lastChecked":" 3822019200000 ","constructor":"a"}', '{"lastChecked":"0x10","2":"b","1":"a"}', '{"lastChecked":"3822019200000","__proto__":"x"}'].map((v) => `UPDATE daemon_state SET value='${v}' WHERE key LIKE 'trigger_state:%'`),
  "UPDATE circuit_breaker_state SET state='OPEN', last_failure_time=NULL, cooldown_ms=60000", "UPDATE circuit_breaker_state SET state='HALF_OPEN', consecutive_failures=7", "UPDATE circuit_breaker_state SET cooldown_ms=1", "UPDATE circuit_breaker_state SET state='OPEN', last_failure_time=3822100000000",
  "UPDATE approval_queue SET params='{nope'", "UPDATE approval_queue SET expires_at=expires_at-3600001", "UPDATE approval_queue SET expires_at=expires_at-3600000", "UPDATE approval_queue SET created_at=created_at-900000000",
  "INSERT INTO budget_entries (cost_usd, timestamp) VALUES (3, 5)", "INSERT INTO trigger_fire_history (trigger_name, result, timestamp) VALUES ('old', 'success', 5)",
  "DROP TABLE trigger_fire_history", "DROP TABLE notification_history",
];
const texts = ["tidy", "tidy", "weiß 🔴 größer", "a, b", "report (daily)"];
const trigger = (i: number): Json => {
  const cooldown = maybe(0.3) ? { cooldown: pick([0, 1, 60, 90.5, 3600, -5]) } : {};
  const name = `t${i}`; const action = pick(texts);
  switch (int(0, 6)) {
    case 0: case 1: return { type: "cron", name, cron: pick(exprs), action, ...cooldown };
    case 2: return { type: "checklist", name, action, ...cooldown, items: Array.from({ length: int(0, 4) }, () => ({ text: pick([...texts, "constructor", "__proto__", ""]), priority: pick(["high", "medium", "low"]), checked: maybe(0.2), ...(maybe(0.5) ? { schedule: pick([...exprs, ""]) } : {}), ...(maybe(0.2) ? { multilineDescription: "more\nlines" } : {}) })) };
    case 3: return { type: "webhook", name, action, ...cooldown };
    case 4: return { type: "watch", name, action, ...cooldown, ...(maybe(0.4) ? { pattern: pick(["*.cs", "[a-c]*", "!*.meta", "{a,b}.txt", "**/*.cs", ""]) } : {}), ...(maybe(0.6) ? { debounce: pick([0, 250, 1000, 3000]) } : {}), ...(maybe(0.3) ? { recursive: maybe(0.5) } : {}), ...(maybe(0.3) ? { ignore: ["*.meta"] } : {}) };
    default: return { type: "fake", name, kind: pick(["cron", "file-watch", "webhook", "checklist", "deploy", "deploy"]), action, ...cooldown, ...(maybe(0.3) ? { flags: { throwDispose: pick(["", "stuck"]) } } : {}) };
  }
};
const count = Number(process.env.SB_COUNT ?? 60);
for (let w = 0; w < count; w++) {
  const timed = maybe(0.4);
  let t = pick([BASE, Date.UTC(2091, 2, 11, 5), Date.UTC(2091, 3, 26, 20)]); const from = t;
  let made = 0;
  const lives = Array.from({ length: pick([1, 1, 2, 3]) }, () => {
    const triggers = Array.from({ length: int(0, 5) }, (_, i) => trigger(i));
    const names = triggers.map((d) => d.name).concat("ghost");
    const of = (type: string) => triggers.filter((d) => d.type === type).map((d) => d.name);
    const steps: Json[] = maybe(0.95) ? [{ op: "start" }] : [];
    const hooks = of("webhook"), files = of("watch"), fakes = of("fake");
    for (let k = int(5, 45); k > 0; k--) {
      const tick = () => { if (timed) { const ms = int(100, 6000); t += ms; steps.push({ op: "wait", ms }); } else { t += pick([20_000, MIN, MIN, 5 * MIN, 17 * MIN + 333, HOUR, 5 * HOUR, 26 * HOUR]); steps.push({ op: "at", t }, { op: "tick" }); } };
      tick();
      const c = int(0, 31);
      if (c < 5) steps.push({ op: "settle", task: maybe(0.7) ? "last" : `task_${int(1, 8)}`, event: pick(["completed", "failed", "failed", "cancelled"]) });
      else if (c < 7 && hooks.length) steps.push({ op: "push", name: pick(hooks), action: pick(texts), ...(maybe(0.5) ? { source: pick(["ci", ""]) } : {}) });
      else if (c < 11 && files.length) { const n = maybe(0.06) ? 230 : int(1, 4); const name = pick(files); for (let q = 0; q < n; q++) steps.push({ op: "file", name, path: n > 100 ? `/p/f${q}.cs` : pick(["/p/a.cs", "b.txt", "/p/q/c.meta", "/p/.hid", "/p/dir/", "a b.cs"]), kind: pick(["add", "change", "unlink"]) }); if (!timed) { t += 4000; steps.push({ op: "at", t }); } }
      else if (c === 11 && files.length) steps.push({ op: "fileError", name: pick(files), message: pick(["ENOSPC", "EPERM"]) });
      else if (c < 14 && fakes.length) steps.push({ op: "flag", name: pick(fakes), ...pick([{ flag: "due", value: false }, { flag: "due", value: true }, { flag: "throwShouldFire", value: pick(["", "bad look"]) }, { flag: "throwOnFired", value: pick(["", "bad fire"]) }, { flag: "throwOnSubmitFailed", value: pick(["", "bad back"]) }, { flag: "disabled", value: maybe(0.4) }]) });
      else if (c === 14) steps.push({ op: "submitMode", value: pick(["ok", "ok", "throw", "failed"]) });
      else if (c === 15) steps.push({ op: "foreground", value: maybe(0.4) });
      else if (c === 16) steps.push({ op: "spend", usd: pick([0.1, 0.35, 0.78, 0.805, 1, 9.995]), name: "t0" });
      else if (c === 17) steps.push({ op: "providers", down: maybe(0.4) });
      else if (c === 18) steps.push({ op: "enqueueUrgent", tool: pick(["shell_exec", "日本 tool"]), params: pick([{}, { a: 1.5, b: null, c: ["x"] }, { text: "é🔴".repeat(int(60, 70)) }, { "2": 1, "1": 2 }]), ...(maybe(0.6) ? { trigger: pick(["t0", ""]) } : {}), ...(maybe(0.5) ? { urgency: pick(["low", "high", "critical"]) } : {}) });
      else if (c === 19) steps.push({ op: "decide", index: int(0, 1), deny: maybe(0.5), ...(maybe(0.7) ? { by: pick(["ada", ""]) } : {}) }, { op: "pending", ...(maybe(0.5) ? { limit: 2 } : {}) });
      else if (c < 22) steps.push({ op: "fire", name: pick(names) }, { op: "states" });
      else if (c === 22) steps.push({ op: "user", ...(maybe(0.5) ? { chat: "chat-1" } : {}) });
      else if (c === 23) { const who = pick(["engine", "core", "deploy"]); steps.push({ op: "mode", who, value: pick(who === "engine" ? ["completed", "interrupted", "failed", "throw", "hang", "hang"] : who === "core" ? ["ok", "throw", "hang", "hang"] : ["ready", "no", "throw", "hang"]) }); }
      else if (c < 26) { const who = pick(["engine", "core", "core", "deploy"]); steps.push({ op: "release", who, value: pick(who === "engine" ? ["completed", "interrupted", "throw"] : ["ready", "ok", "throw"]) }); }
      else if (c === 26) steps.push({ op: "userTask", task: "u1", ...(maybe(0.5) ? { origin: pick(["user", "daemon"]) } : {}) }, { op: "settled", task: pick(["u1", "u1", "nobody", "task_1"]) }, ...(maybe(0.3) ? [{ op: "settled", task: "u1" }] : []));
      else if (c === 27) steps.push(pick([{ op: "hold", source: pick(["daemon", "chat"]), usd: pick([0.5, 2, 6]) }, { op: "unhold" }, { op: "wallet", source: pick(["daemon", "chat"]), usd: pick([0.4, 1.005, 3]) }, { op: "wallet", source: "daemon", usd: 0.7 }]));
      else if (c === 28) steps.push(pick([{ op: "stop" }, { op: "start" }]), ...(maybe(0.6) ? [{ op: "start" }] : []));
      else if (c === 29 && maybe(0.8)) { const q = int(0, sqls.length - 1); steps.push({ op: "sql", sql: sqls[q]! }); tick(); if (maybe(0.7)) steps.push({ op: "sql", sql: undo[q]! }); }
      else if (c === 30) steps.push({ op: "sql", sql: pick(other) });
      else if (c === 31) steps.push(pick([{ op: "status" }, { op: "reset", name: pick(names) }, { op: "expire" }]));
    }
    steps.push({ op: "states" }, { op: "status" });
    if (maybe(0.4)) steps.push({ op: "shutdown" }, { op: "states" }, { op: "settle", task: "task_1", event: "failed" }, { op: "start" }, { op: "tick" });
    return { triggers, steps, end: maybe(0.5) ? "shutdown" : "crash" };
  });
  const world: Json = {
    start: from, intervalMs: timed ? pick([1000, 1500, 5000]) : 2_000_000_000, timezone: pick(zones), idlePause: maybe(0.4), approvalTimeoutMin: pick([0, 5, 30]), warnPct: pick([0.8, 0.5, 0.04, 0]),
    ...(maybe(0.7) ? { dailyBudgetUsd: pick([0, 1, 10, 2.5]) } : {}), baseCooldownMs: pick([1000, MIN, 5 * MIN]), maxCooldownMs: pick([MIN, 60 * MIN]), failureThreshold: int(1, 3), retentionDays: pick([1, 30]), dedupWindowMs: pick([0, MIN, 5 * MIN]),
    ...(maybe(0.4) ? { unified: { ...(maybe(0.7) ? { [KEYS[0]!]: pick(["1", "5", "0"]) } : {}), ...(maybe(0.5) ? { [KEYS[1]!]: pick(["5", "2"]) } : {}), ...(maybe(0.7) ? { [KEYS[2]!]: pick(["1", "0.5", "3"]) } : {}) } } : {}),
    ...(maybe(0.4) ? { idleMinutes: pick([0, 0.01, 1, 30]) } : {}), ...(maybe(0.4) ? { core: true } : {}), ...(maybe(0.4) ? { deploy: true } : {}), ...(maybe(0.3) ? { recorder: pick(["ok", "throw"]) } : {}), lives,
  };
  const clean = JSON.parse(JSON.stringify(world));
  await rec.caseAsync(`world ${w}`, "world", clean, () => run(JSON.parse(JSON.stringify(clean))).then((x) => JSON.parse(JSON.stringify(x))));
}
// A consolidation the user interrupts, which random worlds seldom line up.
const interrupted = {
  start: BASE, intervalMs: 2_000_000_000, timezone: "UTC", idlePause: false, approvalTimeoutMin: 5, warnPct: 0.8,
  baseCooldownMs: MIN, maxCooldownMs: MIN, failureThreshold: 2, retentionDays: 30, dedupWindowMs: 0, idleMinutes: 1,
  lives: [{ triggers: [], end: "shutdown", steps: [
    { op: "start" }, { op: "mode", who: "engine", value: "hang" },
    { op: "at", t: BASE + 5 * MIN }, { op: "tick" }, { op: "at", t: BASE + 6 * MIN }, { op: "tick" },
    { op: "user", chat: "chat-1" }, { op: "release", who: "engine", value: "interrupted" },
    { op: "at", t: BASE + 20 * MIN }, { op: "tick" }, { op: "stop" }, { op: "release", who: "engine", value: "completed" },
  ] }],
};
await rec.caseAsync("an interrupted consolidation", "world", interrupted, () => run(JSON.parse(JSON.stringify(interrupted))).then((x) => JSON.parse(JSON.stringify(x))));
rec.write();
process.exit(0);
