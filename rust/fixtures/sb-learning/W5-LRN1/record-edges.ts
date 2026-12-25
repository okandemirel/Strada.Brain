// Records what `record.ts` does not reach: where the database is opened, the maintenance lock,
// half-made databases, odd stored values, limits, ties and random sequences of calls.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN1/record-edges.ts \
//        rust/fixtures/sb-learning/W5-LRN1/edges.json
//
// The cases have the form of `record.ts`. `$T` in a text is the case's folder and `$PID` the
// process. SB_SEED draws other sequences.
import { existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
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

const next = random(Number(process.env.SB_SEED ?? 77));
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const out = recorder("sb-learning/W5-LRN1");

let logs: unknown[] = [];
const logger = createLogger("debug", join(tmpdir(), "record-edges.log"));
for (const level of ["error", "warn"] as const) {
  (logger as any)[level] = (message: string, meta?: object) => {
    logs.push([level, message, meta === undefined ? null : JSON.parse(JSON.stringify(meta))]);
  };
}

type Step = [string, ...any[]];
const plain = (value: unknown): unknown => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

function runCase(name: string, steps: Step[]): void {
  now = T0;
  const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-lrn-")));
  process.env.STRADA_HOME = join(root, "home");
  const here = (text: string) => text.replaceAll("$T", root).replaceAll("$PID", String(process.pid));
  let path = join(root, "learning.db");
  let storage = new LearningStorage(path);
  const raw = () => storage.getDatabase()!;
  const special: Record<string, (...args: any[]) => unknown> = {
    // The replay's clock runs the flush timer, which writes the buffers in the same way. A
    // write that fails there is Node's `uncaughtException`; the buffer stays.
    tick: (ms: number) => {
      now += ms;
      if (ms < 5000 || !(storage as any).flushTimer) return;
      try {
        storage.flush();
      } catch (error: any) {
        return { uncaught: String(error.message) };
      }
    },
    at: (to: string) => {
      path = here(to);
      storage = new LearningStorage(path);
    },
    write: (to: string, text: string) => {
      mkdirSync(dirname(here(to)), { recursive: true });
      writeFileSync(here(to), here(text));
    },
    exists: (at: string) => existsSync(here(at)),
    list: (at: string) => readdirSync(here(at)).sort(),
    // Statements on a file no storage has open.
    prepare: (sql: string) => {
      const db = new Database(path);
      db.exec(sql);
      db.close();
    },
    reopen: () => {
      storage.close();
      storage = new LearningStorage(path);
      storage.initialize();
    },
    dump: () => dump(raw()),
    sql: (sql: string, params: unknown[] = []) => {
      const statement = raw().prepare(sql);
      return statement.reader ? statement.all(...params) : void statement.run(...params);
    },
    migrate: () => new MigrationRunner(raw(), path).run([migration001CrossSessionProvenance]),
    // `n` ids after the ones given.
    markMany: (op: "markTrajectoriesProcessed" | "markObservationsProcessed", ids: string[], n: number) =>
      storage[op]([...ids, ...Array.from({ length: n }, (_, i) => `none${i}`)]),
    scoresOfMany: (ids: string[], n: number) =>
      [...storage.getLatestTrajectoryVerdictScores([...ids, ...Array.from({ length: n }, (_, i) => `none${i}`)])],
    getResponseAttribution: (channel: string, chat: string, ref: string | null, since: number) =>
      storage.getResponseAttribution(channel, chat, ref ?? undefined, since),
    scoped: (options: any) => {
      const events: unknown[] = [];
      const eventBus = { emit: (event: string, payload: unknown) => void events.push([event, payload]) } as any;
      return { found: storage.getInstinctsForScope({ ...options, eventBus }), events };
    },
    getLatestTrajectoryVerdictScores: (ids: string[]) => [...storage.getLatestTrajectoryVerdictScores(ids)],
    updateInstinctFromStore: (id: string) => storage.updateInstinct(storage.getInstinct(id)!),
    // An applied instinct, as the scorer gives it back.
    applyOutcome: (id: string) => {
      const found = storage.getInstinct(id);
      if (!found) return;
      const stats = { ...found.stats, timesApplied: 7, successRate: 0.875 as any };
      storage.updateInstinct({ ...found, stats, confidence: 0.625 });
    },
  };
  const results = steps.map(([op, ...args]) => {
    logs = [];
    let result: any;
    try {
      result = { ok: plain(special[op] ? special[op]!(...args) : (storage as any)[op](...args)) };
    } catch (error: any) {
      const message = String(error.message).replaceAll(root, "$T").replaceAll(`pid ${process.pid} `, "pid $PID ");
      result = { err: { name: String(error.name), message } };
    }
    if (logs.length > 0) result.logs = logs;
    return result;
  });
  try {
    storage.close();
  } catch {
    // A buffer that cannot be written; the folder goes anyway.
  }
  rmSync(root, { recursive: true, force: true });
  out.case(name, "steps", { db: null, steps }, () => results);
}

// ─── Inputs ──────────────────────────────────────────────────────────────────

const INIT: Step = ["initialize"];
const DAY = 86_400_000;
const stats = { timesSuggested: 1, timesApplied: 3, timesFailed: 2, successRate: 0.5, averageExecutionMs: 10 };
const instinct = (id: string, over: object = {}) => ({
  id, name: `name ${id}`, type: "error_fix", status: "active", confidence: 0.5, triggerPattern: `pattern ${id}`,
  action: "act", contextConditions: [], stats, createdAt: T0 - 10, updatedAt: T0 - 5, sourceTrajectoryIds: [], tags: [], ...over,
});
const outcome = { success: true, totalSteps: 1, hadErrors: false, errorCount: 0, durationMs: 5, completionRate: 1 };
const trajectory = (id: string, over: object = {}) => ({
  id, sessionId: "s", taskDescription: "task", steps: [], outcome, appliedInstinctIds: [], createdAt: T0 - 5, processed: false, ...over,
});
const observation = (id: string, over: object = {}) => ({
  id, type: "error", sessionId: "s", toolName: "t", input: {}, output: "o", success: true, timestamp: T0 - 5, processed: false, ...over,
});
const artifact = (id: string, over: object = {}) => ({
  id, kind: "skill", state: "active", name: "n", description: "d", guidance: "g", taskTypes: ["a"], taskPatterns: ["p"],
  requiredToolNames: ["t"], requiredCapabilities: ["c"], sourceInstinctIds: ["i1"], sourceTrajectoryIds: ["t1"],
  stats: { shadowSampleCount: 1, activeUseCount: 0, cleanCount: 0, retryCount: 0, failureCount: 0, blockerCount: 0, harmfulCount: 0, recentEvaluations: [], regressionFingerprints: {} },
  createdAt: T0 - 5, updatedAt: T0 - 5, ...over,
});
const verdict = (id: string, trajectoryId: string, judgeType = "human", over: object = {}) => ({
  id, trajectoryId, judgeType, judgeId: "j", score: 0.5, dimensions: { efficiency: 1, correctness: 0, quality: 0.5, bestPractices: 0.1, innovation: 0.2, maintainability: 1 }, createdAt: T0 - 5, ...over,
});
const pattern = (id: string, over: object = {}) => ({
  id, name: "n", category: "syntax", messagePattern: `m ${id}`, filePatterns: ["*.cs"], occurrenceCount: 1, firstSeen: 1, lastSeen: 2, isActive: true, ...over,
});
const feedback = (id: string, over: object = {}) => ({ id, type: "teaching", createdAt: T0 - 5, ...over });
const many = (n: number, step: (i: number) => Step): Step[] => Array.from({ length: n }, (_, i) => step(i));

// ─── Where it opens ──────────────────────────────────────────────────────────

for (const [label, path] of [
  ["folders that are not there", "$T/a/b/c/x.db"], ["in memory", ":memory:"],
  ["no path", ""], ["a file for a folder", "$T/plain/x.db"], ["a folder below a file", "$T/plain/sub/x.db"], ["a folder", "$T/dir"],
] as const) {
  runCase(`opening: ${label}`, [
    ["write", "$T/plain", "text"], ["write", "$T/dir/file", "text"], ["at", path], INIT, ["countInstincts"],
    ["createInstinct", instinct("i1")], INIT, ["countInstincts"], ["list", "$T"], ["close"], ["countInstincts"],
  ]);
}
runCase("opening: no database", [["write", "$T/learning.db", "this is no database, but it is long enough to be read as one".repeat(20)], INIT, ["countInstincts"], ["getInstinct", "a"], ["close"]]);

const lock = (text: string): Step => ["write", "$T/home/maintenance.lock", text];
runCase("a maintenance lock", [
  lock('{"pid":$PID,"purpose":"restore","startedAtIso":"2030-01-01T00:00:00.000Z"}'), INIT, ["exists", "$T/learning.db"],
  lock('{"pid":$PID}'), ["at", "$T/deep/x.db"], INIT, ["exists", "$T/deep"],
  lock('{"pid":999999999}'), INIT, ["createInstinct", instinct("i1")], ["createTrajectory", trajectory("t1")],
  // Refused before the open connection is closed.
  lock('{"pid":$PID}'), INIT, ["countInstincts"], ["getTrajectory", "t1"], ["flush"], ["getTrajectory", "t1"],
  lock("{oops"), INIT, ["countInstincts"],
]);

// ─── Databases that lack a column a statement names ──────────────────────────

const OBSERVATIONS = "CREATE TABLE observations (id TEXT PRIMARY KEY, type TEXT, session_id TEXT, tool_name TEXT, input TEXT, output TEXT, success INTEGER, correction TEXT, timestamp INTEGER, processed INTEGER);";
const TRAJECTORIES = "CREATE TABLE trajectories (id TEXT PRIMARY KEY, session_id TEXT, task_description TEXT, outcome TEXT, applied_instinct_ids TEXT, created_at INTEGER, processed INTEGER);";
const VERDICTS = "CREATE TABLE verdicts (id TEXT PRIMARY KEY, trajectory_id TEXT, judge_type TEXT CHECK(judge_type IN ('human', 'hybrid')), score REAL, created_at INTEGER);";
const PATTERNS = "CREATE TABLE error_patterns (id TEXT PRIMARY KEY, name TEXT, category TEXT, message_pattern TEXT UNIQUE, file_patterns TEXT, occurrence_count INTEGER, first_seen INTEGER, last_seen INTEGER);";
const INSTINCTS = "CREATE TABLE instincts (id TEXT PRIMARY KEY, type TEXT, status TEXT, confidence REAL);";
for (const [label, sql] of [
  ["observations", OBSERVATIONS], ["trajectories", TRAJECTORIES], ["observations and trajectories", OBSERVATIONS + TRAJECTORIES],
  ["verdicts", VERDICTS], ["verdicts and observations", VERDICTS + OBSERVATIONS], ["error patterns", PATTERNS],
  ["error patterns and observations", PATTERNS + OBSERVATIONS], ["instincts", INSTINCTS],
] as const) {
  runCase(`a column is missing: ${label}`, [
    ["prepare", sql], INIT,
    ["createInstinct", instinct("i1")], ["getInstinct", "i1"], ["updateInstinct", instinct("i1")], ["getInstincts", {}],
    ["createTrajectory", trajectory("t1")], ["flush"], ["getTrajectory", "t1"], ["getUnprocessedTrajectories"],
    ["upsertErrorPattern", pattern("p1")], ["getUnprocessedObservations"], ["recordVerdict", verdict("v1", "t1")],
    ["recordObservation", observation("o1")], ["flush"], ["close"], ["countInstincts"],
  ]);
}

// ─── Old CHECKs in other pairs than `record.ts` has ──────────────────────────

const FIVE = "'error_fix', 'tool_usage', 'correction', 'verification', 'optimization'";
const OLD = "'proposed', 'active', 'deprecated', 'evolved'";
const old = (types: string, statuses: string, more = "") => `
CREATE TABLE instincts (id TEXT PRIMARY KEY, name TEXT NOT NULL, type TEXT NOT NULL CHECK(type IN (${types})), status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN (${statuses})), confidence REAL NOT NULL, trigger_pattern TEXT NOT NULL, action TEXT NOT NULL, context_conditions TEXT NOT NULL, stats TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, evolved_to TEXT${more});
CREATE INDEX idx_instincts_type_status ON instincts(type, status);
INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, created_at, updated_at) VALUES
  ('i1', 'n', 'error_fix', 'active', 0.5, 't', 'a', '[]', '{"timesApplied":4,"timesFailed":1}', 1, 2),
  ('i2', 'n', 'correction', 'evolved', 0.5, 't', 'a', '[]', '{"timesApplied":0,"timesFailed":2}', 1, 2);`;
const generation = (name: string, sql: string) => runCase(`an old database: ${name}`, [
  ["prepare", sql], INIT, ["dump"], ["reopen"], ["dump"], ["applyOutcome", "i1"], ["reopen"], ["dump"], ["getInstincts", {}],
]);
generation("four types", old("'error_fix', 'tool_usage', 'correction', 'verification'", OLD));
generation("permanent, four types", old("'error_fix', 'tool_usage', 'correction', 'verification'", `${OLD}, 'permanent'`));
generation("tool chains, not permanent", old(`${FIVE}, 'tool_chain'`, OLD));
generation("tool chains, not permanent, empty alpha", old(`${FIVE}, 'tool_chain'`, OLD, ", bayesian_alpha REAL, bayesian_beta REAL"));
generation("stats that are no JSON", old(FIVE, OLD) + "UPDATE instincts SET stats = 'x' WHERE id = 'i2';");
generation("empty alpha", old(FIVE, OLD, ", bayesian_alpha REAL, bayesian_beta REAL, tags TEXT, source_trajectory_ids TEXT"));
generation("a rebuild that fails", old(FIVE, OLD, ", CHECK(1)") + "PRAGMA ignore_check_constraints = ON; UPDATE instincts SET confidence = 3 WHERE id = 'i1';");

// A start that ended between writing a probe row and removing it.
for (const probe of ["__check_permanent__", "__check_tool_chain__", "__check_error_pattern__"]) {
  for (const [label, over] of [["trust and seed", { trustLevel: "auto_enabled", seed: true }], ["a type of today", { type: "seed" }], ["a status of today", { status: "quarantined" }]] as const) {
    runCase(`a probe row was left, ${probe}: ${label}`, [
      INIT, ["createInstinct", instinct("i1", over), "/a"], ["createTrajectory", trajectory("t1", { appliedInstinctIds: ["i1"] })], ["flush"],
      ["sql", "INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, created_at, updated_at) VALUES (?, '__test__', 'error_fix', 'active', 0.5, '__test__', '__test__', '[]', '{}', 0, 0)", [probe]],
      ["reopen"], ["getInstinct", "i1"], ["dump"], ["reopen"], ["dump"],
    ]);
  }
}

// The factor columns as an existing database can have them.
runCase("factor columns that are not at their defaults", [
  INIT, ["createInstinct", instinct("i1")], ["sql", "UPDATE instincts SET factor_recency = 0.8, factor_consistency = 0.9, factor_scope_breadth = 0.3, factor_user_validation = 0.7, factor_cross_session = 0.4"],
  ...([["updateInstinctFromStore", "i1"], ["applyOutcome", "i1"], ["reopen"]] as Step[]).flatMap((step): Step[] => [step, ["sql", "SELECT factor_recency, factor_consistency, factor_scope_breadth, factor_user_validation, factor_cross_session FROM instincts"]]),
]);

// ─── Odd stored values ───────────────────────────────────────────────────────

const ownedBy = (text: string): Step[] => [
  ["sql", "UPDATE runtime_artifacts SET source_instinct_ids = ?, source_trajectory_ids = ?, owner_scope = 'unknown', owner_user_id = NULL", [text, text]],
  ["getRuntimeArtifact", "a1"], ["getRuntimeArtifactBySourceInstinct", "i1"], ["getRuntimeArtifactsBySourceInstinct", "10"],
  ["quarantineUnownedRuntimeArtifacts"], ["getRuntimeArtifacts", { visibility: { userId: "u" } }],
];
runCase("odd id lists", [
  INIT, ["createInstinct", instinct("i1", { scopeType: "user", userId: "u" }), "/w"], ["createInstinct", instinct("10")],
  ["upsertRuntimeArtifact", artifact("a1")],
  ...['["i1",["b",["c",null]],{},true,1e21,-0,null]', '[{"toString":1},"i1"]', "[10]", '[" i1 "]', '[["i1"]]', '"i1"', "{}", "null", "", "[oops"].flatMap(ownedBy),
]);

runCase("odd evidence", [
  INIT, ["createInstinct", instinct("i1")], ["upsertRuntimeArtifact", artifact("a1")],
  ...['{"b":1,"10":2,"2":3,"a":null,"c":true,"d":1e999}', '{"__proto__":5,"x":1}', "{}", "[1]", "null", "5", "", "{oops"].flatMap((text): Step[] => [
    ["sql", "UPDATE runtime_artifacts SET source_evidence_at_close = ?", [text]], ["getRuntimeArtifact", "a1"],
  ]),
  ["createInstinct", instinct("10")], ["createInstinct", instinct("2")], ["createInstinct", instinct("__proto__")],
  ["instinctEvidenceCounts", ["i1", "10", "2", "i1"]], ["instinctEvidenceCounts", ["__proto__", "i1"]],
]);

runCase("odd artifact columns", [
  INIT, ["createInstinct", instinct("i1")], ["upsertRuntimeArtifact", artifact("a1")],
  ["upsertRuntimeArtifact", artifact("a2", { projectWorldFingerprint: "", lastStateReason: "", ownerScope: "user", ownerUserId: "u", sourceEvidenceAtClose: {}, shadowActivatedAt: 1.5 })],
  ["getRuntimeArtifact", "a2"], ["sql", "SELECT * FROM runtime_artifacts WHERE id = 'a2'"],
  ...["task_types", "task_patterns", "required_tool_names", "required_capabilities", "stats"].flatMap((column): Step[] => [
    ["sql", `UPDATE runtime_artifacts SET ${column} = ? WHERE id = 'a1'`, [`{${column}`]], ["getRuntimeArtifact", "a1"], ["getRuntimeArtifacts"],
    ["retireInstinct", "i1", { reason: "r", actor: "a", now: T0 }], ["getInstinct", "i1"],
    ["sql", `UPDATE runtime_artifacts SET ${column} = ? WHERE id = 'a1'`, [column === "stats" ? "{}" : "[]"]],
  ]),
  ["sql", "UPDATE runtime_artifacts SET source_instinct_ids = '{oops' WHERE id = 'a2'"],
  ["getRuntimeArtifactBySourceInstinct", "i1"], ["getRuntimeArtifactsBySourceInstinct", "i1"], ["retireInstinct", "i1", { reason: "r", actor: "a", now: T0 }],
  ["getLifecycleLogs"],
]);

const row = (id: string, set: string): Step[] => [["createInstinct", instinct(id)], ["sql", `UPDATE instincts SET ${set} WHERE id = '${id}'`], ["getInstinct", id], ["applyOutcome", id], ["sql", "SELECT * FROM instincts WHERE id = ?", [id]]];
runCase("odd instinct columns", [
  INIT,
  ...row("a", "bayesian_alpha = NULL, bayesian_beta = NULL, cooling_failures = NULL, cross_session_hit_count = NULL, trust_level = NULL, seed = NULL"),
  ...row("b", "evolved_to = '', origin_session_id = '', trust_level = '', seed = 2, cooling_started_at = 0, migrated_at = 0, embedding = ''"),
  ...row("c", "trust_level = 'other', cooling_failures = 2, origin_boot_count = 0, cooling_started_at = 9, migrated_at = 8, seed = 1, embedding = '[]'"),
  ...row("d", `stats = '{"extra":[1],"lastAppliedAt":5,"timesFailed":1,"timesApplied":2}', context_conditions = '[{"match":"exclude","type":"custom","weight":0.5,"id":"c"}]'`),
  ...["context_conditions", "stats", "source_trajectory_ids", "tags", "embedding"].flatMap((column): Step[] => [
    ["sql", `UPDATE instincts SET ${column} = '[1,' WHERE id = 'a'`], ["getInstinct", "a"], ["getInstincts", {}], ["getInstincts", { withEmbedding: false }],
    ["instinctEvidenceCounts", ["b", "a"]], ["mergeInstincts", "b", "a"], ["sql", `UPDATE instincts SET ${column} = '[]' WHERE id = 'a'`],
  ]),
  ["sql", "ALTER TABLE instincts ADD COLUMN later TEXT"], ["getInstincts", { withEmbedding: false }], ["reopen"], ["getInstincts", { withEmbedding: false, status: "", type: "" }],
]);

runCase("odd trajectories and observations", [
  INIT,
  ...many(13, (i) => ["createTrajectory", trajectory(`t${i}`, { taskRunId: i % 2 ? "r" : "", chatId: i % 3 ? "c" : "", userId: i % 2 ? "u" : "", projectId: i % 4 ? "p" : "", createdAt: T0 - (i % 3) })]),
  ...many(13, (i) => ["recordObservation", observation(`o${i}`, { timestamp: T0 - (i % 3), ...(i % 2 ? { output: "", correction: "", success: false } : { correction: "c", errorDetails: { category: "x", message: "", suggestedFixes: ["f"], stackTrace: "s", file: "a.cs", line: 0 } }) })]),
  ["flush"], ["getTrajectories", {}], ["getUnprocessedObservations"],
  ["getReplayTrajectoriesForOwner", { userId: "u", projectId: "p", limit: 3 }], ["getReplayTrajectoriesForOwner", { userId: "u", projectId: "", limit: -1 }],
  ["getReplayTrajectoriesForOwner", { userId: "\u00a0\ufeff", limit: 3 }], ["getReplayTrajectoriesForOwner", { userId: "u", limit: 0.5 }],
  ["getTrajectoryByTaskRun", "r", "c"], ["getTrajectoryByTaskRun", ""], ["getTrajectoryByTaskRun", "r", "none"],
  ...[1.5, -1, 0].flatMap((n): Step[] => [["getUnprocessedTrajectories", n], ["getUnprocessedObservations", n], ["getTrajectories", { limit: n }]]),
  ["sql", "UPDATE observations SET success = 2, tool_name = NULL, error_details = '' WHERE id = 'o1'"],
  ["sql", "UPDATE observations SET success = NULL, processed = 2 WHERE id = 'o2'"], ["getUnprocessedObservations", 5],
  ["sql", "UPDATE trajectories SET outcome = '', processed = 0"], ["sql", "UPDATE trajectories SET id = NULL WHERE id = 't3'"],
  ["getReplayTrajectoriesForOwner", { userId: "u", projectId: "p", limit: 30 }], ["getTrajectoryByTaskRun", "r"],
  ["getUnprocessedTrajectories", 12], ["getUnprocessedTrajectories", 12], ["sql", "SELECT id, processed FROM trajectories ORDER BY id"],
  ["sql", "UPDATE observations SET error_details = '{', input = 'x', processed = 0"], ["getUnprocessedObservations"], ["getUnprocessedObservations"],
]);

runCase("more ids than a small statement holds", [
  INIT, ["createTrajectory", trajectory("t1")], ["recordObservation", observation("o1")], ["flush"], ["recordVerdict", verdict("v1", "t1")],
  ["markMany", "markTrajectoriesProcessed", ["t1"], 40_000], ["markMany", "markObservationsProcessed", ["o1"], 40_000], ["scoresOfMany", ["t1"], 40_000],
  ["sql", "SELECT (SELECT processed FROM trajectories) AS t, (SELECT processed FROM observations) AS o"],
]);

// ─── Batches ─────────────────────────────────────────────────────────────────

runCase("a batch that cannot be written fails the hundredth call and every one after", [
  INIT, ["createTrajectory", trajectory("dup")], ...many(99, (i) => ["createTrajectory", trajectory(i === 40 ? "dup" : `t${i}`)]),
  ["createTrajectory", trajectory("x")], ["recordObservation", observation("o1")], ["flush"], ["getStats"], ["close"], ["getStats"], INIT, ["getStats"],
  ["pruneProcessedObservations", T0], ["pruneProcessedTrajectories", T0],
]);
const KEY = "password=" + "Zx9".repeat(8);
runCase("what a batch hides", [
  INIT, ["createInstinct", instinct("i1")],
  ["createTrajectory", trajectory("t1", {
    taskDescription: `use ${KEY}`, appliedInstinctIds: ["i1", "i1"], chatId: "c", processed: true,
    steps: [
      { stepNumber: 1, toolName: "t", input: { password: "hunter2hunter2", deep: { list: [KEY] } }, result: { kind: "success", output: KEY, data: { a: 1 } }, timestamp: 1, durationMs: 2, appliedInstinctId: "i1", context: { k: KEY } },
      { stepNumber: 2, toolName: "t", input: {}, result: { kind: "error", error: { category: "syntax", message: KEY } }, timestamp: 1, durationMs: 2 },
      { stepNumber: 3, toolName: "t", input: {}, result: { kind: "cancelled", reason: "r" }, timestamp: 1, durationMs: 2 },
      { stepNumber: 4, toolName: "t", input: {}, result: { kind: "timeout", limitMs: 9 }, timestamp: 1, durationMs: 2 },
    ],
    outcome: { ...outcome, finalOutput: KEY, replayContext: { branchSummary: KEY, learnedInsights: [KEY], phaseTelemetry: [{ phase: "plan", role: "r", provider: "p", source: "s", retryCount: 0, timestamp: 3 }] } },
  })],
  ["recordObservation", observation("o1", { input: { list: ["a", KEY], token: "x".repeat(30) }, output: "y".repeat(9000) + KEY, correction: KEY, errorDetails: { category: "x", message: KEY, stackTrace: KEY } })],
  ["flush"], ["getTrajectory", "t1"], ["getUnprocessedObservations"], ["recordVerdict", verdict("v1", "t1", "self", { feedback: KEY })], ["recordVerdict", verdict("v2", "t1", "self", { feedback: "" })],
  ["recordVerdict", verdict("v3", "t1", "robot")], ["sql", "SELECT * FROM verdicts ORDER BY id"], ["sql", "SELECT * FROM trajectories"], ["sql", "SELECT * FROM observations"], ["sql", "SELECT * FROM trajectory_instincts"],
]);

// ─── Merging, retiring, scopes ───────────────────────────────────────────────

runCase("merging", [
  INIT, ["createInstinct", instinct("i1", { scopeType: "user", userId: "u1" }), "/a"], ["createInstinct", instinct("i2", { scopeType: "user", userId: "u2", status: "permanent" }), "/a"],
  ["addInstinctScopeV2", "i2", "/b", "user", "u2"], ["addInstinctScopeV2", "i2", "*", "global"], ["incrementCrossSessionHitCount", "i2", "s1"],
  ["tick", 5], ["mergeInstincts", "i1", "i2"], ["getInstinct", "i1"], ["getInstinct", "i2"], ["getInstinctScopes", "i1"],
  ["mergeInstincts", "ghost", "i2"], ["getInstinct", "i2"], ["mergeInstincts", "i1", "i1"], ["getInstinct", "i1"], ["incrementCrossSessionHitCount", "i1", "s1"], ["incrementCrossSessionHitCount", "ghost", "s1"],
  ["getInstinct", "i1"], ["getLifecycleLogs", { limit: 1.5 }], ["getLifecycleLogs", { since: -1, limit: -1 }], ["getLifecycleLogs"],
  ["getInstinctByPattern", "pattern i1", "session_hit"], ["getInstinctByPattern", "pattern i1", "global"], ["getInstinctByPattern", "PATTERN i1"],
  ["sql", "UPDATE instinct_scopes SET scope_type = NULL WHERE project_path = '*'"], ["getInstinctScopeCount", "i1"], ["getInstinctScopes", "i1"],
]);

const FACE = "\u{1F600}";
runCase("retiring", [
  INIT, ...many(4, (i) => ["createInstinct", instinct(`i${i}`, { bayesianAlpha: 2 })]),
  ["upsertRuntimeArtifact", artifact("a1", { sourceInstinctIds: ["i1", "i2", "gone"], updatedAt: 5 })], ["upsertRuntimeArtifact", artifact("a2", { state: "shadow", updatedAt: 5 })],
  ["upsertRuntimeArtifact", artifact("a3", { state: "rejected" })],
  ["tick", 9], ["retireInstinct", "i1", { reason: "x".repeat(481) + FACE + FACE, actor: "me" }], ["retireInstinct", "i1", { reason: "again", actor: "me" }],
  ["retireInstinct", "i1", { reason: "again", actor: "me", quarantine: true, now: 0 }], ["retireInstinct", "i1", { reason: "back", actor: "me" }],
  ["retireInstinct", "i2", { reason: "x".repeat(461) + FACE + "tail", actor: `me${FACE}` }], ["retireInstinct", "", { reason: "", actor: "" }],
  ["sql", "SELECT id, status, updated_at FROM instincts ORDER BY id"], ["getRuntimeArtifacts"], ["getLifecycleLogs"],
]);

runCase("ages", [
  INIT,
  ...[0, 1, 2, 3, 4, 5].map((n): Step => ["createInstinct", instinct(`i${n}`, { createdAt: T0 - (n + 1) * DAY, updatedAt: T0 - (n % 2 ? 2 : 9) * DAY, confidence: n % 2 ? 0.5 : 0.25, status: n === 4 ? "permanent" : "active", seed: n === 5 }), "/a"]),
  ["addInstinctScope", "i2", "*"], ["incrementCrossSessionHitCount", "i2", "/b"], ["addInstinctScopeV2", "i3", "/z", "user", "u"],
  ...["project-only", "project+universal", "all"].flatMap((scopeFilter) => [0, 2, 2.5, -1].flatMap((maxAgeDays): Step[] => [
    ["scoped", { projectPath: "/a", scopeFilter, maxAgeDays }], ["scoped", { projectPath: "/b", scopeFilter, maxAgeDays, userId: "u", withEmbedding: false }],
  ])),
  ["scoped", { projectPath: "/a", scopeFilter: "all", status: [], maxAgeDays: 1 }], ["scoped", { projectPath: "/a", scopeFilter: "all", status: ["active", "active"], userId: "" }],
  ["getInstincts", { visibleTo: { userId: "" } }], ["getInstincts", { visibleTo: { userId: "u" }, minConfidence: 0.5 }],
  ["touchInstinct", "i0", 1.5], ["touchInstinct", "i0"], ["touchInstinct", "none"], ["getInstinct", "i0"],
]);

// ─── Feedback, ledgers, health ───────────────────────────────────────────────

const ID = "a\\b%c_d";
runCase("feedback", [
  INIT,
  ...many(105, (i) => ["storeFeedback", feedback(`f${i}`, { instinctIds: JSON.stringify([ID, `n${i}`]), createdAt: T0 - (i % 7) })]),
  ["storeFeedback", feedback("g1", { type: "thumbs_up", userId: "u", instinctIds: JSON.stringify(["i1", 5, null]) })], ["storeFeedback", feedback("g2", { type: "thumbs_up", userId: "u", instinctIds: '{"i2":"i2"}' })],
  ["storeFeedback", feedback("g3", { type: "thumbs_up", userId: "u", instinctIds: '"i3"', content: "", scopeType: "", source: "" })], ["storeFeedback", feedback("g4", { type: "thumbs_up", userId: "u" })], ["storeFeedback", feedback("g4")],
  ["storeFeedback", feedback("g5", { type: "thumbs_up", userId: "u", instinctIds: JSON.stringify([ID]) })],
  ...["i1", "I1", "i2", "i3", "5", "null", "", ID, "a"].flatMap((id): Step[] => [["hasReactionFrom", "u", id, "thumbs_up"], ["getFeedbackByInstinct", id]]),
  ["getHealthAggregates"],
]);

runCase("ledgers", [
  INIT,
  ...many(6, (i) => ["recordInstinctCredit", { instinctId: "i1", sessionId: "s", taskRunId: i % 2 ? "" : "r", success: true, verdictScore: 0.5, source: "terminal", confidenceBefore: 0, confidenceAfter: 1, statusAt: "active", timestamp: T0 - (i % 2), exposedAt: i }]),
  ["sql", "UPDATE instinct_credit_log SET applied = 2, success = 2, source = 'other' WHERE id = 1"], ["getInstinctCredits", { instinctId: "", taskRunId: "", limit: -1 }], ["getInstinctCredits", { since: T0, limit: 1.5 }],
  ["countInstinctCreditsAcross", "i1", 3], ["pruneInstinctCredits", T0],
  ...["b", "a", "c"].flatMap((id): Step[] => [["recordInstinctExposure", { instinctId: id, sessionId: "s", taskRunId: "\u00a0r\n", shownAt: 5.5 }], ["recordInstinctExposure", { instinctId: id, sessionId: "s", taskRunId: "r", shownAt: 5 }]]),
  ["markInstinctExposureJudged", { instinctId: "a", sessionId: "s", taskRunId: " r", judgedAs: "credited" }], ["markInstinctExposureJudged", { instinctId: "a", sessionId: "s", judgedAs: "credited" }],
  ["getExposureCoverage", { since: 0, until: 0, instinctId: "" }], ["getExposureCoverage", {}],
  ...["approval", "rejection", "approval"].flatMap((signal, n): Step[] => [["recordTrustSignal", { instinctId: "i", userId: "u", runKey: "r", signal, createdAt: n, keep: 1.5 }], ["recordTrustSignal", { instinctId: "i", userId: `u${n}`, runKey: "r", signal, createdAt: n, keep: n }]]),
  ["getTrustSignals", "i", -1], ["getTrustSignals", "i", 0], ["updateInstinctTrustLevel", "none", "trusted"],
  ["recordResponseAttribution", { channel: "", chatId: "", messageRef: "", runId: "", requesterUserId: "", instinctIds: [], warnedRules: [], createdAt: 1 }], ["getResponseAttribution", "", "", "", 1], ["getResponseAttribution", "", "", null, 1.5],
  ...['["a",1,[2]]', "[oops", "null"].flatMap((text): Step[] => [["sql", "UPDATE response_attributions SET instinct_ids = ?, warned_rules = ?", [text, text]], ["getResponseAttribution", "", "", null, 0]]),
  ["sql", "UPDATE response_attributions SET warned_rules = ?", ['["s",[],{"instinctId":"a"},{"toolName":"t","instinctId":"b"}]']], ["getResponseAttribution", "", "", null, 0],
  ["pruneResponseAttributions", 1, -1], ["pruneResponseAttributions", 1, 0], ["pruneResponseAttributions", 0, 0.5],
  ...many(9, () => ["tick", DAY / 2 + 1]).flatMap((t): Step[] => [t, ["incrementWeeklyCounter", "deprecated"], ["getWeeklyCounters", 0.5]]), ["getWeeklyCounters", -1], ["getWeeklyCounters"],
  ...many(4, (i) => ["logIntervention", { id: `v${i}`, instinctId: "i", toolName: "t", tier: "warn", actionTaken: "", userId: "", createdAt: 5 }]), ["logIntervention", { id: "v1", instinctId: "i", toolName: "t", tier: "warn", actionTaken: "a", createdAt: 5 }],
  ["getInterventionLogs", "i", 2], ["getInterventionLogs", "i", -1], ["getInterventionLogs", "i", 1.5], ["getInterventionLogs", "none"],
]);

runCase("ties", [
  INIT, ...many(12, (i) => ["createInstinct", instinct(`i${(i * 7) % 12}`, { confidence: i % 3 ? 0.5 : 0.75, status: pick(["active", "proposed", "permanent"]) })]),
  ["getHealthAggregates"], ["getInstincts", {}], ["getInstincts", { status: "active" }], ["getInstincts", { type: "error_fix" }], ["deleteLowestConfidenceInstincts", "active", 2, "i7"], ["deleteLowestConfidenceInstincts", "active", -1], ["getInstincts", {}],
  ...many(8, (i) => ["upsertRuntimeArtifact", artifact(`a${(i * 3) % 8}`)]), ["getRuntimeArtifacts"], ["getRuntimeArtifacts", { limit: 1.5 }], ["getRuntimeArtifacts", { states: ["active"], limit: 3 }], ["getRuntimeArtifactBySourceInstinct", "i1"],
  ["upsertErrorPattern", pattern("p1", { solutionInstinctId: "i7", codePattern: "" })], ["upsertErrorPattern", pattern("p1")], ["upsertErrorPattern", pattern("p2", { messagePattern: "m p1", name: "other" })], ["sql", "SELECT * FROM error_patterns"],
]);

runCase("backups", [
  INIT, ["createInstinct", instinct("i1")], ["addInstinctScope", "i1", "*"],
  ...["learning.db.bak-5", "learning.db.bak-9999999999999", "learning.db.bak-x", "learning.db.bak-", "learning.db.bak-7.bak-8", "learning.db.old", "learning.db.bak-6/sub"].map((name): Step => ["write", `$T/${name}`, "x"]),
  ["migrate"], ["list", "$T"], ["migrate"], ["sql", "SELECT * FROM migrations"], ["getInstinctScopes", "i1"], ["getInstinct", "i1"],
  // The copy of this moment is there already.
  ["sql", "DELETE FROM migrations"], ["migrate"], ["sql", "SELECT * FROM migrations"],
  ["at", ":memory:"], INIT, ["migrate"], ["migrate"],
]);

// ─── Random sequences ────────────────────────────────────────────────────────

const id = () => pick(["i1", "i2", "i3", "i4"]);
const user = () => pick([undefined, "u1", "u2", ""]);
const at = () => T0 - int(5) * DAY;
const half = () => pick([0, 0.25, 0.5, 1]);
const status = () => pick(["proposed", "active", "deprecated", "evolved", "permanent", "quarantined"]);
const calls: (() => Step)[] = [
  () => ["createInstinct", instinct(id(), { status: status(), confidence: half(), scopeType: pick([undefined, "user", "global", "project"]), userId: user(), createdAt: at(), updatedAt: at(), seed: chance(0.2), triggerPattern: pick(["p", "q"]) }), pick([null, "/a", "/b", "*", ""])],
  () => ["updateInstinct", instinct(id(), { status: status(), confidence: half(), bayesianAlpha: pick([undefined, 1, 4]), evolvedTo: pick([undefined, "", "i1"]) })],
  () => ["applyOutcome", id()], () => ["getInstinct", id()], () => ["touchInstinct", id()], () => ["updateInstinctEmbedding", id(), [half(), 1e-9]],
  () => ["getInstincts", { status: pick([undefined, status()]), minConfidence: pick([undefined, half()]), visibleTo: pick([undefined, {}, { userId: user() }]), withEmbedding: chance(0.5) }],
  () => ["scoped", { projectPath: pick(["/a", "/b"]), scopeFilter: pick(["project-only", "project+universal", "all"]), maxAgeDays: pick([undefined, 1, 3]), userId: user(), minConfidence: pick([undefined, 0.5]), status: pick([undefined, [status(), status()]]) }],
  () => ["addInstinctScopeV2", id(), pick(["/a", "/b", "*"]), pick(["user", "project", "global"]), user() ?? null], () => ["addInstinctScope", id(), "/b"],
  () => ["incrementCrossSessionHitCount", id(), pick(["s1", "s2"])], () => ["getInstinctScopeCount", id()], () => ["getInstinctScopes", id()],
  () => ["quarantineOwnerlessPrivateInstincts"], () => ["quarantineUnownedRuntimeArtifacts"], () => ["mergeInstincts", id(), id()],
  () => ["retireInstinct", id(), { reason: "r", actor: "a", quarantine: chance(0.4) }], () => ["deleteLowestConfidenceInstincts", status(), int(3), id()],
  () => ["getInstinctByPattern", pick(["p", "q"]), pick([null, "user", "project"])], () => ["countInstincts"],
  () => ["upsertRuntimeArtifact", artifact(pick(["a1", "a2", "a3"]), { sourceInstinctIds: pick([[], [id()], [id(), id()]]), state: pick(["shadow", "active", "retired"]), ownerScope: pick([undefined, undefined, "public", "user", "unknown"]), ownerUserId: user(), updatedAt: at() })],
  () => ["getRuntimeArtifacts", { visibility: pick([undefined, {}, { userId: user() }]), limit: pick([undefined, 1]) }], () => ["getRuntimeArtifactBySourceInstinct", id(), pick(["", "skill"]), pick([[], ["active"]])],
  () => ["createTrajectory", trajectory(`t${int(6)}`, { appliedInstinctIds: chance(0.3) ? [id()] : [], createdAt: at(), userId: user(), taskRunId: pick([undefined, "r"]), processed: chance(0.3) })],
  () => ["recordObservation", observation(`o${int(1000)}`, { type: pick(["error", "tool_use"]), timestamp: at(), processed: chance(0.3) })],
  () => ["flush"], () => ["getUnprocessedTrajectories", int(4)], () => ["getUnprocessedObservations"], () => ["getTrajectories", { limit: pick([undefined, 2]), since: pick([undefined, at()]) }],
  () => ["pruneProcessedTrajectories", at()], () => ["pruneProcessedObservations", at()], () => ["pruneSessionHitMarkers", T0 + DAY], () => ["recordVerdict", verdict(`v${int(20)}`, `t${int(6)}`, pick(["human", "self", "hybrid", "automated"]), { score: half(), createdAt: at() })],
  () => ["getLatestTrajectoryVerdictScores", ["t3", "t1", "t0", "t5"]], () => ["tick", int(3) * DAY], () => ["reopen"], () => ["initialize"], () => ["getStats"], () => ["getHealthAggregates"], () => ["getLifecycleLogs", { instinctId: id() }],
];
for (let round = 0; round < 6; round++) {
  runCase(`a random sequence ${round}`, [INIT, ...many(60, () => pick(calls)()), ["dump"]]);
}

out.write();
process.exit(0);
