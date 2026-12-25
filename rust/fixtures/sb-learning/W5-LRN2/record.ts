// Records what the scoring, intervention, matching, feedback, queue, seed, artifact and
// retriever modules do, for `crates/sb-learning/tests/lrn2_replay.rs`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN2/record.ts \
//        rust/fixtures/sb-learning/W5-LRN2/scenarios.json
//
// A case is a list of calls on one fresh database. Ids that are drawn at random are renamed by
// the order in which they are first seen, on both sides. With SB_SEED set, other inputs are
// drawn (the held-out run).
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { archiveToolFailure } from "../../../../src/agents/tool-failure-archive.js";
import { InstinctRetriever } from "../../../../src/agents/instinct-retriever.js";
import { clampMemoryEntry, selectSkillKnowledge } from "../../../../src/agents/skill-knowledge-selection.js";
import { TrajectoryReplayRetriever } from "../../../../src/agents/trajectory-replay-retriever.js";
import { CorrectionDetector } from "../../../../src/learning/feedback/correction-detector.js";
import { FeedbackHandler } from "../../../../src/learning/feedback/feedback-handler.js";
import { capLearnedText } from "../../../../src/learning/feedback/learned-text.js";
import * as attribution from "../../../../src/learning/feedback/response-attribution.js";
import { TeachingParser } from "../../../../src/learning/feedback/teaching-parser.js";
import { authorizedTeachingScope, mayTeachForEveryone } from "../../../../src/learning/feedback/teaching-scope.js";
import { foldTurkishLetters } from "../../../../src/learning/feedback/turkish-letters.js";
import { InterventionEngine } from "../../../../src/learning/intervention/intervention-engine.js";
import * as tiers from "../../../../src/learning/intervention/intervention-types.js";
import * as matching from "../../../../src/learning/matching/pattern-matcher.js";
import { LearningQueue } from "../../../../src/learning/pipeline/learning-queue.js";
import { RuntimeArtifactManager } from "../../../../src/learning/runtime-artifact-manager.js";
import { ConfidenceScorer, getVerdictScore } from "../../../../src/learning/scoring/confidence-scorer.js";
import { seedAllFrameworkConventions } from "../../../../src/learning/seeds/framework-seeds.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { encode, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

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

const next = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

const out = recorder("sb-learning/W5-LRN2");
createLogger("error", join(tmpdir(), "record.log"));

const plain = (value: unknown): unknown =>
  value === undefined ? null : (JSON.parse(JSON.stringify(value)) as unknown);

/** Renames drawn ids by first sight, in the whole of a case's results. */
function renamed(results: unknown[]): unknown[] {
  const seen = new Map<string, string>();
  const text = JSON.stringify(results).replace(
    /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|(?<![0-9a-f.])(?=\d*[a-f])[0-9a-f]{16,}|(?<=_\d{13}_)[0-9a-f]{8}/g,
    (id) => seen.get(id) ?? (seen.set(id, `#${seen.size}`), `#${seen.size - 1}`),
  );
  return JSON.parse(text) as unknown[];
}

// ─── Inputs ──────────────────────────────────────────────────────────────────

const WORDS = [
  "compile", "error", "CS0246", "namespace", "missing", "Unity", "İstanbul", "straße", "😀", "öğren", "bunu",
  "her zaman", "use", "don't", "never", "wrong", "hayır", "yanlış", "for everyone", "globally", "file_read",
  "async", "test", "a.b", "(x)", "\n", "  ", "_", "'", '"', "Component", "module", "ECS", "remember", "that",
  "herkes için", "no,", "actually", "instead", "I meant", "teach:", "Kelvin K", "ǅ",
];
const words = (n = 4): string => some(1 + int(n), () => pick(WORDS)).join(chance(0.9) ? " " : "");
const long = (): string => (chance(0.15) ? words(3).repeat(40) + "😀".repeat(int(200)) : words(8));
const TYPES = ["error_fix", "tool_usage", "correction", "verification", "optimization", "user_teaching", "error_pattern"];
const STATUSES = ["proposed", "active", "deprecated", "evolved", "permanent", "quarantined"];
const TRUST = ["new", "suggest_only", "warn_enabled", "auto_enabled", "odd", undefined];
const TOOLS = ["file_read", "file_write", "shell_exec", "vault_search"];

