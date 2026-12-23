/**
 * Verdicts per exact (seat, model) and kind of work, and the labels they earn
 * (design section 5). A verdict judges the work of the model that served it: a
 * reviewer's status says what it thought of someone else's work, so review
 * sources count nothing. One run holds one verdict per kind, its last. Nothing
 * is chosen from these yet.
 */

import type {
  ExecutionPhase,
  ExecutionRole,
  ExecutionTrace,
  ExecutionTraceSource,
  PhaseOutcome,
  TaskType,
} from "../../../agent-core/routing/routing-types.js";
import { getLoggerSafe } from "../../../utils/logger.js";
import { MAX_EFFECTIVE_SAMPLES, PROFILE_PRIOR_WEIGHT } from "../dynamic-behavioral-profiles.js";
import type { WorkloadType } from "../provider-behavioral-profiles.js";
import { isChainName, providerRecordKey } from "../provider-identity.js";
import { DAY_MS, type ModelRoster, type VerdictRow } from "./model-roster.js";
import type { RunEvidence } from "./run-evidence.js";

/** The kind of work a task is. */
export const TASK_TYPE_TO_WORKLOAD: Record<TaskType, WorkloadType> = {
  planning: "planning",
  "code-generation": "implementation",
  "code-review": "review",
  "simple-question": "coordination",
  conversational: "coordination",
  analysis: "analysis",
  refactoring: "implementation",
  "destructive-operation": "debugging",
  debugging: "debugging",
};

export const VERDICT_WINDOW_MS = 30 * DAY_MS;
/** Fewer verdicts than this never make a label. */
export const MIN_LABELLED_VERDICTS = 5;
/** Runs whose worker is remembered for a verification that follows. */
const REMEMBERED_RUNS = 1000;

export type VerdictLabel = "unproven" | "strong" | "good" | "mixed" | "weak";

export interface VerdictRecord {
  readonly n: number;
  readonly successes: number;
  readonly score: number;
  readonly label: VerdictLabel;
}

export interface ModelRecord {
  readonly seat: string;
  readonly model: string;
  readonly kinds: Readonly<Partial<Record<WorkloadType, VerdictRecord>>>;
  /** Over all kinds, one verdict per run: for the roles nothing measures. */
  readonly pooled: VerdictRecord;
}

/** `verdicts` newest first; only the newest MAX_EFFECTIVE_SAMPLES count. */
export function recordOf(verdicts: ReadonlyArray<{ readonly success: boolean }>): VerdictRecord {
  const counted = verdicts.slice(0, MAX_EFFECTIVE_SAMPLES);
  const n = counted.length;
  const successes = counted.filter((verdict) => verdict.success).length;
  const score = (successes + PROFILE_PRIOR_WEIGHT / 2) / (n + PROFILE_PRIOR_WEIGHT);
  const label: VerdictLabel = n < MIN_LABELLED_VERDICTS
    ? "unproven"
    : score >= 0.75 ? "strong" : score >= 0.6 ? "good" : score <= 0.4 ? "weak" : "mixed";
  return { n, successes, score, label };
}

const WORK_SOURCES: ReadonlySet<ExecutionTraceSource> = new Set([
  "supervisor-strategy",
  "tool-turn-affinity",
  "synthesis",
]);

function isWork(record: { source: ExecutionTraceSource; role: ExecutionRole; phase: ExecutionPhase }): boolean {
  // An omitted source reads as supervisor-strategy, so the role and the phase are checked too.
  return WORK_SOURCES.has(record.source) && record.role !== "reviewer" && !record.phase.endsWith("-review");
}

/** Success, failure, or nothing to count. */
export function judgedOutcome(outcome: PhaseOutcome): boolean | undefined {
  if (!isWork(outcome) || outcome.awaitsOwner) return undefined;
  if (outcome.status === "approved") return true;
  if (outcome.status === "replanned" || outcome.status === "blocked") return false;
  if (outcome.status !== "failed") return undefined;
  // A worker phase is "failed" when the model's own draft says the work did not
  // succeed; a call that never answered records nothing there. A synthesis also
  // fails on the call itself (an outage, a quota, a refusal), and only an
  // answered one has output tokens.
  return outcome.source !== "synthesis" || (outcome.telemetry?.outputTokens ?? 0) > 0 ? false : undefined;
}

