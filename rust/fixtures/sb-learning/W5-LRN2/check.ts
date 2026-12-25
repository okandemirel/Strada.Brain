// A second set of cases from the original, aimed where `record.ts` seldom goes: long artifact
// lives, duplicate rules and ties, odd action payloads, hooks and storage that fail, metrics rows,
// and the timing of both queues. Replayed by `crates/sb-learning/tests/lrn2_replay.rs`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN2/check.ts \
//        rust/fixtures/sb-learning/W5-LRN2/check.json
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { InstinctRetriever } from "../../../../src/agents/instinct-retriever.js";
import { archiveToolFailure } from "../../../../src/agents/tool-failure-archive.js";
import { TrajectoryReplayRetriever } from "../../../../src/agents/trajectory-replay-retriever.js";
import { FeedbackHandler } from "../../../../src/learning/feedback/feedback-handler.js";
import * as attribution from "../../../../src/learning/feedback/response-attribution.js";
import { InterventionEngine } from "../../../../src/learning/intervention/intervention-engine.js";
import { PatternMatcher } from "../../../../src/learning/matching/pattern-matcher.js";
import { EmbeddingQueue } from "../../../../src/learning/pipeline/embedding-queue.js";
import { LearningQueue } from "../../../../src/learning/pipeline/learning-queue.js";
import { RuntimeArtifactManager } from "../../../../src/learning/runtime-artifact-manager.js";
import { seedAllFrameworkConventions } from "../../../../src/learning/seeds/framework-seeds.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { encode, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const T0 = 2_000_000_000_000;
const DAY = 86_400_000;
const Real = Date;
let now = T0;
function pinClock(): void {
  (globalThis as any).Date = class extends Real {
    constructor(...args: any[]) {
      if (args.length === 0) super(now);
      else super(...(args as [number]));
    }
    static override now() {
      return now;
    }
  };
}

const seed = Number(process.env.SB_SEED ?? 77001);
const next = random(seed);
/** How many of the drawn cases: SB_SEED=5000001 records five times as many as the kept file has. */
const scale = Math.max(1, Math.floor(seed / 1_000_000));
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

const out = recorder("sb-learning/W5-LRN2-check");
createLogger("error", join(tmpdir(), "record.log"));

/** As JSON, without the factor columns: the port does not read them. */
const plain = (value: unknown): unknown =>
  value === undefined ? null : (JSON.parse(JSON.stringify(value, (key, item) => (key.startsWith("factor") ? undefined : item))) as unknown);

function renamed(results: unknown[]): unknown[] {
  const seen = new Map<string, string>();
  const text = JSON.stringify(results).replace(
    /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|(?<![0-9a-f.])(?=\d*[a-f])[0-9a-f]{16,}|(?<=_\d{13}_)[0-9a-f]{8}/g,
    (id) => seen.get(id) ?? (seen.set(id, `#${seen.size}`), `#${seen.size - 1}`),
  );
  return JSON.parse(text) as unknown[];
}

const WORDS = [
  "provider", "setup", "Tower", "ΣΑΣ", "ΟΔΟΣ", "İzmir", "ılık", "ﬁx", "a+b", "x_y", "k-9", "two", "ab", "日本語", "naïve",
  "compile", "null", "reference", "scene", "prefab", "build", "fails", "loader", "\u00a0", "\ufeff", "\u2028", "é", "e\u0301", "🧪", "0x1F",
];
const words = (n = 5): string => some(1 + int(n), () => pick(WORDS)).join(pick([" ", " ", "  ", "\t"]));