function instinct(id: string, over: Record<string, unknown> = {}) {
  const action = chance(0.3)
    ? JSON.stringify({ tool: pick(TOOLS), description: words(), solution: words(), steps: [words()] })
    : words(6);
  return {
    id,
    name: words(),
    type: pick(TYPES),
    status: pick(["proposed", "active", "active", "permanent", "deprecated"]),
    confidence: pick([0, 0.1, 0.35, 0.5, 0.6, 0.75, 0.81, 0.95, 1]),
    triggerPattern: words(5),
    action,
    contextConditions: chance(0.4)
      ? [{ id: "c1", type: pick(["tool_name", "error_code", "file_type"]), value: pick([...TOOLS, "CS0246", ".cs"]), match: pick(["include", "exclude"]) }]
      : [],
    stats: { timesSuggested: int(9), timesApplied: int(9), timesFailed: int(4), successRate: pick([0, 0.25, 0.5, 1]), averageExecutionMs: pick([0, 12.5]) },
    createdAt: T0 - int(1_000_000_000),
    updatedAt: T0 - int(100_000),
    sourceTrajectoryIds: chance(0.5) ? ["t1", "t2"] : [],
    tags: chance(0.5) ? [pick(TOOLS), words(1)] : [],
    ...(chance(0.3) ? { trustLevel: pick(TRUST.filter(Boolean)) } : {}),
    ...(chance(0.2) ? { userId: pick(["u1", "u2"]) } : {}),
    ...(chance(0.2) ? { scopeType: pick(["user", "global", "project"]) } : {}),
    ...(chance(0.3) ? { bayesianAlpha: 1 + int(9), bayesianBeta: 1 + int(9) } : {}),
    ...over,
  };
}

// ─── One call each ───────────────────────────────────────────────────────────

const scorer = new ConfidenceScorer({ confidenceWeights: [1, 2, 3, 4, 5] });
for (let i = 0; i < 60; i++) {
  const it = instinct(`instinct_${i}`);
  const success = chance(0.5);
  const score = pick([undefined, 0, 0.2, 0.6, 1]);
  out.case(`update ${i}`, "updateConfidence", [it, success, score], () => plain(scorer.updateConfidence(it as any, success, score)));
  const delta = { alphaDelta: pick([0, 0.5, 2]), betaDelta: pick([0, 1, 3]) };
  out.case(`evidence ${i}`, "applyEvidence", [it, delta], () => plain(scorer.applyEvidence(it as any, delta)));
}
for (let i = 0; i < 30; i++) {
  const args: [number, number] = [pick([-1, 0, 1, 2.5, 7, 100, int(40)]), pick([0, 0.3, 0.6, 1])];
  out.case(`clean ${i}`, "cleanRuns", args, () => scorer.confidenceAfterCleanRuns(...args));
}
for (const success of [true, false]) {
  for (const retry of [undefined, 0, 1, 2, 5]) {
    out.case(`verdict ${success} ${retry}`, "verdict", [success, retry], () => plain(getVerdictScore({ success, ...(retry === undefined ? {} : { retryCount: retry }) })));
  }
}
const advance = new InterventionEngine(undefined as any);
for (let i = 0; i < 80; i++) {
  const args: any = [pick(TRUST.filter(Boolean)), { approvals: int(14), rejections: int(3), signal: pick(["approval", "rejection"]) }];
  out.case(`trust ${i}`, "advanceTrust", args, () => advance.advanceTrust(args[0], args[1]));
}
const TIERS = ["passive", "suggest", "warn", "auto"];
const ACTIONS = ["none", "log", "suggest", "warn", "auto_apply"];
for (const c of [-1, 0, 0.1, 0.3, 0.49999, 0.5, 0.7, 0.75, 0.8, 0.9, 0.95, 1, 2]) {
  out.case(`tier of ${c}`, "tierOf", [c], () => tiers.getInterventionTier(c));
}
for (const a of TIERS) {
  out.case(`action of ${a}`, "actionOf", [a], () => tiers.actionFromTier(a as any));
  for (const b of TIERS) out.case(`cap ${a} ${b}`, "cap", [a, b], () => tiers.capTier(a as any, b as any));
  for (const s of [...STATUSES, "odd"]) {
    out.case(`lifecycle ${a} ${s}`, "lifecycle", [a, s], () => [tiers.maxTierForLifecycle(s as any), tiers.isTierValidForLifecycle(a as any, s as any)]);
  }
  for (const t of TRUST.filter(Boolean)) {
    out.case(`trusted ${a} ${t}`, "trustTier", [a, t], () => [tiers.maxTierForTrust(t as any), tiers.isTrustLevelValidForLifecycle(a as any, t as any)]);
  }
}
for (let i = 0; i < 20; i++) {
  const actions = some(int(4), () => pick(ACTIONS));
  out.case(`highest ${i}`, "highest", [actions], () => tiers.highestPriorityAction(actions.map((action) => ({ action })) as any));
}

