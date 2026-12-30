// Records the parts of the original's delegation one by one: tier derivation, the tier router, the
// timeout learned from history, the budget tracker, the delegation log and the swarm and delegation
// tools over a scripted manager. Inputs are drawn from a seed (SB_SEED draws others). Run through
// record.mjs.
import Database from "better-sqlite3";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { DaemonStorage } from "../../../../src/daemon/daemon-storage.js";
import { AgentBudgetTracker } from "../../../../src/agents/multi/agent-budget-tracker.js";
import { DelegationLog } from "../../../../src/agents/multi/delegation/delegation-log.js";
import { resolveDelegationBudget } from "../../../../src/agents/multi/delegation/delegation-budget.js";
import { TierRouter } from "../../../../src/agents/multi/delegation/tier-router.js";
import { familyKey, resolveTierMap } from "../../../../src/agents/multi/delegation/tier-resolution.js";
import { DelegationTool } from "../../../../src/agents/multi/delegation/delegation-tool.js";
import { SwarmTool } from "../../../../src/agents/multi/delegation/swarm-tool.js";
import { createBudget } from "../../../../src/agent-core/control/budget.js";

type Any = Record<string, any>;
const scratch = mkdtempSync(join(tmpdir(), "del1-parts-"));
createLogger("error", join(scratch, "strada.log"));
const T0 = 1_790_000_000_000;
let now = T0;
Date.now = () => now;

const seed = Number(process.env.SB_SEED ?? 11);
const draw = random(seed);
/** The fixture holds a few of the draws; another seed draws them all. */
const many = (n: number) => (process.env.SB_SEED === undefined ? Math.ceil(n / 8) : n);
const int = (n: number) => Math.floor(draw() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const maybe = (p: number) => draw() < p;
const record = recorder("W8-DEL1 parts");
const TIERS = ["local", "cheap", "standard", "premium"];
const TIMES = ["timestamp", "updated_at", "startedAt", "completedAt"];
/** Times are counted from the start of the case; what was never set is left out. */
const shown = (value: any): any => {
  if (Array.isArray(value)) return value.map(shown);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).filter(([, v]) => v !== undefined).map(([key, v]) =>
    [key, TIMES.includes(key) && typeof v === "number" && v >= T0 ? v - T0 : shown(v)]));
};
/** Every step answered, a throw included. */
const steps = (ops: any[][], table: Any) => ops.map(([op, ...args]) => {
  try {
    return table[op](...args) ?? null;
  } catch (error) {
    return { threw: [(error as Error).name, (error as Error).message] };
  }
});

// ─── tier derivation ─────────────────────────────────────────────────────────
const IDS = [
  "bird-4", "bird-4-2025-03-11", "bird-4@20250311", "bird-4-20250311", "Bird-4-LATEST", "bird-4-latest-preview", "bird-4-preview",
  "ft:bird-4:mine", "finch:cloud", "finch-cloud", "finch-cloudy", "wren-search-api", "wren-search-preview", "wren-deep-research",
  "wren-tts-1", "wrentts", "wren_tts", "crow-image-1", "crow-audio", "crow-embedding", "crow-embeddings", "owl-7b", "owl-70b", "owl-70b-2024-1-1",
  "owl-70b-20240101-20240202", "şahin-2", "İbis-3", "owl:7b-2025-0102", "x-2025-03-11-latest", "-2025-03-11", "jay\u2028tts",
];
const PROVIDERS = ["openai", "OpenAI", "groq", "ollama", "LMStudio", "vllm", "deepseek", "İda"];
const PRICES = [undefined, 0, 0.05, 0.1, 0.27, 1, 2.5, 3, 5, 10, 15, 60, 75, 150, 200, 487.5, -1, 0.005, 1.005];
const CONTEXTS = [0, -5, 1, 999, 1000, 4096, 128_000, 200_000, 999_999.5, 1_000_000, 1_048_576, 10_000_000, 1234567.891];
for (let n = 0; n < many(90); n++) {
  const catalog = Array.from({ length: pick([0, 1, 3, 8, 20, 45]) }, () => ({
    id: pick(IDS), provider: pick(PROVIDERS), contextWindow: pick(CONTEXTS), maxOutputTokens: pick([0, 1, 4096, 8192, 64_000, 128_000, 500_000]),
    inputPricePerMillion: pick(PRICES), outputPricePerMillion: pick(PRICES),
    supportsVision: maybe(0.5), supportsThinking: maybe(0.5), supportsToolCalling: maybe(0.85), supportsStreaming: true, lastUpdated: 0,
  }));
  const configured: Any = {};
  for (const tier of TIERS) {
    if (maybe(0.3)) configured[tier] = pick(["", "  ", " groq:owl-70b ", "openai:bird-4-2025-03-11", "nocolon", ":lead", "tail:", "a:b:c", "OPENAI:Bird-4-latest", "\u00a0x:y\ufeff"]);
  }
  const availableProviders = PROVIDERS.filter(() => maybe(0.7)).map((p) => (maybe(0.1) ? ` ${p}` : p));
  const chain = maybe(0.6) ? undefined : [" OPENAI ", "groq", "", "ollama", "İDA"].filter(() => maybe(0.6));
  const scores: Any = {};
  if (maybe(0.5)) for (const id of IDS) if (maybe(0.4)) scores[id] = pick([0, 1, 0.5, 0.93, -2, 7, NaN, Infinity]);
  const input = { configured, catalog, availableProviders, chain, scores };
  record.case(`tier map ${n}`, "tiers", input, () => {
    const { tiers, derivations } = resolveTierMap({ ...input, behavioralScore: (_p: string, id: string) => scores[id] } as never);
    return shown({ tiers, derivations: derivations.map(({ tier, spec, source, reason }) => ({ tier, spec, source, reason })) });
  });
}
record.case("families", "family", { ids: IDS }, () => IDS.map((id) => familyKey("İx", id)));

