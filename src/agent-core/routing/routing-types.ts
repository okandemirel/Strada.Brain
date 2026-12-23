/**
 * Multi-Provider Routing Types
 */

export type TaskType =
  | "planning"
  | "code-generation"
  | "code-review"
  | "simple-question"
  | "conversational"
  | "analysis"
  | "refactoring"
  | "destructive-operation"
  | "debugging";

export type TaskComplexity = "trivial" | "simple" | "moderate" | "complex";
export type TaskCriticality = "low" | "medium" | "high" | "critical";

export interface TaskClassification {
  readonly type: TaskType;
  readonly complexity: TaskComplexity;
  readonly criticality: TaskCriticality;
}

export type RoutingPreset = "budget" | "balanced" | "performance";

export interface RoutingWeights {
  readonly costWeight: number;
  readonly capabilityWeight: number;
  readonly speedWeight: number;
  readonly diversityWeight: number;
}

export interface RoutingDecision {
  readonly provider: string;
  /** Named when model selection substituted one; otherwise the seat's own. */
  readonly model?: string;
  readonly reason: string;
  readonly task: TaskClassification;
  readonly timestamp: number;
  readonly identityKey?: string;
  /** Belongs to no one chat (a choice made for a run or a shared service): every chat's view lists it. */
  readonly shared?: boolean;
  readonly catalogSignal?: {
    readonly freshnessScore: number;
    readonly alignmentScore: number;
    readonly stale: boolean;
    readonly updatedAt?: number;
  };
  readonly replaySignal?: {
    readonly phase: ExecutionPhase;
    readonly score: number;
    readonly sampleSize: number;
    readonly sameWorldMatches: number;
    readonly verdictSampleSize: number;
    readonly verdictScore: number;
    readonly latestTimestamp: number;
  };
}

export interface ProviderRoutingDecision {
  readonly provider: string;
  readonly model: string;
  readonly reason: string;
  readonly timestamp: number;
  readonly assignmentVersion: number;
  readonly catalog: {
    readonly stale: boolean;
    readonly degraded: boolean;
    readonly freshnessScore: number;
    readonly alignmentScore: number;
    readonly updatedAt?: number;
  };
}

export type ExecutionRole = "planner" | "executor" | "reviewer" | "synthesizer";
export type ExecutionPhase =
  | "planning"
  | "executing"
  | "reflecting"
  | "replanning"
  | "synthesis"
  | "clarification-review"
  | "completion-review"
  | "visibility-review"
  | "consensus-review"
  | "shell-review";
export type ExecutionTraceSource =
  | "supervisor-strategy"
  | "tool-turn-affinity"
  | "synthesis"
  | "clarification-review"
  | "completion-review"
  | "visibility-review"
  | "consensus-review"
  | "shell-review";

export interface ExecutionTrace {
  readonly provider: string;
  readonly model?: string;
  /** A fallback chain carried the call and named no member: `model` is only the pick. */
  readonly modelUnconfirmed?: boolean;
  readonly role: ExecutionRole;
  readonly phase: ExecutionPhase;
  readonly source: ExecutionTraceSource;
  readonly reason: string;
  readonly task: TaskClassification;
  readonly timestamp: number;
  readonly identityKey?: string;
  readonly chatId?: string;
  readonly taskRunId?: string;
}

export type PhaseOutcomeStatus =
  | "approved"
  | "continued"
  | "replanned"
  | "blocked"
  | "failed";

export type VerifierDecision = "approve" | "continue" | "replan";
export type PhaseVerdict = "clean" | "retry" | "failure";

export interface PhaseOutcomeTelemetry {
  readonly verifierDecision?: VerifierDecision;
  readonly phaseVerdict?: PhaseVerdict;
  readonly phaseVerdictScore?: number;
  readonly retryCount?: number;
  readonly rollbackDepth?: number;
  readonly failureFingerprint?: string;
  readonly projectWorldFingerprint?: string;
  readonly inputTokens?: number;
  readonly outputTokens?: number;
}

export interface PhaseOutcome {
  readonly provider: string;
  readonly model?: string;
  /** As on ExecutionTrace. */
  readonly modelUnconfirmed?: boolean;
  readonly role: ExecutionRole;
  readonly phase: ExecutionPhase;
  readonly source: ExecutionTraceSource;
  readonly status: PhaseOutcomeStatus;
  readonly reason: string;
  readonly task: TaskClassification;
  readonly timestamp: number;
  readonly identityKey?: string;
  readonly chatId?: string;
  readonly taskRunId?: string;
  readonly telemetry?: PhaseOutcomeTelemetry;
  /** The run stopped to wait for the owner: it says nothing about the model's work. */
  readonly awaitsOwner?: boolean;
}

export interface PhaseScore {
  readonly provider: string;
  readonly role: ExecutionRole;
  readonly phase: ExecutionPhase;
  readonly sampleSize: number;
  readonly score: number;
  readonly approvedCount: number;
  readonly continuedCount: number;
  readonly replannedCount: number;
  readonly blockedCount: number;
  readonly failedCount: number;
  readonly verifierSampleSize: number;
  readonly verifierCleanRate: number;
  readonly verdictSampleSize: number;
  readonly verdictScore: number;
  readonly rollbackRate: number;
  readonly avgRetryCount: number;
  readonly avgTokenCost: number;
  readonly repeatedFailureCount: number;
  readonly repeatedWorldContextCount: number;
  readonly latestTimestamp: number;
  readonly latestReason: string;
  readonly identityKey?: string;
}

export interface OriginalOutput {
  readonly text?: string;
  readonly toolCalls?: Array<{ name: string; input: Record<string, unknown> }>;
}

export type ConsensusStrategy = "review" | "re-execute" | "skip";

export interface ConsensusResult {
  readonly agreed: boolean;
  readonly strategy: ConsensusStrategy;
  readonly originalProvider: string;
  readonly reviewProvider?: string;
  readonly reasoning?: string;
  /**
   * What the reviewer's own calls consumed, one entry per call, each
   * attributed to the provider and model that actually SERVED it (a chain
   * may have fallen over). The consensus path returned only a verdict, so
   * every reviewer turn was model spend nobody accounted for (audit 03.3 /
   * D22, 2026-09-13); summing across identities billed a paid fallback at
   * the free model's rate (Codex 2026-09-17 #1). Present on failure too,
   * with whatever was spent before the failure.
   */
  readonly usages?: ReadonlyArray<ConsensusUsageEntry>;
  /**
   * Set when no verdict came back: the reviewer's call threw or timed out.
   * `agreed` stays false so nothing is approved, but this is not a
   * disagreement, and a caller must not present it as a reviewer's objection.
   */
  readonly unanswered?: { readonly error: string };
}

export interface ConsensusUsageEntry {
  readonly provider?: string;
  readonly model?: string;
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly cacheCreationInputTokens?: number;
  readonly cacheReadInputTokens?: number;
}