const ACTIONS: readonly string[] = [
  "  plain words with room around  ",
  JSON.stringify({ description: "  Trim me  ", toolSequence: ["File_Read", " Shell_Exec ", "", 3] }),
  JSON.stringify({ action: "do it", steps: [{ tool: " Vault_Search " }, "text", { name: "File_Read" }, { tool: "  ", name: 4 }] }),
  JSON.stringify({ steps: ["one", "  ", { description: " two " }, 5, [], { description: 6 }] }),
  JSON.stringify({ steps: ["one", null, { tool: "file_read" }] }),
  JSON.stringify({ steps: [], toolSequence: ["A", "  ", "B"] }),
  JSON.stringify({ steps: [{ tool: "İSTANBUL" }], summary: "sum", instructions: "ins" }),
  JSON.stringify({ description: 7, instructions: "by instruction" }),
  JSON.stringify({ description: "", tool: "shell_exec", output: "o".repeat(250) }),
  JSON.stringify({ tool: "shell_exec", output: "o".repeat(200) }),
  JSON.stringify({ tool: ["a", null, 2], output: ["x", null, { y: 1 }] }),
  JSON.stringify({ tool: { a: 1 }, output: some(205, (i) => i) }),
  JSON.stringify({ tool: null, output: null }),
  JSON.stringify({ tool: false, output: { length: 3, x: 1 } }),
  JSON.stringify({ output: { length: "12" } }),
  JSON.stringify({ output: { length: null } }),
  JSON.stringify({ output: { length: true } }),
  JSON.stringify({ description: ["a", ["b", null]] }),
  JSON.stringify({ description: 0 }),
  JSON.stringify({ description: false }),
  "null", "[]", "[1,2]", "12.50", "\"quoted\"", "{\"a\":", "{}",
  "x".repeat(299) + "🧪 and more",
  "y".repeat(285) + "   " + "z".repeat(40),
];
// Its `slice` is not there: formatting throws, and the retrieval with it.
const THROWS: readonly string[] = [
  JSON.stringify({ output: 5 }),
  JSON.stringify({ output: true }),
  JSON.stringify({ output: { stdout: "s" } }),
  JSON.stringify({ output: { length: 201 } }),
  JSON.stringify({ output: { length: "long" } }),
];
const TYPES = ["error_fix", "tool_usage", "tool_chain", "verification", "optimization", "correction", "user_teaching"];
const TOOLS = ["file_read", "File_Read", " shell_exec ", "vault_search", "İstanbul"];

function condition() {
  return {
    id: "c", type: pick(["tool_name", "tool_name", "error_code", "file_type", "custom", "project_type", "language"]),
    value: pick([" File_Read ", "CS0246", "cs", "any", "*", "", "ΟΔΟΣ", "true", "1,2"]), match: pick(["include", "include", "exclude"]),
  };
}

function instinct(id: string, over: Record<string, unknown> = {}) {
  return {
    id, name: words(3), type: pick(TYPES), status: pick(["proposed", "active", "permanent"]),
    confidence: pick([0, 0.3, 0.5, 0.5, 0.8, 0.95, 1]),
    triggerPattern: words(), action: pick(ACTIONS), contextConditions: some(int(4), condition),
    stats: { timesSuggested: int(9), timesApplied: int(4), timesFailed: int(3), successRate: pick([0, 0.125, 0.335, 2 / 3, 1]), averageExecutionMs: 0 },
    createdAt: T0 - int(500) * DAY + int(3), updatedAt: T0 - int(40) * DAY, sourceTrajectoryIds: some(int(3), () => pick(["t1", "t2", "t3"])), tags: [],
    ...over,
  };
}

type Step = [string, ...any[]];

