// Records unit W5-KRN2 at its public surface: results, thrown messages, log lines, and the order of
// every call into a collaborator, with microtask ticks in between where an await is involved.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-kernel/W5-KRN2/record.ts \
//     rust/fixtures/sb-kernel/W5-KRN2/cases.json
//
// `SB_SEED` draws other inputs; `heldout.json` was made with one after the port.
import { join } from "node:path";
import { tmpdir } from "node:os";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { ConfidenceEstimator } from "../../../../src/agent-core/routing/confidence-estimator.js";
import { ConsensusManager } from "../../../../src/agent-core/routing/consensus-manager.js";
import { derivePhaseVerdict, scorePhaseVerdictFallback } from "../../../../src/agent-core/routing/phase-verdict.js";
import { ROUTING_PRESETS } from "../../../../src/agent-core/routing/routing-presets.js";
import { TaskClassifier } from "../../../../src/agent-core/routing/task-classifier.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { clean, retrieverFor, runConsensus, runGateway, runRouter, signalOf } from "./harness.js";

const seed = Number(process.env.SB_SEED ?? 20260502);
const next = random(seed);
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

const NOW = 1_800_000_000_000;
pin({ now: NOW, seed });
createLogger("debug", join(tmpdir(), "krn2.log"));
const rec = recorder("W5-KRN2");

const TYPES = ["planning", "code-generation", "code-review", "simple-question", "conversational", "analysis", "refactoring", "destructive-operation", "debugging"] as const;
const COMPLEXITIES = ["trivial", "simple", "moderate", "complex"] as const;
const CRITICALITIES = ["low", "medium", "high", "critical"] as const;
const PHASES = ["planning", "executing", "reflecting", "replanning", "synthesis", "clarification-review", "completion-review", "visibility-review", "consensus-review", "shell-review"] as const;
const STATUSES = ["approved", "continued", "replanned", "blocked", "failed"] as const;
const DECISIONS = ["approve", "continue", "replan"] as const;
const ROLES = ["planner", "executor", "reviewer", "synthesizer"] as const;
const SOURCES = ["supervisor-strategy", "synthesis", "completion-review", "shell-review"] as const;
const task = () => ({ type: pick(TYPES), complexity: pick(COMPLEXITIES), criticality: pick(CRITICALITIES) });
const maybe = <T>(p: number, make: () => T): T | undefined => (chance(p) ? make() : undefined);

// ─── classification, verdicts, presets ───────────────────────────────────────
const classifier = new TaskClassifier();
const WORDS = ["analyze", "Explain", "what  is", "how does", "review", "check", "fix", "CS1234", "error", "refactor", "clean up", "cleanup", "plan", "design", "create", "add", "build", "the", "module", "lütfen", "dosyayı", "düzelt", "修复", "😀", "errored", "addition", "?", "？", "؟", "\n", "\t", "  ", "debugger", "failing", "FAIL", "cs12345"];
for (let i = 0; i < 160; i++) {
  const prompt = some(int(24), () => pick(WORDS)).join(pick([" ", " ", ""])) + (chance(0.3) ? pick(["?", "？", "؟ ", " \u00a0"]) : "");
  rec.case(`classify ${i}`, "classify", { prompt }, () => classifier.classify(prompt));
}
for (const len of [19, 20, 59, 60, 119, 120]) {
  for (const tail of ["", "?"]) {
    const prompt = `  ${"x".repeat(len - tail.length)}${tail} \n`;
    rec.case(`classify len ${len}${tail}`, "classify", { prompt }, () => classifier.classify(prompt));
  }
}
for (const name of ["file_delete", "file_delete_directory", "shell_exec", "git_push", "file_write", "file_edit", "file_create", "file_read", "file_list", "dotnet_build", "dotnet_test", "other", "", "File_Read", "__proto__"]) {
  rec.case(`tool ${name}`, "tool", { name }, () => classifier.classifyToolCall(name));
}
for (const status of [...STATUSES, null]) {
  for (const decision of [...DECISIONS, null]) {
    rec.case(`phase verdict ${status} ${decision}`, "phaseVerdict", { status, decision }, () => ({
      derived: derivePhaseVerdict(status ?? undefined, decision ?? undefined),
      fallback: scorePhaseVerdictFallback(status ?? undefined, decision ?? undefined),
    }));
  }
}
for (const preset of ["budget", "balanced", "performance"] as const) {
  rec.case(`preset ${preset}`, "preset", { preset }, () => ROUTING_PRESETS[preset]);
}

