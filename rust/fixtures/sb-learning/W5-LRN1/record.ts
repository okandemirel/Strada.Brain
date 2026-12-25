// Records what `learning/storage/learning-storage.ts`, its migrations and
// `learning/project-scope.ts` do, for `crates/sb-learning/tests/replay.rs`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN1/record.ts \
//        rust/fixtures/sb-learning/W5-LRN1/scenarios.json
//
// A case is a list of calls on one database. The databases that a case starts from are written
// beside the fixture (`<fixture>-db/`), so that the port opens files that Node wrote.
// With SB_SEED set, other inputs are drawn (the held-out run).
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import Database from "better-sqlite3";
import { createProjectScopeFingerprint, projectScopeMatches } from "../../../../src/learning/project-scope.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { MigrationRunner } from "../../../../src/learning/storage/migrations/index.js";
import { migration001CrossSessionProvenance } from "../../../../src/learning/storage/migrations/001-cross-session-provenance.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";

const T0 = 2_000_000_000_000;
let now = T0;
const Real = Date;
(globalThis as any).Date = class extends Real {
  constructor(...args: any[]) {
    if (args.length === 0) super(now);
    else super(...(args as [number]));
  }
  static override now() {
    return now;
  }
};

const seeded = process.env.SB_SEED !== undefined;
const next = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;

const out = recorder("sb-learning/W5-LRN1");
const outPath = process.env.SB_REPLAY_OUT!;
const dbDirName = `${basename(outPath, ".json")}-db`;
const dbDir = join(dirname(outPath), dbDirName);
rmSync(dbDir, { recursive: true, force: true });
mkdirSync(dbDir, { recursive: true });

// The warnings the original logs, seen at the logger.
let logs: unknown[] = [];
const logger = createLogger("debug", join(tmpdir(), "record.log"));
for (const level of ["error", "warn"] as const) {
  (logger as any)[level] = (message: string, meta?: object) => {
    logs.push([level, message, meta === undefined ? null : JSON.parse(JSON.stringify(meta))]);
  };
}

const plain = (value: unknown): unknown =>
  value === undefined ? null : (JSON.parse(JSON.stringify(value)) as unknown);

type Step = [string, ...any[]];

function runCase(name: string, steps: Step[], from?: string): void {
  now = T0;
  const root = mkdtempSync(join(tmpdir(), "sb-lrn-"));
  process.env.STRADA_HOME = join(root, "home");
  const dbPath = join(root, "learning.db");
  if (from) copyFileSync(join(dbDir, from), dbPath);
  let storage = new LearningStorage(dbPath);
  const results: unknown[] = [];
  const raw = () => storage.getDatabase()!;
  const special: Record<string, (...args: any[]) => unknown> = {
    tick: (ms: number) => void (now += ms),
    reopen: () => {
      storage.close();
      storage = new LearningStorage(dbPath);
      storage.initialize();
    },
    dump: () => dump(raw()),
    sql: (sql: string, params: unknown[] = []) => {
      const statement = raw().prepare(sql);
      return statement.reader ? statement.all(...params) : void statement.run(...params);
    },
    // `messageRef` is left out, not null, when the newest response is meant.
    getResponseAttribution: (channel: string, chat: string, ref: string | null, since: number) =>
      storage.getResponseAttribution(channel, chat, ref ?? undefined, since),
    migrate: () => new MigrationRunner(raw(), dbPath).run([migration001CrossSessionProvenance]),
    backups: () =>
      readdirSync(root)
        .filter((f) => f.startsWith("learning.db.bak-"))
        .sort(),
    scoped: (options: any) => {
      const events: unknown[] = [];
      const bus = { emit: (event: string, payload: unknown) => void events.push([event, payload]) };
      const found = storage.getInstinctsForScope({ ...options, eventBus: bus as any });
      return { found, events };
    },
    getLatestTrajectoryVerdictScores: (ids: string[]) => [...storage.getLatestTrajectoryVerdictScores(ids as any)],
    // What an outcome does: the pair read, one added, written back.
    updateInstinctAlpha: (id: string) => {
      const found = storage.getInstinct(id as any)!;
      storage.updateInstinct({ ...found, bayesianAlpha: (found.bayesianAlpha ?? 1) + 1 });
    },
    updateInstinctFromStore: (id: string) => storage.updateInstinct(storage.getInstinct(id as any)!),
  };
  for (const [op, ...args] of steps) {
    logs = [];
    let result: any;
    try {
      const value = special[op] ? special[op]!(...args) : (storage as any)[op](...args);
      result = { ok: plain(value) };
    } catch (error: any) {
      result = { err: { name: String(error.name), message: String(error.message).replaceAll(root, "$T") } };
    }
    if (logs.length > 0) result.logs = logs;
    results.push(result);
  }
  try {
    storage.close();
  } catch {
    // A buffer that cannot be written; the folder goes anyway.
  }
  rmSync(root, { recursive: true, force: true });
  out.case(name, "steps", { db: from ? `${dbDirName}/${from}` : null, steps }, () => results);
}

// ─── Inputs ──────────────────────────────────────────────────────────────────

const WORDS = ["compile", "error", "CS0246", "namespace", "missing", "Unity", "İstanbul", "straße", "😀", "a%b", "x_y", "c:\\dir", 'say "hi"'];
const words = (n = 3): string => Array.from({ length: 1 + int(n) }, () => pick(WORDS)).join(" ");
const TYPES = ["error_fix", "tool_usage", "correction", "verification", "optimization", "tool_chain", "error_pattern", "workflow_pattern", "user_teaching", "seed"];
const STATUSES = ["proposed", "active", "deprecated", "evolved", "permanent", "quarantined"];
// A generic shape that the sanitizer redacts: no line here may look like a provider's key.
const SECRET = "api_key=" + "Q7".repeat(16);

const stats = () => ({
  timesSuggested: int(9),
  timesApplied: int(9),
  timesFailed: int(4),
  successRate: pick([0, 0.25, 0.5, 1]),
  averageExecutionMs: pick([0, 12.5, 1000]),
  ...(chance(0.4) ? { lastAppliedAt: T0 - int(1000) } : {}),
});

