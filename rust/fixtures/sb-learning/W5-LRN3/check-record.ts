// Records the cases of `crates/sb-learning/tests/lrn3_check_replay.rs`: what the inputs of
// `pipeline-record.ts` do not reach.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN3/check-record.ts \
//        rust/fixtures/sb-learning/W5-LRN3/check-pipeline.json
//
// With SB_SEED set, other inputs are drawn, and more of them: for looking, not for keeping.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createLogger } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { runCase, type Step } from "./pipeline-world.js";

const out = recorder("sb-learning/W5-LRN3-check");
createLogger("error", join(tmpdir(), "record.log"));

const next = random(Number(process.env.SB_SEED ?? 90417));
const DRAWN = process.env.SB_SEED === undefined ? 1 : 40;
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));
const maybe = (p: number, over: () => Record<string, unknown>): Record<string, unknown> => (chance(p) ? over() : {});

const record = (name: string, steps: Step[]): Promise<void> =>
  out.caseAsync(name, "run", steps, () => runCase(steps));

async function drawn(family: string, make: () => Step[]): Promise<void> {
  for (let c = 0; c < DRAWN; c++) await record(`${family} ${c}`, gathered(make()));
}

/** Some neighbours of the calls that await become one call started in one go. */
const AWAITING = new Set(["handle", "after", "consider", "observeCorrection", "recordCorrection", "detect"]);
const awaits = ([op, , b]: Step): boolean => AWAITING.has(op) || (op === "as" && awaits(b as unknown as Step));
function gathered(steps: Step[]): Step[] {
  const all: Step[] = [];
  for (let i = 0; i < steps.length; ) {
    let end = i;
    if (chance(0.35)) while (end < steps.length && end - i < 4 && awaits(steps[end]!)) end++;
    if (end - i > 1) all.push(["together", steps.slice(i, end)]);
    else all.push(steps[(end = i)]!);
    i = Math.max(end, i + 1);
  }
  return all;
}

// ─── Inputs ──────────────────────────────────────────────────────────────────

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const BAYESIAN = {
  enabled: true, deprecatedThreshold: 0.3, activeThreshold: 0.7, evolutionThreshold: 0.9, autoEvolveThreshold: 0.95,
  maxInitial: 0.5, coolingPeriodDays: 7, coolingMinObservations: 10, coolingMaxFailures: 3, promotionMinObservations: 25,
  verdictCleanSuccess: 0.9, verdictRetrySuccess: 0.6, verdictFailure: 0.2,
};
const HIGH = "\ud83d";
const LOW = "\ude00";
const LETTERS = ["İSTANBUL", "ΟΔΥΣΣΕΥΣ", "Straße", "ǅ", "ﬁle", "çığ", "K", "ſ", "\u00a0", "\u2028", "\ufeff", "😀", HIGH, LOW, "é", "e\u0301"];
const FAILURES = [
  "error CS0246: The type 'Kettle' could not be found",
  "  12 | throw new InvalidOperationException(x)\nBuild failed: Kettle.cs is missing a brace",
  "Cannot open the harbour gate\r\nCannot open the harbour gate\r\n  7| invalid lantern value",
  "NullReferenceException: lantern was missing\n\"errors\": 3,\nerrors: 3",
  "all fine here",
  "exceptional weather, misfailed nothing",
];
const ACTIONS = [
  "add the missing using directive for the Kettle namespace",
  "Add the `missing` using directive   for the Kettle namespace!!",
  "guard the lantern reference before the first frame",
  "Rebuild",
  "",
  "   ",
];
const TOOLS = ["file_edit", "shell_exec", "dotnet_build"];
const TARGETS = [
  { path: "Assets/Kettle.cs" }, { path: ".\\Assets\\Kettle.cs" }, { file_path: "Assets/Lantern.cs" }, { command: "dotnet build" },
  { command: "FOO=1 dotnet   build -v q" }, { command: "dotnet restore&&DOTNET build;" }, { command: "a ||| dotnet build" }, {},
];
const letters = (n = 4): string => some(1 + int(n), () => pick([...LETTERS, "lantern", "kettle", "gate"])).join(pick([" ", ""]));
/** Text whose pairs lie across the places where the original cuts. */
const across = (cut: number): string => "a".repeat(cut - 1 - int(2)) + "😀".repeat(3) + letters();