const near = (s: string): string => (chance(0.5) ? s.slice(int(3)) + (chance(0.5) ? words(1) : "") : long());
for (let i = 0; i < 150; i++) {
  const a = chance(0.05) ? "" : chance(0.1) ? words(3).repeat(60) : long();
  const b = near(a);
  const max = pick([0, 1, 3, 10, 600, undefined]);
  const min = pick([undefined, 0, 0.3, 0.5, 0.7, 0.9, 1]);
  out.case(`levenshtein ${i}`, "levenshtein", [a, b, max ?? null], () => matching.boundedLevenshtein(a, b, max));
  out.case(`string similarity ${i}`, "stringSimilarity", [a, b, min ?? null], () => (matching as any).stringSimilarity(a, b, min));
  out.case(`combined ${i}`, "combinedSimilarity", [a, b, min ?? null], () => (matching as any).combinedSimilarity(a, b, min));
}

for (let i = 0; i < 200; i++) {
  const text = chance(0.03) ? "" : pick(["", "no ", "No, ", "hayır ", "öğren: ", "remember that ", "bunu öğren ", "that's wrong, ", "teach: ", "always ", "her zaman ", "  "]) + long() + pick(["", "", " for everyone", " herkes için", " globally", "?", "."]);
  out.case(`turkish ${i}`, "turkish", [text], () => foldTurkishLetters(text));
  out.case(`correction ${i}`, "isCorrection", [text], () => CorrectionDetector.isCorrection(text));
  out.case(`teaching ${i}`, "teaching", [text], () => [TeachingParser.isTeachingIntent(text), plain(TeachingParser.parse(text))]);
}
for (let i = 0; i < 40; i++) {
  const text = words(5) + "😀".repeat(int(8));
  const max = pick([0, 1, 5, 9, 10, 40, undefined]);
  out.case(`cap learned ${i}`, "capLearned", [text, max ?? null], () => capLearnedText(text, max));
  out.case(`clamp memory ${i}`, "clampMemory", [text, max ?? null], () => clampMemoryEntry(text, max));
}
for (let i = 0; i < 40; i++) {
  const turns = some(int(5), () => ({
    role: pick(["assistant", "user", "system"]),
    content: pick([long(), "", [{ type: "text", text: words() }, { type: "tool_use" }, { type: "text", text: words() }], [], null, 3, [{ type: "text" }]]),
  }));
  out.case(`last text ${i}`, "lastAgentText", [turns], () => CorrectionDetector.lastAgentText(turns) ?? null);
}
for (const requested of [undefined, "user", "global", "project", "session"]) {
  for (const may of [true, false]) {
    out.case(`scope ${requested} ${may}`, "teachingScope", [requested ?? null, may], () => {
      let asked = 0;
      const scope = authorizedTeachingScope(requested as any, () => (asked++, may));
      return [scope, asked];
    });
  }
}
for (const user of [undefined, "", "u1"]) out.case(`everyone ${user}`, "teachEveryone", [user ?? null], () => mayTeachForEveryone(user));
for (let i = 0; i < 30; i++) {
  const params = {
    instinctIds: some(int(4), () => pick(["a", "b", "c", "a"])),
    warnings: some(int(6), () => ({ instinctId: pick(["a", "b", "c", "d", "e"]), toolName: pick(TOOLS), name: long(), seed: chance(0.3) })),
    ...(chance(0.5) ? { runId: "r1" } : {}),
    ...(chance(0.5) ? { requesterUserId: "u1" } : {}),
  };
  const text = chance(0.2) ? "" : words() + pick(["", "\n", "  ", "\n\n"]);
  out.case(`run response ${i}`, "runResponse", [params, text], () => {
    const response = attribution.buildRunResponse(params);
    return plain([response, attribution.appendWarningFooter(text, response.footer)]);
  });
}
for (let i = 0; i < 30; i++) {
  const prompt = words(10);
  const skills = some(int(6), (n) => ({
    manifest: {
      name: pick(["ecs", "Unity", "test", "", "a.b", "async", `s${n}`]),
      version: "1.0.0",
      description: "d",
      ...(chance(0.2) ? { inject: pick(["always", "on-demand"]) } : {}),
      ...(chance(0.5) ? { triggers: some(int(3), () => pick(["compile", "(x)", "İstanbul", "", "error", "the"])) } : {}),
    },
    status: pick(["active", "active", "disabled", "error"]),
    ...(chance(0.85) ? { body: pick(["", long()]) } : {}),
  }));
  out.case(`skills ${i}`, "skills", [skills, prompt], () => {
    const found = selectSkillKnowledge(skills as any, prompt);
    return plain([found.included.map((s) => s.manifest.name), found.withheld]);
  });
}