function instinct(id: string, over: Record<string, unknown> = {}) {
  return {
    id,
    name: words(),
    type: pick(TYPES),
    status: pick(["proposed", "active"]),
    confidence: pick([0, 0.1, 0.5, 0.75, 1]),
    triggerPattern: `${id} ${words()}`,
    action: words(5),
    contextConditions: chance(0.5) ? [{ id: "c1", type: "tool_name", value: words(), match: "include" }] : [],
    stats: stats(),
    createdAt: T0 - int(100_000),
    updatedAt: T0 - int(100_000),
    sourceTrajectoryIds: chance(0.5) ? ["t1", "t2"] : [],
    tags: chance(0.5) ? [words(1), "b"] : [],
    ...over,
  };
}

function trajectory(id: string, over: Record<string, unknown> = {}) {
  return {
    id,
    sessionId: pick(["s1", "s2"]),
    taskDescription: words(6),
    steps: Array.from({ length: int(3) }, (_, i) => ({
      stepNumber: i + 1,
      toolName: "file_read",
      input: { path: words(1) },
      result: { kind: "success", output: words() },
      timestamp: T0 - 50,
      durationMs: int(100),
    })),
    outcome: { success: chance(0.5), totalSteps: int(3), hadErrors: chance(0.3), errorCount: int(2), durationMs: int(5000), completionRate: pick([0, 0.5, 1]) },
    appliedInstinctIds: [],
    createdAt: T0 - int(100_000),
    processed: false,
    ...over,
  };
}

const observation = (id: string, over: Record<string, unknown> = {}) => ({
  id,
  type: pick(["tool_use", "correction", "error", "success"]),
  sessionId: "s1",
  toolName: "file_write",
  input: { path: words(1), n: int(9) },
  output: words(),
  success: chance(0.5),
  timestamp: T0 - int(100_000),
  processed: false,
  ...over,
});

const artifactStats = () => ({
  shadowSampleCount: int(5), activeUseCount: int(5), cleanCount: int(5), retryCount: 0, failureCount: int(2),
  blockerCount: 0, harmfulCount: 0, recentEvaluations: [], regressionFingerprints: {},
});

const artifact = (id: string, over: Record<string, unknown> = {}) => ({
  id,
  kind: pick(["skill", "workflow", "knowledge_patch"]),
  state: pick(["shadow", "active", "retired", "rejected"]),
  name: words(),
  description: words(),
  guidance: words(6),
  taskTypes: [words(1)],
  taskPatterns: [words()],
  requiredToolNames: [],
  requiredCapabilities: [],
  sourceInstinctIds: ["i1"],
  sourceTrajectoryIds: [],
  stats: artifactStats(),
  createdAt: T0 - int(1000),
  updatedAt: T0 - int(1000),
  ...over,
});

const verdict = (id: string, trajectoryId: string, judgeType: string, score: number, createdAt = T0 - 5) => ({
  id, trajectoryId, judgeType, judgeId: "j", score,
  dimensions: { efficiency: 0.5, correctness: 1, quality: 0, bestPractices: 0.25 },
  feedback: chance(0.5) ? `${words()} ${SECRET}` : "fine", createdAt,
});

const INIT: Step = ["initialize"];
const ids = (prefix: string, n: number) => Array.from({ length: n }, (_, i) => `${prefix}${i + 1}`);

// ─── Scenarios ───────────────────────────────────────────────────────────────

runCase("a fresh database", [INIT, ["dump"], ["initialize"], ["dump"], ["getStats"], ["getHealthAggregates"], ["close"], ["close"]]);

runCase("calls before initialize", [
  ["getInstinct", "a"], ["getStats"], ["createInstinct", instinct("i1")], ["flush"], ["getDatabase"],
  ["deleteLowestConfidenceInstincts", "nope", -1], ["createTrajectory", trajectory("t1")], ["countInstincts"],
]);

