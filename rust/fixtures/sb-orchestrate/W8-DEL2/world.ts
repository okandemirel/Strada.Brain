// The original AgentManager in a world of its own: a virtual clock, the real registry, ledger and
// agent memories, and an Orchestrator whose work is replaced by a stand-in that writes down every
// call. A scenario is a list of steps; what comes back is the trace of calls, events, sends, log
// lines and rows, each stamped with the milliseconds since the scenario started.
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import Database from "better-sqlite3";

const realImmediate = setImmediate;
const realTimeout = setTimeout;
const T0 = 1_790_000_000_000;
let now = T0;
let order = 0;
const timers = new Map<number, { at: number; seq: number; every?: number; run: () => void }>();
let timerId = 0;
const arm = (run: () => void, ms: number, every?: number) => {
  const id = ++timerId;
  const wait = ms >= 1 && ms <= 2 ** 31 - 1 ? Math.floor(ms) : 1;
  timers.set(id, { at: now + wait, seq: ++order, every: every === undefined ? undefined : wait, run });
  return { id, unref() { return this; }, ref() { return this; } };
};
globalThis.setTimeout = ((run: (...a: unknown[]) => void, ms = 0, ...args: unknown[]) => arm(() => run(...args), ms)) as never;
globalThis.setInterval = ((run: () => void, ms = 0) => arm(run, ms, ms)) as never;
const disarm = (handle?: { id: number }) => { if (handle) timers.delete(handle.id); };
globalThis.clearTimeout = disarm as never;
globalThis.clearInterval = disarm as never;
Date.now = () => now;

const tick = () => new Promise((r) => realImmediate(r));
/** File work of a memory is real: a turn of the loop is waited for until none is under way. */
const busy = () => process.getActiveResourcesInfo().some((kind) => /^(FSReq|FileHandle|ZlibRequest)/.test(kind) && kind !== "FileHandle");
const breathe = async () => {
  for (let quiet = 0; quiet < 20; ) {
    await tick();
    quiet = busy() ? 0 : quiet + 1;
  }
};

/** Time passes: every timer due by then fires, in (time, arming) order. */
async function advance(ms: number) {
  const until = now + ms;
  for (;;) {
    await breathe();
    let next: [number, { at: number; seq: number; every?: number; run: () => void }] | undefined;
    for (const entry of timers) {
      if (entry[1].at > until) continue;
      if (!next || entry[1].at < next[1].at || (entry[1].at === next[1].at && entry[1].seq < next[1].seq)) next = entry;
    }
    if (!next) break;
    const [id, timer] = next;
    now = timer.at;
    if (timer.every === undefined) timers.delete(id);
    else timers.set(id, { ...timer, at: now + timer.every, seq: ++order });
    timer.run();
  }
  now = until;
}

/** Calls under way, and those of them that wait at a gate the scenario holds. */
let unsettled = 0;
let waiting: { which: string; gate: Deferred }[] = [];
/** A step is over once every call has settled or waits at a gate: a memory opens and closes with
 * real file work, so this is a state to wait for, never a time. */
async function settle() {
  for (let i = 0; unsettled > waiting.length && i < 60_000; i++) await new Promise((r) => realTimeout(r, 1));
  await advance(1);
}
/** What a call came to is written in the tick it settles in, as the port's side does. */
const track = <T>(promise: Promise<T>, counted: boolean, done: (value: T) => void, failed: (error: unknown) => void) => {
  unsettled += 1;
  let over = false;
  const written = promise.then(
    (value) => { over = true; unsettled -= 1; done(value); },
    (error) => { over = true; unsettled -= 1; failed(error); },
  );
  if (counted) void (async () => { let n = 0; for (; !over && n < 1000; n++) await undefined; say(`ticks ${n}`); })();
  return written;
};