async function runCase(name: string, steps: Step[]): Promise<void> {
  now = T0;
  const root = mkdtempSync(join(tmpdir(), "sb-lrn2-"));
  process.env.STRADA_HOME = join(root, "home");
  const storage = new LearningStorage(join(root, "learning.db"));
  storage.initialize();
  const events: unknown[] = [];
  const calls: unknown[] = [];
  const bus = { emit: (event: string, payload: unknown) => void events.push([event, plain(payload)]) };
  const embedder = {
    embed: async (text: string) => {
      calls.push(["embed", text]);
      let x = 0;
      for (let i = 0; i < text.length; i++) x = (x + text.charCodeAt(i)) % 97;
      if (x % 11 === 0) throw new Error("embedder down");
      return { vector: [1, x % 5, x % 3], dimensions: 3 };
    },
  };
  const matcher = new PatternMatcher(storage, { eventBus: bus as any });
  const semantic = new PatternMatcher(storage, { embedder, eventBus: bus as any });
  const engine = new InterventionEngine(storage);
  const ledger = new attribution.ResponseAttributionLedger(storage, () => now);
  const manager = new RuntimeArtifactManager(storage);
  const trajectories = new TrajectoryReplayRetriever(storage, 20);
  const failing = (which: string) => {
    const hook = (own: string) => (...args: any[]) => {
      calls.push([own, typeof args[0] === "string" ? args[0] : (args[0].id ?? args[0].instinctId)]);
      if (own === which) throw new Error(`${own} fails`);
    };
    return new FeedbackHandler(storage, { onReaction: hook("onReaction"), onHumanSignal: hook("onHumanSignal"), onWarningVerdict: hook("onWarningVerdict") });
  };
  const artifactIds = (): string[] =>
    (storage.getDatabase()!.prepare("SELECT id FROM runtime_artifacts ORDER BY rowid").all() as Array<{ id: string }>).map((r) => r.id);
  const found = (matches: any[]) => matches.map((m) => [m.instinct.id, m.type, m.confidence, m.relevance, m.matchReason, m.priority, m.matchedFields]);
  const results: unknown[] = [];
  for (const [op, ...args] of steps) {
    calls.length = 0;
    events.length = 0;
    let result: any;
    try {
      let value: unknown;
      switch (op) {
        case "tick": now += args[0]; break;
        case "create": storage.createInstinct(args[0]); break;
        case "scope": storage.addInstinctScopeV2(args[0], args[1], args[2], args[3] ?? undefined); break;
        case "trajectory": storage.createTrajectory(args[0]); storage.flush(); break;
        case "sql": value = storage.getDatabase()!.prepare(args[0]).all(); break;
        case "exec": storage.getDatabase()!.exec(args[0]); break;
        case "close": storage.close(); break;
        case "evaluate": value = engine.evaluate(args[0], {}, storage.getInstincts({})); break;
        case "logIntervention": await engine.logIntervention(args[0], args[1], args[2], args[3], args[4] ?? undefined); break;
        case "forError": {
          const { refuse, ...options } = args[1];
          value = found(matcher.findInstinctsForError(args[0], { ...options, ...(refuse ? { admit: (m: any) => !refuse.includes(m.type) } : {}) }));
          break;
        }
        case "similar": value = found(await matcher.findSimilarInstincts(args[0], { ...args[1] })); break;
        case "similarSemantic": value = found(await semantic.findSimilarInstincts(args[0], { ...args[1] })); break;
        case "reactFailing": failing(args[0])[args[1] as "handleThumbsUp"]({ ...args[2] }); break;
        case "ledgerRecord": ledger.record(args[0], args[1], args[2], args[3]); break;
        case "ledgerResolve": value = ledger.resolve(args[0], args[1], args[2] ?? undefined); break;
        case "ledgerPrune": value = ledger.prune(); break;
        case "seed": await seedAllFrameworkConventions(storage, args[0] ?? undefined); break;
        case "materializeRaw": {
          const made = manager.materializeShadowArtifact(args[0], args[1] ?? undefined);
          value = { artifact: made.artifact, proposalCreated: made.proposalCreated, created: made.created };
          break;
        }
        case "match": value = manager.matchForTask({ ...args[0] }); break;
        case "record": {
          const ids = artifactIds();
          const of = (picks: number[]) => picks.map((p) => ids[p % Math.max(1, ids.length)] ?? "none");
          value = manager.recordEvaluation({ ...args[0], artifactIds: of(args[1]), exposedArtifactIds: of(args[2]) });
          break;
        }
        case "recent": value = manager.getRecentArtifactsForIdentity(args[0], { ...args[1] }); break;
        case "replayInsights": value = trajectories.getInsightsForTask({ ...args[0] }); break;
        case "replayRun": value = trajectories.getReplayContextForTaskRun({ ...args[0] }); break;
        case "retrieve": {
          const [setup, query, max, user] = args;
          const metrics: unknown[] = [];
          const retriever = new InstinctRetriever(setup.semantic ? semantic : matcher, {
            storage,
            ...(setup.scope ? { scopeContext: setup.scope } : {}),
            metricsRecorder: { recordRetrievalMetrics: (row: unknown) => void metrics.push(plain(row)) } as any,
          });
          try {
            value = [await retriever.getInsightsForTask(query, max ?? undefined, user ?? undefined), metrics];
          } catch (error: any) {
            value = [String(error.message), metrics];
          }
          break;
        }
        case "outcomeFailing": {
          const retriever = new InstinctRetriever(matcher, { storage, onOutcome: () => { throw new Error("onOutcome fails"); } });
          await retriever.recordOutcome(args[0], args[1]);
          break;
        }
        default: throw new Error(`no step ${op}`);
      }
      result = { ok: plain(value) };
    } catch (error: any) {
      result = { err: String(error.message).replaceAll(root, "$T") };
    }
    if (calls.length > 0) result.calls = [...calls];
    if (events.length > 0) result.events = [...events];
    results.push(result);
  }
  storage.close();
  rmSync(root, { recursive: true, force: true });
  out.case(name, "checkSteps", [steps], () => encode(renamed(results)));
}

const SELECT = {
  artifacts: "SELECT * FROM runtime_artifacts ORDER BY rowid",
  instincts: "SELECT id, status, evolved_to, confidence, updated_at, cross_session_hit_count FROM instincts ORDER BY rowid",
  scopes: "SELECT * FROM instinct_scopes ORDER BY instinct_id, project_path, scope_type",
  log: "SELECT instinct_id, from_status, to_status, reason, confidence_at_transition, observation_count, timestamp FROM instinct_lifecycle_log ORDER BY rowid",
  feedback: "SELECT type, user_id, instinct_ids, source FROM feedback ORDER BY rowid",
};
const PATHS = [null, "", "  ", "/work/Tower", "/work/Tower-Defense", "C:\\Work\\Tower\\", "/work/Tower/Assets", "/İş/ΣΑΣ", "/" + "🧪a/".repeat(70)];
const TASKS = ["analysis", "code-generation", "refactoring", "debugging", "code-review", "planning"];