const rounds = seeded ? 6 : 3;
for (let round = 0; round < rounds; round++) {
  const all = ids("i", 6).map((id) => instinct(id, chance(0.3) ? {
    bayesianAlpha: 2.5, bayesianBeta: 1, coolingStartedAt: pick([0, T0 - 5]), coolingFailures: int(3),
    originSessionId: "s9", originBootCount: int(3), crossSessionHitCount: int(3), migratedAt: pick([0, T0 - 9]),
    trustLevel: pick(["new", "trusted", "warn_enabled"]), seed: chance(0.5), evolvedTo: pick(["", "sk1"]),
  } : {}));
  runCase(`instincts ${round}`, [
    INIT,
    ...all.map((i): Step => ["createInstinct", i, pick([undefined, "/w/a", "/w/b"]) ?? null]),
    ["createInstinct", all[0]],
    ["createInstinct", instinct("bad", { confidence: 2 })],
    ["createInstinct", instinct("bad2", { type: "nope" })],
    ...all.map((i): Step => ["getInstinct", i.id]),
    ["getInstinct", "none"],
    ["getInstincts", {}],
    ["getInstincts", { status: pick(["proposed", "active"]) }],
    ["getInstincts", { type: pick(TYPES), minConfidence: 0.5 }],
    ["getInstincts", { minConfidence: pick([0, 0.75]) }],
    ["getInstincts", { visibleTo: {} }],
    ["getInstincts", { visibleTo: { userId: "u1" }, withEmbedding: false }],
    ["tick", 7],
    ["updateInstinct", { ...all[1], name: words(), confidence: 0.9, evolvedTo: "sk2", seed: true }],
    ["updateInstinct", instinct("none")],
    ["touchInstinct", "i2"],
    ["touchInstinct", "i3", 5],
    ["updateInstinctEmbedding", "i2", [0.1, -2, 1e-7, 3]],
    ["getInstinct", "i2"],
    ["getInstincts", { withEmbedding: false }],
    ["countInstincts"],
    ["getInstinctByPattern", all[2]!.triggerPattern],
    ["getInstinctByPattern", "none"],
    ["getInstinctByPattern", all[2]!.triggerPattern, pick(["project", "user", ""])],
    ["deleteLowestConfidenceInstincts", "proposed", 0],
    ["deleteLowestConfidenceInstincts", "proposed", 1],
    ["deleteLowestConfidenceInstincts", "active", 1, "i2"],
    ["deleteLowestConfidenceInstincts", "active", 1.5],
    ["deleteLowestConfidenceInstincts", "quarantined", 1],
    ["deleteLowestConfidenceInstincts", "nope", -1],
    ["sql", "SELECT * FROM instincts ORDER BY id"],
    ["sql", "SELECT * FROM instinct_scopes ORDER BY instinct_id, project_path"],
  ]);

  const scoped = ids("i", 6).map((id) => instinct(id, {
    status: pick(STATUSES), createdAt: T0 - int(40) * 86_400_000, updatedAt: T0 - int(40) * 86_400_000,
    seed: chance(0.2), sourceTrajectoryIds: [],
  }));
  const options: Step[] = [];
  for (const scopeFilter of ["project-only", "project+universal", "all"]) {
    options.push(["scoped", { projectPath: "/w/a", scopeFilter }]);
    options.push(["scoped", { projectPath: "/w/b", scopeFilter, maxAgeDays: pick([0, 10, 30]), userId: pick(["u1", "u2"]) }]);
    options.push(["scoped", { projectPath: "/w/a", scopeFilter, status: [pick(STATUSES), "active"], minConfidence: 0.5, withEmbedding: false }]);
  }
  runCase(`scopes ${round}`, [
    INIT,
    ...scoped.map((i): Step => ["createInstinct", i, pick(["/w/a", "/w/b", "*"])]),
    ["addInstinctScope", "i1", "*"],
    ["addInstinctScope", "i2", "/w/a"],
    ["addInstinctScope", "i2", "/w/a"],
    ["addInstinctScope", "none", "/w/a"],
    ["addInstinctScopeV2", "i3", "/w/a", "user", "u1"],
    ["addInstinctScopeV2", "i4", "/w/b", "user", "u2"],
    ["addInstinctScopeV2", "i5", "/w/a"],
    ["addInstinctScopeV2", "i6", "/w/a", "global"],
    ["getInstinctScopeCount", "i2"],
    ["incrementCrossSessionHitCount", "i1", "s1"],
    ["incrementCrossSessionHitCount", "i1", "s1"],
    ["incrementCrossSessionHitCount", "i1", "s2"],
    ["incrementCrossSessionHitCount", "i1", "s1"],
    ["reopen"],
    ["incrementCrossSessionHitCount", "i1", "s2"],
    ["getInstinctScopeCount", "i1"],
    ["getInstinctScopes", "i1"],
    ["getInstinctScopes", "i3"],
    ...options,
    ["instinctEvidenceCounts", ["i1", "i2", "none"]],
    ["instinctEvidenceCounts", []],
    ["upsertRuntimeArtifact", artifact("a1", { sourceInstinctIds: ["i1", "i2"], state: "active" })],
    ["upsertRuntimeArtifact", artifact("a2", { sourceInstinctIds: ["i2"], state: "shadow" })],
    ["mergeInstincts", "i1", "i2"],
    ["mergeInstincts", "i1", "none"],
    ["retireInstinct", "i3", { reason: words(), actor: "tester", now: T0 + 3, quarantine: false }],
    ["retireInstinct", "i2", { reason: words(), actor: "tester", now: T0 + 4, quarantine: true }],
    ["retireInstinct", "none", { reason: "r", actor: "a", now: T0, quarantine: false }],
    ["pruneSessionHitMarkers", T0 + 1],
    ["getLifecycleLogs"],
    ["dump"],
  ]);

  const trajectories = ids("t", 7).map((id) => trajectory(id, {
    ...(chance(0.5) ? { chatId: pick(["", "c1"]), taskRunId: "r1" } : {}),
    ...(chance(0.6) ? { userId: "u1", projectId: pick([undefined, "p1"]) } : {}),
    appliedInstinctIds: chance(0.5) ? ["i1", "i1"] : [],
  }));
  runCase(`trajectories ${round}`, [
    INIT,
    ["createInstinct", instinct("i1")],
    ...trajectories.map((t): Step => ["createTrajectory", t]),
    ["getTrajectory", "t1"],
    ["flush"],
    ...trajectories.map((t): Step => ["getTrajectory", t.id]),
    ["getTrajectoryByTaskRun", "r1"],
    ["getTrajectoryByTaskRun", "r1", "c1"],
    ["getTrajectoryByTaskRun", "r1", ""],
    ["getTrajectories", {}],
    ["getTrajectories", { since: T0 - 50_000 }],
    ["getTrajectories", { limit: 2 }],
    ["getTrajectories", { since: 0, limit: 0 }],
    ["getReplayTrajectoriesForOwner", { userId: "u1", limit: 5 }],
    ["getReplayTrajectoriesForOwner", { userId: "u1", projectId: "p1", limit: 2 }],
    ["getReplayTrajectoriesForOwner", { userId: "  ", limit: 5 }],
    ["recordVerdict", verdict("v1", "t1", "self", 0.1, T0 - 1)],
    ["recordVerdict", verdict("v2", "t1", "human", 0.2, T0 - 9)],
    ["recordVerdict", verdict("v3", "t2", "automated", 0.3)],
    ["recordVerdict", verdict("v4", "t2", "automated", 0.4)],
    ["recordVerdict", verdict("v5", "t3", "hybrid", 0.5)],
    ["recordVerdict", verdict("v6", "none", "human", 0.5)],
    ["recordVerdict", verdict("v7", "t3", "human", 5)],
    ["getLatestTrajectoryVerdictScores", ["t3", "t1", "t2", "none"]],
    ["getLatestTrajectoryVerdictScores", []],
    ["getUnprocessedTrajectories", 3],
    ["markTrajectoriesProcessed", ["t1", "t2"]],
    ["markTrajectoriesProcessed", []],
    ["getUnprocessedTrajectories"],
    ["sql", "UPDATE trajectories SET steps = '{oops' WHERE id = 't4'"],
    ["sql", "UPDATE trajectories SET outcome = 'nope', processed = 0 WHERE id = 't5'"],
    ["getTrajectory", "t4"],
    ["getTrajectories", {}],
    ["getUnprocessedTrajectories", 20],
    ["sql", "SELECT id, processed FROM trajectories ORDER BY id"],
    ["pruneProcessedTrajectories", pick([T0 - 50_000, T0])],
    ["dump"],
  ]);

  const observations = ids("o", 5).map((id) => observation(id, chance(0.5) ? {
    errorDetails: { category: "syntax", message: `${words()} ${SECRET}`, code: "CS1002", line: int(9) },
    correction: `token ${SECRET}`,
  } : chance(0.5) ? { toolName: "", input: undefined, output: undefined, success: undefined } : { input: { key: SECRET, deep: [words()] } }));
  const patterns = ids("p", 3).map((id) => ({
    id, name: words(), category: pick(["syntax", "runtime"]), messagePattern: pick(["m1", "m2"]),
    filePatterns: [words(1)], occurrenceCount: 1 + int(3), firstSeen: T0 - 10, lastSeen: T0 - int(5),
    ...(chance(0.5) ? { codePattern: words() } : {}), isActive: true,
  }));
  runCase(`observations and error patterns ${round}`, [
    INIT,
    ...observations.map((o): Step => ["recordObservation", o]),
    ["getStats"],
    ["flush"],
    ["getUnprocessedObservations"],
    ["getUnprocessedObservations", 2],
    ["markObservationsProcessed", ["o1", "o2"]],
    ["sql", "UPDATE observations SET input = '{oops' WHERE id = 'o3'"],
    ["getUnprocessedObservations"],
    ["getUnprocessedObservations"],
    ["pruneProcessedObservations", pick([T0 - 50_000, T0])],
    ...patterns.map((p): Step => ["upsertErrorPattern", p]),
    ["upsertErrorPattern", { ...patterns[0], id: "p9", messagePattern: "m9", solutionInstinctId: "ghost" }],
    ["getStats"],
    ["dump"],
  ]);

  const owned = ["i1", "i2", "i3"].map((id, n) => instinct(id, { status: "active", confidence: 0.2 * (n + 1) }));
  runCase(`runtime artifacts ${round}`, [
    INIT,
    ...owned.map((i): Step => ["createInstinct", i]),
    ["addInstinctScopeV2", "i1", "/w", "user", "u1"],
    ["addInstinctScopeV2", "i2", "/w", "project"],
    ["addInstinctScopeV2", "i3", "/w", "user", "u2"],
    ["upsertRuntimeArtifact", artifact("a1", { sourceInstinctIds: ["i1"] })],
    ["upsertRuntimeArtifact", artifact("a2", { sourceInstinctIds: ["i2"] })],
    ["upsertRuntimeArtifact", artifact("a3", { sourceInstinctIds: ["i1", "i3"] })],
    ["upsertRuntimeArtifact", artifact("a4", { sourceInstinctIds: [] })],
    ["upsertRuntimeArtifact", artifact("a5", { ownerScope: "user", ownerUserId: "" })],
    ["upsertRuntimeArtifact", artifact("a6", {
      ownerScope: "public", ownerUserId: "u9", projectWorldFingerprint: "root a", shadowActivatedAt: 1, promotedAt: 0,
      rejectedAt: T0, retiredAt: T0, lastStateReason: words(), sourceEvidenceAtClose: { i1: 3, i2: 0 },
    })],
    ["upsertRuntimeArtifact", artifact("a1", { name: "again", state: "active" })],
    ["upsertRuntimeArtifact", artifact("bad", { state: "nope" })],
    ["getRuntimeArtifact", "a6"],
    ["getRuntimeArtifact", "none"],
    ["getRuntimeArtifacts"],
    ["getRuntimeArtifacts", { visibility: {} }],
    ["getRuntimeArtifacts", { visibility: { userId: " u1 " }, limit: 2 }],
    ["getRuntimeArtifacts", { states: ["active", "shadow"], kinds: ["skill", "workflow"] }],
    ["getRuntimeArtifacts", { states: [], kinds: [], limit: 0 }],
    ["getRuntimeArtifactBySourceInstinct", "i1"],
    ["getRuntimeArtifactBySourceInstinct", "i1", "skill", ["active"]],
    ["getRuntimeArtifactBySourceInstinct", "i1", "", []],
    ["getRuntimeArtifactsBySourceInstinct", "i1"],
    ["sql", "UPDATE runtime_artifacts SET source_evidence_at_close = '{\"a\":1,\"b\":\"x\",\"2\":2}', owner_scope = 'unknown', source_instinct_ids = '[1,null,\"i1\"]' WHERE id = 'a2'"],
    ["getRuntimeArtifact", "a2"],
    ["sql", "UPDATE runtime_artifacts SET owner_scope = 'unknown', owner_user_id = NULL"],
    ["reopen"],
    ["sql", "SELECT id, owner_scope, owner_user_id FROM runtime_artifacts ORDER BY id"],
    ["dump"],
  ]);

  const credit = (instinctId: string, over: Record<string, unknown> = {}) => ({
    instinctId, sessionId: "s1", success: chance(0.5), verdictScore: pick([0, 0.5, 1]), source: pick(["terminal", "observed"]),
    confidenceBefore: 0.5, confidenceAfter: 0.6, statusAt: "active", timestamp: T0 - int(1000),
    ...(chance(0.5) ? { taskRunId: "r1", exposedAt: T0 - int(2000) } : {}),
    ...(chance(0.3) ? { applied: false } : {}),
    ...over,
  });
  const lifecycle = (n: number) => ({
    instinctId: pick(["i1", "i2"]), fromStatus: "proposed", toStatus: "active", reason: words(),
    confidenceAtTransition: 0.5, bayesianAlpha: 2, bayesianBeta: 1, observationCount: n, timestamp: T0 - n * 10,
  });
  const attribution = (n: number) => ({
    channel: "cli", chatId: "c1", messageRef: `m${n % 3}`, instinctIds: ["i1", "i2"],
    warnedRules: chance(0.5) ? [{ instinctId: "i1", toolName: words(1) }] : [], createdAt: T0 - 100 + n,
    ...(chance(0.5) ? { runId: "r1", requesterUserId: "u1" } : {}),
  });
  runCase(`ledgers ${round}`, [
    INIT,
    ["createInstinct", instinct("i1")],
    ...[1, 2, 3, 4].map((n): Step => ["writeLifecycleLog", lifecycle(n)]),
    ["getLifecycleLogs"],
    ["getLifecycleLogs", { instinctId: "i1" }],
    ["getLifecycleLogs", { since: T0 - 25, limit: 2 }],
    ["getLifecycleLogs", { instinctId: "", since: 0, limit: 0 }],
    ...ids("i", 6).map((id): Step => ["recordInstinctCredit", credit(pick(["i1", "i2"]))]),
    ["getInstinctCredits"],
    ["getInstinctCredits", { instinctId: "i1", taskRunId: "r1" }],
    ["getInstinctCredits", { since: 0, limit: 0 }],
    ["getInstinctCredits", { since: T0 - 500, limit: 2 }],
    ["countInstinctCreditsAcross", "i1", T0 - 600],
    ["countInstinctCreditsAcross", "none", T0],
    ["pruneInstinctCredits", T0 - 500],
    ["recordInstinctExposure", { instinctId: "i1", sessionId: "s1", shownAt: T0 - 10 }],
    ["recordInstinctExposure", { instinctId: "i1", sessionId: "s1", taskRunId: "  ", shownAt: T0 - 20 }],
    ["recordInstinctExposure", { instinctId: "i1", sessionId: "s1", shownAt: T0 }],
    ["recordInstinctExposure", { instinctId: "i2", sessionId: "s1", taskRunId: " r1 ", shownAt: T0 - 30 }],
    ["recordInstinctExposure", { instinctId: "i2", sessionId: "s2", taskRunId: "r2", shownAt: T0 - 40 }],
    ["markInstinctExposureJudged", { instinctId: "i1", sessionId: "s1", judgedAs: "credited" }],
    ["markInstinctExposureJudged", { instinctId: "i1", sessionId: "s1", judgedAs: "not-applied", judgedAt: 4 }],
    ["markInstinctExposureJudged", { instinctId: "i2", sessionId: "s1", taskRunId: "r1", judgedAs: "not-applied", judgedAt: 4 }],
    ["getExposureCoverage"],
    ["getExposureCoverage", { since: T0 - 35, until: T0 - 5, instinctId: "i2" }],
    ["sql", "SELECT * FROM instinct_exposure_log ORDER BY instinct_id, session_id, task_run_id"],
    ["pruneInstinctExposures", T0 - 25],
    ...[1, 2, 2, 3, 4].map((n): Step => ["recordTrustSignal", { instinctId: "i1", userId: `u${n}`, runKey: "r", signal: pick(["approval", "rejection"]), createdAt: T0 - n, keep: 2 }]),
    ["getTrustSignals", "i1", 5],
    ["pruneTrustSignals", T0 - 3],
    ["updateInstinctTrustLevel", "i1", "trusted"],
    ["getInstinct", "i1"],
    ...[1, 2, 3, 4, 5].map((n): Step => ["recordResponseAttribution", attribution(n)]),
    ["getResponseAttribution", "cli", "c1", null, 0],
    ["getResponseAttribution", "cli", "c1", "m1", 0],
    ["getResponseAttribution", "cli", "c1", "m1", T0],
    ["getResponseAttribution", "cli", "none", null, 0],
    ["sql", "UPDATE response_attributions SET warned_rules = '[{\"instinctId\":1},{\"instinctId\":\"a\",\"toolName\":\"b\",\"x\":1},null]', instinct_ids = '{}' WHERE message_ref = 'm1'"],
    ["getResponseAttribution", "cli", "c1", "m1", 0],
    ["pruneResponseAttributions", T0 - 97, 2],
    ["incrementWeeklyCounter", "promoted"],
    ["incrementWeeklyCounter", "promoted"],
    ["incrementWeeklyCounter", "cooling_started"],
    ["tick", 3 * 86_400_000],
    ["incrementWeeklyCounter", "deprecated"],
    ...[1, 2, 3, 4, 5, 6, 7, 8].flatMap((): Step[] => [["tick", 86_400_000], ["incrementWeeklyCounter", "cooling_recovered"]]),
    ["sql", "SELECT * FROM instinct_weekly_counters ORDER BY week_start, event_type"],
    ["getWeeklyCounters"],
    ["getWeeklyCounters", 0],
    ["logIntervention", { id: "v1", instinctId: "i1", toolName: "t", tier: "warn", actionTaken: words(), createdAt: T0 - 2 }],
    ["logIntervention", { id: "v2", instinctId: "i2", toolName: "t", tier: "block", actionTaken: words(), userId: "u1", createdAt: T0 - 1 }],
    ["getInterventionLogs"],
    ["getInterventionLogs", "i1"],
    ["getInterventionLogs", "", 1],
    ["pruneInterventionLog", T0 - 1],
    ["dump"],
  ]);

  const tricky = pick(["i_1", "i%2", "i\\3", "i1"]);
  const feedback = (n: number) => ({
    id: `f${n}`, type: pick(["thumbs_up", "thumbs_down", "teaching", "correction"]),
    instinctIds: JSON.stringify([pick([tricky, "iX1", "i12"])]), createdAt: T0 - n,
    ...(chance(0.6) ? { userId: "u1", content: words(), scopeType: "user", source: "cli" } : {}),
  });
  runCase(`feedback and health ${round}`, [
    INIT,
    ["getHealthAggregates"],
    ...ids("i", 8).map((id): Step => ["createInstinct", instinct(id, { status: pick(STATUSES), confidence: int(100) / 100 })]),
    ...ids("f", 12).map((_, n): Step => ["storeFeedback", feedback(n)]),
    ["storeFeedback", { id: "f98", type: "nope", createdAt: 1 }],
    ["storeFeedback", { id: "f99", type: "teaching", userId: "u1", instinctIds: "not json", createdAt: T0 }],
    ["hasReactionFrom", "u1", tricky, "thumbs_up"],
    ["hasReactionFrom", "u1", tricky, "teaching"],
    ["hasReactionFrom", "u1", "i", "teaching"],
    ["hasReactionFrom", "u2", tricky, "correction"],
    ["getFeedbackByInstinct", tricky],
    ["getFeedbackByInstinct", "i1"],
    ["getStats"],
    ["getHealthAggregates"],
    ["sql", "DROP TABLE feedback"],
    ["getHealthAggregates"],
  ]);
}

