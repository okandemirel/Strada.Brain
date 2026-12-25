// Records what the learning pipeline and the error learning hooks do, for
// `crates/sb-learning/tests/lrn3_replay.rs`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN3/pipeline-record.ts \
//        rust/fixtures/sb-learning/W5-LRN3/pipeline.json
//
// A case is a list of calls on one fresh database, on a clock that only `advance` moves. After
// each call come the events it emitted, the calls it made on the fakes and the tables it
// changed. Times in the inputs are offsets from the start of the case. With SB_SEED set, other
// inputs are drawn (the held-out run).
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createLogger } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { runCase, T0, type Step } from "./pipeline-world.js";

const out = recorder("sb-learning/W5-LRN3");
createLogger("error", join(tmpdir(), "record.log"));

const next = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

async function record(name: string, steps: Step[]): Promise<void> {
  await out.caseAsync(name, "run", steps, () => runCase(steps));
}

// ─── Inputs ──────────────────────────────────────────────────────────────────

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const WORDS = [
  "compile", "error", "CS0246", "namespace", "missing", "Unity", "İstanbul", "straße", "😀", "öğren", "use", "don't",
  "never", "async", "test", "a.b", "(x)", "\n", "  ", "_", "'", '"', "Component", "module", "ECS", "Assets/Player.cs",
];
const words = (n = 5): string => some(1 + int(n), () => pick(WORDS)).join(" ");
const long = (): string => (chance(0.15) ? words(3).repeat(40) + "😀".repeat(int(200)) : words(9));
const TOOLS = ["file_edit", "shell_exec", "dotnet_build", "file_read"];
const SESSIONS = ["chat-1", "chat-2"];
const STATUSES = ["proposed", "active", "deprecated", "evolved", "permanent", "quarantined"];
const TYPES = ["error_fix", "tool_usage", "correction", "verification", "optimization", "user_teaching", "error_pattern"];

const input = (): Record<string, unknown> =>
  pick<Record<string, unknown>>([
    { path: "Assets/Player.cs" }, { path: " ./src\\a.ts " }, { file_path: "Assets/Enemy.cs", content: "x" },
    { command: "dotnet build" }, { command: "A=1 cd x && dotnet build -c Debug" }, { command: "npm test | tee log" },
    { query: "nothing" }, {},
  ]);

function instinct(id: string, over: Record<string, unknown> = {}): any {
  return {
    id,
    name: `rule ${id}`,
    type: pick(TYPES),
    status: pick(STATUSES),
    confidence: pick([0.2, 0.35, 0.5, 0.72, 0.91, 0.96]),
    triggerPattern: pick(["CS0246 namespace missing", words(), "compile error in Unity Component"]),
    action: chance(0.3) ? JSON.stringify({ tool: pick(TOOLS), description: words(), solution: words() }) : words(9),
    contextConditions: chance(0.5) ? [] : [{ id: `ctx_${id}`, type: pick(["tool_name", "error_code"]), value: pick([...TOOLS, "CS0246"]), match: "include" }],
    stats: { timesSuggested: int(30), timesApplied: int(30), timesFailed: int(5), successRate: 0.5, averageExecutionMs: 0 },
    createdAt: -int(40) * DAY,
    updatedAt: -int(10) * DAY,
    sourceTrajectoryIds: [],
    tags: [],
    ...(chance(0.3) ? { userId: pick(["u-one", "u-two"]) } : {}),
    ...(chance(0.3) ? { bayesianAlpha: 1 + int(30), bayesianBeta: 1 + int(5) } : {}),
    ...over,
  };
}

function toolResult(over: Record<string, unknown> = {}): any {
  const success = chance(0.55);
  return {
    sessionId: pick(SESSIONS),
    toolName: pick(TOOLS),
    input: input(),
    output: long(),
    success,
    ...(success || chance(0.4) ? {} : {
      errorDetails: {
        category: pick(["compilation", "runtime", "unknown", "nonsense"]),
        code: pick(["CS0246", "CS0103", "E_BAD", "not a code!"]),
        message: words(),
        ...(chance(0.6) ? { file: pick(["Assets/Player.cs", "/etc/x", "../y.cs"]), line: int(100) } : {}),
      },
    }),
    ...(chance(0.4) ? { taskRunId: pick(["run-1", "run-2", " "]) } : {}),
    ...(chance(0.5) ? { appliedInstinctIds: some(1 + int(2), () => pick(["i0", "i1", "i2", "gone"])) } : {}),
    ...(chance(0.3) ? { retryCount: int(3) } : {}),
    timestamp: -int(1000) || 0,
    ...over,
  };
}

