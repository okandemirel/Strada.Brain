// What the recording scripts of W5-KRN2 share: the mocks around the original and what is kept of a run.
import { mkdtempSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { createAgentRunEventBus } from "../../../../src/agent-core/events/event-bus.js";
import { FakeClock } from "../../../../src/agent-core/control/clock.js";
import { ModelGateway } from "../../../../src/agent-core/model/model-gateway.js";
import { ConsensusManager } from "../../../../src/agent-core/routing/consensus-manager.js";
import { ProviderRouter } from "../../../../src/agent-core/routing/provider-router.js";
import { TrajectoryPhaseSignalRetriever } from "../../../../src/agent-core/routing/trajectory-phase-signal-retriever.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { ProviderManager } from "../../../../src/agents/providers/provider-manager.js";
import { DynamicBehavioralProfileStore } from "../../../../src/agents/providers/dynamic-behavioral-profiles.js";
import { LearningMetrics } from "../../../../src/learning/learning-metrics.js";
import { getLogRingBuffer } from "../../../../src/utils/logger.js";

let logged = getLogRingBuffer().length;
/** The log lines since the last call. */
export function logs(): string[] {
  const all = getLogRingBuffer();
  if (all.length >= 500) throw new Error("the log ring is full: its new lines cannot be told");
  const fresh = all.slice(logged);
  logged = all.length;
  return fresh.map((e) => `${e.level}|${e.message}|${JSON.stringify(e.meta ?? {})}`);
}

/** Without the members that are `undefined`, the order kept. */
export function clean(value: any): any {
  if (Array.isArray(value)) return value.map(clean);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).filter(([, v]) => v !== undefined).map(([k, v]) => [k, clean(v)]));
}

/** Pushes `t` at every microtask until `done`, so that the trace shows where each step falls. */
function ticker(trace: string[], done: () => boolean): void {
  void (async () => {
    for (let i = 0; i < 40 && !done(); i++) {
      trace.push("t");
      await null;
    }
  })();
}

/** One call of the gateway, traced. */
export async function runGateway(input: any) {
  const trace: string[] = [];
  let finished = false;
  const bus = createAgentRunEventBus({ runId: "run", clock: new FakeClock(5) });
  bus.addSink({ id: "trace", deliver: (e: any) => { const { runId, seq, ts, ...body } = e; trace.push(`event ${seq} ${JSON.stringify(clean(body))}`); } });
  const provider: any = { name: input.name, capabilities: { streaming: input.streaming }, chat: async () => null, ...(input.hasStream ? { chatStream: async () => null } : {}), ...(input.model === null ? {} : { model: input.model }) };
  const session = { s: 1 };
  const clock = { c: 1 };
  const external = new AbortController().signal;
  const gateway = new ModelGateway(async (chatId, system, s, p, tools, signal, onLiveness, runClock, turnContext) => {
    trace.push(`stream ${chatId} ${system} ${s === session} ${p === provider} ${tools.length} ${signal === external} ${runClock === clock} ${turnContext ?? "-"}`);
    for (let b = 0; b < input.beats; b++) onLiveness!();
    await null;
    for (let t = 0; t < (input.ticks ?? 0); t++) await null;
    trace.push("stream resumes");
    if (input.error) throw new Error(input.error);
    return input.response as any;
  });
  const call = gateway.call({ chatId: "chat-1", systemPrompt: "sys", session, provider, toolDefinitions: [{ name: "t", description: "d", input_schema: {} }], externalSignal: external, runClock: clock, ...(input.turnContext ? { turnContext: input.turnContext } : {}) }, bus);
  trace.push("returned");
  ticker(trace, () => finished);
  try {
    const result = await call;
    finished = true;
    return { empty: result.empty, text: result.response.text, trace: [...trace] };
  } catch (error) {
    finished = true;
    return { thrown: (error as Error).message, trace: [...trace] };
  }
}

export function retrieverFor(spec: any, trace: string[]) {
  const storage: any = {
    getTrajectories: ({ limit }: { limit: number }) => {
      trace.push(`trajectories ${limit}`);
      if (spec.failing) throw new Error("storage is closed");
      return spec.trajectories;
    },
    getLatestTrajectoryVerdictScores: (ids: string[]) => {
      trace.push(`verdicts ${ids.join(",")}`);
      return new Map(spec.verdicts.map(([id, score]: [string, number]) => [id, { score, createdAt: 1 }]));
    },
  };
  return new TrajectoryPhaseSignalRetriever(storage, spec.limit === null ? undefined : { maxTrajectories: spec.limit });
}
export const signalOf = ({ successCount, failureCount, ...kept }: any) => kept;