// Private instincts with no owner, one owner or two, and artifacts with no owner recorded.
const sweeps = (name: string, close: Step[]): void => {
  const made = ids("i", 8).map((id, n) => instinct(id, { status: ["active", "proposed", "deprecated", "evolved", "quarantined", "permanent", "active", "active"][n] }));
  const scope = (id: string, path: string, type: string | null, user: string | null): Step => ["sql", "INSERT INTO instinct_scopes (instinct_id, project_path, created_at, scope_type, user_id) VALUES (?, ?, 1, ?, ?)", [id, path, type, user]];
  runCase(name, [
    INIT,
    ...made.map((i): Step => ["createInstinct", i]),
    scope("i1", "/a", "user", null), scope("i1", "/b", "user", "u1"),
    scope("i2", "/a", "user", null), scope("i2", "/b", "user", "u1"), scope("i2", "/c", "user", "u2"),
    scope("i3", "/a", "user", null), scope("i4", "/a", "user", null), scope("i5", "/a", "user", null),
    scope("i6", "/a", "user", null), scope("i6", "/b", "project", "u9"),
    scope("i7", "/a", "user", "u7"), scope("i8", "/a", null, null),
    ...["i1", "i2", "i6", "i7", "i8", "ghost"].map((id, n): Step => ["upsertRuntimeArtifact", artifact(`a${n}`, { sourceInstinctIds: [id] })]),
    ["upsertRuntimeArtifact", artifact("b1", { sourceInstinctIds: ["i7", "i8"] })],
    ["upsertRuntimeArtifact", artifact("b2", { sourceInstinctIds: ["i7", "i1"] })],
    ["upsertRuntimeArtifact", artifact("b3", { sourceInstinctIds: [" ", ""] })],
    ["upsertRuntimeArtifact", artifact("b4", { sourceInstinctIds: ["i8", "ghost"] })],
    ["sql", "UPDATE runtime_artifacts SET owner_scope = 'unknown', owner_user_id = NULL"],
    ["tick", 11],
    ...close,
    ["sql", "SELECT id, status, updated_at FROM instincts ORDER BY id"],
    ["sql", "SELECT * FROM instinct_scopes ORDER BY instinct_id, project_path"],
    ["sql", "SELECT id, owner_scope, owner_user_id FROM runtime_artifacts ORDER BY id"],
  ]);
};
sweeps("the sweeps, called", [["quarantineOwnerlessPrivateInstincts"], ["quarantineUnownedRuntimeArtifacts"], ["quarantineOwnerlessPrivateInstincts"], ["quarantineUnownedRuntimeArtifacts"]]);
sweeps("the sweeps, at a start", [["reopen"]]);