pinClock();

// Every action payload, made into an artifact and rendered as an insight.
for (const [n, action] of [...ACTIONS, ...THROWS].entries()) {
  const it = instinct("a1", { action, triggerPattern: "build fails loader", status: "active", confidence: 0.8, contextConditions: n % 2 ? [condition()] : [] });
  await runCase(`payload ${n}`, [
    ["create", it], ["materializeRaw", it, pick(PATHS)], ["sql", SELECT.artifacts],
    ["retrieve", {}, "build fails loader", null, null],
  ]);
}

// Long lives: mostly clean and exposed, then trouble.
const FINGERPRINTS = [undefined, undefined, "f1", "f2", "2", "10", "1", "", "constructor", "toString", "__proto__", "ΣΑΣ 🧪"];
for (let n = 0; n < 7 * scale; n++) {
  const ids = ["i1", "i2", "i3"];
  const held = ids.map((id) => instinct(id, chance(0.3) ? { scopeType: "user", ...(chance(0.7) ? { userId: pick([" u1 ", "u1", "u2", " "]) } : {}) } : {}));
  // What is materialized need not say what its row says, but there is a row.
  const steps: Step[] = held.flatMap((it): Step[] => [["create", it], ["materializeRaw", it, pick(PATHS)]]);
  const cleanliness = pick([1, 0.95, 0.8, 0.5]);
  const failure = pick(FINGERPRINTS);
  for (let i = 0; i < 45; i++) {
    const trouble = i > 18 && chance(0.4) ? 0.3 : cleanliness;
    const verdict = chance(trouble) ? "clean" : pick(["retry", "retry", "failure"]);
    const fingerprint = verdict === "clean" ? undefined : chance(0.6) ? failure : pick(FINGERPRINTS);
    steps.push(["record", {
      verdict, blocker: verdict !== "clean" && chance(0.15), reason: words(3),
      ...(fingerprint === undefined ? {} : { failureFingerprint: fingerprint }),
      ...(chance(0.6) ? { presentedInstinctIds: [pick([" i1 ", "i2", "i3"]), "i1"] } : {}),
      ...(chance(0.8) ? { identityKey: pick(["u1", " u1 ", "u2", "chat"]) } : {}),
    }, some(1 + int(3), () => int(4)), some(int(3), () => int(4))]);
    if (chance(0.15)) steps.push(["match", { taskDescription: pick([held[int(3)]!.triggerPattern, words(12), ""]), taskType: pick(TASKS), availableToolNames: some(int(4), () => pick(TOOLS)), ...(chance(0.5) ? { projectWorldFingerprint: pick(["", " ", "root work tower", "root work tower_defense", "root work tower assets extra", "root"]) } : {}), ...(chance(0.3) ? { maxMatches: pick([-1, 0, 1.9, 2, NaN]) } : {}), ...(chance(0.5) ? { userId: pick(["u1", " u1 ", "u2", " "]) } : {}) }]);
    if (chance(0.1)) steps.push(["recent", pick(["u1", " u1", "u2", "chat", " "]), { ...(chance(0.3) ? { states: [pick(["shadow", "active", "retired", "rejected"])] } : {}), ...(chance(0.3) ? { limit: pick([-1, 0, 2, 2.7]) } : {}) }]);
    if (chance(0.2)) steps.push(["tick", pick([1, 1000, DAY])]);
    if (chance(0.25)) {
      const it = held[int(3)]! as any;
      if (chance(0.4)) it.stats = { ...it.stats, timesApplied: it.stats.timesApplied + 1 };
      if (chance(0.2)) { it.scopeType = pick(["user", "project", "global"]); it.userId = pick(["u1", "u2"]); }
      steps.push(["materializeRaw", structuredClone(it), pick(PATHS)]);
    }
    if (chance(0.04)) steps.push(["sql", "UPDATE runtime_artifacts SET source_evidence_at_close = NULL WHERE state IN ('rejected', 'retired') RETURNING state"]);
  }
  steps.push(["sql", SELECT.artifacts]);
  await runCase(`life ${n}`, steps);
}

