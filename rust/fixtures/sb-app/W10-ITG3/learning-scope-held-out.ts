// The checker's inputs for the cross-session scope of the learning store: drawn instincts with
// owners, ages, seeds and several scope rows, the scope queries over them, and the matcher's
// scores, merges and events. `SB_SEED` draws others.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-ITG3/learning-scope-held-out.ts rust/fixtures/sb-app/W10-ITG3/learning-scope-held-out.json
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

// Later than any clock the port runs under: its virtual time only moves on.
const NOW = 4_000_000_000_000;
Date.now = () => NOW;
const home = mkdtempSync(join(tmpdir(), "w10-itg3-"));
process.env["STRADA_HOME"] = join(home, "home");
const { LearningStorage } = await import("../../../../src/learning/storage/learning-storage.js");
const { PatternMatcher } = await import("../../../../src/learning/matching/pattern-matcher.js");
const { createLogger } = await import("../../../../src/utils/logger.js");
createLogger("error", join(home, "record.log"));

type Any = any;
const DAY = 86_400_000;
const next = random(Number(process.env["SB_SEED"] ?? 31));
const pick = <T>(items: readonly T[]): T => items[Math.floor(next() * items.length)]!;
const chance = (p: number) => next() < p;
const out = recorder("sb-app/W10-ITG3");

const PROJECTS = ["/invented/quay", "/invented/lamp room", "*", "/INVENTED/quay"];
const USERS = [null, null, "ada", "bo"];
const TRIGGERS = ["the lamp goes out at dawn", "the lamp goes out at dusk", "the lamp goes out at dawn!", "rope frays near the winch", "ferry ışık is late"];
const ACTIONS = ['{"description":"fill the lamp"}', '{"description":"fill the lamps"}', '{"description":"call the keeper and wait"}'];
const scope = () => ({ project: pick(PROJECTS), type: pick(["project", "project", "user", "global", "session_hit"]), user: pick(USERS) });

for (let n = 0; n < 14; n++) {
  const instincts = Array.from({ length: 9 }, (_, i) => {
    const age = pick([0, 0.5, 29.9999, 30, 30.0001, 90, 364, 365, 800, -3]);
    return {
      id: `inst_${n}_${i}`, status: pick(["active", "active", "proposed", "permanent", "deprecated"]), confidence: pick([0.3, 0.55, 0.8, 0.81, 0.95]) + i / 1000,
      trigger: pick(TRIGGERS), action: pick(ACTIONS), created: NOW - age * DAY, updated: NOW - (chance(0.3) ? age / 2 : age) * DAY,
      seed: chance(0.15), type: pick(["error_fix", "correction"]), embedding: chance(0.4) ? pick([[1, 0, 0], [0.6, 0.8, 0], [0, 1], [0, 0, 0]]) : null,
      first: chance(0.8) ? scope() : null, more: Array.from({ length: Math.floor(next() * 3) }, scope),
    };
  });
  const queries = Array.from({ length: 12 }, () => ({
    project: pick(PROJECTS), filter: pick(["project-only", "project+universal", "all"]), age: pick([null, 0, 30, 90, 0.5, -1]),
    status: pick([null, null, ["deprecated"], ["active", "permanent"], []]), floor: pick([null, null, 0.55, 0.9]), user: pick([...USERS, ""]),
  }));
  const asks = Array.from({ length: 4 }, () => ({
    text: pick([...TRIGGERS, "please: the lamp goes out at dawn, again and again"]), project: pick(PROJECTS), filter: pick(["project-only", "project+universal", "all"]),
    age: pick([null, 60]), user: pick(USERS), recency: pick([1, 0, 1.7]), boost: pick([1.1, 1, 0.4]), bar: pick([null, 0.2, 0.95]), most: pick([null, 1, 20]),
    type: pick([null, null, "correction"]), request: chance(0.4), vector: pick([null, [0.8, 0.6, 0], [0, 0, 0]]),
  }));
  await out.caseAsync(`store ${n}`, "learningScope", { now: NOW, instincts, queries, asks }, async () => {
    const storage = new LearningStorage(":memory:") as Any;
    storage.initialize();
    for (const i of instincts) {
      storage.createInstinct({
        id: i.id, name: i.id, type: i.type, status: i.status, confidence: i.confidence, triggerPattern: i.trigger, action: i.action, contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0, averageExecutionMs: 0 },
        createdAt: i.created, updatedAt: i.updated, sourceTrajectoryIds: [], tags: [], seed: i.seed,
        ...(i.embedding ? { embedding: i.embedding } : {}), ...(i.first ? { scopeType: i.first.type, ...(i.first.user ? { userId: i.first.user } : {}) } : {}),
      }, i.first?.project);
      for (const s of i.more) storage.addInstinctScopeV2(i.id, s.project, s.type, s.user ?? undefined);
    }
    let events: unknown[] = [];
    const bus = {
      emit: (name: string, e: Any) => void events.push(name === "instinct:merged" ? [name, e.winner.id, e.loserId, e.reason, e.timestamp] : [name, e.instinctId, e.ageDays, e.maxAgeDays, e.timestamp]),
    };
    const taken = () => events.splice(0);
    const found = queries.map((q) => [
      storage.getInstinctsForScope({
        projectPath: q.project, scopeFilter: q.filter, eventBus: bus, ...(q.age === null ? {} : { maxAgeDays: q.age }), ...(q.status ? { status: q.status } : {}),
        ...(q.floor === null ? {} : { minConfidence: q.floor }), ...(q.user === null ? {} : { userId: q.user }),
      }).map((i: Any) => [i.id, i.confidence, i.scopeType ?? null, i.userId ?? null]),
      taken(),
    ]);
    const counts = instincts.map((i) => storage.getInstinctScopeCount(i.id));
    const matched = [];
    for (const a of asks) {
      const matcher = new PatternMatcher(storage, { eventBus: bus as Any, ...(a.vector ? { embedder: { embed: async () => ({ vector: a.vector, dimensions: a.vector!.length }) } } : {}) } as Any);
      const matches = await matcher.findSimilarInstincts(a.text, {
        scope: { projectPath: a.project, scopeFilter: a.filter, recencyBoost: a.recency, scopeBoost: a.boost, ...(a.age === null ? {} : { maxAgeDays: a.age }), ...(a.user ? { userId: a.user } : {}) } as Any,
        ...(a.bar === null ? {} : { minSimilarity: a.bar }), ...(a.most === null ? {} : { maxResults: a.most }), ...(a.type ? { typeFilter: a.type as Any } : {}), queryIsRequest: a.request,
      });
      matched.push([matches.map((m: Any) => [m.id, m.type, m.confidence, m.relevance, m.matchReason, m.matchedFields, m.priority]), taken(), instincts.map((i) => storage.getInstinct(i.id)?.status ?? null)]);
    }
    storage.close();
    return { found, counts, matched };
  });
}
rmSync(home, { recursive: true, force: true });
out.write();