// Rows that only another hand could have written: what a read gives and what an update keeps.
const odd: [string, string, string, string, string][] = [
  ["nothing stored in them", "[]", "{}", "[]", "[]"],
  ["not objects", '[5,"text",null,[],{}]', "7", "[]", "[]"],
  ["extra members", '[{"z":1,"value":"v","id":"c","type":"t","match":"m"},5,null]', '{"zz":true,"timesApplied":"3","successRate":null}', '["x","y"]', '["b","c"]'],
];
for (const [label, conditions, statsText, sources, tags] of odd) {
  runCase(`a raw row: ${label}`, [
    INIT,
    ["sql", "INSERT INTO instincts (id,name,type,status,confidence,trigger_pattern,action,context_conditions,stats,created_at,updated_at,source_trajectory_ids,tags,embedding,trust_level,seed) VALUES ('r','n','error_fix','active',0.5,'t','a',?,?,1,2,?,?,'[1,null,2.5]',NULL,0)", [conditions, statsText, sources, tags]],
    ["getInstinct", "r"],
    ["updateInstinctFromStore", "r"],
    ["sql", "SELECT context_conditions, stats, source_trajectory_ids, tags, trust_level, seed FROM instincts"],
  ]);
}

runCase("a failed flush keeps the buffer", [
  INIT,
  ["recordObservation", observation("o1", { type: "tool_use" })],
  ["recordObservation", observation("o2", { type: "approval" })],
  ["flush"],
  ["getStats"],
  ["flush"],
  ["close"],
  ["getStats"],
]);