// Duplicates, ties, ages, owners and errors.
const GONE = "/other";
for (let n = 0; n < 10 * scale; n++) {
  const triggers = some(3, () => words());
  const actions = some(2, () => pick([...ACTIONS]));
  const steps: Step[] = [];
  for (let i = 0; i < 9; i++) {
    const trigger = pick(triggers);
    steps.push(["create", instinct(`i${i}`, {
      triggerPattern: chance(0.7) ? trigger : pick([trigger.toUpperCase(), ` ${trigger}`, `${trigger}.`]),
      action: chance(0.7) ? actions[0] : actions[1], confidence: pick([0.5, 0.5, 0.8, 0.95]),
      status: pick(["active", "active", "proposed", "permanent", "deprecated", "quarantined"]),
      ...(chance(0.3) ? { originBootCount: pick([0, 2, 3]) } : {}),
      ...(chance(0.4) ? { embedding: pick([[1, 0, 0], [1, 2, 1], [0, 0, 0], [1, 1], [0, -1, 0.5]]) } : {}),
    })]);
    for (const [path, type, user] of [pick([["/p", "project", null], ["/p", "user", "u1"], ["/p", "user", "u2"], ["*", "global", null], [GONE, "project", null]])]) steps.push(["scope", `i${i}`, path, type, user]);
  }
  for (let i = 0; i < 8; i++) {
    const query = pick([pick(triggers), `please look at ${pick(triggers)} again, thanks`, words(9), "", " "]);
    const scope = {
      projectPath: "/p", scopeFilter: pick(["all", "project-only", "project+universal"]), recencyBoost: pick([1, 1.2]), scopeBoost: pick([1, 1.1]),
      ...(chance(0.6) ? { maxAgeDays: pick([0, 5, 30, 90]) } : {}), ...(chance(0.6) ? { currentBootCount: pick([0, 3]) } : {}), ...(chance(0.7) ? { currentSessionId: pick(["s1", "s2", ""]) } : {}),
    };
    if (chance(0.5)) {
      steps.push(["retrieve", { semantic: chance(0.5), ...(chance(0.8) ? { scope } : {}) }, query, pick([null, 0, 1, 2, 30]), pick([null, "", "u1", "u2"])]);
    } else if (chance(0.5)) {
      steps.push([pick(["similar", "similarSemantic"]), query, {
        minSimilarity: pick([0, 0.4, 0.6, 0.85, 0.95, 1]), maxResults: pick([-2, 0, 2, 2.5, 50]), queryIsRequest: chance(0.5),
        ...(chance(0.7) ? { scope: { ...scope, ...(chance(0.5) ? { userId: pick(["u1", ""]) } : {}) } } : {}),
      }]);
    } else {
      steps.push(["forError", {
        ...(chance(0.8) ? { errorMessage: pick([pick(triggers), `'${pick(triggers)}'  "at" line`, words(9), "", "'\""]) } : {}),
        ...(chance(0.5) ? { errorCode: pick(["CS0246", "cs0246", "ΟΔΟΣ", ""]) } : {}), ...(chance(0.5) ? { toolName: pick(["file_read", "FILE_READ_ALL", ""]) } : {}),
        ...(chance(0.5) ? { filePath: pick(["a.CS", "noext", "dir.x/", "a.b.cs", ""]) } : {}),
        ...(chance(0.6) ? { context: pick([{}, { custom: null }, { custom: true }, { custom: [1, 2] }, { custom: { a: 1 } }, { custom: "" }, { custom: 1.50 }, { custom: "ΟΔΟΣ" }]) } : {}),
      }, { minConfidence: pick([0, 0.3, 0.45]), maxResults: pick([-1, 0, 3, 50]), ...(chance(0.4) ? { refuse: [pick(["contextual", "exact", "fuzzy", "error_code"])] } : {}), ...(chance(0.4) ? { userId: pick(["u1", ""]) } : {}), ...(chance(0.4) ? { statusFilter: pick([["permanent"], ["active", "quarantined"]]) } : {}) }]);
    }
    if (chance(0.3)) steps.push(["tick", pick([1, DAY, 40 * DAY])]);
  }
  steps.push(["sql", SELECT.instincts], ["sql", SELECT.scopes], ["sql", SELECT.log]);
  await runCase(`rules ${n}`, steps);
}