// ─── tier router ─────────────────────────────────────────────────────────────
const SPECS = ["groq:owl", "auto", "auto:", "", "   ", ":x", "a:b:c", " Groq : m "];
const KEYS = ["cheap", "premium", "code_review", "", "çay", "a%b", "Local"];
for (let n = 0; n < many(40); n++) {
  const map: Any = {};
  for (const tier of TIERS) if (maybe(0.85)) map[tier] = pick(SPECS);
  const rows = Array.from({ length: int(6) }, (_, i) => [
    `${pick(["delegation_tier_override:", "DELEGATION_TIER_OVERRIDE:", "delegationXtierYoverride:", "delegation_tier_overrid:"])}${pick(KEYS)}${i > 3 ? i : ""}`,
    pick([...TIERS, "PREMIUM", "", "best", " cheap"]),
  ]);
  const ops: any[][] = Array.from({ length: 14 }, () => {
    switch (int(7)) {
      case 0: return ["set", pick([...KEYS, ...TIERS]), pick(TIERS)];
      case 1: return ["get", pick(KEYS)];
      case 2: return ["effective", pick(KEYS), pick(TIERS)];
      case 3: return ["escalate", pick(TIERS)];
      case 4: return ["derive", Object.fromEntries(TIERS.filter(() => maybe(0.5)).map((t) => [t, pick(SPECS)]))];
      case 5: return ["spec", pick(TIERS)];
      default: return ["config", pick(TIERS)];
    }
  });
  record.case(`router ${n}`, "router", { map, rows, ops }, () => {
    now = T0;
    const db = new Database(":memory:");
    db.exec("CREATE TABLE daemon_state (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at INTEGER NOT NULL)");
    for (const [key, value] of rows) db.prepare("INSERT OR REPLACE INTO daemon_state VALUES (?, ?, 1)").run(key, value);
    const router = new TierRouter(map as never, db);
    const answers = steps(ops, {
      set: (k: string, t: never) => { now += 5; router.setOverride(k, t); },
      get: (k: string) => router.getOverride(k),
      effective: (k: string, t: never) => router.getTypeEffectiveTier(k, t),
      escalate: (t: never) => router.getEscalationTier(t),
      derive: (d: never) => router.applyDerivedTiers(d),
      spec: (t: never) => router.resolveProviderSpec(t),
      config: (t: never) => router.resolveProviderConfig(t),
    });
    return shown({ answers, rows: db.prepare("SELECT key, value, updated_at FROM daemon_state ORDER BY key").all() });
  });
}