function rule(id: string, over: Record<string, unknown> = {}): any {
  return {
    id, name: `rule ${id}`, type: "error_fix", status: "active", confidence: 0.6, triggerPattern: FAILURES[0],
    action: ACTIONS[0], contextConditions: [],
    stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0, averageExecutionMs: 0 },
    createdAt: -DAY, updatedAt: -DAY, sourceTrajectoryIds: [], tags: [], ...over,
  };
}
const stats = (timesApplied: number, timesFailed: number): any =>
  ({ stats: { timesSuggested: 0, timesApplied, timesFailed, successRate: 0, averageExecutionMs: 0 } });

function result(over: Record<string, unknown> = {}): any {
  const success = chance(0.5);
  return {
    sessionId: "chat-1", toolName: pick(TOOLS), input: pick(TARGETS), output: pick(FAILURES), success,
    ...(success || chance(0.3) ? {} : { errorDetails: details() }), timestamp: -int(500) || 0, ...over,
  };
}
const details = (): any => ({
  category: pick(["compilation", "syntax", "runtime", "teapot"]), code: pick(["CS0246", "CS0103", "", "TS2304", "cs0246"]), message: letters(),
  ...maybe(0.6, () => ({ file: pick(["Assets/Kettle.cs", "", "C:\\x.cs", "a/../b.cs", "Assets/İ.cs"]) })), ...maybe(0.5, () => ({ line: pick([0, -1, 7, 1.5]) })),
});
const failure = (over: Record<string, unknown> = {}): any => ({
  toolName: pick(TOOLS), errorOutput: pick(FAILURES),
  analysis: { summary: pick(["missing_type", "undefined_symbol access", "type_mismatch syntax", "missing_reference", "none"]), recoveryInjection: "" },
  sessionId: "chat-1", timestamp: 0, ...over,
});

// ─── The families ────────────────────────────────────────────────────────────

const IDS = ["i0", "i1", "i2"];
const USERS = ["u-one", "u-two", " u-one ", "", "  "];
const RUNS = ["run-1", "run-2", " run-1 ", ""];
/** A finished run that applied every rule, so that its requester can judge it. */
const finished = (run: string): Step[] => [
  ["emit", "tool:result", result({ taskRunId: run, appliedInstinctIds: IDS })],
  ["clearRun", "chat-1", { runId: run, verdict: { success: chance(0.7) } }],
];

await drawn("people judge the runs they asked for", () => [
  ["new", { bus: true }],
  ...IDS.map((id, i): Step => ["put", rule(id, { ...maybe(0.5, () => ({ trustLevel: pick(["new", "suggest_only", "warn_enabled", "auto_enabled"]) })), ...(i === 2 ? { seed: true } : {}), status: pick(["active", "permanent", "proposed"]) })]),
  ...["run-1", "run-2", "run-3", "run-4"].flatMap(finished),
  ...some(30, (): Step => {
    const who = chance(0.6)
      ? { userId: pick(["u-one", " u-one ", "u-two"]), requesterUserId: "u-one", runId: pick(["run-1", " run-1", "run-2", "run-3", "run-4"]) }
      : { ...maybe(0.9, () => ({ userId: pick(USERS) })), ...maybe(0.9, () => ({ requesterUserId: pick(USERS) })), ...maybe(0.9, () => ({ runId: pick(RUNS) })) };
    switch (int(7)) {
      case 0: case 1: return ["emit", "tool:result", result({ taskRunId: pick(RUNS), appliedInstinctIds: IDS, sessionId: pick(["chat-1", "chat-2"]) })];
      case 2: return ["clearRun", pick(["chat-1", "chat-2"]), { runId: pick(RUNS), ...maybe(0.7, () => ({ verdict: { success: chance(0.7) } })) }];
      case 3: return ["signal", { instinctId: pick(IDS), signal: pick(["approval", "approval", "rejection"]), ...who }];
      case 4: return ["warned", { instinctId: pick([...IDS, "gone"]), toolName: pick(TOOLS), accepted: chance(0.6), ...who }];
      default: return ["emit", "feedback:reaction", { type: pick(["thumbs_up", "thumbs_up", "thumbs_down"]), instinctIds: some(int(4), () => pick([...IDS, "gone"])), source: pick(["reaction", "button"]), ...who, ...maybe(0.5, () => ({ warnedRules: some(1 + int(3), () => ({ instinctId: pick(IDS), toolName: pick(TOOLS) })) })), timestamp: 0 }];
    }
  }),
  ["ledger", "i0"], ["ledger", "i1"], ["suspects", true],
]);