/** A reported success of `kind`, held against what the run showed; undefined says nothing. */
export function judgedSuccess(kind: WorkloadType, evidence: RunEvidence | undefined): boolean | undefined {
  if (!evidence) return true;
  // Words alone do not fail a run that changed something: they may be about a
  // step given up on the way, so nothing is filed and a verifier's word counts.
  const admitted = evidence.admits ? (evidence.changed === "no" ? false : undefined) : true;
  // Only work that leaves a change behind can be seen not to have happened.
  if (kind !== "implementation" && kind !== "debugging") return admitted;
  if (evidence.undone) return false;
  if (!admitted) return admitted;
  if (evidence.changed === "yes") return true;
  return evidence.changed === "no" && evidence.claims ? false : undefined;
}

interface Worker {
  readonly seat: string;
  readonly model: string;
  readonly kind: WorkloadType;
}

export class ModelVerdicts {
  /** run → who did its latest work. In memory: verification follows in the same process. */
  private readonly workers = new Map<string, Worker>();
  /** run → the kind of work it was assigned as, where a choice was made for it. */
  private readonly kinds = new Map<string, WorkloadType>();
  /** run → what it showed when it finished. */
  private readonly results = new Map<string, RunEvidence>();

  constructor(
    private readonly roster: ModelRoster,
    private readonly isSeat: (seat: string) => boolean,
    private readonly now: () => number,
  ) {}

  noteRunKind(run: string, kind: WorkloadType): void {
    this.kinds.delete(run);
    this.kinds.set(run, kind);
    if (this.kinds.size > REMEMBERED_RUNS) this.kinds.delete(this.kinds.keys().next().value!);
  }

  /** Who did the run's latest work; undefined when that is not known exactly. */
  workerOf(run: string): { readonly seat: string; readonly model: string } | undefined {
    return this.workers.get(run);
  }

  noteTrace(trace: ExecutionTrace): void {
    const run = trace.taskRunId;
    // The synthesizer words the answer; it did not do the work a verifier judges.
    if (!run || trace.source === "synthesis" || !isWork(trace)) return;
    const exact = this.exactModel(trace);
    this.workers.delete(run);
    if (!exact) return;
    this.workers.set(run, { ...exact, kind: this.kinds.get(run) ?? TASK_TYPE_TO_WORKLOAD[trace.task.type] });
    if (this.workers.size > REMEMBERED_RUNS) this.workers.delete(this.workers.keys().next().value!);
  }

  noteOutcome(outcome: PhaseOutcome): void {
    const success = judgedOutcome(outcome);
    const exact = this.exactModel(outcome);
    if (success === undefined || !exact || !outcome.taskRunId) return;
    const kind = this.kinds.get(outcome.taskRunId) ?? TASK_TYPE_TO_WORKLOAD[outcome.task.type];
    const judged = success ? judgedSuccess(kind, this.results.get(outcome.taskRunId)) : false;
    if (judged !== undefined) this.file({ ...exact, kind, run: outcome.taskRunId, success: judged });
  }

  /** The run finished: successes already filed for it are held against what it showed. */
  noteRunResult(run: string, evidence: RunEvidence): void {
    this.results.delete(run);
    this.results.set(run, evidence);
    if (this.results.size > REMEMBERED_RUNS) this.results.delete(this.results.keys().next().value!);
    for (const row of this.roster.verdicts(this.since()).filter((filed) => filed.run === run && filed.success)) {
      const kind = row.kind as WorkloadType;
      const judged = judgedSuccess(kind, evidence);
      if (judged === undefined) this.roster.dropVerdict(row);
      else if (!judged) this.file({ seat: row.seat, model: row.model, kind, run, success: false });
    }
  }