// ─── Calls on one database ───────────────────────────────────────────────────

type Step = [string, ...any[]];

async function runCase(name: string, steps: Step[]): Promise<void> {
  now = T0;
  const root = mkdtempSync(join(tmpdir(), "sb-lrn2-"));
  process.env.STRADA_HOME = join(root, "home");
  const storage = new LearningStorage(join(root, "learning.db"));
  storage.initialize();
  const events: unknown[] = [];
  const bus = { emit: (event: string, payload: unknown) => void events.push([event, plain(payload)]) };
  const calls: unknown[] = [];
  const embedder = {
    embed: async (text: string) => {
      calls.push(["embed", text]);
      let x = 0;
      for (let i = 0; i < text.length; i++) x = (x + text.charCodeAt(i)) % 97;
      if (x % 11 === 0) throw new Error("embedder down");
      return { vector: [1, x % 5, x % 3], dimensions: 3 };
    },
  };
  const matcher = new matching.PatternMatcher(storage, { eventBus: bus as any });
  const semantic = new matching.PatternMatcher(storage, { embedder, eventBus: bus as any });
  const engine = new InterventionEngine(storage);
  const feedback = new FeedbackHandler(storage, {
    onReaction: (it, positive) => void calls.push(["onReaction", it.id, positive]),
    onHumanSignal: (id, user, positive, context) => void calls.push(["onHumanSignal", id, user, positive, plain(context)]),
    onWarningVerdict: (rule, user, accepted, context) => void calls.push(["onWarningVerdict", plain(rule), user, accepted, plain(context)]),
  });
  let clock = 0;
  const ledger = new attribution.ResponseAttributionLedger(storage, () => now + clock);
  const manager = new RuntimeArtifactManager(storage);
  const trajectories = new TrajectoryReplayRetriever(storage, 20);
  const retriever = new InstinctRetriever(semantic, {
    storage,
    onOutcome: (id, success) => void calls.push(["onOutcome", id, success]),
    scopeContext: { projectPath: "/p", scopeFilter: "all" as any, recencyBoost: 1.2, scopeBoost: 1.5, currentSessionId: "now", maxAgeDays: 5 },
  });
  const stored = () => storage.getInstincts({});
  const artifactIds = (): string[] =>
    (storage.getDatabase()!.prepare("SELECT id FROM runtime_artifacts ORDER BY rowid").all() as Array<{ id: string }>).map((r) => r.id);
  const found = (matches: any[]) => matches.map((m) => [m.instinct?.id ?? m.pattern?.id ?? null, m.type, m.confidence, m.relevance, m.matchReason ?? null]);
  const results: unknown[] = [];
  for (const [op, ...args] of steps) {
    calls.length = 0;
    events.length = 0;
    let result: any;
    try {
      let value: unknown;
      switch (op) {
        case "tick":
          now += args[0];
          break;
        case "create":
          storage.createInstinct(args[0]);
          break;
        case "scope":
          storage.addInstinctScopeV2(args[0], args[1], args[2], args[3] ?? undefined);
          break;
        case "trajectory":
          storage.createTrajectory(args[0]);
          storage.flush();
          break;
        case "sql":
          value = storage.getDatabase()!.prepare(args[0]).all();
          break;
        case "evaluate":
          value = engine.evaluate(args[0], {}, stored());
          break;
        case "logIntervention":
          await engine.logIntervention(args[0], args[1], args[2], args[3], args[4] ?? undefined);
          break;
        case "forError":
          value = found(matcher.findInstinctsForError(args[0], { ...args[1] }));
          break;
        case "similar":
          value = found(await matcher.findSimilarInstincts(args[0], { ...args[1] }));
          break;
        case "similarSemantic":
          value = found(await semantic.findSimilarInstincts(args[0], { ...args[1] }));
          break;
        case "thumbsUp":
          feedback.handleThumbsUp({ ...args[0] });
          break;
        case "thumbsDown":
          feedback.handleThumbsDown({ ...args[0] });
          break;
        case "teach":
          feedback.handleTeaching({ ...args[0] });
          break;
        case "correct":
          feedback.handleCorrection({ ...args[0] });
          break;
        case "ledgerRecord":
          ledger.record(args[0], args[1], args[2], args[3]);
          break;
        case "ledgerResolve":
          value = ledger.resolve(args[0], args[1], args[2] ?? undefined);
          break;
        case "ledgerPrune":
          clock += args[0];
          value = ledger.prune();
          break;
        case "seed":
          await seedAllFrameworkConventions(storage, args[0] ?? undefined);
          break;
        case "materialize": {
          const it = stored().find((i) => i.id === args[0]);
          const made = manager.materializeShadowArtifact(it!, args[1] ?? undefined);
          value = { artifact: made.artifact, proposalCreated: made.proposalCreated, created: made.created };
          break;
        }
        case "match":
          value = manager.matchForTask({ ...args[0] });
          break;
        case "record": {
          const ids = artifactIds();
          const of = (picks: number[]) => picks.map((p) => ids[p % Math.max(1, ids.length)] ?? "none");
          value = manager.recordEvaluation({ ...args[0], artifactIds: of(args[1]), exposedArtifactIds: of(args[2]) });
          break;
        }
        case "recent":
          value = manager.getRecentArtifactsForIdentity(args[0], { ...args[1] });
          break;
        case "replayInsights":
          value = trajectories.getInsightsForTask({ ...args[0] });
          break;
        case "replayRun":
          value = trajectories.getReplayContextForTaskRun({ ...args[0] });
          break;
        case "insights":
          value = await retriever.getInsightsForTask(args[0], args[1] ?? undefined, args[2] ?? undefined);
          break;
        case "matched":
          value = (await retriever.getMatchedInstincts(args[0], args[1] ?? undefined, args[2] ?? undefined)).map((i) => i.id);
          break;
        case "outcome":
          retriever.recordOutcome(args[0], args[1]);
          break;
        default:
          throw new Error(`no step ${op}`);
      }
      result = { ok: plain(value) };
    } catch (error: any) {
      result = { err: { name: String(error.name), message: String(error.message).replaceAll(root, "$T") } };
    }
    if (calls.length > 0) result.calls = [...calls];
    if (events.length > 0) result.events = [...events];
    results.push(result);
  }
  storage.close();
  rmSync(root, { recursive: true, force: true });
  out.case(name, "steps", [steps], () => encode(renamed(results)));
}

