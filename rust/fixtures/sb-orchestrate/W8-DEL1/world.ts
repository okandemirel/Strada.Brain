// One scenario of whole delegations of the original: the real DelegationManager, orchestrator,
// ledger, delegation log and tier router, with a provider answered in this process and a scripted
// workspace lease. The clock is virtual (it stands still while anything can run and jumps to the
// next timer otherwise), as sb-rt's `use_virtual_time` does.
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const realImmediate = setImmediate;
const T0 = 1_790_000_000_000;
const STARTED = Date.now();
let now = T0;
let order = 0;
const timers = new Map<number, { at: number; seq: number; every?: number; run: () => void }>();
let timerId = 0;
const arm = (run: () => void, ms: number, every?: number) => {
  const id = ++timerId;
  const wait = ms >= 1 ? Math.floor(ms) : 1;
  timers.set(id, { at: now + wait, seq: ++order, every: every === undefined ? undefined : wait, run });
  return { id, unref() { return this; }, ref() { return this; } };
};
globalThis.setTimeout = ((run: (...a: unknown[]) => void, ms = 0, ...args: unknown[]) => arm(() => run(...args), ms)) as never;
globalThis.setInterval = ((run: () => void, ms = 0) => arm(run, ms, ms)) as never;
const disarm = (handle?: { id: number }) => { if (handle) timers.delete(handle.id); };
globalThis.clearTimeout = disarm as never;
globalThis.clearInterval = disarm as never;
Date.now = () => now;

async function drive<T>(work: () => Promise<T>): Promise<T> {
  let settled: { value?: T; error?: unknown; done: boolean } = { done: false };
  work().then((value) => { settled = { value, done: true }; }, (error) => { settled = { error, done: true }; });
  for (;;) {
    // The database and the logger answer in real turns: give them several.
    for (let i = 0; i < 20; i++) await new Promise((resolve) => realImmediate(resolve));
    if (settled.done) break;
    let next: [number, { at: number; seq: number; every?: number; run: () => void }] | undefined;
    for (const entry of timers) {
      if (!next || entry[1].at < next[1].at || (entry[1].at === next[1].at && entry[1].seq < next[1].seq)) next = entry;
    }
    if (!next) throw new Error("the run waits for nothing");
    const [id, timer] = next;
    now = timer.at;
    if (timer.every === undefined) timers.delete(id);
    else timers.set(id, { ...timer, at: now + timer.every, seq: ++order });
    timer.run();
  }
  if ("error" in settled) throw settled.error;
  return settled.value as T;
}

// ─── the provider, answered here ─────────────────────────────────────────────
type Answer = { text?: string; status?: number; hang?: boolean; delayMs?: number; input?: number; output?: number };
let answers: Answer[] = [];
let asked: { url: string; model: string; tools: string[] }[] = [];
globalThis.fetch = (async (url: string, init: { body?: string; signal?: AbortSignal }) => {
  const body = JSON.parse(init.body ?? "{}");
  fire("asked");
  asked.push({
    url: String(url),
    model: body.model,
    tools: (body.tools ?? []).map((t: { function: { name: string } }) => t.function.name),
  });
  const answer: Answer = answers.length > 1 ? answers.shift()! : (answers[0] ?? { text: "Done." });
  if (answer.hang) {
    return new Promise((_resolve, reject) => {
      init.signal?.addEventListener("abort", () => reject(new DOMException("This operation was aborted", "AbortError")));
    });
  }
  if (answer.delayMs) await new Promise((resolve) => setTimeout(resolve, answer.delayMs));
  if (answer.status) return new Response(JSON.stringify({ error: { message: "bad request from the sink" } }), { status: answer.status });
  return new Response(
    JSON.stringify({
      choices: [{ message: { role: "assistant", content: answer.text ?? "Done." }, finish_reason: "stop" }],
      usage: { prompt_tokens: answer.input ?? 1000, completion_tokens: answer.output ?? 200, total_tokens: 1200 },
    }),
    { status: 200, headers: { "content-type": "application/json" } },
  );
}) as never;

const { createLogger } = await import("../../../../src/utils/logger.js");
const { DaemonStorage } = await import("../../../../src/daemon/daemon-storage.js");
const { AgentBudgetTracker } = await import("../../../../src/agents/multi/agent-budget-tracker.js");
const { DelegationLog } = await import("../../../../src/agents/multi/delegation/delegation-log.js");
const { DelegationManager } = await import("../../../../src/agents/multi/delegation/delegation-manager.js");
const { TierRouter } = await import("../../../../src/agents/multi/delegation/tier-router.js");
const { DEFAULT_DELEGATION_TYPES } = await import("../../../../src/agents/multi/delegation/delegation-types.js");
const { ProviderHealthRegistry } = await import("../../../../src/agents/providers/provider-health.js");