const errorContext = (over: Record<string, unknown> = {}): any => ({
  toolName: pick(TOOLS),
  errorOutput: pick([
    "error CS0246: The type or namespace name 'Foo' could not be found",
    "NullReferenceException: Object reference not set at Assets/Player.cs:12",
    long(),
  ]),
  analysis: {
    summary: words(),
    recoveryInjection: chance(0.5) ? "" : words(),
    ...(chance(0.6) ? { errors: [{ code: pick(["CS0246", "CS0103"]), message: words(), file: "Assets/Player.cs", line: 3 }] } : {}),
  },
  sessionId: pick(SESSIONS),
  ...(chance(0.4) ? { taskRunId: pick(["run-1", "run-2"]) } : {}),
  ...(chance(0.3) ? { userId: pick(["u-one", "u-two"]) } : {}),
  ...(chance(0.3) ? { filePath: "Assets/Player.cs" } : {}),
  timestamp: -int(1000) || 0,
  ...over,
});

const newPipeline = (over: Record<string, unknown> = {}): Step => ["new", { bus: true, embed: chance(0.3), ...over }];
const seeded = (n: number, over: () => Record<string, unknown> = () => ({})): Step[] =>
  some(n, (i): Step => ["put", instinct(`i${i}`, over())]);

// ─── Fixed cases ─────────────────────────────────────────────────────────────