// ─── confidence and the choice of a strategy ─────────────────────────────────
const estimator = new ConfidenceEstimator();
const capabilities = () => ({
  maxTokens: pick([4096, 8192, 15999, 16000, 64000]),
  streaming: chance(0.7),
  structuredStreaming: false,
  toolCalling: chance(0.6),
  vision: chance(0.4),
  systemPrompt: true,
  ...(chance(0.7) ? { contextWindow: pick([0, 8000, 32000, 99999, 100000, 200000, 1_000_000]) } : {}),
  ...(chance(0.6) ? { thinkingSupported: chance(0.5) } : {}),
  ...(chance(0.6) ? { specialFeatures: some(int(3), () => pick(["search", "reviewer", "prompt-caching", "context-caching", "json_mode", "Search", "fast_inference", "cost_efficient", "local", "offline"])) } : {}),
});
for (let i = 0; i < 120; i++) {
  const input = {
    task: task(),
    providerName: pick(["claude", "openai", "x"]),
    providerCapabilities: chance(0.15) ? null : capabilities(),
    agentState: { consecutiveErrors: int(5), stepResults: some(int(6), () => ({ success: chance(0.6) })), iteration: int(9) },
    responseLength: pick([0, 9, 10, 500, 10000, 10001]),
  };
  rec.case(`estimate ${i}`, "estimate", input, () => estimator.estimate(input));
}
for (let i = 0; i < 150; i++) {
  const input = { mode: pick(["auto", "critical-only", "always", "disabled"] as const), threshold: pick([0, 0.3, 0.4, 0.5, 0.9, 1]), confidence: pick([0, 0.2, 0.39, 0.4, 0.49, 0.5, 0.75, 1]), task: task(), count: pick([0, 1, 2, 5]) };
  rec.case(`should consult ${i}`, "shouldConsult", input, () => new ConsensusManager({ mode: input.mode, threshold: input.threshold }).shouldConsult(input.confidence, input.task, input.count));
}

// ─── the gateway ─────────────────────────────────────────────────────────────
const TEXTS = ["", "  ", "hello", "done 😀", "<think>x</think>", "\n"];
const usage = () => ({ inputTokens: int(500), outputTokens: int(300), totalTokens: int(900), ...(chance(0.3) ? { cacheReadInputTokens: int(100) } : {}), ...(chance(0.3) ? { cacheCreationInputTokens: int(100) } : {}) });
for (let i = 0; i < 40; i++) {
  const input = {
    name: pick(["mock", "", "claude"]),
    model: pick([undefined, "", "m-1"]) ?? null,
    streaming: chance(0.6),
    hasStream: chance(0.7),
    beats: int(3),
    turnContext: chance(0.5) ? "iteration 2" : null,
    error: chance(0.15) ? "stream broke" : null,
    response: { text: pick(TEXTS), toolCalls: chance(0.3) ? [{ id: "c1", name: "file_read", input: { path: "a" } }] : [], stopReason: pick(["end_turn", "max_tokens", "tool_use"]), usage: usage(), ...(chance(0.15) ? { meta: { empty: true } } : {}) },
  };
  await rec.caseAsync(`gateway ${i}`, "gateway", input, () => runGateway(input));
}

