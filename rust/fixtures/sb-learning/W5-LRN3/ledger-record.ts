// Records what `learning/ledger.ts` answers, for `crates/sb-learning/tests/lrn3_ledger_replay.rs`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN3/ledger-record.ts \
//        rust/fixtures/sb-learning/W5-LRN3/ledger.json
//
// A case is a list of steps on one fresh in-memory database, at one pinned clock. With SB_SEED
// set, other inputs are drawn (the held-out run).
import {
  buildInstinctLedger,
  exposureCoverage,
  findSuspectGuidance,
  formatDurationMs,
  isRetrievableStatus,
  renderExposureCoverage,
  renderLedgerEntry,
  renderSuspects,
  retireGuidance,
  searchGuidance,
} from "../../../../src/learning/ledger.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const T0 = 1_900_000_000_000;
const HOUR = 3_600_000;
const Real = Date;
(globalThis as any).Date = class extends Real {
  constructor(...args: any[]) {
    if (args.length === 0) super(T0);
    else super(...(args as [number]));
  }
  static override now() {
    return T0;
  }
};

const next = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

const out = recorder("sb-learning/W5-LRN3");
createLogger("error", join(tmpdir(), "record.log"));

const plain = (value: unknown): unknown =>
  value === undefined ? null : (JSON.parse(JSON.stringify(value)) as unknown);

const WORDS = [
  "compile", "CS0246", "İstanbul", "ΟΔΟΣ", "straße", "😀", "Object Pool", "namespace", "  ", "\n", "%", "_", "Ǆ", "K",
];
const words = (): string => some(1 + int(4), () => pick(WORDS)).join(" ");
const STATUSES = ["active", "proposed", "permanent", "deprecated", "quarantined", "evolved"];
const at = (): number => pick([T0 - 200 * 24 * HOUR, T0 - 49 * HOUR, T0 - 3 * HOUR, T0 - HOUR, T0 - 90_000, T0 - 500, T0]) + int(3);

function instinctOf(id: string): any {
  const failed = chance(0.5) ? int(5) : 0;
  const applied = chance(0.5) ? int(30) : 0;
  return {
    id,
    name: chance(0.2) ? words() + " " + id : `rule ${id}`,
    type: pick(["error_fix", "correction", "user_teaching"]),
    status: pick(STATUSES),
    confidence: pick([0.0005, 0.125, 0.5, 0.8, 0.9995, 1]),
    triggerPattern: words(),
    action: words(),
    contextConditions: [],
    stats: { timesSuggested: 0, timesApplied: applied, timesFailed: failed, successRate: 0, averageExecutionMs: 0 },
    createdAt: at(),
    updatedAt: at(),
    sourceTrajectoryIds: chance(0.3) ? ["traj_a", "traj_b"] : [],
    tags: [],
    ...(chance(0.3) ? { originSessionId: pick(["", "sess-o"]) } : {}),
    ...(chance(0.3) ? { userId: pick(["u-one", "u-two"]) } : {}),
    ...(chance(0.3) ? { scopeType: pick(["user", "project", "global"]) } : {}),
    ...(chance(0.2) ? { seed: true } : {}),
    ...(chance(0.3) ? { bayesianAlpha: pick([1.25, 3, 7.05]), bayesianBeta: pick([1.15, 2]) } : {}),
  };
}

function artifactOf(id: string, source: string): any {
  const state = pick(["shadow", "active", "retired", "rejected"]);
  return {
    id,
    kind: "workflow",
    state,
    name: chance(0.3) ? words() : `flow ${id}`,
    description: "d",
    guidance: "g",
    taskTypes: ["debugging"],
    taskPatterns: ["cs0246"],
    requiredToolNames: [],
    requiredCapabilities: [],
    sourceInstinctIds: [source],
    sourceTrajectoryIds: [],
    stats: {
      shadowSampleCount: 0, activeUseCount: 0, cleanCount: 0, retryCount: 0, failureCount: 0,
      blockerCount: 0, harmfulCount: 0, recentEvaluations: [], regressionFingerprints: {},
    },
    ...(state === "retired" && chance(0.7) ? { retiredAt: at() } : {}),
    ...(state === "rejected" && chance(0.7) ? { rejectedAt: at() } : {}),
    createdAt: T0 - 5 * HOUR,
    updatedAt: at(),
  };
}

function creditOf(instinctId: string): any {
  return {
    instinctId,
    sessionId: pick(["chat-1", "chat-2", "chat 😀"]),
    ...(chance(0.3) ? { taskRunId: "run-" + int(3) } : {}),
    ...(chance(0.6) ? { exposedAt: at() } : {}),
    ...(chance(0.25) ? { applied: false } : {}),
    success: chance(0.5),
    verdictScore: pick([0.005, 0.15, 0.25, 0.9]),
    source: pick(["terminal", "observed"]),
    confidenceBefore: pick([0.5, 0.8, 0.1234]),
    confidenceAfter: pick([0.444, 0.82, 0.0005]),
    statusAt: "active",
    timestamp: at(),
  };
}