const IDS = ["i1", "i2", "i3", "i4", "i5", "i6"];
const SELECT = {
  interventions: "SELECT instinct_id, tool_name, tier, action_taken, user_id, created_at, length(id) AS id_length FROM intervention_log ORDER BY rowid",
  feedback: "SELECT * FROM feedback ORDER BY rowid",
  instincts: "SELECT id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, trust_level, seed, created_at, updated_at, cross_session_hit_count FROM instincts ORDER BY rowid",
  artifacts: "SELECT * FROM runtime_artifacts ORDER BY rowid",
  attributions: "SELECT * FROM response_attributions ORDER BY rowid",
  scopes: "SELECT * FROM instinct_scopes ORDER BY rowid",
};

const some_instincts = (): Step[] => IDS.map((id) => ["create", instinct(id)] as Step);

for (let n = 0; n < 12; n++) {
  const steps = some_instincts();
  for (let i = 0; i < 6; i++) {
    steps.push(["evaluate", pick(TOOLS)]);
    steps.push(["logIntervention", pick(IDS), pick(TOOLS), pick(TIERS), pick(["applied", "overridden"]), pick([null, "u1"])]);
  }
  steps.push(["sql", SELECT.interventions]);
  await runCase(`intervention ${n}`, steps);
}

for (let n = 0; n < 25; n++) {
  const steps = some_instincts();
  const triggers = steps.map((s) => s[1].triggerPattern as string);
  const query = (): string => (chance(0.3) ? pick(triggers) : chance(0.6) ? near(pick(triggers)) : long());
  for (let i = 0; i < 5; i++) {
    const input: Record<string, unknown> = { errorMessage: query() };
    if (chance(0.5)) input.errorCode = pick(["CS0246", "CS0103", ""]);
    if (chance(0.3)) input.toolName = pick(TOOLS);
    if (chance(0.3)) input.filePath = pick(["a.cs", "b.ts"]);
    const options: Record<string, unknown> = {};
    if (chance(0.4)) options.minConfidence = pick([0, 0.3, 0.8]);
    if (chance(0.4)) options.maxResults = pick([0, 1, 3]);
    if (chance(0.3)) options.statusFilter = pick([["active"], ["proposed", "active"], []]);
    if (chance(0.3)) options.userId = pick(["u1", "u2"]);
    steps.push(["forError", input, options]);
    const similar: Record<string, unknown> = {};
    if (chance(0.6)) similar.minSimilarity = pick([0, 0.3, 0.5, 0.9]);
    if (chance(0.3)) similar.maxResults = pick([1, 2, 10]);
    if (chance(0.2)) similar.typeFilter = pick(TYPES);
    if (chance(0.3)) similar.queryIsRequest = true;
    if (chance(0.3)) {
      similar.scope = { projectPath: "/p", scopeFilter: pick(["all", "project-only", "project+universal"]), recencyBoost: 1.2, scopeBoost: 1.5, ...(chance(0.5) ? { userId: "u1", maxAgeDays: 5, currentSessionId: "s9", currentBootCount: 3 } : {}) };
    }
    steps.push([pick(["similar", "similarSemantic"]), query(), similar]);
  }
  steps.push(["sql", SELECT.instincts]);
  await runCase(`matching ${n}`, steps);
}