await record("a creation gate above the cap is refused", [["new", { config: { minConfidenceForCreation: 0.6 } }]]);
await record("targets and repairs", [
  ...[null, "x", {}, { path: "  " }, { path: "./a\\b" }, { filename: "f", command: "c" }, { command: " ls " }].flatMap((a): Step[] => [
    ["repair", a, { path: "a/b" }], ["repair", a, a],
  ]),
  ...some(30, (): Step => ["repair", input(), input()]),
  ...["", "  ", "When x fails with this pattern, the resolution involved: y", "When x fails with this pattern, the resolution was to retry with corrected input", "fix it"]
    .map((a): Step => ["unverified", a]),
  ...[0, 1, 25, 200].map((n): Step => ["bar", { enabled: true, deprecatedThreshold: 0.3, activeThreshold: 0.7, evolutionThreshold: 0.9, autoEvolveThreshold: 0.95, maxInitial: 0.5, coolingPeriodDays: 7, coolingMinObservations: 10, coolingMaxFailures: 3, promotionMinObservations: n, verdictCleanSuccess: 0.9, verdictRetrySuccess: 0.6, verdictFailure: 0.2 }]),
]);
await record("every type considered and created, with and without a confidence", [
  ["new", {}],
  ...TYPES.flatMap((type, i): Step[] => [
    ["consider", { type, triggerPattern: `trigger number ${i} ${"abcdefg"[i]!.repeat(20)}`, action: `action ${"gfedcba"[i]!.repeat(25)}`, toolName: "file_edit" }],
    ["consider", { type, triggerPattern: `second ${"hijklmn"[i]!.repeat(30)}`, action: `other ${"nmlkjih"[i]!.repeat(30)}`, confidence: i / 7, scopeType: "user", userId: "u-one" }],
    ["create", { name: `made ${i}`, type, status: "proposed", confidence: 0.45, triggerPattern: `made ${i}`, action: "do it", contextConditions: [] }],
  ]),
  ["stats"],
]);
await record("corrections of every source", [
  ["new", { embed: true }],
  ...["reaction", "button", "natural_language", "file_heuristic"].map((source, i): Step => [
    "recordCorrection", { original: `before ${"qrstuv"[i]!.repeat(40)}`, corrected: `after ${"vutsrq"[i]!.repeat(40)}`, source, ...(i % 2 ? { userId: "u-one" } : {}) },
  ]),
  ["recordCorrection", { original: long().repeat(20), corrected: long().repeat(20), source: "natural_language" }],
  ["teach", "always NOEMBED use the pool " + long().repeat(10), { scope: "user", user: "u-one" }],
  ["teach", "", { scope: "universal" }],
]);
await record("tool results interleaved", [
  ["new", { bus: true, embed: true }],
  ...seeded(3, () => ({ status: "active" })),
  ["fire", ["handle", toolResult({ sessionId: "chat-1", toolName: "shell_exec", success: false, input: { command: "dotnet build" } })]],
  ["fire", ["handle", toolResult({ sessionId: "chat-1", toolName: "shell_exec", success: true, input: { command: "dotnet build" }, appliedInstinctIds: ["i0"] })]],
  ["fire", ["observeCorrection", { sessionId: "chat-1", toolName: "file_edit", originalInput: {}, originalOutput: "error one", correctedOutput: "ok", correction: "use the other overload instead" }]],
  ["fire", ["handle", toolResult({ sessionId: "chat-2", success: false, appliedInstinctIds: ["i1", "i2"] })]],
  ["settle"],
  ["flush"],
  ["clearRun", "chat-1", { verdict: { success: true } }],
  ["clearRun", "chat-2", {}],
]);
await record("errors and corrections of the hooks interleaved", [
  ["new", { embed: true }],
  ["before", errorContext({ sessionId: "chat-1", toolName: "dotnet_build" })],
  ["fire", ["after", { errorContext: errorContext({ sessionId: "chat-1", toolName: "dotnet_build" }), action: "add the missing using directive", success: true }]],
  ["fire", ["after", { errorContext: errorContext({ sessionId: "chat-2", toolName: "file_edit" }), action: "guard the reference before use", success: true, resolutionTool: "file_edit" }]],
  ["fire", ["consider", { type: "error_fix", triggerPattern: "unrelated thing zzz", action: "another thing yyy" }]],
  ["settle"],
]);
await record("timers", [
  ["new", { bus: true, config: { detectionIntervalMs: 1000, evolutionIntervalMs: 2500 } }],
  ...seeded(4),
  ["trajectory", { sessionId: "chat-1", taskDescription: "a task", steps: [{ stepNumber: 1, toolName: "shell_exec", input: { command: "x" }, result: { kind: "error", error: { category: "compilation", code: "CS0246", message: "m" } }, timestamp: 0, durationMs: 1 }, { stepNumber: 2, toolName: "shell_exec", input: { command: "y" }, result: { kind: "success", output: "ok" }, timestamp: 1, durationMs: 1 }], outcome: { success: true, totalSteps: 2, hadErrors: true, errorCount: 1, durationMs: 2 } }],
  ["start"],
  ["start"],
  ["advance", 999],
  ["advance", 1],
  ["advance", 4000],
  ["stop"],
  ["advance", 10_000],
  ["stats"],
]);
await record("disabled pipelines do not start", [["new", { config: { enabled: false } }], ["start"], ["advance", DAY]]);
await record("retention", [
  ["new", { bus: true }],
  ...seeded(8, () => ({ createdAt: -int(400) * DAY, updatedAt: -int(400) * DAY })),
  ["shown", { sessionId: "chat-1", instinctIds: ["i0", "i1"], shownAt: -200 * DAY }],
  ["handle", toolResult({ success: false })],
  ["flush"],
  ["advance", 100 * DAY],
  ["prune", "history"], ["prune", "exposures"], ["prune", "observations"],
  ["evolve"],
]);
for (const mode of ["run", "hold", "refuse", "abandon", "throw"]) {
  await record(`a settlement barrier that will ${mode}`, [
    ["new", { bus: true }],
    ...seeded(2, () => ({ status: "active", contextConditions: [] })),
    ["barrier", mode],
    ["shown", { sessionId: "chat-1", instinctIds: ["i0", "i1"], shownAt: -50 }],
    ["emit", "tool:result", toolResult({ sessionId: "chat-1", success: true, appliedInstinctIds: ["i0", "i1"] })],
    ["clearRun", "chat-1", { verdict: { success: false, verdictScore: 0.1 } }],
    ["release"],
    ["applied", { sessionId: "chat-1", instinctId: "i0", success: true, verdictScore: 0.9, confidenceBefore: 0.5, confidenceAfter: 0.6 }],
  ]);
}
await record("the note writer", [
  ["new", { embed: true }],
  ["writer"],
  ["create", { name: 'a "quoted"\nname', type: "error_fix", status: "active", confidence: 0.9, triggerPattern: long().repeat(20), action: long().repeat(20), contextConditions: [] }],
  ["create", { name: "NONOTE", type: "error_fix", status: "active", confidence: 0.9, triggerPattern: "t", action: "NONOTE", contextConditions: [] }],
  ["trajectory", { sessionId: "chat-1", taskDescription: "clean " + long(), steps: [{ stepNumber: 1, toolName: "file_edit", input: {}, result: { kind: "success", output: "ok" }, timestamp: 0, durationMs: 1 }], outcome: { success: true, totalSteps: 1, hadErrors: false, errorCount: 0, durationMs: 2 } }],
]);
await record("unknown things", [
  ["new", { bus: true }],
  ["applied", { sessionId: "s", instinctId: "nobody", success: true, verdictScore: 1, confidenceBefore: 0, confidenceAfter: 1 }],
  ["notApplied", { sessionId: "s", instinctId: "nobody", betaDelta: 0.5 }],
  ["verdict", { trajectoryId: "traj_nobody", judgeType: "human", score: 1, dimensions: {} }],
  ["trust", { instinctId: "nobody", signal: "approval" }],
  ["warning", { instinctId: "nobody", toolName: "t", accepted: false }],
  ["evidence", "nobody", true],
  ["reinforce", "nobody", { errorContext: errorContext(), success: true }],
  ["penalize", "nobody", { errorContext: errorContext(), reason: "r" }],
  ["discard", "nobody"],
  ["evict", "s"],
  ["clearRun", "s", {}],
  ["detect"],
]);