await drawn("windows of several sessions", () => {
  const n = 1 + int(5);
  return [
    ["new", { embed: chance(0.3), config: { batchSize: pick([0, 1, 3, 5, 6.5, 10]), minObservationsBeforeLearning: pick([0, 1, 3, 9]) } }],
    ...some(50, (i): Step => {
      const success = chance(0.6);
      const call: Step = ["handle", {
        sessionId: pick(["chat-1", "chat-1", "chat-2"]), toolName: chance(0.85) ? TOOLS[(i % n) % 3] : pick(["a->b", "c"]),
        input: {}, output: "x", success, ...(success ? {} : { errorDetails: details() }), timestamp: 0,
      }];
      return call;
    }),
    ["detect"], ["stats"],
  ];
});

await drawn("results not waited for", () => [
  ["new", { bus: true, embed: chance(0.3), config: { batchSize: pick([1, 3, 5, 10]), minObservationsBeforeLearning: pick([1, 3, 9]) } }],
  ...some(30, (): Step => {
    const call: Step = ["handle", {
      sessionId: pick(["chat-1", "chat-1", "chat-2"]), toolName: pick(["shell_exec", "shell_exec", "a->b"]), input: {}, output: "x",
      ...(chance(0.6) ? { success: true } : { success: false, errorDetails: { category: "runtime", code: "CS0246", message: "m" } }), timestamp: 0,
    }];
    return chance(0.4) ? ["fire", call] : call;
  }),
  ["settle"], ["stats"],
]);

await drawn("a life of many runs", () => {
  const config = { ...BAYESIAN, coolingMinObservations: pick([2, 5]), promotionMinObservations: pick([3, 6]), coolingMaxFailures: pick([0, 1, 3]), coolingPeriodDays: pick([0.5, 7]), autoEvolveThreshold: pick([0.95, 0.6]), activeThreshold: pick([0.55, 0.7]) };
  const steps: Step[] = [["new", { bus: true, bayesian: config }], ["writer"], ["setProjectPath", "/no-such-place/harbour"]];
  for (const id of IDS) steps.push(["put", rule(id, { status: pick(["proposed", "active", "permanent", "quarantined"]), confidence: pick([0.31, 0.5, 0.66]), ...stats(int(4), int(4)), ...maybe(0.5, () => ({ bayesianAlpha: 1 + int(4), bayesianBeta: 1 + int(4) })), action: letters(6) })]);
  let good = chance(0.5);
  for (let r = 0; r < 26; r++) {
    if (chance(0.2)) good = !good;
    const run = { ...maybe(0.6, () => ({ taskRunId: `run-${r}` })) } as { taskRunId?: string };
    if (chance(0.3)) steps.push(["shown", { sessionId: "chat-1", ...run, instinctIds: [" i0 ", "i1", ""], shownAt: -int(900) || 0 }]);
    steps.push(["emit", "tool:result", result({ ...run, success: good, appliedInstinctIds: IDS, ...maybe(0.3, () => ({ retryCount: int(3) })) })]);
    if (chance(0.2)) steps.push(["notApplied", { sessionId: "chat-1", ...run, instinctId: pick(IDS), betaDelta: 0.25, exposedAt: -int(3) || 0 }]);
    steps.push(["clearRun", "chat-1", { ...(run.taskRunId ? { runId: run.taskRunId } : {}), ...maybe(0.8, () => ({ verdict: { success: good, ...maybe(0.3, () => ({ verdictScore: pick([0, 0.3, 1]) })) } })) }]);
    if (chance(0.2)) steps.push(["emit", "tool:result", result({ ...run, success: !good, appliedInstinctIds: IDS })]);
    if (chance(0.15)) steps.push(["advance", pick([MINUTE, 0.6 * DAY, 8 * DAY])]);
    if (chance(0.15)) steps.push(["evolve"]);
    if (chance(0.15)) steps.push(["evidence", pick(IDS), good]);
  }
  steps.push(["tickEvolution"], ["ledger", "i0"], ["ledger", "i1"], ["ledger", "i2"], ["suspects", false], ["coverage"], ["prune", "history"]);
  return steps;
});

