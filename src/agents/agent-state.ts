import { createHash } from "node:crypto";

export enum AgentPhase {
  PLANNING = "planning",
  EXECUTING = "executing",
  REFLECTING = "reflecting",
  REPLANNING = "replanning",
  COMPLETE = "complete",
  FAILED = "failed",
}

export interface StepResult {
  readonly toolName: string;
  readonly success: boolean;
  readonly summary: string;
  readonly timestamp: number;
  readonly errorCategory?: import("./orchestrator-runtime-utils.js").StepErrorCategory;
  /**
   * The call's input as a short digest (stepInputSignature), so a later call
   * can be told to be the same call run again: a failed `node main.js`
   * followed by a successful `ls` is the same tool, not the same step.
   * Absent on states recorded before it existed.
   */
  readonly inputSignature?: string;
  /**
   * The path the call names (stepTargetPath), so a failed write can be told
   * answered by a later write: the same path, or the same file name in
   * another directory. A write to some other file answers nothing (QA of
   * #41, 2026-11-16). Absent when the input names no path.
   */
  readonly targetPath?: string;
  /**
   * The command a shell_exec call ran, read from its input: what tells a
   * check (`npm test`) from a program run (`node app.js`). The summary is the
   * output's head, and a crash with a short stderr carried the error
   * recovery's "re-run to verify" into it and read as a check (#100).
   * Absent for other tools, for a call whose input has no string command,
   * and on states recorded before it existed.
   */
  readonly command?: string;
}

/** The path a call's input names: `path`/`file`/`name`, or a rename's `new_path`; undefined when none. */
export function stepTargetPath(input: Readonly<Record<string, unknown>> | undefined): string | undefined {
  if (!input) return undefined;
  return [input["path"], input["file"], input["name"], input["new_path"]].find(
    (value): value is string => typeof value === "string" && value.trim() !== "",
  );
}

/** Sorted-key JSON of a call's input, sha1, 16 hex: equal inputs give equal signatures whatever their key order. */
export function stepInputSignature(input: unknown): string {
  const canonical = (value: unknown): unknown =>
    Array.isArray(value)
      ? value.map(canonical)
      : value !== null && typeof value === "object"
        ? Object.fromEntries(Object.keys(value).sort().map((k) => [k, canonical((value as Record<string, unknown>)[k])]))
        : value;
  return createHash("sha1").update(JSON.stringify(canonical(input ?? null)) ?? "null").digest("hex").slice(0, 16);
}

export interface AgentState {
  readonly phase: AgentPhase;
  readonly taskDescription: string;
  readonly iteration: number;
  readonly plan: string | null;
  readonly stepResults: readonly StepResult[];
  /**
   * Monotonic count of mutation/verification steps this run has taken.
   * audited 2026-09-02: stepResults is a 50-entry window, so the reflection
   * cadence must not be derived from it — see recordStepResultsAndCheckReflection.
   */
  readonly consequentialStepCount?: number;
  readonly failedApproaches: readonly string[];
  readonly reflectionCount: number;
  readonly lastReflection: string | null;
  readonly consecutiveErrors: number;
  readonly learnedInsights: readonly string[];
  /** Number of times PAOR reflection override has forced CONTINUE over DONE. */
  readonly reflectionOverrideCount: number;
  /** Set to true when loop detection has blocked this task. Prevents PAOR from overriding DONE. */
  readonly loopDetectionBlocked: boolean;
}

const VALID_TRANSITIONS: ReadonlyMap<AgentPhase, ReadonlySet<AgentPhase>> =
  new Map([
    [AgentPhase.PLANNING, new Set([AgentPhase.EXECUTING, AgentPhase.REPLANNING, AgentPhase.FAILED])],
    [
      AgentPhase.EXECUTING,
      new Set([AgentPhase.REFLECTING, AgentPhase.COMPLETE, AgentPhase.FAILED]),
    ],
    [
      AgentPhase.REFLECTING,
      new Set([
        AgentPhase.EXECUTING,
        AgentPhase.REPLANNING,
        AgentPhase.COMPLETE,
        AgentPhase.FAILED,
      ]),
    ],
    [
      AgentPhase.REPLANNING,
      // REPLANNING -> REPLANNING is an idempotent self-edge: a verifier/loop-recovery
      // gate can request "replan again" while the loop is still in REPLANNING (the
      // REPLANNING -> EXECUTING clear happens later in the same iteration), so
      // re-entering REPLANNING must be allowed rather than throwing and failing the
      // supervisor node. Scoped to REPLANNING only — no other phase gets a self-edge.
      new Set([AgentPhase.EXECUTING, AgentPhase.REPLANNING, AgentPhase.FAILED]),
    ],
    [AgentPhase.COMPLETE, new Set<AgentPhase>()],
    [AgentPhase.FAILED, new Set<AgentPhase>()],
  ]);

export function createInitialState(taskDescription: string): AgentState {
  return {
    phase: AgentPhase.PLANNING,
    taskDescription,
    iteration: 0,
    consequentialStepCount: 0,
    plan: null,
    stepResults: [],
    failedApproaches: [],
    reflectionCount: 0,
    lastReflection: null,
    consecutiveErrors: 0,
    learnedInsights: [],
    reflectionOverrideCount: 0,
    loopDetectionBlocked: false,
  };
}

export function canTransition(from: AgentPhase, to: AgentPhase): boolean {
  const allowed = VALID_TRANSITIONS.get(from);
  return allowed?.has(to) ?? false;
}

export function transitionPhase(state: AgentState, to: AgentPhase): AgentState {
  if (!canTransition(state.phase, to)) {
    throw new Error(
      `Invalid phase transition: ${state.phase} -> ${to}`,
    );
  }
  return { ...state, phase: to };
}