runCase("a link to no instinct fails the flush", [
  INIT,
  ["createTrajectory", trajectory("t1")],
  ["createTrajectory", trajectory("t2", { appliedInstinctIds: ["ghost"] })],
  ["flush"],
  ["getTrajectory", "t1"],
  ["pruneProcessedTrajectories", T0],
  ["close"],
]);

runCase("a full buffer is written", [
  INIT,
  ...ids("t", 101).map((id): Step => ["createTrajectory", trajectory(id, { steps: [] })]),
  ...ids("o", 100).map((id): Step => ["recordObservation", observation(id, { type: "success" })]),
  ["sql", "SELECT (SELECT COUNT(*) FROM trajectories) AS t, (SELECT COUNT(*) FROM observations) AS o"],
  ["close"],
  ["initialize"],
  ["sql", "SELECT (SELECT COUNT(*) FROM trajectories) AS t, (SELECT COUNT(*) FROM observations) AS o"],
]);

runCase("the migration runner", [
  INIT,
  ["createInstinct", instinct("i1")],
  ["createInstinct", instinct("i2")],
  ["migrate"],
  ["backups"],
  ["dump"],
  ["tick", 1],
  ["migrate"],
  ["backups"],
  ["sql", "DELETE FROM migrations"],
  ["migrate"],
  ["sql", "DELETE FROM migrations"],
  ["tick", 1],
  ["migrate"],
  ["sql", "DELETE FROM migrations"],
  ["tick", 1],
  ["migrate"],
  ["backups"],
  ["dump"],
]);

// ─── Databases of every generation the migrations accept ─────────────────────

interface Generation {
  types: string;
  statuses: string;
  instinctColumns?: string;
  trajectoryColumns?: string;
  judges?: string;
  extra?: string;
}