// ─── the signal retriever ────────────────────────────────────────────────────
const TASKS = ["fix the save system bug", "Fix the SAVE system!", "add an inventory screen", "refactor combat module", "", "  ", "修复 存档", "save load crash in the editor", "unrelated words entirely"];
const WORLDS = [undefined, "w1", " w1 ", "w2", ""];
function trajectory(i: number) {
  const telemetry = () => ({
    phase: pick(["planning", "executing", "synthesis", "completion-review", "odd"]),
    role: pick(ROLES),
    provider: pick(["claude", " Claude ", "openai", "kimi", "", "Groq"]),
    source: "synthesis",
    status: maybe(0.9, () => pick([...STATUSES, "odd"])),
    verifierDecision: maybe(0.5, () => pick([...DECISIONS, "odd"])),
    phaseVerdict: maybe(0.3, () => pick(["clean", "retry", "failure"])),
    phaseVerdictScore: maybe(0.3, () => pick([0, 0.4, 0.9, 1, 1.7, -2])),
    timestamp: NOW - int(5) * 1000,
  });
  return {
    id: `traj-${i}`,
    taskDescription: pick(TASKS),
    createdAt: NOW - pick([0, 1, 10, 44, 46, 400]) * 86_400_000,
    outcome: {
      success: true,
      ...(chance(0.9)
        ? { replayContext: clean({ projectWorldFingerprint: pick(WORLDS), verifierSummary: maybe(0.4, () => pick(["", "ok"])), phaseTelemetry: chance(0.9) ? some(int(4), telemetry) : undefined }) }
        : {}),
    },
  };
}
const retrieverSpec = () => {
  const trajectories = some(int(9), trajectory);
  return {
    trajectories,
    verdicts: trajectories.filter(() => chance(0.5)).map((t) => [t.id, pick([0, 0.2, 0.8, 1, 3])]),
    limit: chance(0.3) ? int(50) : null,
    failing: chance(0.05),
  };
};
for (let i = 0; i < 120; i++) {
  const input = { ...retrieverSpec(), taskDescription: pick(TASKS), phase: pick(["planning", "executing", "synthesis", "completion-review"] as const), world: pick(WORLDS) ?? null };
  rec.case(`signals ${i}`, "signals", input, () => {
    const trace: string[] = [];
    const signals = retrieverFor(input, trace).getSignalsForTask({ taskDescription: input.taskDescription, phase: input.phase, projectWorldFingerprint: input.world ?? undefined });
    return { signals: signals.map(signalOf), trace };
  });
}

