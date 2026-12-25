// The world a recorded case runs in: a clock only `advance` moves, a fresh database, the fakes and
// the calls. `pipeline-record.ts` and `check-record.ts` make their cases with it, and
// `crates/sb-learning/tests/lrn3_replay_support` is its counterpart.
import { TypedEventBus } from "../../../../src/core/event-bus.js";
import { ErrorLearningHooks } from "../../../../src/learning/hooks/error-learning-hooks.js";
import { PatternMatcher } from "../../../../src/learning/matching/pattern-matcher.js";
import * as pipelines from "../../../../src/learning/pipeline/learning-pipeline.js";
import { ConfidenceScorer } from "../../../../src/learning/scoring/confidence-scorer.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { withRunProvenance } from "../../../../src/learning/run-provenance.js";
import { buildInstinctLedger, exposureCoverage, findSuspectGuidance, renderExposureCoverage, renderLedgerEntry, renderSuspects } from "../../../../src/learning/ledger.js";

export const T0 = 2_000_000_000_000;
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

interface Interval { at: number; every: number; run: () => void; order: number }
const intervals = new Set<Interval>();
let order = 0;
(globalThis as any).setInterval = (run: () => void, every: number) => {
  const timer = { at: now + every, every, run, order: order++ };
  intervals.add(timer);
  return timer;
};
(globalThis as any).clearInterval = (timer: Interval) => void intervals.delete(timer);
// One-shot timers move on the same clock: nothing fires on the machine's own.
(globalThis as any).setTimeout = (run: () => void, after = 0) => {
  const timer = { at: now + Math.max(after, 1), every: 0, run, order: order++, unref: () => timer };
  intervals.add(timer);
  return timer;
};
(globalThis as any).clearTimeout = (timer: Interval) => void intervals.delete(timer);
const settle = async (): Promise<void> => {
  for (let i = 0; i < 3; i++) await new Promise((resolve) => setImmediate(resolve));
};
async function advance(ms: number): Promise<void> {
  const end = now + ms;
  for (;;) {
    const due = [...intervals].filter((t) => t.at <= end).sort((a, b) => a.at - b.at || a.order - b.order)[0];
    if (!due) break;
    now = due.at;
    if (due.every) due.at += due.every;
    else intervals.delete(due);
    due.run();
    await settle();
  }
  now = end;
}

const plain = (value: unknown): unknown =>
  value === undefined ? null : (JSON.parse(JSON.stringify(value)) as unknown);

// ─── The world of one case ───────────────────────────────────────────────────

export type Step = [string, any?, any?];