/** Makes one step on the original and returns what the port must answer. */
function step(storage: LearningStorage, s: any[]): unknown {
  const [op, a, b] = s;
  switch (op) {
    case "instinct": return plain(storage.createInstinct(a));
    case "credit": return plain(storage.recordInstinctCredit(a));
    case "feedback": return plain(storage.storeFeedback(a));
    case "lifecycle": return plain(storage.writeLifecycleLog(a));
    case "artifact": return plain(storage.upsertRuntimeArtifact(a));
    case "scope": return plain(storage.addInstinctScopeV2(a, b.path, b.type, b.user));
    case "exposure": return plain(storage.recordInstinctExposure(a));
    case "judge": return plain(storage.markInstinctExposureJudged(a));
    case "ledger": {
      const entry = buildInstinctLedger(storage, a, b);
      return entry === undefined ? null : [plain(entry), renderLedgerEntry(entry)];
    }
    case "suspects": {
      const rows = findSuspectGuidance(storage, a);
      return [plain(rows), renderSuspects(rows)];
    }
    case "search": return plain(searchGuidance(storage, a, b));
    case "coverage": {
      const coverage = exposureCoverage(storage, a);
      return [plain(coverage), renderExposureCoverage(coverage)];
    }
    case "retire": {
      const result = retireGuidance(storage, a, b);
      return [plain(result), result.entry ? renderLedgerEntry(result.entry) : null];
    }
    case "duration": return formatDurationMs(a);
    case "retrievable": return isRetrievableStatus(a);
    default: throw new Error(op);
  }
}

function record(name: string, steps: any[][]): void {
  const storage = new LearningStorage(":memory:");
  storage.initialize();
  out.case(name, "ledger", steps, () => steps.map((s) => step(storage, s)));
  storage.close();
}

record("durations and statuses", [
  ...[-1, 0, 999, 999.5, 1000, 59_999, 3_599_999, 3_600_000, 172_799_999, 172_800_000, 1e18].map((n) => ["duration", n]),
  ...[...STATUSES, "cooling", ""].map((s) => ["retrievable", s]),
]);
record("empty store", [
  ["ledger", "nope", {}],
  ["suspects", {}],
  ["search", "", {}],
  ["coverage", {}],
  ["coverage", { sinceMs: T0 - HOUR, retentionDays: 1 }],
  ["retire", "nope", { reason: "r", actor: "a" }],
]);
record("a date that cannot be written", [
  ["instinct", { ...instinctOf("i0"), createdAt: 9e15 }],
  ["ledger", "i0", {}],
]);
record("a coverage window that cannot be written", [["coverage", { sinceMs: -9e15 }]]);
record("long lists are cut", [
  ["instinct", { ...instinctOf("i0"), status: "active" }],
  ...some(14, (i) => ["credit", { ...creditOf("i0"), applied: true, timestamp: T0 - i * HOUR }]),
  ...some(13, (i) => ["credit", { ...creditOf("i0"), applied: false, timestamp: T0 - i * HOUR }]),
  ["ledger", "i0", {}],
  ["ledger", "i0", { runLimit: 3 }],
  ...some(14, (i) => ["exposure", { instinctId: `e${i}`, sessionId: "s", shownAt: T0 - i * HOUR }]),
  ["judge", { instinctId: "e3", sessionId: "s", judgedAs: "credited" }],
  ["coverage", { retentionDays: 90 }],
  ["coverage", { sinceMs: T0 - 2 * HOUR, now: T0, retentionDays: 90 }],
]);

for (let c = 0; c < 60; c++) {
  const ids = some(1 + int(4), (i) => `i${i}`);
  const steps: any[][] = [];
  for (const id of ids) steps.push(["instinct", instinctOf(id)]);
  for (const id of ids) {
    if (chance(0.5)) steps.push(["scope", id, { path: pick(["/proj", "*"]), type: pick(["user", "project"]), ...(chance(0.5) ? { user: "u-one" } : {}) }]);
    for (let n = chance(0.3) ? 0 : int(5); n > 0; n--) steps.push(["credit", creditOf(id)]);
    for (let n = chance(0.5) ? 0 : int(4); n > 0; n--) {
      steps.push(["feedback", {
        id: `fb-${id}-${n}`,
        type: pick(["thumbs_up", "thumbs_down", "teaching", "correction"]),
        instinctIds: JSON.stringify([id]),
        createdAt: at(),
      }]);
    }
    for (let n = chance(0.5) ? 0 : int(3); n > 0; n--) {
      steps.push(["lifecycle", {
        instinctId: id, fromStatus: pick(STATUSES), toStatus: pick(STATUSES), reason: pick([words(), ""]),
        confidenceAtTransition: pick([0.25, 0.8]), bayesianAlpha: 1, bayesianBeta: 1, observationCount: 1, timestamp: at(),
      }]);
    }
    for (let n = chance(0.6) ? 0 : int(3); n > 0; n--) steps.push(["artifact", artifactOf(`art-${id}-${n}`, id)]);
    if (chance(0.3)) steps.push(["exposure", { instinctId: id, sessionId: "s", shownAt: at() }]);
  }
  for (const id of ids) steps.push(["ledger", id, chance(0.5) ? { now: T0 + HOUR } : {}]);
  steps.push(["suspects", chance(0.5) ? { includeRetired: true, limit: pick([0, 1, 10, -1]) } : {}]);
  steps.push(["search", pick(["compile", " CS0246 ", "İ", "i̇", "οδος", "ǆ", "k", "rule i1", "   ", "zzz"]), chance(0.3) ? { limit: pick([0, 1, -1]) } : {}]);
  steps.push(["coverage", chance(0.5) ? { retentionDays: pick([0, 1, 90]) } : { sinceMs: T0 - pick([HOUR, 100 * HOUR]) }]);
  steps.push(["retire", pick(ids), { reason: chance(0.2) ? "x".repeat(490) + "😀😀😀😀😀" : words(), actor: "operator", ...(chance(0.3) ? { quarantine: true } : {}), ...(chance(0.5) ? { now: T0 + 2 * HOUR } : {}) }]);
  steps.push(["suspects", { includeRetired: true }]);
  record(`drawn ${c}`, steps);
}

out.write();