const { createLogger, getLoggerSafe, getLogRingBuffer } = await import("../../../../src/utils/logger.js");
const { DaemonStorage } = await import("../../../../src/daemon/daemon-storage.js");
const { AgentBudgetTracker } = await import("../../../../src/agents/multi/agent-budget-tracker.js");
const { AgentRegistry } = await import("../../../../src/agents/multi/agent-registry.js");
const { AgentManager } = await import("../../../../src/agents/multi/agent-manager.js");
const { Orchestrator } = await import("../../../../src/agents/orchestrator.js");
const { UnifiedBudgetManager } = await import("../../../../src/budget/unified-budget-manager.js");

export function quietLog(path: string) {
  for (const transport of createLogger("info", path).transports) if (transport.constructor.name === "Console") transport.silent = true;
}

// ─── the trace ───────────────────────────────────────────────────────────────
let trace: string[] = [];
let marks = 0;
const ids = new Map<string, string>();
const label = (id: string) => {
  if (!ids.has(id)) ids.set(id, `agent#${ids.size + 1}`);
  return ids.get(id)!;
};
const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;
const masked = (text: string) => text.replace(UUID, (id) => label(id));
const LOGGED = /AgentManager|Agent memory|Buffered burst|dropped-message|eviction guard|queue\/burst|memory-count|configured cap|^\[AgentDBMemory\] (Shutting down|Initializing)|AgentDBMemory\] Re-embed/;
let mark = 0;
let at0 = T0;
const push = (line: string) => trace.push(`@${now - at0} ${masked(line)}`);
/** The log lines written since the last look, into the trace. */
function drain() {
  const entries = getLogRingBuffer();
  const from = entries.findLastIndex((e) => e.message === `--mark ${mark}`);
  for (const e of entries.slice(from + 1)) {
    if (!LOGGED.test(e.message)) continue;
    const meta = e.meta ? { ...e.meta } : undefined;
    if (meta) { delete (meta as Record<string, unknown>).dbPath; delete (meta as Record<string, unknown>).stack; }
    trace.push(`log ${e.level} ${masked(e.message)}${e.message.startsWith("[AgentDBMemory]") ? "" : ` ${masked(JSON.stringify(meta ?? {}))}`}`);
  }
  mark = ++marks;
  getLoggerSafe().info(`--mark ${mark}`);
}
const say = (line: string) => { drain(); push(line); };

// ─── the orchestrator stand-in ───────────────────────────────────────────────
type Deferred = { promise: Promise<void>; resolve: () => void };
const deferred = (): Deferred => { let resolve!: () => void; const promise = new Promise<void>((r) => { resolve = r; }); return { promise, resolve }; };
let held = { handle: false, submit: false, dispose: false };
const hold = (which: "handle" | "submit" | "dispose") => {
  if (!held[which]) return undefined;
  const gate = deferred();
  waiting.push({ which, gate });
  return gate.promise;
};
let orchestrators: object[] = [];
/** The usage each request reports before it ends. */
let reports: Record<string, unknown> | undefined;
const names = new WeakMap<object, string>();
const nameOf = (o: object) => names.get(o) ?? "orch#?";
const proto = Orchestrator.prototype as unknown as Record<string, (this: any, ...args: any[]) => unknown>;
const rebuild = proto["rebuildBaseSystemPrompt"]!;
proto["rebuildBaseSystemPrompt"] = function (this: any) {
  if (!names.has(this)) { orchestrators.push(this); names.set(this, `orch#${orchestrators.length}`); say(`construct ${nameOf(this)}`); }
  return rebuild.call(this);
};
for (const method of ["setUnifiedBudgetManager", "setWorkspaceBus", "setMonitorLifecycle", "setGoalStorage", "setTaskCheckpointStore", "setCommandGate", "setFrameworkPromptGenerator"]) {
  proto[method] = function (this: any) { say(`${nameOf(this)}.${method}`); };
}
proto["addTool"] = function (this: any, tool: { name: string }) { say(`${nameOf(this)}.addTool ${tool.name}`); };
proto["cleanupSessions"] = function (this: any) { say(`${nameOf(this)}.cleanupSessions`); };
proto["dispose"] = function (this: any) {
  say(`${nameOf(this)}.dispose`);
  return hold("dispose")?.then(() => say(`${nameOf(this)}.disposed`)) ?? Promise.resolve();
};
proto["handleMessage"] = async function (this: any, msg: { text: string; chatId: string }) {
  say(`${nameOf(this)}.handleMessage ${msg.chatId} ${JSON.stringify(msg.text)}`);
  await hold("handle");
  if (reports) this.onUsage(reports);
};