const FIVE = "'error_fix', 'tool_usage', 'correction', 'verification', 'optimization'";
const SIX = `${FIVE}, 'tool_chain'`;
const TEN = `${SIX}, 'error_pattern', 'workflow_pattern', 'user_teaching', 'seed'`;
const OLD_STATUS = "'proposed', 'active', 'deprecated', 'evolved'";
const MID_STATUS = `${OLD_STATUS}, 'permanent'`;
const NEW_STATUS = `${MID_STATUS}, 'quarantined'`;
const BAYES = ", bayesian_alpha REAL DEFAULT 1.0, bayesian_beta REAL DEFAULT 1.0, cooling_started_at INTEGER, cooling_failures INTEGER DEFAULT 0";
const ARTIFACTS = (extra: string) => `CREATE TABLE runtime_artifacts (id TEXT PRIMARY KEY, kind TEXT NOT NULL CHECK(kind IN ('skill', 'workflow', 'knowledge_patch')), state TEXT NOT NULL CHECK(state IN ('shadow', 'active', 'retired', 'rejected')), name TEXT NOT NULL, description TEXT NOT NULL, guidance TEXT NOT NULL, task_types TEXT NOT NULL, task_patterns TEXT NOT NULL, project_world_fingerprint TEXT, required_tool_names TEXT NOT NULL, required_capabilities TEXT NOT NULL, source_instinct_ids TEXT NOT NULL, source_trajectory_ids TEXT NOT NULL, stats TEXT NOT NULL, shadow_activated_at INTEGER, promoted_at INTEGER, rejected_at INTEGER, retired_at INTEGER, last_state_reason TEXT,${extra} created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
INSERT INTO runtime_artifacts (id,kind,state,name,description,guidance,task_types,task_patterns,required_tool_names,required_capabilities,source_instinct_ids,source_trajectory_ids,stats,created_at,updated_at) VALUES ('a1','skill','active','n','d','g','[]','[]','[]','[]','["i1"]','[]','{}',1,2), ('a2','skill','shadow','n','d','g','[]','[]','[]','[]','["ghost"]','[]','{}',1,3);`;
const PROPOSALS = `CREATE TABLE evolution_proposals (id TEXT PRIMARY KEY, instinct_id TEXT NOT NULL, target_type TEXT NOT NULL CHECK(target_type IN ('skill', 'command', 'agent')), name TEXT NOT NULL, description TEXT NOT NULL, confidence REAL NOT NULL, implementation TEXT, status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending', 'approved', 'rejected', 'implemented', 'cancelled')), proposed_at INTEGER NOT NULL, decided_at INTEGER, affected_trajectory_ids TEXT NOT NULL);
INSERT INTO evolution_proposals VALUES ('e1','i1','skill','n','d',0.5,NULL,'pending',1,NULL,'[]');`;

const GENERATIONS: Record<string, Generation> = {
  "first": { types: FIVE, statuses: OLD_STATUS },
  "permanent": { types: FIVE, statuses: MID_STATUS, instinctColumns: BAYES, extra: PROPOSALS },
  "tool-chain": { types: SIX, statuses: MID_STATUS, instinctColumns: BAYES, trajectoryColumns: ", chat_id TEXT, task_run_id TEXT", judges: "'human', 'automated', 'self', 'hybrid'" },
  "six-six": {
    types: SIX, statuses: NEW_STATUS, instinctColumns: BAYES,
    extra: `${ARTIFACTS("")}
CREATE TABLE instinct_scopes (instinct_id TEXT NOT NULL, project_path TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY (instinct_id, project_path), FOREIGN KEY (instinct_id) REFERENCES instincts(id) ON DELETE CASCADE) WITHOUT ROWID;
INSERT INTO instinct_scopes VALUES ('i1', '/w/a', 1), ('i2', '*', 2);
CREATE TABLE instinct_credit_log (id INTEGER PRIMARY KEY AUTOINCREMENT, instinct_id TEXT NOT NULL, session_id TEXT NOT NULL, task_run_id TEXT, success INTEGER NOT NULL, verdict_score REAL NOT NULL, source TEXT NOT NULL, confidence_before REAL NOT NULL, confidence_after REAL NOT NULL, status_at TEXT NOT NULL, timestamp INTEGER NOT NULL);
INSERT INTO instinct_credit_log (instinct_id,session_id,success,verdict_score,source,confidence_before,confidence_after,status_at,timestamp) VALUES ('i1','s1',1,1.0,'terminal',0.5,0.6,'active',5);
CREATE TABLE feedback (id TEXT PRIMARY KEY, type TEXT NOT NULL CHECK(type IN ('thumbs_up', 'thumbs_down', 'teaching', 'correction')), user_id TEXT, instinct_ids TEXT, content TEXT, scope_type TEXT, source TEXT, created_at INTEGER NOT NULL);`,
  },
  "v2-types": { types: TEN, statuses: NEW_STATUS, instinctColumns: `${BAYES}, trust_level TEXT DEFAULT 'new', factor_recency REAL DEFAULT 0.5, factor_consistency REAL DEFAULT 0.5`, extra: ARTIFACTS(" owner_scope TEXT NOT NULL DEFAULT 'unknown', owner_user_id TEXT,") },
};