// ─── Drawn cases ─────────────────────────────────────────────────────────────

const ids = ["i0", "i1", "i2", "i3"];
const run = (): Record<string, unknown> => ({
  sessionId: pick(SESSIONS),
  ...(chance(0.4) ? { taskRunId: pick(["run-1", "run-2"]) } : {}),
});

function drawn(): Step {
  switch (int(21)) {
    case 0: case 1: case 2: case 3: return ["handle", toolResult()];
    case 4: return ["emit", "tool:result", toolResult()];
    case 5: return ["shown", { ...run(), instinctIds: some(1 + int(3), () => pick([...ids, "gone"])), ...(chance(0.5) ? { shownAt: -int(5000) || 0 } : {}), ...(chance(0.2) ? { exposureRunId: "x-1" } : {}) }];
    case 6: return ["notApplied", { ...run(), instinctId: pick(ids), betaDelta: pick([0, 0.5, 1]), ...(chance(0.5) ? { exposedAt: -int(3) * 100 || 0 } : {}), ...(chance(0.2) ? { exposureRunId: "x-1" } : {}) }];
    case 7: return ["applied", { ...run(), instinctId: pick(ids), success: chance(0.6), verdictScore: pick([0.1, 0.9]), confidenceBefore: 0.5, confidenceAfter: pick([0.4, 0.6]), ...(chance(0.5) ? { exposedAt: -int(3) * 100 || 0 } : {}) }];
    case 8: return ["clearRun", pick(SESSIONS), { ...(chance(0.6) ? { verdict: { success: chance(0.5), ...(chance(0.5) ? { verdictScore: pick([0.15, 0.9]) } : {}) } } : {}), ...(chance(0.4) ? { runId: pick(["run-1", "run-2"]) } : {}) }];
    case 9: return ["trust", { instinctId: pick(ids), signal: pick(["approval", "rejection"]), ...(chance(0.8) ? { userId: pick(["u-one", "u-two"]) } : {}), ...(chance(0.4) ? { requesterUserId: pick(["u-one", "u-two"]) } : {}), ...(chance(0.4) ? { runId: "run-1" } : {}) }];
    case 10: return ["warning", { instinctId: pick(ids), toolName: pick(TOOLS), accepted: chance(0.5), userId: pick(["u-one", "u-two"]), ...(chance(0.4) ? { runId: "run-1" } : {}) }];
    case 11: return ["evidence", pick(ids), chance(0.6)];
    case 12: return ["status", pick(ids), { confidence: pick([0.1, 0.29, 0.5, 0.71, 0.92, 0.97]), bayesianAlpha: 1 + int(40), bayesianBeta: 1 + int(6), ...(chance(0.3) ? { coolingStartedAt: -8 * DAY + T0, coolingFailures: int(4) } : {}) }];
    case 13: return ["observeCorrection", { sessionId: pick(SESSIONS), toolName: pick(TOOLS), originalInput: input(), originalOutput: long(), correctedOutput: words(), correction: long() }];
    case 14: return ["before", errorContext()];
    case 15: return ["after", { errorContext: errorContext(), action: long(), success: chance(0.7), ...(chance(0.4) ? { resolutionTool: pick(TOOLS) } : {}), ...(chance(0.3) ? { resolutionTimeMs: int(5000), attempts: int(4) } : {}), ...(chance(0.5) ? { appliedInstinctIds: [pick(ids)] } : {}), ...(chance(0.5) ? { correlationId: "$corr" } : {}), ...(chance(0.3) ? { derivation: pick(["observed-success", "reported"]) } : {}) }];
    case 16: return chance(0.5)
      ? ["reinforce", pick(ids), { errorContext: errorContext(), success: chance(0.6), ...(chance(0.5) ? { verdictScore: pick([0.15, 0.9]) } : {}) }]
      : ["penalize", pick(ids), { errorContext: errorContext(), reason: words() }];
    case 17: return ["emit", "feedback:reaction", { type: pick(["thumbs_up", "thumbs_down"]), instinctIds: some(1 + int(2), () => pick(ids)), source: pick(["reaction", "button"]), userId: pick(["u-one", "u-two"]), ...(chance(0.4) ? { runId: "run-1" } : {}), ...(chance(0.4) ? { warnedRules: [{ instinctId: pick(ids), toolName: pick(TOOLS) }] } : {}), timestamp: 0 }];
    case 18: return ["trajectory", { ...run(), taskDescription: long(), ...(chance(0.4) ? { chatId: "chat-1", userId: "u-one", projectId: "/proj" } : {}), steps: some(int(4), (i) => ({ stepNumber: i + 1, toolName: pick(TOOLS), input: input(), result: chance(0.5) ? { kind: "success", output: words() } : { kind: "error", error: { category: "compilation", code: "CS0246", message: words() } }, timestamp: i, durationMs: 1 })), outcome: { success: chance(0.7), totalSteps: 2, hadErrors: chance(0.3), errorCount: 0, durationMs: 9 }, ...(chance(0.6) ? { appliedInstinctIds: some(1 + int(3), () => pick(ids)) } : {}) }];
    case 19: return pick<Step>([["detect"], ["evolve"], ["flush"], ["stats"], ["evict", pick(SESSIONS)], ["toolUse", { sessionId: "chat-1", toolName: "shell_exec", input: {}, output: "o", success: false, errorDetails: { category: "runtime", message: words() } }]]);
    default: return ["advance", pick([1000, 6 * 60_000, 11 * 60_000, DAY, 8 * DAY])];
  }
}

for (let c = 0; c < 80; c++) {
  const steps: Step[] = [
    newPipeline({ config: { ...(chance(0.3) ? { trajectoryLevelCredit: true } : {}), ...(chance(0.2) ? { maxInstincts: 3 } : {}), ...(chance(0.2) ? { minConfidenceForCreation: pick([0, 0.5]) } : {}) } }),
    ["setProjectPath", "/proj"],
    ...seeded(2 + int(3), () => (chance(0.5) ? { status: "active" } : {})),
    ...(chance(0.15) ? [["writer"] as Step] : []),
  ];
  for (let n = 8 + int(14); n > 0; n--) steps.push(drawn());
  await record(`drawn ${c}`, steps);
}

out.write();