// Rules that say the same thing: one is merged into the other, unless the owner, the action or the
// storage is in the way.
for (let n = 0; n < 24 * scale; n++) {
  const trigger = pick(["compile fails in ΣΑΣ loader", "scene 🧪 reference lost", "build fails on the loader"]);
  const same = pick(["use the assembly definition file here", JSON.stringify({ description: "use the assembly definition" })]);
  const owner = pick([undefined, "u1"]);
  const steps: Step[] = [];
  for (let i = 0; i < 3 + int(4); i++) {
    const user = chance(0.85) ? owner : "u2";
    steps.push(["create", instinct(`d${i}`, {
      triggerPattern: pick([trigger, trigger, trigger.toUpperCase(), `${trigger}.`, `${trigger} again`]), action: pick([same, same, `${same}.`, "something else altogether"]),
      confidence: pick([0.5, 0.5, 0.8, 0.95]), status: pick(["active", "proposed", "permanent"]), createdAt: T0 - int(20) * DAY, contextConditions: [],
      ...(chance(0.3) ? { embedding: [1, 2, 1] } : {}),
    })], ["scope", `d${i}`, user ? "/p" : pick(["/p", "*"]), user ? "user" : "project", user ?? null]);
  }
  if (chance(0.25)) steps.push(["exec", "CREATE TRIGGER held BEFORE UPDATE ON instincts WHEN OLD.id = 'd1' BEGIN SELECT RAISE(ABORT, 'held'); END"]);
  const scope = { projectPath: "/p", scopeFilter: "all", recencyBoost: 1.2, scopeBoost: 1.1, ...(chance(0.7) ? { currentSessionId: "s1", currentBootCount: 4 } : {}), ...(chance(0.5) ? { maxAgeDays: 10 } : {}) };
  for (let i = 0; i < 2; i++) steps.push(pick([
    ["retrieve", { semantic: chance(0.5), scope }, trigger, null, "u1"],
    [pick(["similar", "similarSemantic"]), trigger, { minSimilarity: 0.4, maxResults: 20, scope: { ...scope, userId: "u1" } }],
  ] as Step[]));
  steps.push(["sql", SELECT.instincts], ["sql", "SELECT id, stats, source_trajectory_ids, tags FROM instincts ORDER BY rowid"], ["sql", SELECT.scopes], ["sql", SELECT.log]);
  await runCase(`duplicates ${n}`, steps);
}

// A row whose counts were never written.
await runCase("uncounted", [
  ["create", instinct("i1", { triggerPattern: "build fails loader", action: "say so", status: "active" })],
  ["sql", "UPDATE instincts SET stats = '{}' RETURNING id"],
  ["retrieve", {}, "build fails loader", null, null],
  ["sql", "UPDATE instincts SET stats = '{\"timesApplied\":null,\"successRate\":1}' RETURNING id"],
  ["retrieve", {}, "build fails loader", null, null],
  ["sql", "UPDATE instincts SET stats = '{\"timesApplied\":0}' RETURNING id"],
  ["retrieve", {}, "build fails loader", null, null],
]);

// Every name a plain object already answers to, as a blocker's fingerprint, three times.
for (const name of Object.getOwnPropertyNames(Object.prototype)) {
  const blocked = ["record", { verdict: "retry", blocker: false, reason: "r", failureFingerprint: name }, [0], [0]] as Step;
  await runCase(`fingerprint ${name}`, [
    ["create", instinct("i1")], ["materializeRaw", instinct("i1"), null], blocked, blocked, ["record", { verdict: "retry", blocker: true, reason: "r", failureFingerprint: name }, [0], [0]], ["sql", SELECT.artifacts],
  ]);
}

// Hooks that throw, a table that is gone, and a closed database.
const RULES = [{ instinctId: "i2", toolName: "file_read" }, { instinctId: "i2", toolName: "shell_exec" }, { instinctId: "gone", toolName: "x" }];
const ALL: Step[] = [
  ["logIntervention", "i1", "file_read", "warn", "applied", "u1"], ["forError", { errorMessage: "x" }, {}],
  ["similar", "x", {}], ["similarSemantic", "x", { scope: { projectPath: "/p", scopeFilter: "all", recencyBoost: 1, scopeBoost: 1, maxAgeDays: 1 } }],
  ["ledgerRecord", "web", "c", "m", { instinctIds: ["i1"], warnedRules: RULES }], ["ledgerResolve", "web", "c", "m"], ["ledgerPrune"], ["seed", { mcpInstalled: true }],
  ["materializeRaw", instinct("i1"), "/p"], ["match", { taskDescription: "x", taskType: "analysis", availableToolNames: [] }], ["record", { verdict: "clean", blocker: false, reason: "r" }, [0], []],
  ["replayInsights", { taskDescription: "x", userId: "u1" }], ["replayRun", { taskRunId: "r" }], ["retrieve", {}, "x", null, null], ["outcomeFailing", "i1", true],
  ["reactFailing", "none", "handleThumbsUp", { instinctIds: ["i1"], userId: "u1", source: "button", warnedRules: RULES }],
];
const TABLES = ["instincts", "instinct_scopes", "runtime_artifacts", "feedback", "response_attributions", "intervention_log", "trajectories", "instinct_lifecycle_log"];
for (const table of TABLES) {
  await runCase(`without ${table}`, [
    ["create", instinct("i1", { status: "active" })], ["create", instinct("i2", { status: "active" })],
    ["scope", "i1", "/p", "project", null], ["materializeRaw", instinct("i2"), "/p"],
    ["exec", "PRAGMA foreign_keys = OFF"], ["exec", `ALTER TABLE ${table} RENAME TO away`], ...ALL.filter(([op]) => table !== "runtime_artifacts" || op !== "record"),
  ]);
}
await runCase("closed", [["create", instinct("i1")], ["close"], ...ALL.filter(([op]) => op !== "record")]);
for (const which of ["onReaction", "onHumanSignal", "onWarningVerdict", "none"]) {
  for (const user of ["u1", "  ", undefined]) {
    const params = { instinctIds: ["i1", "i2", "i1", "gone", "i3"], source: "reaction", ...(user === undefined ? {} : { userId: user }), warnedRules: RULES };
    await runCase(`hooks ${which} ${user}`, [
      ...["i1", "i2", "i3"].map((id) => ["create", instinct(id)] as Step),
      ["reactFailing", which, "handleThumbsUp", params], ["reactFailing", which, "handleThumbsUp", params], ["reactFailing", which, "handleThumbsDown", params],
      ["outcomeFailing", "i1", true], ["outcomeFailing", "gone", true], ["sql", SELECT.feedback],
    ]);
  }
}
(globalThis as any).Date = Real;

