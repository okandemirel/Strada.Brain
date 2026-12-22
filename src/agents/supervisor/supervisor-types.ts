import type { TaskClassification } from "../../agent-core/routing/routing-types.js";
import type { WorkspaceLease as ManagedWorkspaceLease, WorkspaceLeaseKind } from "../multi/workspace-lease-manager.js";
import type { MessageContent } from "../providers/provider-core.interface.js";

export interface ProviderCatalogSnapshot {
  readonly provider: string;
  readonly model?: string;
  readonly freshness: number;
  readonly officialAlignment: number;
  readonly stale: boolean;
  readonly updatedAt?: number;
  readonly degraded: boolean;
  readonly version: string;
}

export interface ProviderRoutingDecision {
  readonly provider: string;
  readonly model?: string;
  readonly task: TaskClassification;
  readonly reason: string;
  readonly assignmentVersion: number;
  readonly timestamp: number;
  readonly identityKey?: string;
  readonly catalog: ProviderCatalogSnapshot;
}

export type WorkspaceLeaseMode = WorkspaceLeaseKind;
export type WorkspaceLease = ManagedWorkspaceLease;

export interface WorkerToolTrace {
  readonly toolName: string;
  /**
   * The provider's own tool-call id, when the spine had one. Audited
   * 2026-09-02: without it the supervisor bridge fabricated `trace-N` ids on
   * NodeResult.toolResults — ids that match nothing in the transcript, so a red
   * row could not be traced back to the call that produced it.
   */
  readonly toolCallId?: string;
  readonly success: boolean;
  readonly summary: string;
  readonly timestamp: number;
  readonly workspaceId?: string;
  /**
   * The call's own arguments, capped and redacted. Required-evidence used to
   * accept ANY successful call of a named tool, so "run unity_playthrough
   * with sessions \"all\"" was satisfied by a single-session run (Codex
   * 2026-09-11, review B #13's residue).
   */
  readonly args?: string;
}

/** A call that ran, as a turn reports it and the run keeps it until the result projection. */
export type ToolTraceRow = Pick<WorkerToolTrace, "toolName" | "success" | "args"> & {
  toolCallId: string;
  resultText?: string;
};

export interface WorkerVerificationResult {
  readonly name: string;
  readonly status: "clean" | "issues" | "not_applicable";
  readonly summary: string;
}

export interface WorkerReviewFinding {
  readonly source:
    | "code-review"
    | "simplify"
    | "security-review"
    | "integration"
    | "completion-review";
  readonly severity: "info" | "warning" | "error";
  readonly message: string;
}

export interface WorkerArtifactMetadata {
  readonly kind: "workspace" | "patch" | "result";
  readonly summary: string;
  readonly path?: string;
}

export interface WorkerUsageEvent {
  readonly provider: string;
  /** The full prompt, cached portion included — see TokenUsage. */
  readonly inputTokens: number;
  readonly outputTokens: number;
  /** Share of inputTokens written to the cache (Anthropic bills these ~1.25x). */
  readonly cacheCreationInputTokens?: number;
  /** Share of inputTokens served from the cache (billed ~0.1x on Anthropic). */
  readonly cacheReadInputTokens?: number;
}

export interface WorkerExecutionEnvelope {
  readonly chatId: string;
  readonly channelType?: string;
  readonly conversationId?: string;
  readonly userId?: string;
  readonly taskRunId?: string;
  readonly assignedProvider?: string;
  readonly assignedModel?: string;
  readonly attachments?: import("../../channels/channel.interface.js").Attachment[];
  readonly userContent?: string | MessageContent[] | null;
  readonly onUsage?: (usage: WorkerUsageEvent) => void;
  readonly workspaceLease?: WorkspaceLease;
  /**
   * "none" = this run edits the REAL project root and must NOT be given a
   * workspace lease of its own. The top-level executor honoured this and then
   * every path below it re-acquired one anyway: a direct worker got a
   * `background-worker-<id>` lease, and each supervisor node — running with
   * `context.workspaceLease` undefined because the task had none — got a
   * `<mode>-worker-<taskRunId>` lease of its own. Measured 2026-09-08 14:07 on
   * the real-tree guardian's fix task: two goal leases under strada-workspaces,
   * a prompt that told the agent "you are NOT in a workspace lease", and
   * deletions (the guardian's stated reason for the policy) impossible.
   */
  readonly workspacePolicy?: "none";
  /**
   * "per-node" = every supervisor node gets a lease of its own — a real git
   * worktree off the project root, committed under the project write lock and
   * replayed onto the project's HEAD when the node ends — instead of sharing
   * the task's lease. Set ONLY by the executor that owns a lease manager, so a
   * node can never run on the real tree just because the flag was requested.
   * Until 2026-09-10 every leased task ran its nodes strictly one at a time
   * (a 12-node plan with 1-hour nodes was a 12-hour sprint).
   */
  readonly nodeWorkspaces?: "per-node";
  /**
   * Whole-goal MONITOR scope (optional). When a supervisor-decomposed worker runs with its
   * own chatId/conversationId, the parent goal's conversationScope is stamped here so the
   * worker's monitor events JOIN the parent episode (one workspace per whole goal) instead
   * of minting a sibling conversation. MONITOR-only — never re-keys identity/session/memory.
   */
  readonly monitorScope?: string;
}

export interface WorkerRunRequest extends WorkerExecutionEnvelope {
  readonly prompt: string;
  readonly mode: "interactive" | "background" | "delegated";
}

export type WorkerRunStatus = "completed" | "failed" | "blocked";

export interface WorkerRunResult {
  readonly status: WorkerRunStatus;
  readonly finalSummary: string;
  readonly visibleResponse: string;
  readonly provider: string;
  readonly model?: string;
  readonly catalogVersion: string;
  readonly assignmentVersion: number;
  readonly workspaceId?: string;
  readonly touchedFiles: readonly string[];
  readonly toolTrace: readonly WorkerToolTrace[];
  readonly verificationResults: readonly WorkerVerificationResult[];
  readonly reviewFindings: readonly WorkerReviewFinding[];
  readonly artifacts: readonly WorkerArtifactMetadata[];
  readonly reason?: string;
}

export function createCatalogVersion(snapshot: {
  provider: string;
  model?: string;
  updatedAt?: number;
  stale: boolean;
  degraded: boolean;
}): string {
  return [
    snapshot.provider,
    snapshot.model ?? "default",
    snapshot.updatedAt ?? "unknown",
    snapshot.stale ? "stale" : "fresh",
    snapshot.degraded ? "degraded" : "healthy",
  ].join(":");
}