// ─── the timeout learned from history ────────────────────────────────────────
for (let n = 0; n < many(60); n++) {
  const at = T0;
  const input = {
    type: pick(["code_review", "a \"b\"", ""]), timeoutMs: pick([60_000, 1000, 0, -5, 0.5, 600_000, 700_000, 299_999.75, NaN, Infinity]), now: at,
    recent: Array.from({ length: int(9) }, () => ({
      status: pick(["timeout", "timeout", "timeout", "timeout", "blocked", "completed", "TIMEOUT"]),
      durationMs: pick([undefined, 600_000, 600_000, 570_000, 569_999, 60_000]),
      startedAt: pick([undefined, at, at - 21_600_000, at - 21_600_001, at + 5, 0, at - 1000, at - 1000]),
    })),
  };
  record.case(`learned timeout ${n}`, "learned", input, () => shown(resolveDelegationBudget(input.type, input.timeoutMs, input.recent, input.now)));
}

// ─── the budget tracker ──────────────────────────────────────────────────────
const COSTS = [0, 0.1, 0.2, 0.30000000000000004, 1e-9, 5, 123.456, -1, -0.05, 1e21, Infinity, NaN];
const HOUR = 3_600_000;
for (let n = 0; n < many(50); n++) {
  const agent = () => pick(["a", "b", "çay", ""]);
  const ops: any[][] = Array.from({ length: 22 }, () => {
    switch (int(12)) {
      case 0: case 1: return ["record", agent(), pick(COSTS), maybe(0.3) ? undefined : { model: pick([undefined, "", "m"]), tokensIn: pick([undefined, 0, 12, 1.5]), tokensOut: pick([undefined, 7, -1]), triggerName: pick([undefined, "t"]) }, maybe(0.4) ? int(4) : -1];
      case 2: case 3: return ["reserve", agent(), pick(COSTS)];
      case 4: return ["release", int(4)];
      case 5: return ["settle", int(4), agent(), pick(COSTS)];
      case 6: return ["reserved", agent()];
      case 7: return ["commitment", agent(), pick([undefined, 0, 1, -3, NaN, Infinity])];
      case 8: return ["exceeded", agent(), pick([0, 0.1, 0.30000000000000004, 5, -1, NaN, Infinity])];
      case 9: return ["usage", agent(), pick([undefined, 0, 2])];
      case 10: return ["all"];
      default: return pick([["pass", HOUR], ["pass", HOUR + 1], ["pass", 24 * HOUR], ["pass", 24 * HOUR - 1], ["pass", 1], ["global", 3], ["global", undefined]]);
    }
  });
  record.case(`tracker ${n}`, "tracker", { ops }, () => {
    now = T0;
    const storage = new DaemonStorage(join(scratch, `tracker-${n}.db`));
    storage.initialize();
    const tracker = new AgentBudgetTracker(storage);
    tracker.initialize();
    const ids: string[] = [];
    const answers = steps(ops, {
      record: (a: never, cost: number, opts: Any | undefined, id: number) => tracker.recordCost(a, cost, id < 0 ? opts : { ...opts, reservationId: ids[id] ?? "none" }),
      reserve: (a: never, cost: number) => { ids.push(tracker.reserve(a, cost)); },
      release: (id: number) => tracker.release(ids[id] ?? "none"),
      settle: (id: number, a: never, cost: number) => tracker.settle(ids[id] ?? "none", a, cost, { model: "s", tokensIn: 0, tokensOut: 0 }),
      reserved: (a: never) => tracker.getAgentReservedUsd(a),
      commitment: (a: never, cap?: number) => tracker.getAgentCommitment(a, cap),
      exceeded: (a: never, cap: number) => tracker.isAgentExceeded(a, cap),
      usage: (a: never, cap?: number) => tracker.getAgentUsage(a, cap),
      global: (cap?: number) => tracker.getGlobalUsage(cap),
      all: () => [...tracker.getAllAgentUsages()],
      pass: (ms: number) => { now += ms; },
    });
    const rows = storage.getDatabase()!.prepare("SELECT agent_id, cost_usd, model, tokens_in, tokens_out, trigger_name, timestamp, source FROM budget_entries ORDER BY id").all();
    storage.close();
    return shown({ answers, rows });
  });
}