  /** A verifier's pass or fail replaces what the run's worker said of itself; a pass the run itself denies is none. */
  noteVerification(run: string, success: boolean): void {
    const worker = this.workers.get(run);
    if (!worker) return;
    const own = this.roster.verdicts(this.since(), worker.seat, worker.model).filter((row) => row.run === run);
    for (const kind of new Set([worker.kind, ...own.map((row) => row.kind as WorkloadType)])) {
      this.file({ ...worker, kind, run, success: success && (judgedSuccess(kind, this.results.get(run)) ?? true) });
    }
  }

  records(): ModelRecord[] {
    const byModel = new Map<string, VerdictRow[]>();
    for (const row of this.roster.verdicts(this.since())) {
      const key = `${row.seat}\u0000${row.model}`;
      const rows = byModel.get(key);
      if (rows) rows.push(row);
      else byModel.set(key, [row]);
    }
    return [...byModel.values()].map((rows) => {
      const kinds: Partial<Record<WorkloadType, VerdictRecord>> = {};
      for (const kind of new Set(rows.map((row) => row.kind as WorkloadType))) {
        kinds[kind] = recordOf(rows.filter((row) => row.kind === kind));
      }
      const perRun = new Map<string, VerdictRow>();
      for (const row of rows) if (!perRun.has(row.run)) perRun.set(row.run, row);
      return { seat: rows[0]!.seat, model: rows[0]!.model, kinds, pooled: recordOf([...perRun.values()]) };
    });
  }

  private since(): number {
    return this.now() - VERDICT_WINDOW_MS;
  }

  /** The seat and model that did the work; undefined when that is not known exactly. */
  private exactModel(record: { provider: string; model?: string; modelUnconfirmed?: boolean }) {
    if (record.modelUnconfirmed || !record.model || isChainName(record.provider)) return undefined;
    const seat = providerRecordKey(record.provider);
    return this.isSeat(seat) ? { seat, model: record.model } : undefined;
  }

  private file(verdict: Worker & { run: string; success: boolean }): void {
    const { seat, model, kind } = verdict;
    const current = () => recordOf(this.roster.verdicts(this.since(), seat, model).filter((row) => row.kind === kind));
    const before = current().label;
    this.roster.recordVerdict({ ...verdict, at: this.now() }, this.since());
    const after = current();
    if (after.label !== before) {
      getLoggerSafe().info("Model label", { seat, model, kind, label: after.label, was: before, n: after.n });
    }
  }
}

let active: ModelVerdicts | undefined;

/** The returned function removes the recorder unless another has replaced it. */
export function installModelVerdicts(verdicts: ModelVerdicts): () => void {
  active = verdicts;
  return () => {
    if (active === verdicts) active = undefined;
  };
}

/** A run never fails because a verdict could not be kept. */
function safely(note: (verdicts: ModelVerdicts) => void): void {
  if (!active) return;
  try {
    note(active);
  } catch (error) {
    getLoggerSafe().warn("Model verdict not recorded", { error: error instanceof Error ? error.message : String(error) });
  }
}

export const noteRunKind = (run: string, kind: WorkloadType): void => safely((verdicts) => verdicts.noteRunKind(run, kind));
export const workerOfRun = (run: string): { readonly seat: string; readonly model: string } | undefined => active?.workerOf(run);
export const noteModelTrace = (trace: ExecutionTrace): void => safely((verdicts) => verdicts.noteTrace(trace));
export const noteModelOutcome = (outcome: PhaseOutcome): void => safely((verdicts) => verdicts.noteOutcome(outcome));
export const noteRunResult = (run: string, evidence: RunEvidence): void =>
  safely((verdicts) => verdicts.noteRunResult(run, evidence));
export const noteNodeVerification = (run: string, success: boolean): void =>
  safely((verdicts) => verdicts.noteVerification(run, success));