export function quietLog(path: string) {
  createLogger("error", path);
}

const tool = (name: string) => ({
  name,
  description: `The ${name} tool.`,
  inputSchema: { type: "object", properties: {} },
  execute: async () => ({ content: "ok" }),
});
let fire: (point: string) => void = () => {};
const PARENT_TOOLS = ["file_read", "file_write", "delegate_code_review", "swarm_dispatch", "grep_search"];

type Commit = { written?: string[]; conflicts?: string[]; removed?: string[]; failed?: string[]; quarantined?: number; under?: string; throws?: string };
export type Scenario = {
  name: string;
  answers?: Answer[];
  lease?: Commit;
  types?: { name: string; tier: string; timeoutMs: number; maxIterations: number }[];
  tiers?: Record<string, string>;
  maxConcurrent?: number;
  cap?: number;
  chain?: string[];
  exhaustive?: boolean;
  runBudget?: { costUsd: number; outputTokens: number };
  calls: { type: string; task?: string; context?: string; atMs?: number }[];
  cancelAtMs?: number;
  cancelBefore?: boolean;
  shutdownAtMs?: number;
  settleMs?: number;
  history?: string[];
  /** Cancels the caller or shuts the manager down from inside the seam named. */
  inject?: { at: string; how: "cancel" | "shutdown" };
  commitDelayMs?: number;
};