// ─── the delegation log ──────────────────────────────────────────────────────
const LIMITS = [undefined, 0, 1, 2, -1, 2.5, 1e3, NaN, 1e20];
for (let n = 0; n < many(40); n++) {
  const type = () => pick(["code_review", "analysis", "10", "2", "__proto__", "çay"]);
  const ops: any[][] = Array.from({ length: 24 }, () => {
    switch (int(10)) {
      case 0: case 1: case 2: return ["start", { parentAgentId: "p", subAgentId: "s", type: type(), model: pick(["m", ""]), tier: pick([...TIERS, "7", "01"]), depth: pick([0, 1, 1.5]) }];
      case 3: return ["complete", 1 + int(5), { durationMs: pick([0, 10, 33.25, 1e10]), costUsd: pick([0, 0.1, 0.7, 1e-7]), resultSummary: pick(["ok", "", "\u{1F41D}", "x\ud83d", "a\0b"]), escalatedFrom: pick([undefined, "cheap"]), status: pick([undefined, "blocked", "completed"]) }];
      case 4: return ["fail", 1 + int(5), pick(["why", ""]), pick([undefined, "standard"])];
      case 5: return ["timeout", 1 + int(5), pick([undefined, {}, { durationMs: 5 }, { costUsd: 0.25 }, { durationMs: 7.5, costUsd: 1 }])];
      case 6: return ["cancel", 1 + int(5)];
      case 7: return ["history", pick(LIMITS)];
      case 8: return ["recent", type(), pick(LIMITS)];
      default: return ["stats"];
    }
  });
  ops.push(["stats"], ["history", undefined]);
  record.case(`log ${n}`, "log", { ops }, () => {
    now = T0;
    const db = new Database(":memory:");
    const log = new DelegationLog(db);
    const tick = (run: (...a: any[]) => unknown) => (...a: any[]) => { now += 7; return run(...a); };
    const answers = steps(ops, {
      start: tick((entry) => log.start(entry)),
      complete: tick((id, result) => log.complete(id, result)),
      fail: tick((id, why, from) => log.fail(id, why, from)),
      timeout: tick((id, usage) => log.timeout(id, usage)),
      cancel: tick((id) => log.cancel(id)),
      history: (limit?: number) => log.getHistory(limit),
      recent: (t: string, limit?: number) => log.getRecentByType(t, limit),
      stats: () => log.getStats(),
    });
    return shown({ answers });
  });
}