export async function runCase(steps: Step[]): Promise<unknown[]> {
  now = T0;
  intervals.clear();
  const storage = new LearningStorage(":memory:");
  storage.initialize();
  const calls: unknown[] = [];
  const events: unknown[] = [];
  const held: (() => unknown)[] = [];
  const fired: Promise<unknown>[] = [];
  let pipeline: any;
  let hooks: any;
  let bus: any;
  let correlation = "none";
  const correlations: string[] = [];

  const embedder = {
    name: "fake",
    dimensions: 4,
    async embed(texts: string[]) {
      calls.push(["embed", texts]);
      if (texts.some((t) => t.includes("NOEMBED"))) throw new Error("no embedding");
      return {
        embeddings: texts.map((t) => [t.length % 7, t.charCodeAt(0) % 5 || 0, 1, t.includes("error") ? 3 : 0]),
        usage: { totalTokens: texts.length },
      };
    },
  };
  const writer = {
    async writeNote(relPath: string, content: string) {
      calls.push(["note", relPath, content]);
      if (content.includes("NONOTE")) throw new Error("no note");
      return true;
    },
  };

  const db = (storage as any).db;
  let last = new Map<string, string>();
  const ordered = (name: string): string => {
    // Its key is a drawn id: the rules' own order is the one both sides share.
    if (name === "instinct_scopes") return "(SELECT rowid FROM instincts WHERE id = instinct_id), 2";
    const sql = db.prepare("SELECT sql FROM sqlite_master WHERE name = ?").get(name).sql as string;
    return /without\s+rowid/i.test(sql) ? "1, 2" : "rowid";
  };
  const dump = (): unknown => {
    const changed: Record<string, unknown> = {};
    const names = db.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name").all();
    for (const { name } of names as { name: string }[]) {
      // Stored proposals are not ported (RECORD-W5-LRN1, W5-15).
      if (/^(sqlite_|schema_|_|migration|evolution_proposals)/.test(name) || name.includes("fts")) continue;
      let seeds = 0;
      const rows: unknown[] = [];
      for (const row of db.prepare(`SELECT * FROM "${name}" ORDER BY ${ordered(name)}`).all() as any[]) {
        if (String(row.id ?? row.instinct_id ?? "").startsWith("seed_")) {
          seeds++;
          continue;
        }
        // The port neither reads nor moves the factor columns (RECORD-W5-LRN1, W5-25).
        for (const key of Object.keys(row)) if (key.startsWith("factor")) delete row[key];
        for (const key of Object.keys(row)) if (Buffer.isBuffer(row[key])) row[key] = { bytes: row[key].length };
        rows.push(row);
      }
      const value = seeds ? [{ seeds }, ...rows] : rows;
      const text = JSON.stringify(value);
      if (text !== (last.get(name) ?? "[]")) changed[name] = value;
      last.set(name, text);
    }
    return changed;
  };

  const nth = (ref: unknown): any => {
    if (typeof ref === "string" && ref.startsWith("$nth:")) {
      const rows = db.prepare("SELECT id FROM instincts ORDER BY rowid").all() as { id: string }[];
      return rows.filter((r) => !r.id.startsWith("seed_"))[Number(ref.slice(5))]?.id ?? "nobody";
    }
    if (ref === "$corr") return correlation;
    if (typeof ref === "string" && ref.startsWith("$corr:")) return correlations[Number(ref.slice(6))] ?? "none";
    if (Array.isArray(ref)) return ref.map(nth);
    if (ref && typeof ref === "object") return Object.fromEntries(Object.entries(ref).map(([k, v]) => [k, nth(v)]));
    return ref;
  };
  const at = (params: any, ...keys: string[]): any => {
    for (const key of keys) if (typeof params?.[key] === "number") params[key] += T0;
    return params;
  };
  const context = (c: any): any => ({ ...c, timestamp: new Date(T0 + (c.timestamp ?? 0)) });

  async function call([op, a, b]: Step): Promise<unknown> {
    a = nth(a);
    b = nth(b);
    switch (op) {
      case "new": {
        bus = a.bus ? new TypedEventBus() : undefined;
        for (const name of ["instinct:cooling-started", "instinct:deprecated", "instinct:promoted", "instinct:quarantined", "instinct:scope_promoted", "instinct:age_expired"]) {
          bus?.on(name, (event: any) => events.push([name, plain(event)]));
        }
        pipeline = new pipelines.LearningPipeline(storage, a.config ?? {}, a.embed ? embedder : undefined, a.bayesian, bus);
        hooks = new ErrorLearningHooks(pipeline, new PatternMatcher(storage), new ConfidenceScorer(), storage);
        return null;
      }
      case "writer": return void pipeline.setNoteWriter(writer);
      case "barrier": return void pipeline.setSettlementBarrier((task: () => unknown, options: any) => {
        calls.push(["barrier", a, options?.label ?? null]);
        if (a === "run") return void task();
        if (a === "hold") return void held.push(task);
        if (a === "refuse") return false;
        if (a === "abandon") return void options?.onAbandoned?.();
        throw new Error("barrier broke");
      });
      case "release": for (const task of held.splice(0)) await task(); return null;
      case "put": return plain(storage.createInstinct(at(a, "createdAt", "updatedAt")));
      case "start": return void pipeline.start(a ? { stradaDeps: a } : {});
      case "stop": return void pipeline.stop();
      case "advance": return void (await advance(a));
      case "tickEvolution": return void pipeline.tickEvolution();
      case "setProjectPath": return void pipeline.setProjectPath(a);
      case "setPromotionThreshold": return void pipeline.setPromotionThreshold(a);
      case "shown": return void pipeline.noteGuidanceShown(at(a, "shownAt"));
      case "notApplied": return pipeline.noteGuidanceNotApplied(at(a, "exposedAt"));
      case "applied": return pipeline.noteGuidanceApplied(at(a, "exposedAt"));
      case "clearRun": return void pipeline.clearRunInstinctCredits(a, b?.verdict, b?.runId);
      case "evict": return pipeline.evictSessionPendingResolutions(a, b);
      case "creditNote": return void pipeline.noteAppliedInstinctCredit(at(a, "timestamp"));
      case "handle": return void (await pipeline.handleToolResult(at(a, "timestamp")));
      case "emit": bus.emit(a, at(b, "timestamp")); return null;
      case "fire": fired.push(call(a as unknown as Step).then((ok) => ({ ok: ok ?? null }), (e) => ({ err: String(e.message) }))); return null;
      case "settle": return Promise.all(fired.splice(0));
      case "toolUse": return void pipeline.observeToolUse(a);
      case "observeCorrection": return void (await pipeline.observeCorrection(a));
      case "recordCorrection": return void (await pipeline.recordCorrection(a));
      case "teach": return pipeline.teachExplicit(a, b.scope, b.user);
      case "trajectory": return void pipeline.recordTrajectory(a);
      case "verdict": return void pipeline.submitVerdict(a);
      case "trust": return void pipeline.recordHumanTrustSignal(a);
      case "warning": return void pipeline.recordWarningVerdict(a);
      case "evidence": return void pipeline.recordInstinctOutcomeEvidence(a, b);
      case "status": {
        const instinct = storage.getInstinct(a);
        return instinct ? void pipeline.updateInstinctStatus({ ...instinct, ...b }) : null;
      }
      case "consider": return plain(await pipeline.considerInstinctCreation(a));
      case "create": return plain(pipeline.createInstinct(a));
      case "detect": return plain(await pipeline.runDetectionBatch());
      case "evolve": return plain(pipeline.runEvolution());
      case "materialize": return plain(pipeline.materializeRuntimeArtifact(storage.getInstinct(a)!));
      case "prune": return plain(a === "history" ? pipeline.pruneHistory() : a === "exposures" ? pipeline.pruneExposures() : pipeline.pruneObservations());
      case "stats": return plain([pipeline.getStats(), pipeline.isTrajectoryLevelCreditEnabled()]);
      case "flush": return void storage.flush();
      case "before": return plain((({ correlationId, ...offer }) => {
        correlation = correlationId;
        correlations.push(correlationId);
        // A match's priority is read by nobody, and the port's id is text.
        const suggestions = offer.suggestions.map(({ priority, ...match }: any) => match);
        return { ...offer, suggestions, correlationId: correlationId.toWellFormed() };
      })(hooks.onBeforeErrorAnalysis(context(a))));
      case "after": return void (await hooks.onAfterErrorResolution({ ...a, errorContext: context(a.errorContext) }));
      case "reinforce": return plain(hooks.reinforceInstinct(a, { ...b, errorContext: context(b.errorContext) }));
      case "penalize": return void hooks.penalizeInstinct(a, { ...b, errorContext: context(b.errorContext) });
      case "discard": return void hooks.discardExposure(a);
      case "enable": return void hooks.enable();
      case "repair": return plain([pipelines.repairTarget(a), pipelines.repairTarget(b), pipelines.isRepairOf(pipelines.repairTarget(a), pipelines.repairTarget(b))]);
      case "unverified": return pipelines.isUnverifiedRepairAction(a);
      case "bar": return pipelines.reachableAutoEvolveBar(a, new ConfidenceScorer());
      // The calls below are only in the checks' cases.
      case "signal": return pipeline.recordHumanTrustSignal(a);
      case "warned": return pipeline.recordWarningVerdict(a);
      case "scope": return void storage.addInstinctScopeV2(a, b.path, b.type, b.user);
      case "as": return await withRunProvenance(a, () => call(b as unknown as Step));
      case "many": {
        for (let i = 0; i < a; i++) await call(JSON.parse(JSON.stringify(b).replaceAll("%i", String(i))) as Step);
        return null;
      }
      // Started in one go, so the calls interleave by their own awaits alone; in the order they end.
      case "together": {
        const ended: unknown[] = [];
        await Promise.all((a as Step[]).map((step, i) => call(step).then(
          (ok) => void ended.push([i, { ok: ok ?? null }]),
          (e) => void ended.push([i, { err: String(e.message) }]),
        )));
        return ended;
      }
      case "ticks": for (let i = 0; i < a; i++) await null; return null;
      case "ledger": {
        const entry = buildInstinctLedger(storage, a);
        return entry ? renderLedgerEntry(entry) : null;
      }
      case "suspects": return renderSuspects(findSuspectGuidance(storage, { includeRetired: a === true }));
      // Equal rows come in the order of their drawn ids: the lines are compared as a set.
      case "coverage": return renderExposureCoverage(exposureCoverage(storage, { retentionDays: 90 }))
        .replace(/instinct_[0-9a-f-]+/g, "drawn").split("\n").sort();
      default: throw new Error(op);
    }
  }

  const results: unknown[] = [];
  for (const step of steps) {
    let outcome: any;
    try {
      outcome = { ok: (await call(structuredClone(step))) ?? null };
    } catch (error: any) {
      outcome = { err: String(error.message) };
    }
    if (step[0] !== "fire") await settle();
    // What a started call has written by the time the next line runs depends on its ticks.
    results.push({ ...outcome, events: events.splice(0), calls: calls.splice(0), tables: step[0] === "fire" ? {} : dump() });
  }
  pipeline?.stop();
  storage.close();
  return results;
}