export async function runRouter(spec: any, ops: any[]) {
  const trace: string[] = [];
  const listed = () => spec.entries.map((e: any) => ({ ...e }));
  const manager: any = {
    listAvailable: () => (trace.push("list"), listed()),
    getProviderCapabilities: (name: string, model?: string) => {
      trace.push(`capabilities ${name} ${model}`);
      return spec.capabilities.find(([n]: [string]) => n === name)?.[1] ?? undefined;
    },
    isAvailable: () => true,
    ...(spec.mode === "candidates" ? { listExecutionCandidates: (key?: string) => (trace.push(`candidates ${key ?? "-"}`), listed()) } : {}),
    ...(spec.mode === "describe" ? { describeAvailable: () => (trace.push("describe"), listed()) } : {}),
    ...(spec.catalog ? { getCatalogSnapshot: (key?: string) => (trace.push(`catalog ${key ?? "-"}`), spec.catalog) } : {}),
  };
  const intelligence: any = spec.intelligence
    ? {
        getModelInfo: (id: string) => (trace.push(`info ${id}`), spec.intelligence.models.find(([m]: [string]) => m === id)?.[1]),
        ...(spec.intelligence.seatPrices
          ? { getSeatPrice: (seat: string, id: string) => {
              trace.push(`price ${seat} ${id}`);
              const found = spec.intelligence.seatPrices.find(([m]: [string]) => m === id);
              return found ? { input: found[1], output: found[2] } : undefined;
            } }
          : {}),
      }
    : undefined;
  const retriever = spec.retriever ? retrieverFor(spec.retriever, trace) : undefined;
  const router = new ProviderRouter(manager, spec.preset, {
    ...(intelligence ? { modelIntelligence: intelligence } : {}),
    ...(retriever ? { trajectoryPhaseSignalRetriever: retriever } : {}),
    ...(spec.dynamic ? { dynamicProfiles: new DynamicBehavioralProfileStore() } : {}),
    ...(spec.phaseSwitching === null ? {} : { phaseSwitching: spec.phaseSwitching }),
    ...(spec.cooling ? { providerHealth: { isAvailable: (name: string) => (trace.push(`health ${name}`), !spec.cooling.includes(name)) } } : {}),
  });
  const read = (n: number, key: string | undefined) => ({
    decisions: router.getRecentDecisions(n, key),
    traces: router.getRecentExecutionTraces(n, key),
    outcomes: router.getRecentPhaseOutcomes(n, key).map((o) => `${o.provider} ${o.status} ${o.identityKey ?? "-"}`),
    scoreboard: router.getPhaseScoreboard(n, key),
    preset: router.getPreset(),
    weights: router.getWeights(),
    profiles: router.getDynamicProfileSnapshots().map((s) => `${s.key} ${s.observationCount}`),
    rankings: router.getDynamicModelRankings("implementation").map((r) => `${r.key} ${r.score}`),
  });
  const steps = ops.map((op) => {
    let got: unknown;
    try {
      switch (op.op) {
        case "resolve": got = router.resolve(op.task, op.phase ?? undefined, op.options); break;
        case "ranked": got = router.resolveRanked(op.task, op.phase ?? undefined, op.options); break;
        case "catalog": got = router.resolveWithCatalog(op.task, op.phase ?? undefined, op.options); break;
        case "outcome": router.recordPhaseOutcome(op.outcome); got = null; break;
        case "decision": router.recordDecision(op.decision); got = null; break;
        case "trace": router.recordExecutionTrace(op.trace); got = null; break;
        case "read": got = read(op.n, op.identityKey ?? undefined); break;
        case "preset": router.setPreset(op.preset); got = router.getPreset(); break;
      }
    } catch (error) {
      got = { thrown: (error as Error).message };
    }
    return { got: clean(got), trace: trace.splice(0) };
  });
  steps.push({ got: clean(read(100, undefined)), trace: [] });
  return { steps, logs: logs() };
}