// The archive: a full day, a hundred failures in one millisecond, days that fall out, cuts, no date.
const failed = (tool: string, at: number, over: Record<string, unknown> = {}) => ({ tool, chatId: "c", input: {}, content: "", at, ...over });
const ARCHIVES: Record<string, any[]> = {
  "a full day": [...some(502, (i) => failed(`t${i % 400}`, T0 + i)), failed("next day", T0 + DAY)],
  "one millisecond": some(103, (i) => failed("a/b.txt", T0, { content: `${i}` })),
  "old days": [-40, -20, -14, 0, -15, 0, -14, 1, 0].map((d, i) => failed(`t${i}`, T0 + d * DAY)),
  cuts: [3996, 3997, 3998, 3999, 4000].map((n) => failed("cut", T0 + n, { input: "a".repeat(n - 1) + "🧪b", content: "🧪".repeat(3) })),
  "no date": [failed("t", NaN), failed("t", 8.64e15), failed("t", -62198755200000), failed("t", -1000), failed("t", -499), failed("t", 8.64e15 + 1)],
};
for (const [name, failures] of Object.entries(ARCHIVES)) {
  out.case(`archive: ${name}`, "archive", [failures], () => {
    const root = mkdtempSync(join(tmpdir(), "sb-arch-"));
    const written = failures.map((f) => {
      try {
        return archiveToolFailure({ ...f, at: new Date(f.at) }, root)?.slice(root.length + 1) ?? null;
      } catch (error: any) {
        return error.message;
      }
    });
    const files = readdirSync(root).sort().flatMap((day) => readdirSync(join(root, day)).sort().map((file) => [`${day}/${file}`, readFileSync(join(root, day, file), "utf8")]));
    rmSync(root, { recursive: true, force: true });
    return [written, files];
  });
}

// ─── The queues, on real timers ──────────────────────────────────────────────

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

// Items: `ms` of work (null: never ends), what they queue when they run; then a shutdown.
const timed: Array<[string, unknown[]]> = [];
for (let n = 0; n < 25 * scale; n++) {
  const item = (depth: number): any => ({
    durable: chance(0.7), fallback: pick(["none", "ok", "throws"]), ms: pick([0, 0, 40, 40, 400, null]), fails: chance(0.2),
    ...(depth > 0 && chance(0.4) ? { then: some(1 + int(2), () => item(depth - 1)) } : {}),
  });
  timed.push([`timed queue ${n}`, [
    { maxQueueSize: pick([0, 2, 4, 100]), ...(chance(0.4) ? { maxDurableQueueSize: pick([1, 3]) } : {}) },
    some(1 + int(5), () => item(2)), pick([0, 20, 110]), { deadlineMs: pick([-5, 0, 150, 150, 220]), ...(chance(0.4) ? { maxItems: pick([-1, 0, 1, 2]) } : {}) }, chance(0.3),
  ]]);
}
timed.push(["timed queue again and again", [{}, [{ durable: true, fallback: "none", ms: 0, fails: false, again: true }], 0, { deadlineMs: 3000 }, false]]);
timed.push(["timed queue again within budget", [{}, [{ durable: true, fallback: "ok", ms: 0, fails: false, again: true }], 20, { deadlineMs: 3000, maxItems: 7 }, true]]);
for (const deadlineMs of [Infinity, NaN]) {
  timed.push([`timed queue until ${deadlineMs}`, [{}, [{ durable: true, fallback: "ok", ms: 40, fails: false }, { durable: true, fallback: "ok", ms: 0, fails: false }], 0, { deadlineMs }, false]]);
}
const queues = await Promise.all(timed.map(async ([, [options, items, before, shutdown, twice]]: any) => {
  const seen: unknown[] = [];
  const queue = new LearningQueue(options);
  let at = 0;
  const add = (item: any): void => {
    const i = at++;
    if (at > 600) return;
    const taken = queue.enqueue(async () => {
      seen.push(["start", i]);
      if (item.ms === null) await new Promise(() => {});
      if (item.ms > 0) await sleep(item.ms);
      for (const child of item.then ?? []) add(child);
      if (item.again) add(item);
      seen.push(["end", i]);
      if (item.fails) throw new Error(`work ${i} failed`);
    }, {
      durable: item.durable, label: `w${i}`,
      ...(item.fallback === "none" ? {} : { onAbandoned: () => { seen.push(["abandoned", i]); if (item.fallback === "throws") throw new Error("no"); } }),
    });
    seen.push(["enqueued", i, taken]);
  };
  items.forEach(add);
  if (before > 0) await sleep(before);
  seen.push(["stats", queue.stats()]);
  const reports = twice ? await Promise.all([queue.shutdown(shutdown), queue.shutdown(shutdown)]) : [await queue.shutdown(shutdown)];
  seen.push(["reports", reports, queue.stats()]);
  add({ durable: true, fallback: "ok", ms: 0 });
  add({ durable: false, fallback: "ok", ms: 0 });
  await sleep(500);
  seen.push(["stats", queue.stats(), await queue.shutdown()]);
  return plain(seen);
}));
timed.forEach(([name, input], i) => out.case(name, "timedQueue", input, () => queues[i]));