// ─── the router ──────────────────────────────────────────────────────────────
const NAMES = ["claude", "openai", "kimi", "groq", "ollama", "gemini", "opencode", "deepseek", "custom"];
const MODELS = ["claude-sonnet-5", "gpt-5.2", "kimi-for-coding", "llama3.3", "some-model:free", "big-free", "unknown-model", "gemini-3-flash-preview", ""];
function entry(name: string) {
  return {
    name,
    label: pick([name.toUpperCase(), name]),
    defaultModel: pick(MODELS),
    ...(chance(0.25) ? { capabilities: chance(0.2) ? null : capabilities() } : {}),
    ...(chance(0.25) ? { catalogFreshnessScore: pick([0, 0.28, 0.5, 0.98]) } : {}),
    ...(chance(0.25) ? { officialAlignmentScore: pick([0, 0.35, 0.95, 1]) } : {}),
    ...(chance(0.2) ? { catalogStale: chance(0.5) } : {}),
    ...(chance(0.2) ? { catalogUpdatedAt: NOW - int(9999) } : {}),
  };
}
function routerSpec() {
  const count = pick([0, 1, 2, 3, 3, 4, 5]);
  const names = [...NAMES].sort(() => next() - 0.5).slice(0, count);
  const entries = names.map(entry);
  if (count > 2 && chance(0.1)) entries.push({ ...entries[0]!, label: "twin" });
  return {
    mode: pick(["candidates", "describe", "list", "list"]),
    entries,
    capabilities: entries.map((e) => [e.name, chance(0.7) ? capabilities() : null]),
    preset: pick(["budget", "balanced", "performance"] as const),
    phaseSwitching: pick([null, true, false]),
    cooling: chance(0.35) ? names.filter(() => chance(0.5)) : null,
    retriever: chance(0.35) ? retrieverSpec() : null,
    dynamic: chance(0.3),
    intelligence: chance(0.4)
      ? {
          seatPrices: chance(0.4) ? MODELS.filter(() => chance(0.5)).map((m) => [m, pick([0, 1, 5]), pick([0, 2, 30])]) : null,
          models: MODELS.filter((m) => m && chance(0.5)).map((m) => [m, {
            contextWindow: pick([4000, 128000, 1_000_000]),
            supportsVision: chance(0.5), supportsThinking: chance(0.5), supportsToolCalling: chance(0.7), supportsStreaming: chance(0.8),
            ...(chance(0.6) ? { inputPricePerMillion: pick([0, 0.1, 3, 15]) } : {}),
            ...(chance(0.6) ? { outputPricePerMillion: pick([0, 0.4, 15, 75]) } : {}),
          }]),
        }
      : null,
    catalog: chance(0.5)
      ? {
          generatedAt: NOW, assignmentVersion: int(9), stale: chance(0.5), degraded: chance(0.5),
          health: clean({ stale: false, degraded: false, freshnessScore: 0.7, alignmentScore: 0.6, updatedAt: maybe(0.5, () => NOW - 5) }),
          providers: entries.filter(() => chance(0.6)).map((e) => clean({ name: pick([e.name, ` ${e.name.toUpperCase()} `]), label: e.label, defaultModel: "d-model", model: "m-model", active: false, capabilityDriftReasons: [], catalogStale: maybe(0.5, () => true), catalogFreshnessScore: maybe(0.5, () => 0.9), officialAlignmentScore: maybe(0.5, () => 0.2), catalogUpdatedAt: maybe(0.5, () => 12) })),
        }
      : null,
  };
}
const identity = () => pick([undefined, undefined, "", "chat-a", "chat-b"]);
function outcome(names: string[]) {
  return clean({
    provider: names.length && chance(0.9) ? pick(names) : "other",
    model: maybe(0.3, () => pick(MODELS)),
    role: pick(ROLES),
    phase: pick(["planning", "executing", "reflecting", "completion-review"]),
    source: pick(SOURCES),
    status: pick(STATUSES),
    reason: pick(["r1", "r2", "😀"]),
    task: task(),
    timestamp: NOW - pick([0, 1, 2, 3, -1]),
    identityKey: identity(),
    telemetry: maybe(0.7, () => clean({
      verifierDecision: maybe(0.6, () => pick(DECISIONS)),
      phaseVerdictScore: maybe(0.4, () => pick([0, 0.3, 1, 2])),
      retryCount: maybe(0.4, () => pick([-1, 0, 2, 9])),
      rollbackDepth: maybe(0.4, () => pick([0, 1, 3])),
      failureFingerprint: maybe(0.4, () => pick(["", " f1 ", "f1", "f2"])),
      projectWorldFingerprint: maybe(0.4, () => pick(["", "w1", "w2"])),
      inputTokens: maybe(0.5, () => pick([-5, 0, 100, 9000])),
      outputTokens: maybe(0.5, () => pick([0, 50, 4000])),
    })),
  });
}
function routerOps(names: string[]) {
  const options = () => clean({ identityKey: identity(), taskDescription: maybe(0.6, () => pick(TASKS)), projectWorldFingerprint: maybe(0.5, () => pick(["w1", "w2"])) });
  const call = (op: string) => ({ op, task: task(), phase: pick([null, "reflecting", "planning", "executing", "synthesis", "completion-review", "odd", ""]), options: options() });
  return some(int(14) + 4, () => {
    const what = pick(["resolve", "resolve", "resolve", "ranked", "catalog", "outcome", "outcome", "outcome", "outcome", "decision", "trace", "read", "preset"]);
    if (what === "outcome") return { op: what, outcome: outcome(names) };
    if (what === "decision") return { op: what, decision: clean({ provider: pick(["p", "q"]), model: maybe(0.3, () => "m"), reason: "why", task: task(), timestamp: int(99), identityKey: identity(), shared: maybe(0.4, () => chance(0.7)) }) };
    if (what === "trace") return { op: what, trace: clean({ provider: pick(["p", "q"]), role: pick(ROLES), phase: pick(PHASES), source: pick(SOURCES), reason: "t", task: task(), timestamp: int(99), identityKey: identity() }) };
    if (what === "read") return { op: what, n: pick([0, 1, 2, 50, -1]), identityKey: identity() ?? null };
    if (what === "preset") return { op: what, preset: pick(["budget", "balanced", "performance"]) };
    return call(what);
  });
}
for (let i = 0; i < 260; i++) {
  const spec = clean(routerSpec());
  const names = spec.entries.map((e: any) => e.name);
  const ops = routerOps(names);
  await rec.caseAsync(`router ${i}`, "router", { spec, ops }, () => runRouter(spec, ops));
}