/** `stored`: the folder is given, and every durable write of the lease is a crash point. */
export async function run(scenario: Scenario, index: number, scratch: string, stored?: { point: (name: string) => void }) {
  const write = (name: string, effect: () => void) => {
    stored?.point(`before lease ${name}`);
    if (stored) effect();
    stored?.point(`after lease ${name}`);
  };
  // Over kept stores the clock starts at the machine's, as the port's does: each side reads how
  // old the other's rows are.
  now = stored ? STARTED : T0;
  timers.clear();
  ProviderHealthRegistry.resetInstance();
  answers = [...(scenario.answers ?? [{ text: "Done." }])];
  asked = [];
  const storage = new DaemonStorage(join(scratch, stored ? "daemon.db" : `daemon-${index}.db`));
  storage.initialize();
  const budgetTracker = new AgentBudgetTracker(storage);
  budgetTracker.initialize();
  const db = storage.getDatabase()!;
  const delegationLog = new DelegationLog(db);
  for (const status of scenario.history ?? []) {
    const id = delegationLog.start({ parentAgentId: "parent-1", subAgentId: `old-${status}`, type: "code_review", model: "m", tier: "cheap", depth: 0 });
    if (status === "timeout") delegationLog.timeout(id, { durationMs: 60_000, costUsd: 0 });
    else delegationLog.complete(id, { durationMs: 1000, costUsd: 0, resultSummary: "ok" });
    now += 1000;
  }
  const tiers = scenario.tiers ?? { local: "groq:model-local", cheap: "groq:model-cheap", standard: "groq:model-standard", premium: "groq:model-premium" };
  const tierRouter = new TierRouter(tiers as never, db);
  const events: unknown[] = [];
  const eventBus = { emit: (name: string, payload: Record<string, unknown>) => { events.push({ name, ...payload }); fire(name.slice("delegation:".length)); }, on: () => {}, off: () => {} };
  const leaseCalls: unknown[] = [];
  const workspaceLeaseManager = scenario.lease && {
    acquireLease: async (request: Record<string, unknown>) => {
      leaseCalls.push({ op: "acquire", label: request.label, forceTempCopy: request.forceTempCopy ?? false });
      fire("acquire");
      write("acquire", () => mkdirSync(join(scratch, "lease"), { recursive: true }));
      const path = join(scratch, "lease");
      return {
        id: "lease", kind: "temp-copy", sourceRoot: scratch, leaseRoot: scratch, path, createdAt: T0,
        commit: async () => {
          leaseCalls.push({ op: "commit" });
          fire("commit");
          write("commit", () => writeFileSync(join(scratch, "published.txt"), "published"));
          if (scenario.commitDelayMs) await new Promise((resolve) => setTimeout(resolve, scenario.commitDelayMs));
          const c = scenario.lease!;
          if (c.throws) throw new Error(c.throws);
          return {
            written: c.written ?? [], conflicts: c.conflicts ?? [], removed: c.removed ?? [], deleted: [], failed: c.failed ?? [],
            quarantined: c.quarantined ?? (c.conflicts ?? []).length,
            ...(c.under ? { conflictsQuarantinedUnder: c.under } : {}),
          };
        },
        release: async () => {
          leaseCalls.push({ op: "release" });
          fire("release");
          write("release", () => rmSync(join(scratch, "lease"), { recursive: true, force: true }));
        },
      };
    },
    dispose: async () => { leaseCalls.push({ op: "dispose" }); },
  };
  const types = scenario.types ?? [...DEFAULT_DELEGATION_TYPES];
  const manager = new DelegationManager({
    config: { enabled: true, maxDepth: 2, maxConcurrentPerParent: scenario.maxConcurrent ?? 3, tiers, types, verbosity: "normal" } as never,
    tierRouter,
    delegationLog,
    eventBus: eventBus as never,
    budgetTracker,
    projectPath: scratch,
    readOnly: false,
    streamingEnabled: false,
    stradaDeps: { coreInstalled: false, corePath: null, modulesInstalled: false, modulesPath: null, mcpInstalled: false, mcpPath: null, mcpVersion: null, warnings: [] } as never,
    parentTools: PARENT_TOOLS.map(tool) as never,
    toolMetadataByName: new Map(PARENT_TOOLS.map((n) => [n, { readOnly: n !== "file_write" }])) as never,
    sharedOrchestratorDeps: {},
    apiKeys: {},
    providerCredentials: { groq: { apiKey: "sink" + "-key" } },
    preferencesDbPath: join(scratch, stored ? "prefs.db" : `prefs-${index}.db`),
    providerChain: scenario.chain,
    chainIsExhaustive: scenario.exhaustive,
    workspaceLeaseManager: workspaceLeaseManager as never,
    ...(scenario.cap === undefined ? {} : { getAgentBudgetCap: () => scenario.cap }),
  } as never);

  const controller = new AbortController();
  if (scenario.cancelBefore) controller.abort();
  const parentRun = scenario.runBudget && {
    budget: {
      carveChild: () => ({ costUsd: scenario.runBudget!.costUsd, outputTokens: scenario.runBudget!.outputTokens }),
      remainingCostUsd: () => scenario.runBudget!.costUsd,
      remainingOutputTokens: () => scenario.runBudget!.outputTokens,
      debit: () => {}, inputTokensSeen: () => 0, outputTokenCap: () => scenario.runBudget!.outputTokens, raiseOutputCap: () => false,
    },
    clockView: undefined,
  };

  const outcomes: unknown[] = [];
  let shutdown: unknown;
  let injected: Promise<void> | undefined;
  let fired = false;
  fire = (point) => {
    if (fired || scenario.inject?.at !== point) return;
    fired = true;
    if (scenario.inject.how === "cancel") controller.abort();
    else injected = manager.shutdownAndReport(scenario.settleMs).then((r) => { shutdown = r; });
  };
  await drive(async () => {
    if (scenario.cancelAtMs !== undefined) setTimeout(() => controller.abort(), scenario.cancelAtMs);
    const stopping = scenario.shutdownAtMs === undefined ? undefined : new Promise<void>((resolve) => {
      setTimeout(() => { manager.shutdownAndReport(scenario.settleMs).then((r) => { shutdown = r; resolve(); }); }, scenario.shutdownAtMs);
    });
    await Promise.all(scenario.calls.map(async (call, at) => {
      try {
        const result = await manager.delegate({
          type: call.type,
          task: call.task ?? "Check the parser module.",
          context: call.context,
          parentAgentId: "parent-1" as never,
          depth: 0,
          mode: "sync",
          toolContext: { projectPath: scratch, workingDirectory: scratch, readOnly: false, signal: controller.signal, ...(parentRun ? { parentRun } : {}) } as never,
        });
        const { workerResult: _worker, ...rest } = result;
        outcomes[at] = { ok: rest };
      } catch (error) {
        outcomes[at] = { err: (error as Error).message };
      }
    }));
    await stopping;
    await injected;
  });
  fire = () => {};

  const rows = db.prepare("SELECT parent_agent_id, sub_agent_id, type, model, tier, depth, status, duration_ms, cost_usd, result_summary, escalated_from, started_at, completed_at FROM delegation_log ORDER BY id").all() as Record<string, unknown>[];
  const budget = db.prepare("SELECT agent_id, cost_usd, model, tokens_in, tokens_out, source FROM budget_entries ORDER BY id").all();
  const reserved = budgetTracker.getAgentReservedUsd("parent-1" as never);
  const active = manager.getActiveDelegations().length;
  storage.close();
  // Sub-agent ids are drawn: name them in the order the rows were written. The folder is this
  // machine's.
  const ids = rows.map((r) => String(r.sub_agent_id));
  let text = JSON.stringify({ outcomes, events, rows, budget, reserved, active, asked, leaseCalls, shutdown });
  ids.forEach((id, i) => { text = text.split(id).join(`sub-${i}`); });
  text = text.split(scratch).join("<root>");
  // Times are counted from the start of the scenario.
  return JSON.parse(text, (key, value) =>
    ["timestamp", "started_at", "completed_at"].includes(key) && typeof value === "number" ? (stored ? 0 : value - T0) : value);
}