// ─── the tools, over a scripted manager ──────────────────────────────────────
const bee = "\u{1F41D}";
const TASKS: unknown[] = [
  "Audit the parser.", "  padded  ", "", "   ", "\u00a0\ufeff", 5, null, undefined, true, {}, [], ["a", "b"], { toString: 1 }, "\ud83d",
  `${"x".repeat(79)}${bee}tail`, `${"y".repeat(78)}${bee}tail`, `${bee.repeat(41)}`, "line\nline", "z".repeat(400),
];
const CONTEXTS_GIVEN: unknown[] = [undefined, undefined, null, "", "  ", "The API changed.", 0, 7, false, true, [], [[]], [null, 1], {}, { a: 1 }, "\udc1d", -0];
const REPLIES: Any[] = [
  { content: "Done." }, { content: "  \n Done. \u00a0", status: "completed" }, { content: "", status: "completed", finalSummary: " sum " }, { content: "  " },
  { content: "", status: "blocked", finalSummary: "  " }, { content: "Stopped.", status: "blocked" }, { content: "No.", status: "failed" },
  { content: `${"a".repeat(1499)}${bee}b`, status: "completed" }, { content: `${"a".repeat(1498)}${bee}b` }, { content: `  ${"b".repeat(1600)}` },
  { fail: "no slot" }, { fail: `${"e".repeat(292)}${bee}tail` }, { fail: `${"e".repeat(293)}${bee}` }, { fail: "" }, { fail: "odd", named: "SqliteError" }, { fail: "", named: "" }, { fail: "bare", named: "" },
];
const TYPES = [
  { name: "code_review", tier: "cheap", timeoutMs: 1000, maxIterations: 2 },
  { name: "deep_static_analysis", tier: "premium", timeoutMs: 1000, maxIterations: 2, systemPrompt: "" },
];
const manager = (replies: Any[], calls: unknown[]) => {
  let at = 0;
  return {
    delegate: async (request: Any) => {
      const { toolContext: _context, ...rest } = request;
      calls.push(rest);
      const reply = replies[at++ % replies.length]!;
      if (reply.fail !== undefined) {
        const error = new Error(reply.fail);
        if (reply.named !== undefined) error.name = reply.named;
        throw error;
      }
      const worker = reply.status && {
        status: reply.status, finalSummary: reply.finalSummary ?? reply.content, visibleResponse: reply.content, provider: "p", catalogVersion: "c", assignmentVersion: 1,
        touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
      };
      return {
        content: reply.content, ...(worker ? { workerResult: worker } : {}),
        metadata: { model: "m", tier: "cheap", costUsd: 0.5, durationMs: 3, toolsUsed: [], escalated: false, ...(reply.commit ? { commit: reply.commit } : {}) },
      };
    },
  };
};
const drawn = (): Any => {
  const count = pick([1, 2, 3, 3, 5, 12, 13, 15]);
  const good = maybe(0.6);
  const entry = (): unknown => {
    if (!good && maybe(0.2)) return pick([null, "text", 5, [], ["task"], false, {}]);
    const spec: Any = { task: good ? pick(TASKS.filter((t) => typeof t === "string" && t.trim())) : pick(TASKS) };
    if (maybe(0.5)) spec.type = pick([undefined, null, "", "code_review", "deep_static_analysis", "implement", " code_review", 0, 5, true, [], ["code_review"], {}]);
    if (maybe(0.5)) spec.context = pick(CONTEXTS_GIVEN);
    return spec;
  };
  const tasks = maybe(0.06) ? pick<unknown>([undefined, null, "a,b", { length: 2 }, 3]) : Array.from({ length: count }, entry);
  return {
    tasks, types: maybe(0.1) ? [] : TYPES, width: pick([3, 1, 2.9, 0, -4, 50, NaN, Infinity]), depth: 1,
    replies: Array.from({ length: 1 + int(5) }, () => pick(REPLIES)),
    budget: maybe(0.3) ? { costUsd: pick([1, 0.07, 0]), outputTokens: pick([1000, 7, 0]) } : undefined, aborted: maybe(0.05),
  };
};
const two = { task: "Audit the lexer." };
const swarm = (tasks: unknown[], over: Any = {}): Any => ({ tasks, types: TYPES, width: 3, depth: 1, replies: [{ content: "Done." }], aborted: false, ...over });
const swarms: [string, Any][] = [
  ["a context with no text", swarm([{ task: "Audit the parser.", context: { toString: 1 } }, two])],
  ["a type with no text", swarm([{ task: "Audit the parser.", type: { toString: 1 } }, two])],
  ["two types with no text", swarm([{ task: "Audit the parser.", type: { toString: 1 } }, { task: "Audit the printer.", type: { toString: 1 } }, two])],
  ["a type with no text, last of a narrow pool", swarm([two, two, { task: "Audit the parser.", type: { toString: 1 } }], { width: 1 })],
  ...Array.from({ length: many(110) }, (_, n): [string, Any] => [`drawn ${n}`, drawn()]),
];
for (const [name, input] of swarms) {
  await record.caseAsync(`swarm: ${name}`, "swarm", input, async () => {
    const calls: unknown[] = [];
    const tool = new SwarmTool(input.types as never, manager(input.replies, calls) as never, "p" as never, input.depth, input.width);
    const controller = new AbortController();
    if (input.aborted) controller.abort();
    const result = await tool.execute({ tasks: input.tasks }, {
      signal: controller.signal,
      ...(input.budget ? { parentRun: { budget: createBudget(input.budget.outputTokens, input.budget.costUsd) } } : {}),
    } as never);
    return shown({ result, calls });
  });
}
const COMMITS = [undefined, { written: 2, conflicts: [], failed: [], removed: [], quarantinedUnder: null }, { written: 0, conflicts: ["a"], failed: ["b"], removed: ["c"], quarantinedUnder: "/kept" }];
for (const [t, type] of TYPES.entries()) {
  for (const [r, reply] of [...REPLIES, { content: "ok", commit: COMMITS[1] }, { content: "ok", commit: COMMITS[2] }].entries()) {
    const input = { type, reply, input: { task: "Audit.", context: "More." } };
    await record.caseAsync(`tool ${t} answers ${r}`, "tool", input, async () => {
      const calls: unknown[] = [];
      const tool = new DelegationTool(type as never, manager([reply], calls) as never, "p" as never, 2);
      return shown(await tool.execute(input.input, {} as never));
    });
  }
}
record.write();