await drawn("errors offered, resolved and forgotten", () => {
  const steps: Step[] = [["new", { bus: true, embed: chance(0.3), ...maybe(0.3, () => ({ config: { minConfidenceForCreation: 0.5 } })) }]];
  if (chance(0.9)) steps.push(["enable"]);
  for (const id of ["i0", "i1", "i2", "i3"]) steps.push(["put", rule(id, { status: pick(["active", "proposed", "permanent", "evolved", "quarantined", "deprecated"]), confidence: pick([0.5, 0.6, 0.9]), triggerPattern: pick(FAILURES), action: chance(0.2) ? across(200) : pick(ACTIONS), type: pick(["error_fix", "error_fix", "correction"]), ...maybe(0.5, () => ({ contextConditions: [{ id: `c-${id}`, type: pick(["error_code", "tool_name"]), value: pick(["CS0246", "shell_exec"]), match: "include" }] })), ...maybe(0.2, () => ({ userId: "u-one" })) })]);
  let offers = 0;
  for (let i = 0; i < 24; i++) {
    const run = maybe(0.3, () => ({ taskRunId: pick(["run-1", " run-2 ", " "]) }));
    const who = maybe(0.3, () => ({ userId: pick(["u-one", "u-two", ""]) }));
    if (offers === 0 || chance(0.45)) {
      offers++;
      steps.push(["before", failure({ ...run, ...who, timestamp: i, ...maybe(0.2, () => ({ errorOutput: across(100) + " error CS0246" })), ...maybe(0.2, () => ({ toolName: "" })) })]);
    } else if (chance(0.8)) {
      const after = { errorContext: failure({ ...run, ...who, timestamp: i }), action: chance(0.2) ? letters(9) : pick(ACTIONS), success: chance(0.75), ...maybe(0.85, () => ({ correlationId: pick([`$corr:${int(offers)}`, ` $corr`, "$corr"]) })), ...maybe(0.6, () => ({ appliedInstinctIds: some(int(3), () => pick(["i0", "i1", " i2 ", "i3", "i0", "gone", " "])) })), ...maybe(0.4, () => ({ taskRunId: pick(["run-1", "run-2", ""]) })), ...maybe(0.3, () => ({ derivation: pick(["observed-success", "reported"]) })) };
      steps.push(["after", after]);
    } else steps.push(pick<Step>([["discard", ` $corr`], ["discard", "$corr"], ["discard", " "], ["advance", 31 * MINUTE], ["clearRun", "chat-1", { verdict: { success: true } }], ["clearRun", "chat-1", { runId: "run-1", verdict: { success: false } }], ["emit", "tool:result", result({ appliedInstinctIds: ["i0", "i1"], ...run })]]));
  }
  steps.push(["coverage"], ["suspects", true], ["ledger", "i0"]);
  return steps;
});