/** One verification, traced, with its health record, metrics and log lines. */
export async function runConsensus(input: any) {
  ProviderHealthRegistry.resetInstance();
  LearningMetrics.reset();
  const trace: string[] = [];
  let finished = false;
  let calls = 0;
  const provider: any = {
    name: input.reviewer,
    capabilities: {},
    chat: (system: string, messages: any[], tools: unknown[], options: any) => {
      const b: any = input.behaviours[calls++]!;
      const { signal, ...rest } = options;
      trace.push(`chat ${system} ${JSON.stringify(messages)} ${tools.length} ${JSON.stringify(rest)} ${signal ? "signal" : "-"}`);
      signal?.addEventListener("abort", () => trace.push("aborted"));
      return (async () => {
        for (let t = 0; t < (b.ticks ?? 0); t++) await null;
        switch (b.kind) {
          case "answer": return b.response;
          case "late": await new Promise((r) => setTimeout(r, b.ms ?? 5)); return b.response;
          case "throw": throw new Error(b.message);
          case "throwUsage": throw Object.assign(new Error(b.message), { usage: b.usage });
          case "hang": return new Promise(() => {});
          default: return new Promise((_, reject) => signal?.addEventListener("abort", () => reject(new Error(b.message))));
        }
      })();
    },
  };
  const manager = new ConsensusManager(input.config as any);
  const pending = manager.verify({ originalOutput: input.original as any, originalProvider: "orig", task: input.task, confidence: input.confidence, reviewProvider: provider, prompt: input.prompt });
  trace.push("returned");
  ticker(trace, () => finished);
  const result = await pending;
  finished = true;
  const health = ProviderHealthRegistry.getInstance().getEntry(input.reviewer);
  const stats = LearningMetrics.getInstance().getConsensusStats();
  return {
    result: clean(result),
    mode: manager.mode,
    trace,
    health: health ? `${health.status} ${health.consecutiveFailures} ${health.lastError ?? "-"}` : null,
    metrics: [stats.totalVerifications, stats.agreementRate, ...stats.disagreements.map((d) => `${d.strategy} ${d.reasoning}`)],
    logs: logs(),
  };
}

/** The router over the real provider manager and health registry; no seat is ever called. */
export function runManager(input: any) {
  const pinned = Date.now;
  let now = input.start;
  Date.now = () => now;
  try {
    ProviderHealthRegistry.resetInstance();
    const health = ProviderHealthRegistry.getInstance();
    const credentials = Object.fromEntries(input.keyed.map((name: string) => [name, { apiKey: "invented" }]));
    const seat: any = { name: "chain(default)", capabilities: {}, chat: async () => { throw new Error("unused"); } };
    const manager = new ProviderManager(seat, credentials, Object.fromEntries(input.overrides), mkdtempSync(join(tmpdir(), "krn2-")), input.order, undefined, undefined, undefined, input.strict);
    manager.setOllamaVerified(input.ollama);
    const listed = new Map<string, string[]>(input.listed);
    manager.setModelCatalog({
      getProviderModels: (name: string) => (listed.get(name) ?? []).map((id) => ({ id })),
      isStale: (name: string) => !listed.has(name),
      getFetchedAt: (name: string) => (listed.has(name) ? input.start - 5 : undefined),
      getCatalogHealth: (name: string) => (listed.has(name) ? { refreshIntervalMs: 3_600_000, stale: false, snapshotAgeMs: 900_000 } : undefined),
    } as any);
    const router = new ProviderRouter(manager, input.preset, { providerHealth: health });
    const steps = input.ops.map((op: any) => {
      now += op.after;
      switch (op.op) {
        case "prefer": manager.setPreference(op.chat, op.name, op.model, op.pin ? "strada-hard-pin" : undefined); return null;
        case "fails": health.recordFailure(op.name, "503 down"); return null;
        case "quota": health.recordQuotaExhausted(op.name, "429 used up"); return null;
        case "resolve": return clean(router.resolve(op.task, op.phase ?? undefined, op.options));
        case "ranked": return router.resolveRanked(op.task, op.phase ?? undefined, op.options);
        default: return clean(router.resolveWithCatalog(op.task, op.phase ?? undefined, op.options));
      }
    });
    manager.shutdown();
    return steps;
  } finally {
    Date.now = pinned;
    ProviderHealthRegistry.resetInstance();
  }
}