// ─── consensus ───────────────────────────────────────────────────────────────
const REPLIES = [
  '{"approved": true, "reasoning": "ok"}', '{"approved": false, "reasoning": "no"}', '```json\n{"agreed": true}\n```', '{"agreed":"FALSE "}', '{"approved":"True"}',
  '{"approved":"yes"}', '{"approved":null}', '{"approved":true} and {"approved":false}', 'prose {"reason":{"approved":true}}', '{"a":"}{"} {"approved":true}',
  '{"approved": true, "approved": false}', '{ broken {"approved":true}', "I approved this", "I do not agree", "Looks incorrect", "agree", "reject", "fine", "", "   ",
  '{"other": 1} approved', "{\"approved\": true, \"reasoning\": \"\\\"}\"}", "``` ``````ts\n{\"approved\":true}", "`".repeat(7) + "approved", "😀".repeat(260) + " agree",
  "<think>not done", "<think>x</think>approved", '{"approved":true,"nested":' + "[".repeat(3) + "]".repeat(3) + "}",
];
function behaviour() {
  const kind = pick(["answer", "answer", "answer", "answer", "answer", "throw", "throwUsage", "hang", "rejectOnAbort", "late"]);
  const response = () => clean({
    text: pick(REPLIES),
    toolCalls: chance(0.2) ? some(int(3) + 1, () => ({ id: "c", name: pick(["file_write", "file_read", "shell_exec"]), input: {} })) : [],
    stopReason: "end_turn",
    usage: chance(0.85) ? usage() : undefined,
    auxiliaryUsage: maybe(0.2, usage),
    servedBy: maybe(0.3, () => clean({ provider: "backup", model: maybe(0.6, () => "b-1") })),
  });
  if (kind === "answer" || kind === "late") return { kind, response: response() };
  if (kind === "throwUsage") return { kind, message: "no answer twice", usage: { inputTokens: pick([0, 7]), outputTokens: pick([0, 3]), totalTokens: 10 } };
  return { kind, message: pick(["502 bad gateway", "401 unauthorized", "insufficient_quota: billing cycle limit reached", "overloaded 529"]) };
}
for (let i = 0; i < 220; i++) {
  const input = {
    config: { mode: pick(["auto", "auto", "always", "critical-only", "disabled"]), threshold: pick([0.5, 0.9]), reviewTimeoutMs: pick([0, 25, 25, 60000]) },
    confidence: pick([0.1, 0.1, 0.45, 0.45, 0.95]),
    task: task(),
    original: clean({
      text: maybe(0.8, () => pick([...REPLIES, "x".repeat(499) + "😀".repeat(300)])),
      toolCalls: maybe(0.4, () => some(int(3), () => ({ name: pick(["file_write", "file_read", "shell_exec"]), input: pick([{}, { path: "a.cs" }, { content: "y".repeat(186) + "😀😀😀" }]) }))),
    }),
    prompt: pick(["do the thing", "p".repeat(299) + "😀".repeat(200), ""]),
    reviewer: pick(["rev", "rev-two"]),
    behaviours: some(2, behaviour),
  };
  if (input.config.reviewTimeoutMs === 0 || input.config.reviewTimeoutMs === 60000) {
    for (const b of input.behaviours) if (b.kind === "hang" || b.kind === "rejectOnAbort") b.kind = "throw";
  }
  await rec.caseAsync(`consensus ${i}`, "consensus", input, () => runConsensus(input));
}

rec.write();