for (let n = 0; n < 15; n++) {
  const steps = some_instincts();
  const rules = () => some(int(3), () => ({ instinctId: pick([...IDS, "gone"]), toolName: pick(TOOLS) }));
  for (let i = 0; i < 14; i++) {
    const reaction: Record<string, unknown> = { instinctIds: some(int(3), () => pick([...IDS, "gone"])), source: pick(["reaction", "button", "natural_language"]) };
    if (chance(0.6)) reaction.userId = pick(["u1", "u2", ""]);
    if (chance(0.3)) reaction.runId = "r1";
    if (chance(0.3)) reaction.requesterUserId = "u1";
    if (chance(0.5)) reaction.warnedRules = rules();
    const who = chance(0.5) ? { userId: "u1" } : {};
    const step = pick<Step>([
      ["thumbsUp", reaction],
      ["thumbsDown", reaction],
      ["teach", { content: long(), scopeType: pick(["user", "global", "project"]), ...who }],
      ["correct", { original: words(), corrected: words(), source: "file_heuristic", ...who, ...(chance(0.5) ? { instinctIds: ["i1"] } : {}) }],
      ["ledgerRecord", pick(["web", "cli"]), pick(["c1", "c2"]), pick(["m1", "m2", "m3"]), { instinctIds: some(int(3), () => pick(IDS)), warnedRules: rules(), ...(chance(0.5) ? { runId: "r1" } : {}), ...(chance(0.5) ? { requesterUserId: "u1" } : {}) }],
      ["ledgerResolve", pick(["web", "cli"]), pick(["c1", "c2"]), pick([null, "m1", "m2", "zz"])],
      ["ledgerPrune", pick([0, 1000, 8 * 86_400_000])],
      ["tick", pick([1, 1000, 86_400_000])],
    ]);
    steps.push(step);
  }
  steps.push(["sql", SELECT.feedback], ["sql", SELECT.attributions]);
  await runCase(`feedback ${n}`, steps);
}