await drawn("rules made, refused, evicted and noted", () => {
  const steps: Step[] = [
    ["new", { bus: true, embed: chance(0.5), config: { maxInstincts: pick([0, 2, 4, 1000]) }, ...maybe(0.5, () => ({ bayesian: { ...BAYESIAN, activeThreshold: pick([0.2, 0.5]) } })) }],
    ...(chance(0.7) ? [["writer"] as Step] : []),
    ...some(3, (i): Step => ["put", rule(`i${i}`, { status: pick(["deprecated", "proposed", "active", "permanent", "evolved"]), confidence: pick([0.1, 0.4]), triggerPattern: letters(5) + " lantern gate kettle" })]),
  ];
  const trigger = (): string => pick([
    "the harbour lantern is missing its kettle", "the harbour lantern is missing its kettles", "The Harbour Lantern Is Missing Its Kettle", `"lantern.gate" : the kettle is on`, "kettles: 12 ,", " 12 | lantern gate kettle",
    "123456789012abcdefghijkl", "12345678901abcdefghijk", "İstanbul öğrenci lantern", across(500), letters(8), " \u2003short lamp\ufeff ", "'open' the \"gate\" 12 times, don't 'wait",
  ]);
  const user = (): Record<string, unknown> => maybe(0.6, () => ({ userId: pick(["u-one", "u-two", ""]) }));
  for (let i = 0; i < 26; i++) {
    let step: Step;
    switch (int(10)) {
      case 0: case 1: case 2: step = ["consider", { type: pick(["error_fix", "correction", "workflow_pattern", "error_pattern"]), triggerPattern: trigger(), action: pick([letters(), across(500), "raise the lantern", "raise the lantern!"]), ...user(), ...maybe(0.5, () => ({ toolName: pick([...TOOLS, ""]) })), ...maybe(0.4, () => ({ scopeType: pick(["user", "project", "global"]) })), ...maybe(0.5, () => ({ confidence: pick([0, 0.39, 0.4, 0.5, 0.9]) })), ...maybe(0.2, () => ({ contextConditions: [] })) }]; break;
      case 3: step = ["create", { name: pick(['"a"\nb ', letters()]), type: "error_fix", status: pick(["active", "proposed", "deprecated"]), confidence: pick([0.2, 0.5, 0.705, 0.995]), triggerPattern: trigger(), action: letters(), contextConditions: [], ...user(), ...maybe(0.4, () => ({ scopeType: "user" })) }]; break;
      case 4: step = ["teach", pick([trigger(), letters(200), across(400)]), { scope: pick(["user", "project", "global"]), ...maybe(0.5, () => ({ user: pick(["u-one", ""]) })) }]; break;
      case 5: step = ["recordCorrection", { original: letters(9), corrected: trigger(), source: pick(["reaction", "button", "natural_language", "file_heuristic"]), ...user() }]; break;
      case 6: step = ["observeCorrection", { sessionId: "chat-1", toolName: pick([...TOOLS, ""]), originalInput: pick(TARGETS), originalOutput: pick([...FAILURES, across(500) + " error"]), correctedOutput: "", correction: pick([...ACTIONS, letters()]) }]; break;
      case 7: step = ["trajectory", { sessionId: "chat-1", taskDescription: pick([across(500), across(80), letters(30), "", ' "\n" ']), steps: some(int(4), (k) => ({ stepNumber: k, toolName: pick(TOOLS), input: pick(TARGETS), result: chance(0.5) ? { kind: "success", output: letters() } : { kind: "error", error: { category: "runtime", ...maybe(0.5, () => ({ code: pick(["", "CS0246"]) })), message: trigger() } }, timestamp: k, durationMs: 1 })), outcome: { success: chance(0.8), totalSteps: pick([1, 4, 5, 1.5]), hadErrors: chance(0.3), errorCount: 0, durationMs: 1 } }]; break;
      case 8: step = pick<Step>([["setProjectPath", ""], ["setProjectPath", "/no-such-place/harbour"], ["setProjectPath", "/no-such-place/İskele"], ["setPromotionThreshold", pick([0, 1, 2])], ["advance", MINUTE], ["scope", "$nth:3", { path: `/no-such-place/${int(4)}`, type: "project" }]]); break;
      default: step = pick<Step>([["detect"], ["detect"], ["flush"], ["stats"], ["verdict", { trajectoryId: "traj_none", judgeType: "human", score: 0.7, dimensions: { quality: 0, efficiency: 1 }, feedback: letters() }]]);
    }
    if (chance(0.3)) step = ["as", { ...maybe(0.8, () => ({ runId: pick(["run-1", ""]) })), ...maybe(0.6, () => ({ campaignId: pick(["harbour", ""]) })) }, step];
    steps.push(step);
  }
  steps.push(["detect"], ["stats"], ["suspects", true]);
  return steps;
});