// ─── a scenario ──────────────────────────────────────────────────────────────
export type Config = {
  maxConcurrent?: number; idleTimeoutMs?: number; maxMemoryEntries?: number; defaultBudgetUsd?: number;
  burstWindowMs?: number; maxBurst?: number; submitter?: "none" | "yes"; embedding?: boolean;
};
export type Step = Record<string, any>;
export type Scenario = { name: string; config?: Config; steps: Step[] };

export async function run(scenario: Scenario, index: number, scratch: string) {
  now = T0;
  at0 = T0;
  timers.clear();
  trace = [];
  ids.clear();
  orchestrators = [];
  reports = undefined;
  waiting = [];
  unsettled = 0;
  held = { handle: false, submit: false, dispose: false };
  drain();
  trace = [];
  const config = scenario.config ?? {};
  const base = join(scratch, `scenario-${index}`);
  mkdirSync(base, { recursive: true });
  const storage = new DaemonStorage(join(base, "daemon.db"));
  storage.initialize();
  const budgetTracker = new AgentBudgetTracker(storage);
  budgetTracker.initialize();
  storage.migrateBudgetSource();
  const db = new Database(":memory:");
  const registry = new AgentRegistry(db);
  registry.initialize();

  let sendFails = false;
  let listThrows = false;
  let tasks: { chatId: string; channelType: string; conversationId?: string; agent?: number }[] = [];
  const channel = {
    name: "cli",
    sendText: async (chatId: string, text: string) => {
      say(`send ${chatId} ${JSON.stringify(text)}`);
      if (sendFails) throw new Error("the channel is closed");
    },
    sendMarkdown: async () => {},
  };
  let raiseCapTo: number | undefined;
  const eventBus = {
    emit: (name: string, payload: Record<string, unknown>) => {
      say(`event ${name} ${JSON.stringify({ ...payload, timestamp: (payload.timestamp as number) - at0 })}`);
      if (name === "agent:budget_exceeded" && raiseCapTo !== undefined) manager.setBudgetCap(payload.agentId as never, raiseCapTo);
    },
  };
  const provider = (text: string[]) => {
    say(`embed ${text.length} ${JSON.stringify(text)}`);
    return Promise.resolve(text.map((t) => [t.length % 7, 1, 0.5, 0, 0, 0, 0, t.charCodeAt(0) % 5]));
  };
  const embedding = { dimensions: 8, embeddingProvider: async (t: string) => (await provider([t]))[0]!, embeddingProviderBatch: provider, embeddingProviderId: "fake:model:8" };
  let memoryManagers: any[] = [];
  const make = (withEmbedding: boolean) => {
    const manager = new AgentManager({
      config: {
        enabled: true,
        defaultBudgetUsd: config.defaultBudgetUsd ?? 5,
        maxConcurrent: config.maxConcurrent ?? 4,
        idleTimeoutMs: config.idleTimeoutMs ?? 0,
        maxMemoryEntries: config.maxMemoryEntries ?? 1000,
      },
      registry,
      budgetTracker,
      eventBus: eventBus as never,
      providerManager: {} as never,
      toolRegistry: { getAllTools: () => [], getMetadataMap: () => new Map() },
      channel: channel as never,
      projectPath: join(base, "project"),
      readOnly: false,
      requireConfirmation: false,
      stradaDeps: { coreInstalled: true } as never,
      memoryConfig: { dimensions: 8, dbBasePath: base, ...(withEmbedding ? { embedding } : {}) },
      messageBurstWindowMs: config.burstWindowMs,
      maxBurstMessages: config.maxBurst,
      sharedOrchestratorDeps: {} as never,
    });
    if (config.submitter === "yes") {
      manager.setBackgroundTaskSubmitter((msg, agent, orchestrator) => {
        say(`submit ${nameOf(orchestrator)} ${agent.id} ${agent.status} ${msg.chatId} attachments=${msg.attachments?.length ?? "-"} length=${msg.text.length} ${JSON.stringify(msg.text)}`);
        const gate = hold("submit");
        return gate && (async () => { await gate; })();
      });
    }
    return manager;
  };
  let manager = make(config.embedding === true);
  const agentId = (k: number) => [...ids.entries()].find(([, name]) => name === `agent#${k}`)?.[0] ?? "00000000-0000-0000-0000-000000000000";
  // The memory of the n-th orchestrator made.
  const memoryOf = (n: number) => (orchestrators[n - 1] as any).memoryManager;
  const usageOf = (n: number) => (orchestrators[n - 1] as any).onUsage as (u: unknown) => void;
  const pending: Promise<void>[] = [];

  for (const step of scenario.steps) {
    if (step.route) {
      const r = step.route;
      const tag = `route ${r.chat} ${JSON.stringify(r.text)}`;
      say(tag);
      const promise = track(manager.routeMessage({
        channelType: r.channel ?? "cli",
        chatId: r.chat,
        ...(r.conv === undefined ? {} : { conversationId: r.conv }),
        userId: "u",
        text: r.text,
        ...(r.attachments ? { attachments: Array.from({ length: r.attachments }, (_, i) => ({ type: "file", name: `f${i}` })) } : {}),
        timestamp: new Date(now),
      } as never), step.ticks === true,
        (value) => say(`${tag} -> ${JSON.stringify(value) ?? "undefined"}`),
        (error) => say(`${tag} !! ${(error as Error).message}`),
      );
      pending.push(promise);
      if (!step.nowait) await settle();
    } else if (step.advance !== undefined) {
      await settle();
      await advance(step.advance);
    } else if (step.settle) {
      await settle();
    } else if (step.evictIdle) {
      manager.evictIdleAgents();
      await settle();
    } else if (step.stop !== undefined) {
      const p = track(manager.stopAgent(agentId(step.stop) as never, step.force), step.ticks === true,
        () => say(`stop agent#${step.stop} done`),
        (e) => say(`stop agent#${step.stop} !! ${(e as Error).message}`),
      );
      pending.push(p);
      await settle();
    } else if (step.start !== undefined) {
      pending.push(track(manager.startAgent(agentId(step.start) as never), step.ticks === true, () => say(`start agent#${step.start} done`), (e) => say(`start !! ${(e as Error).message}`)));
      await settle();
    } else if (step.budgetCap) {
      manager.setBudgetCap(agentId(step.budgetCap[0]) as never, step.budgetCap[1]);
    } else if (step.raiseCapWhenExceeded !== undefined) {
      raiseCapTo = step.raiseCapWhenExceeded;
    } else if (step.reports) {
      const u = step.reports;
      reports = { provider: u.provider, model: u.model, inputTokens: u.input, outputTokens: u.output };
    } else if (step.ledgerRefuses) {
      storage.getDatabase()!.exec("CREATE TRIGGER ledger_refuses BEFORE INSERT ON budget_entries BEGIN SELECT RAISE(ABORT, 'database is locked'); END");
    } else if (step.usage) {
      const u = step.usage;
      usageOf(u.orch)({ provider: u.provider, model: u.model, inputTokens: u.input, outputTokens: u.output });
    } else if (step.unified) {
      const unified = new UnifiedBudgetManager(storage as never, { emit: () => {} } as never, {});
      if (step.unified.agentDefaultUsd !== undefined) unified.updateConfig({ subLimits: { agentDefaultUsd: step.unified.agentDefaultUsd } } as never);
      manager.setUnifiedBudgetManager(unified);
      say(`default cap ${manager.getDefaultAgentCapUsd()}`);
    } else if (step.workspace) {
      manager.setWorkspaceRuntime({} as never, {} as never);
    } else if (step.commands) {
      const handle = async (chatId: string, command: unknown, args: string[], userId: string, channelType: string) => {
        say(`command ${typeof command === "string" ? command : (command as { name?: string }).name} ${chatId} ${JSON.stringify(args)} ${userId} ${channelType}`);
      };
      manager.setCommandHandler({ commandGate: async () => true, handle } as never);
    } else if (step.delegation) {
      manager.setDelegationFactory((agent, depth) => {
        say(`delegation tools for ${agent} depth ${depth}`);
        return step.delegation.map((name: string) => ({ name, description: name, inputSchema: { type: "object", properties: {} }, execute: async () => ({ content: "" }) }));
      });
    } else if (step.taskManager) {
      const all = () => { say("tasks.listAll"); if (listThrows) throw new Error("the task table is locked"); return tasks.map(row); };
      const row = (t: (typeof tasks)[number]) => ({ ...t, agentId: t.agent ? agentId(t.agent) : undefined, status: "executing" });
      const view: Record<string, unknown> = {
        listActiveTasks: (chatId: string) => { say(`tasks.listActive ${chatId}`); if (listThrows) throw new Error("the task table is locked"); return tasks.filter((t) => t.chatId === chatId).map(row); },
      };
      if (step.taskManager.listAll) view.listAllActiveTasks = all;
      manager.setTaskManager(view as never);
    } else if (step.tasks) {
      tasks = step.tasks;
    } else if (step.listThrows !== undefined) {
      listThrows = step.listThrows;
    } else if (step.sendFails !== undefined) {
      sendFails = step.sendFails;
    } else if (step.hold) {
      held[step.hold as keyof typeof held] = true;
    } else if (step.release) {
      held[step.release as keyof typeof held] = false;
      const mine = waiting.filter((w) => w.which === step.release);
      waiting = waiting.filter((w) => w.which !== step.release);
      for (const w of mine) w.gate.resolve();
      await settle();
    } else if (step.notes) {
      for (let i = 0; i < step.notes.count; i++) await memoryOf(step.notes.orch).storeNote(`note number ${i} about subject s${i}`, { tags: [] });
      await advance(1);
    } else if (step.agents) {
      say(`live ${manager.getActiveCount()}`);
      for (const a of manager.getAllAgents()) {
        say(`row ${a.id} ${a.key} ${a.chatId} ${a.status} created=${a.createdAt - at0} active=${a.lastActivity - at0} cap=${a.budgetCapUsd} entries=${a.memoryEntryCount}`);
      }
      for (const a of manager.getAllAgents()) say(`live orchestrator ${a.id}: ${manager.getLiveOrchestrator(a.id) ? nameOf(manager.getLiveOrchestrator(a.id)!) : "none"}`);
    } else if (step.spend) {
      for (const r of storage.getDatabase()!.prepare("SELECT agent_id, cost_usd, source, model, tokens_in, tokens_out FROM budget_entries ORDER BY rowid").all() as Record<string, unknown>[]) {
        say(`spend ${r.agent_id} ${r.source} ${r.model} ${r.tokens_in}/${r.tokens_out} ${r.cost_usd}`);
      }
    } else if (step.shutdown) {
      say("shutdown");
      pending.push(track(manager.shutdown(), step.ticks === true, () => say("shutdown done"), (e) => say(`shutdown !! ${(e as Error).message}`)));
      await settle();
    } else if (step.restart) {
      await manager.shutdown();
      say("restart");
      manager = make(step.restart.embedding === true || config.embedding === true);
      await settle();
    } else if (step.reEmbedIdle) {
      let done = false;
      void manager.whenMemoryReEmbedIdle().then(() => { done = true; say("re-embed idle"); });
      for (let i = 0; i < 100 && !done; i++) await advance(250);
    } else {
      throw new Error(`no such step ${JSON.stringify(step)}`);
    }
  }
  drain();
  await manager.shutdown();
  await settle();
  drain();
  db.close();
  storage.close();
  return trace;
}