for (const [n, deps] of [null, {}, { coreInstalled: true }, { modulesInstalled: true }, { mcpInstalled: true }, { coreInstalled: true, modulesInstalled: true, mcpInstalled: true }].entries()) {
  await runCase(`seeds ${n}`, [
    ["seed", deps],
    ["sql", SELECT.instincts],
    ["sql", SELECT.scopes],
    ["tick", 1000],
    ["sql", "UPDATE instincts SET action = 'old', updated_at = 1 WHERE seed = 1 RETURNING id"],
    ["seed", deps],
    ["sql", SELECT.instincts],
  ]);
}

for (let n = 0; n < 20; n++) {
  const steps: Step[] = IDS.map((id) => ["create", instinct(id, { status: pick(["active", "permanent", "proposed"]) })] as Step);
  const triggers = steps.map((s) => s[1].triggerPattern as string);
  const TASKS = ["analysis", "code-generation", "refactoring", "simple-question", "planning"];
  for (let i = 0; i < 16; i++) {
    const step = pick<Step>([
      ["materialize", pick(IDS), pick([null, "/p", "/q"])],
      ["materialize", pick(IDS), pick([null, "/p"])],
      ["match", { taskDescription: chance(0.7) ? pick(triggers) : long(), taskType: pick(TASKS), availableToolNames: some(int(4), () => pick(TOOLS)), ...(chance(0.3) ? { maxMatches: pick([0, 1, 2]) } : {}), ...(chance(0.3) ? { userId: pick(["u1", "u2"]) } : {}), ...(chance(0.2) ? { projectWorldFingerprint: "root=/p" } : {}) }],
      ["record", { verdict: pick(["clean", "retry", "failure"]), blocker: chance(0.2), reason: long(), ...(chance(0.5) ? { identityKey: pick(["k1", " k2 ", ""]) } : {}), ...(chance(0.4) ? { failureFingerprint: pick(["f1", "__proto__", "", words()]) } : {}), ...(chance(0.3) ? { presentedInstinctIds: ["i1", " i2 "] } : {}) }, some(int(4), () => int(6)), some(int(3), () => int(6))],
      ["recent", pick(["k1", "k2", " k1 ", ""]), { ...(chance(0.3) ? { states: ["shadow", "active"] } : {}), ...(chance(0.3) ? { limit: pick([0, 1, 5]) } : {}) }],
      ["tick", pick([1, 1000, 86_400_000])],
    ]);
    steps.push(step);
  }
  steps.push(["sql", SELECT.artifacts]);
  await runCase(`artifacts ${n}`, steps);
}

for (let n = 0; n < 15; n++) {
  const steps = some_instincts();
  const triggers = steps.map((s) => s[1].triggerPattern as string);
  const tasks: string[] = [];
  for (const id of IDS) {
    if (chance(0.8)) steps.push(["scope", id, pick(["/p", "/p", "/q", "*"]), pick(["project", "project", "global", "user"]), pick([null, "u1"])]);
  }
  for (let i = 0; i < 6; i++) {
    const task = chance(0.5) && tasks.length ? near(pick(tasks)) : long();
    tasks.push(task);
    steps.push(["trajectory", {
      id: `t${i}`, sessionId: "s1", taskDescription: task, taskRunId: `run${i % 4}`, chatId: pick(["c1", "c2"]),
      ...(chance(0.7) ? { userId: "u1" } : {}), ...(chance(0.2) ? { projectId: "p1" } : {}),
      steps: [],
      outcome: {
        success: chance(0.6), totalSteps: int(5), hadErrors: chance(0.3), errorCount: int(2), durationMs: 10, completionRate: pick([0, 0.5, 1]),
        ...(chance(0.7) ? { replayContext: { ...(chance(0.5) ? { projectWorldFingerprint: pick(["root=/p", "other"]) } : {}), ...(chance(0.5) ? { verifierSummary: long() } : {}), ...(chance(0.5) ? { learnedInsights: some(int(5), () => long()) } : {}), ...(chance(0.5) ? { recoverySummary: long() } : {}), ...(chance(0.3) ? { branchSummary: long() } : {}), ...(chance(0.3) ? { phaseSignals: [] } : {}) } } : {}),
      },
      appliedInstinctIds: [], createdAt: T0 - int(100_000), processed: false,
    }]);
  }
  for (let i = 0; i < 6; i++) {
    steps.push(["replayInsights", { taskDescription: chance(0.7) ? pick(tasks) : long(), ...(chance(0.4) ? { projectWorldFingerprint: "root=/p" } : {}), ...(chance(0.3) ? { maxInsights: pick([0, 1, 5]) } : {}), ...(chance(0.7) ? { userId: "u1" } : {}), ...(chance(0.3) ? { projectId: "p1" } : {}) }]);
    steps.push(["replayRun", { taskRunId: pick(["run0", "run1", " run2 ", "", "none"]), ...(chance(0.5) ? { chatId: pick(["c1", " ", "c2"]) } : {}) }]);
    const query = chance(0.3) ? pick(triggers) : chance(0.6) ? near(pick(triggers)) : long();
    steps.push([pick(["insights", "matched"]), query, pick([null, 1, 3]), pick([null, "u1"])]);
    steps.push(["outcome", pick([...IDS, "gone"]), chance(0.5)]);
  }
  steps.push(["sql", SELECT.instincts]);
  await runCase(`retrieval ${n}`, steps);
}