await drawn("failures waiting for their repair", () => [
  ["new", { embed: chance(0.3), config: { detectionIntervalMs: 4 * MINUTE, evolutionIntervalMs: 9 * MINUTE, observationRetentionDays: pick([0, 0.001, 30]), exposureRetentionDays: pick([0, 90]) } }],
  ...(chance(0.6) ? [["start"] as Step] : []),
  ...some(40, (): Step => {
    const run = maybe(0.4, () => ({ taskRunId: pick(RUNS) }));
    switch (int(12)) {
      case 0: return ["advance", pick([1, 299_999, 300_000, 1, 4 * MINUTE])];
      case 1: return ["evict", pick(["chat-1", "chat", "chat-1:x", "chat-2"]), ...(chance(0.5) ? [pick(RUNS)] : [])] as Step;
      case 2: return ["clearRun", pick(["chat-1", "chat"]), { ...maybe(0.5, () => ({ runId: pick(RUNS) })) }];
      case 3: return ["handle", result({ sessionId: pick(["chat-1", "chat"]), ...run, toolName: "shell_exec", ...(chance(0.2) ? { output: across(100) + " error" } : {}) })];
      case 4: return ["stats"];
      default: return ["handle", result({ sessionId: pick(["chat-1", "chat", "chat-1:x"]), ...run, toolName: pick(["shell_exec", "shell_exec", "x:shell_exec"]), input: pick([...TARGETS, { path: across(200) }, { command: `dotnet build ${across(180)}` }]), ...(chance(0.2) ? { output: across(100) + " error\nerror" } : {}) })];
    }
  }),
  ["stop"],
]);

// ─── The limits and the turns, once each ─────────────────────────────────────

if (process.env.SB_SEED === undefined || process.env.SB_SEED === "1") await fixed();