// Each step: wait, then act. The provider answers after `ms`.
const EMBED: Array<[string, unknown[]]> = [
  ["windows", [[["add", "a"], ["wait", 300], ["add", "b"], ["wait", 400], ["add", "c"], ["wait", 600]], [{ ms: 0 }, { ms: 0 }]]],
  ["a slow provider", [[["add", "a"], ["wait", 600], ["add", "b"], ["wait", 700], ["wait", 700]], [{ ms: 1000 }, { ms: 0 }]]],
  ["flush ahead of the timer", [[["add", "a"], ["flush"], ["add", "b"], ["wait", 700]], [{ ms: 0 }, { ms: 0 }]]],
  ["shutdown", [[["add", "a"], ["wait", 100], ["shutdown"], ["add", "b"], ["flush"], ["wait", 700]], []]],
  ["shutdown in flight", [[["add", "a"], ["wait", 600], ["add", "b"], ["shutdown"], ["wait", 700]], [{ ms: 300 }]]],
  ["a failure", [[["add", "a"], ["wait", 600], ["add", "b"], ["wait", 600]], [{ ms: 0, fails: true }, { ms: 0 }]]],
  ["short and empty answers", [[["add", "a"], ["add", "b"], ["add", "c"], ["wait", 600]], [{ ms: 0, vectors: [[1, 2], []] }]]],
  ["the same id twice, and one unknown", [[["add", "a"], ["add", "zz"], ["add", "a"], ["wait", 600]], [{ ms: 0 }]]],
  ["more than it holds", [[["fill", 1003], ["wait", 700]], [{ ms: 0 }]]],
  ["a closed store", [[["add", "a"], ["close"], ["wait", 600], ["add", "b"], ["wait", 600]], [{ ms: 0 }, { ms: 0 }]]],
];
const embeds = await Promise.all(EMBED.map(async ([, [steps, answers]]: any) => {
  const root = mkdtempSync(join(tmpdir(), "sb-lrn2-"));
  const storage = new LearningStorage(join(root, "learning.db"));
  storage.initialize();
  pinClock();
  for (const id of ["a", "b", "c"]) storage.createInstinct(instinct(id, { embedding: undefined }) as any);
  (globalThis as any).Date = Real;
  const seen: unknown[] = [];
  const left = [...answers];
  const provider = {
    embed: async (texts: string[]) => {
      const answer = left.shift();
      seen.push(["embed", texts.length, texts[0], texts.at(-1)]);
      if (answer.ms > 0) await sleep(answer.ms);
      if (answer.fails) throw new Error("provider down");
      return { embeddings: answer.vectors ?? texts.map((_, i) => [i, texts.length]) };
    },
  };
  const queue = new EmbeddingQueue(provider as any, storage);
  let open = true;
  for (const [op, arg] of steps) {
    if (op === "add") queue.enqueue(arg, `text ${arg}`);
    if (op === "fill") for (let i = 0; i < arg; i++) queue.enqueue(`n${i}`, `text ${i}`);
    if (op === "wait") await sleep(arg);
    if (op === "flush") await queue.flush();
    if (op === "shutdown") queue.shutdown();
    if (op === "close") { storage.close(); open = false; }
    seen.push([op, open ? ["a", "b", "c"].map((id) => storage.getInstinct(id)?.embedding ?? null) : null]);
  }
  storage.close();
  rmSync(root, { recursive: true, force: true });
  return plain(seen);
}));
EMBED.forEach(([name, input], i) => out.case(`embedding queue: ${name}`, "embeddingQueue", input, () => embeds[i]));

out.write();