function legacy(name: string, g: Generation): void {
  const db = new Database(join(dbDir, `${name}.db`));
  db.exec(`
CREATE TABLE instincts (id TEXT PRIMARY KEY, name TEXT NOT NULL, type TEXT NOT NULL CHECK(type IN (${g.types})), status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN (${g.statuses})), confidence REAL NOT NULL DEFAULT 0.0 CHECK(confidence >= 0.0 AND confidence <= 1.0), trigger_pattern TEXT NOT NULL, action TEXT NOT NULL, context_conditions TEXT NOT NULL, stats TEXT NOT NULL, embedding TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, evolved_to TEXT, source_trajectory_ids TEXT NOT NULL DEFAULT '[]', tags TEXT NOT NULL DEFAULT '[]'${g.instinctColumns ?? ""});
CREATE TABLE trajectories (id TEXT PRIMARY KEY, session_id TEXT NOT NULL${g.trajectoryColumns ?? ""}, task_description TEXT NOT NULL, steps TEXT NOT NULL, outcome TEXT NOT NULL, applied_instinct_ids TEXT NOT NULL, created_at INTEGER NOT NULL, processed INTEGER NOT NULL DEFAULT 0);
CREATE TABLE trajectory_instincts (trajectory_id TEXT NOT NULL, instinct_id TEXT NOT NULL, PRIMARY KEY (trajectory_id, instinct_id), FOREIGN KEY (trajectory_id) REFERENCES trajectories(id) ON DELETE CASCADE, FOREIGN KEY (instinct_id) REFERENCES instincts(id) ON DELETE CASCADE) WITHOUT ROWID;
CREATE TABLE verdicts (id TEXT PRIMARY KEY, trajectory_id TEXT NOT NULL, judge_type TEXT NOT NULL CHECK(judge_type IN (${g.judges ?? "'human', 'automated', 'self'"})), score REAL NOT NULL CHECK(score >= 0.0 AND score <= 1.0), dimensions TEXT NOT NULL, feedback TEXT, created_at INTEGER NOT NULL, FOREIGN KEY (trajectory_id) REFERENCES trajectories(id) ON DELETE CASCADE);
CREATE INDEX idx_instincts_status_confidence ON instincts(status, confidence DESC);
CREATE INDEX idx_instincts_type_status ON instincts(type, status);
`);
  const insert = db.prepare("INSERT INTO instincts (id,name,type,status,confidence,trigger_pattern,action,context_conditions,stats,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)");
  insert.run("i1", words(), "error_fix", "active", 0.7, "t1", "a", "[]", JSON.stringify(stats()), 10, 20);
  insert.run("i2", words(), pick(["tool_usage", "optimization"]), "evolved", 0.2, "t2", "a", "[]", JSON.stringify({ ...stats(), timesApplied: 3 }), 11, 21);
  insert.run("i3", words(), "correction", "proposed", 0.1, "t3", "a", "[]", JSON.stringify(stats()), 12, 22);
  if (g.instinctColumns) db.exec("UPDATE instincts SET bayesian_alpha = NULL, bayesian_beta = NULL WHERE id = 'i2'; UPDATE instincts SET bayesian_alpha = 4.0 WHERE id = 'i3'");
  db.exec(`
INSERT INTO trajectories (id,session_id,task_description,steps,outcome,applied_instinct_ids,created_at) VALUES ('t1','s','d','[]','{}','["i1","i2"]',1);
INSERT INTO trajectory_instincts VALUES ('t1','i1'), ('t1','i2');
INSERT INTO verdicts VALUES ('v1','t1','human',0.5,'{}',NULL,3);
${g.extra ?? ""}`);
  db.close();
}

for (const [name, generation] of Object.entries(GENERATIONS)) {
  legacy(name, generation);
  runCase(`an old database: ${name}`, [
    INIT,
    ["dump"],
    ["updateInstinctAlpha", "i2"],
    ["reopen"],
    ["dump"],
    ["reopen"],
    ["dump"],
    ["getInstinct", "i1"],
    ["getInstinct", "i2"],
    ["getInstincts", {}],
    ["getStats"],
    ["upsertErrorPattern", { id: "p1", name: "n", category: "syntax", messagePattern: "m", filePatterns: [], occurrenceCount: 1, firstSeen: 1, lastSeen: 2, isActive: true }],
    ["createInstinct", instinct("i9", { type: "seed", status: "quarantined" })],
    ["recordVerdict", verdict("v9", "t1", "hybrid", 0.5)],
    ["getTrajectory", "t1"],
    ["getRuntimeArtifacts"],
    ["migrate"],
    ["dump"],
  ], `${name}.db`);
}

// An old database with no table of the original at all but an empty file.
new Database(join(dbDir, "empty.db")).close();
runCase("an old database: empty", [INIT, ["dump"]], "empty.db");

// A database that the original itself has written: the port opens it and changes nothing.
{
  now = T0;
  const path = join(dbDir, "written.db");
  process.env.STRADA_HOME = join(mkdtempSync(join(tmpdir(), "sb-lrn-")), "home");
  const storage = new LearningStorage(path);
  storage.initialize();
  for (const id of ids("i", 5)) storage.createInstinct(instinct(id, { sourceTrajectoryIds: [] }) as any, "/w/a");
  for (const id of ids("t", 3)) storage.createTrajectory(trajectory(id, { appliedInstinctIds: ["i1"] }) as any);
  storage.recordObservation(observation("o1", { type: "error" }) as any);
  storage.flush();
  storage.upsertErrorPattern({ id: "p1", name: "n", category: "syntax", messagePattern: "m", filePatterns: ["*.cs"], occurrenceCount: 1, firstSeen: 1, lastSeen: 2 } as any);
  storage.upsertRuntimeArtifact(artifact("a1") as any);
  storage.close();
  runCase("an old database: written by the original", [
    INIT,
    ["dump"],
    ["reopen"],
    ["dump"],
    ["getInstinct", "i1"],
    ["getTrajectories", {}],
    ["getUnprocessedObservations"],
    ["getRuntimeArtifacts"],
    ["upsertErrorPattern", { id: "p2", name: "n", category: "syntax", messagePattern: "m", filePatterns: [], occurrenceCount: 1, firstSeen: 1, lastSeen: 9, isActive: true }],
    ["dump"],
  ], "written.db");
}

// ─── Project scope ───────────────────────────────────────────────────────────

const PIECES = ["/", "\\", "work", "Tower", "-", "_", ".", " ", "Defense", "İ", "ẞ", "é", "é", "😀", "\u{10400}", "Σ", "ΟΔΟΣ", "漢", "١", "½", "\t", "\u00a0", "\ufeff", "\u2028", "x".repeat(120)];
const path = () => Array.from({ length: int(9) }, () => pick(PIECES)).join("");
for (let i = 0; i < 150; i++) {
  const p = path();
  out.case(`fingerprint ${i}`, "fingerprint", [p], () => createProjectScopeFingerprint(p) ?? null);
  const base = createProjectScopeFingerprint(path()) ?? "";
  const left = chance(0.7) ? base : path();
  const right = chance(0.5) ? left + pick(PIECES) + (chance(0.5) ? path() : "") : chance(0.5) ? left.slice(0, int(left.length + 1)) : path();
  out.case(`scope match ${i}`, "matches", [left, right], () => projectScopeMatches(left, right));
}
out.case("fingerprint of nothing", "fingerprint", [null], () => createProjectScopeFingerprint(null) ?? null);
out.case("scope match of nothing", "matches", [null, "root"], () => projectScopeMatches(null, "root"));

out.write();
process.exit(0);