async function fixed(): Promise<void> {
  const plain = (over: Record<string, unknown> = {}): any =>
    ({ sessionId: "chat-1", toolName: "shell_exec", input: { command: "dotnet build" }, output: FAILURES[0], success: true, timestamp: 0, ...over });
  const bad = (over: Record<string, unknown> = {}): any => plain({ success: false, ...over });
  const offer = (over: Record<string, unknown> = {}): any =>
    ({ toolName: "shell_exec", errorOutput: FAILURES[0], analysis: { summary: "none", recoveryInjection: "" }, sessionId: "chat-1", timestamp: 0, ...over });

  // One run more than are kept, then events of the first, the second and the last.
  await record("late events around the cap of settled runs", [
    ["new", { bus: true }], ["put", rule("i0")],
    ["many", 201, ["emit", "tool:result", plain({ taskRunId: "run-%i", appliedInstinctIds: ["i0"] })]],
    ["many", 201, ["clearRun", "chat-1", { runId: "run-%i", verdict: { success: true } }]],
    ...["run-0", "run-1", "run-200"].flatMap((taskRunId): Step[] => [
      ["emit", "tool:result", bad({ taskRunId, appliedInstinctIds: ["i0"] })],
      ["clearRun", "chat-1", { runId: taskRunId, verdict: { success: false } }],
      ["signal", { instinctId: "i0", signal: "approval", userId: "u-one", requesterUserId: "u-one", runId: taskRunId }],
    ]),
  ]);
  // One run more than are kept, then the credit of the first, the second and the last.
  const judged = (["run-0", "run-1", "run-200"]).flatMap((taskRunId): Step[] => [
    ["emit", "tool:result", plain({ taskRunId, appliedInstinctIds: ["i0"], timestamp: 500 })],
    ["clearRun", "chat-1", { runId: taskRunId, verdict: { success: true } }],
  ]);
  await record("rules shown in more runs than are kept", [
    ["new", { bus: true }], ["put", rule("i0")],
    ["many", 201, ["shown", { sessionId: "chat-1", taskRunId: "run-%i", instinctIds: ["i0"], shownAt: 0 }]], ...judged,
  ]);
  await record("rules left unused in more runs than are kept", [
    ["new", { bus: true }], ["put", rule("i0")],
    ["many", 201, ["notApplied", { sessionId: "chat-1", taskRunId: "run-%i", instinctId: "i0", betaDelta: 0.25, exposedAt: 0 }]], ...judged,
  ]);
  await record("episodes past the cap and past their time", [
    ["new", {}], ["enable"], ["put", rule("i0")],
    ["many", 257, ["before", offer({ errorOutput: "%i error CS0246: The type 'Kettle' could not be found" })]],
    ...[0, 1, 256, 256].map((n): Step => ["after", { errorContext: offer(), action: "raise the lantern", success: true, correlationId: `$corr:${n}`, appliedInstinctIds: ["i0"] }]),
    ["advance", 30 * MINUTE - 1],
    ["after", { errorContext: offer(), action: "raise the lantern again", success: true, correlationId: "$corr:2", appliedInstinctIds: ["i0"] }],
    ["before", offer({ timestamp: 1 })],
    ["advance", 1],
    ["before", offer({ timestamp: 2 })],
    ["after", { errorContext: offer(), action: "raise the other lantern", success: true, correlationId: "$corr:3", appliedInstinctIds: ["i0"] }],
    ["after", { errorContext: offer(), action: "raise the last lantern", success: false, correlationId: "$corr:257", appliedInstinctIds: ["i0"] }],
  ]);
  await record("episodes at the end of their time", [
    ["new", {}], ["enable"], ["put", rule("i0")],
    ["before", offer()], ["advance", 1], ["before", offer({ timestamp: 1 })], ["advance", 30 * MINUTE], ["before", offer({ timestamp: 2 })],
    ...[0, 1].map((n): Step => ["after", { errorContext: offer(), action: `raise lantern ${n}`, success: true, correlationId: `$corr:${n}`, appliedInstinctIds: ["i0"] }]),
  ]);
  await record("failures at the end of their time", [
    ["new", { config: { detectionIntervalMs: 10 * MINUTE } }], ["handle", bad({ sessionId: "older" })], ["advance", 1], ["handle", bad({ sessionId: "newer" })],
    ["start"], ["advance", 10 * MINUTE], ["evict", "older"], ["evict", "newer"], ["stop"],
  ]);
  // Two failures each; the third counts only for the session whose window is still kept.
  const third = (n: number): any => bad({ sessionId: `s-${n}`, input: {}, errorDetails: { category: "runtime", code: `CS100${n}`, message: "m" } });
  await record("more sessions than windows are kept", [
    ["new", { config: { minObservationsBeforeLearning: 1 } }],
    ["many", 2, ["handle", third(0)]], ["many", 2, ["handle", third(1)]],
    ["many", 255, ["handle", plain({ sessionId: "t-%i", input: {} })]],
    ["handle", third(1)], ["handle", third(0)],
  ]);
  for (const wait of [299_999, 300_000, 300_001]) {
    await record(`a repair ${wait} ms after its failure`, [
      ["new", {}], ["handle", bad()], ["advance", wait], ["handle", plain()], ["handle", plain()],
    ]);
  }
  await record("failures of sessions and runs that share a beginning", [
    ["new", {}], ["start"],
    ...["chat-1", "chat-1:x", "chat", "chat\u0000run-1"].flatMap((sessionId): Step[] => [
      ["handle", bad({ sessionId })], ["handle", bad({ sessionId, taskRunId: "run-1" })], ["handle", bad({ sessionId, taskRunId: "run-10", toolName: "x:shell_exec" })],
    ]),
    ["evict", "chat-1", "run-1"], ["evict", "chat"], ["evict", "chat-1"], ["handle", plain({ sessionId: "chat-1:x" })],
    ["advance", 10 * MINUTE], ["advance", 1], ["evict", "chat-1:x"], ["evict", "chat\u0000run-1"], ["stop"],
  ]);
  await record("one rule learned in several projects", [
    ["new", { bus: true }], ["writer"], ["setPromotionThreshold", 2],
    ...["one", "two", "three"].flatMap((place): Step[] => [
      ["setProjectPath", `/no-such-place/${place}`],
      ["teach", "raise the lantern before the gate opens", { scope: "project", user: "u-one" }],
      ["scope", "$nth:0", { path: `/no-such-place/${place}`, type: "project" }],
      ["trajectory", { sessionId: "chat-1", taskDescription: "d", steps: [{ stepNumber: 0, toolName: "file_edit", input: {}, result: { kind: "success", output: "o" }, timestamp: 0, durationMs: 1 }], outcome: { success: true, totalSteps: 1, hadErrors: false, errorCount: 0, durationMs: 1 } }],
      ["detect"], ["evolve"], ["tickEvolution"],
    ]),
  ]);

  // How many turns each call takes, told by which of sixty calls of a known length end before it.
  const step = (stepNumber: number, result: any): any => ({ stepNumber, toolName: "shell_exec", input: {}, result, timestamp: 0, durationMs: 1 });
  const learned: Step = ["trajectory", { sessionId: "chat-1", taskDescription: "d", outcome: { success: true, totalSteps: 2, hadErrors: true, errorCount: 1, durationMs: 1 },
    steps: [step(0, { kind: "error", error: { category: "runtime", message: FAILURES[0] } }), step(1, { kind: "success", output: "o" })] }];
  const consider: Step = ["consider", { type: "error_fix", triggerPattern: FAILURES[0], action: "raise the lantern" }];
  const looped: Step = ["handle", bad({ input: {}, errorDetails: { category: "runtime", code: "CS0246", message: "m" } })];
  const after = (over: Record<string, unknown> = {}): Step => ["after", { errorContext: offer(), action: "raise the lantern", success: true, ...over }];
  const timed: [string, Step[], Step][] = [
    ["a detection over nothing", [], ["detect"]], ["a detection that learns", [learned], ["detect"]],
    ["a refused creation", [], ["consider", { type: "error_fix", triggerPattern: "x", action: "y" }]], ["a creation", [], consider], ["a second creation", [consider], consider],
    ["a creation without a vector", [], ["consider", { type: "error_fix", triggerPattern: "the NOEMBED lantern is missing", action: "y" }]],
    ["a correction seen", [], ["observeCorrection", { sessionId: "chat-1", toolName: "shell_exec", originalInput: {}, originalOutput: FAILURES[0], correctedOutput: "", correction: "raise the lantern" }]],
    ["a correction told", [], ["recordCorrection", { original: "o", corrected: "raise the lantern first", source: "button" }]],
    ["a result", [], ["handle", plain()]], ["a failed result", [], looped], ["a repair", [["handle", bad()]], ["handle", plain()]], ["a loop", some(9, () => looped), looped],
    ["a recovery nobody announced", [["enable"]], after()], ["a recovery without an action", [["enable"]], after({ action: "" })],
    ["a recovery", [["enable"], ["before", offer()]], after({ correlationId: "$corr" })],
    ["a failed recovery", [["enable"], ["before", offer()]], after({ correlationId: "$corr", success: false })], ["a recovery while off", [], after()],
  ];
  for (const embed of [false, true]) {
    for (const [name, before, call] of timed) {
      await record(`turns of ${name}, ${embed ? "with" : "without"} vectors`, [
        ["new", { embed, config: { minObservationsBeforeLearning: 2 } }], ...before, ["together", [call, ...some(40, (i): Step => ["ticks", i])]],
      ]);
    }
  }
}

out.write();