// ─── The learning queue: the order in which things happen ────────────────────

for (let n = 0; n < 40; n++) {
  const items = some(int(8), () => ({ durable: chance(0.5), fails: chance(0.2), fallback: chance(0.5), turns: int(3), label: pick([null, "w"]) }));
  const options = { maxQueueSize: pick([1, 2, 3, 100]), maxDurableQueueSize: pick([0, 1, 3, 100]) };
  const shutdown = { maxItems: pick([0, 1, 100]) };
  await out.caseAsync(`queue ${n}`, "queue", [options, items, shutdown], async () => {
    const seen: unknown[] = [];
    const queue = new LearningQueue(options);
    items.forEach((item, i) => {
      const accepted = queue.enqueue(
        async () => {
          seen.push(["start", i]);
          for (let t = 0; t < item.turns; t++) await null;
          seen.push(["end", i]);
          if (item.fails) throw new Error(`work ${i} failed`);
        },
        {
          durable: item.durable,
          ...(item.label === null ? {} : { label: `${item.label}${i}` }),
          ...(item.fallback ? { onAbandoned: () => void seen.push(["abandoned", i]) } : {}),
        },
      );
      seen.push(["enqueued", i, accepted]);
    });
    seen.push(["stats", queue.stats()]);
    const report = await queue.shutdown(shutdown);
    seen.push(["report", report], ["stats", queue.stats()]);
    seen.push(["late", queue.enqueue(async () => void seen.push(["never"]))]);
    return plain(seen);
  });
}

// ─── The archive of failed tool calls ────────────────────────────────────────

for (let n = 0; n < 15; n++) {
  now = T0;
  const failures = some(1 + int(4), () => ({
    tool: pick(["shell_exec", "a/b", "..", "", "x".repeat(90)]),
    chatId: pick(["c1", "a b/c", "😀"]),
    input: pick([undefined, null, { cmd: words() }, words(), 3, { token: "api_key=" + "Q7".repeat(16) }]),
    content: chance(0.2) ? "x".repeat(9000) + "😀".repeat(50) : long(),
    at: chance(0.7) ? T0 - int(30) * 86_400_000 : null,
  }));
  out.case(`archive ${n}`, "archive", [failures], () => {
    const root = mkdtempSync(join(tmpdir(), "sb-arch-"));
    const walk = (dir: string): unknown[] =>
      readdirSync(dir).sort().flatMap((entry) => {
        const path = join(dir, entry);
        return statSync(path).isDirectory() ? walk(path) : [[relative(root, path), readFileSync(path, "utf8")]];
      });
    const written = failures.map((f) => {
      const path = archiveToolFailure({ ...f, at: f.at === null ? undefined : new Date(f.at) }, root);
      return path === undefined ? null : relative(root, path);
    });
    const files = walk(root);
    rmSync(root, { recursive: true, force: true });
    return plain([written, files]);
  });
}

out.write();
