/**
 * Agent Core v2 — OrchestratorPort: the bound-method surface V2AgentRunner drives.
 *
 * V2AgentRunner depends ONLY on this port + the four agent-core foundations (control,
 * events, model, runner seam). It NEVER imports the concrete Orchestrator — so there is no
 * cycle (this file imports only types already reachable from agent-core, exactly like
 * agent-runner.ts / model-gateway.ts). The Orchestrator implements this port in the
 * worker-route-flip increment by binding its private methods; until then
 * V2RunnerDeps.orchestratorPort stays `unknown` and run() narrows it to OrchestratorPort.
 *
 * Design rationale (3 decisions):
 *  1. The port is the SOLE bundle of v1 logic V2 drives that closes over Orchestrator `this`
 *     (provider router, session manager, metrics, config). Free functions
 *     (executeAndTrackTools, transitionPhase, mapVerdictToLoopAction, …) are imported directly
 *     by the spine — they do not need the port (no `this`). This keeps the port minimal and the
 *     cycle impossible.
 *  2. The provider call is the ONLY collapse point. The port does NOT expose silentStream to the
 *     spine — the spine calls gateway.call(...). The port's job around the model call is the
 *     NON-call gauntlet work: prepareIteration (produces the FallbackChain-selected provider),
 *     recordExecutionTrace, recordProviderUsage, saveBudgetExceededCheckpoint. The
 *     SilentStreamPort the gateway wraps is supplied at ModelGateway construction time, NOT here.
 *  3. Two methods collapse the entire verdict bridge: buildPolicySeed() and
 *     classifyFailureForVerdict(...). The spine assembles the clock/budget half of VerdictInput
 *     itself (it owns the RunClock/Budget); the port supplies the health/provider-failure half
 *     (it owns the IterationHealthTracker + the v1 failure-classification that decides `benign`).
 *
 * What is NOT here (imported directly by the spine — no `this`):
 *   - free helpers: executeAndTrackTools, refreshMemoryIfNeeded, runConsensusIfAvailable,
 *     pushContinuationMessages, MAX_TOKENS_CONTINUATION_GATE,
 *     buildPhasePromptSection, processReflectionPreamble, recordStepResultsAndCheckReflection,
 *     buildToolResultContentBlocks
 *   - agent-state: createInitialState, transitionPhase, canTransition,
 *     validateReflectionDecision, isEmptyProviderResponse
 *   - control plane: resolveRunBudgetPolicy, openRunClock, createFailureLedger,
 *     mapVerdictToLoopAction, ledger.verdict (the ledger instance is built by ControlPlane)
 *   - the model call: gateway.call(...) (V2RunnerDeps.gateway), whose SilentStreamPort the
 *     Orchestrator wires at gateway-construction time — NOT through this port.
 *
 * PURELY ADDITIVE: nothing in v1 imports this yet. It is the slot the Orchestrator fills in the
 * worker-route-flip increment (Part 3 of the design).
 */

import type { IAIProvider } from "../../agents/providers/provider.interface.js";
import type { MessageContent, ProviderResponse, ProviderServedBy } from "../../agents/providers/provider-core.interface.js";
import type { Attachment } from "../../channels/channel-messages.interface.js";
import type { AgentPhase, AgentState } from "../../agents/agent-state.js";
import type { ExecutionJournal } from "../../agents/autonomy/execution-journal.js";
import type {
  SupervisorAssignment,
  SupervisorExecutionStrategy,
} from "../../agents/orchestrator-supervisor-routing.js";
import type { IterationHealthTracker } from "../../agents/iteration-health-tracker.js";
import type { MemoryRefresher } from "../../agents/memory-refresher.js";
import type {
  WorkerArtifactMetadata,
  WorkerReviewFinding,
  WorkerToolTrace,
  WorkerUsageEvent,
  WorkerVerificationResult,
  WorkspaceLease,
} from "../../agents/supervisor/supervisor-types.js";
import type { TaskClassification } from "../routing/routing-types.js";
import type { PolicySeed } from "../control/policy.js";
import type { CancelReason } from "../control/cancel-reason.js";
import type { GatewayToolDefinition } from "../model/model-gateway.js";
import type { ParentRunScope, RunnerMode, TerminalStatus } from "./agent-runner.js";
import type { InstinctOwner } from "../engine/instinct-scope.js";

/** The runner-facing mode the port keys its mode-dependent dispatch on. */
export type RunnerModeLike = RunnerMode;

// ── Sub-result shapes the port returns (kept structural; mirror v1 internals) ──────────

/** Everything prepareIteration rebuilds for one step (gauntlet #2–#6, minus the call). */
export interface PreparedIteration {
  readonly executionStrategy: SupervisorExecutionStrategy;
  /** The system prompt: the same bytes on every step of a run (prepare-iteration.ts). */
  readonly activePrompt: string;
  /** What the step rebuilt, sent at the end of the last user turn and never stored (turn-context.ts). */
  readonly turnContext: string;
  readonly currentAssignment: SupervisorAssignment;
  /** The provider FallbackChain already selected — handed straight to gateway.call(). */
  readonly currentProvider: IAIProvider;
  readonly currentToolDefinitions: GatewayToolDefinition[];
  readonly currentToolNames: string[];
}

/** The per-run context the spine assembles ONCE in the prologue (gauntlet step C). */
export interface RunSetup {
  readonly systemPrompt: string;
  readonly session: { messages: unknown[] };
  readonly executionJournal: ExecutionJournal;
  readonly memoryRefresher: MemoryRefresher | null;
  readonly identityKey: string;
  readonly fallbackProvider: IAIProvider;
  /** The live IterationHealthTracker behind the FailureLedger's HealthCore adapter. */
  readonly iterationHealth: IterationHealthTracker;
  /** Read-only metrics handle id for recordMetricEnd at terminal. */
  readonly metricId: string;
  readonly enableGoalDetection: boolean;
  /** Step 0 / gap #6 — instinct insights retrieved in the prologue; the spine seeds these into the
   *  initial AgentState so the PLANNING prompt's "### Learned Patterns" block renders them (v1 parity:
   *  runBackgroundTask :3381). Absent/empty ⇒ no insights this run. */
  readonly learnedInsights?: readonly string[];
  /** Whose user-scoped instincts setup retrieved (instinctUserIdOf); lent to the run's sub-agents. */
  readonly instinctUserId?: string;
}

// ── The verdict-bridge contribution type (the load-bearing one) ────────────────────────

/**
 * The HEALTH/FAILURE half of VerdictInput, produced by the port from a provider failure.
 * The spine merges this with the CLOCK/BUDGET half it owns. On a SUCCESSFUL step the spine
 * uses the NO-FAILURE default ({ taskCancelReason:null, benign:false })
 * and calls port.recordHealthSuccess(provider) instead.
 */
export interface FailureVerdictContribution {
  /** Typed reason if the TASK token aborted because of this failure; else null. */
  readonly taskCancelReason: CancelReason | null;
  /** Whether the failure was benign (already recorded as such in the health tracker). */
  readonly benign: boolean;
}

export interface ClassifyFailureParams {
  readonly kind: "throw" | "empty";
  readonly provider: string;
  /** The thrown error (throw path). */
  readonly error?: unknown;
  /** The empty response (empty path). */
  readonly response?: ProviderResponse;
}

// ── Supporting param/result types (the exact shapes the impl binds) ────────────────────

export interface AgentRunSetupInput {
  readonly prompt: string;
  readonly chatId: string;
  readonly channelType: string;
  /** User + conversation identity for resolveIdentityKey — multi-user / cross-channel keying of
   *  sessions, profiles, and provider selection. Absent ⇒ falls back to the conversation scope. */
  readonly userId?: string;
  /** Whose user-scoped instincts setup retrieves when not `userId`'s (see AgentRunRequest). */
  readonly instinctOwner?: InstinctOwner;
  readonly conversationId?: string;
  /** Multimodal inputs — gap #3 builds a FRESH per-run session from these for worker/background
   *  (v1 parity: pre-Step5 runBackgroundTask — v1 @ a3de7d1 orchestrator.ts:3278-3289), so parallel runs on one chatId never collide. */
  readonly attachments?: readonly Attachment[];
  readonly userContent?: string | MessageContent[] | null;
  readonly mode: RunnerModeLike;
  readonly interactiveSession?: unknown;
  readonly assignedProvider?: string;
  readonly assignedModel?: string;
  readonly taskRunId?: string;
  readonly parentMetricId?: string;
  readonly onUsage?: (u: WorkerUsageEvent) => void;
  // Worker isolation + supervisor linkage. Threaded into the bound tool-turn's executeOptions +
  // the result projection; v1 scopes ONLY tools to the worktree (executeToolCalls computes
  // projectPath = options.workspaceLease?.path), never the session/systemPrompt.
  readonly workspaceLease?: WorkspaceLease;
  readonly workspaceLeaseRetained?: boolean;
  /** "none" = real-tree repair with no lease; the conformance guard does not apply (see AgentRunRequest). */
  readonly workspacePolicy?: "none";
  readonly goalContext?: { readonly rootId: string; readonly nodeId: string };
  /** Parent-episode monitor rollup scope (v1 parity: runBackgroundTask :3549-3565) — a worker
   *  carrying this joins the parent whole-goal episode instead of spraying a sibling workspace.
   *  MONITOR-only; identity/session unchanged. See AgentRunRequest.monitorScope. */
  readonly monitorScope?: string;
}

export interface PrepareIterationParams {
  readonly prompt: string;
  readonly identityKey: string;
  readonly agentState: AgentState;
  readonly executionJournal: ExecutionJournal;
  readonly systemPrompt: string;
  readonly fallbackProvider: IAIProvider;
  readonly toolTurnAffinity: SupervisorAssignment | null;
  readonly enableGoalDetection: boolean;
  readonly iterationHealth: IterationHealthTracker;
}

export interface RecordExecutionTraceParams {
  readonly chatId?: string;
  readonly identityKey: string;
  readonly assignment: SupervisorAssignment;
  readonly phase: "planning" | "executing" | "reflecting" | "replanning";
  readonly task: TaskClassification;
  readonly taskRunId?: string;
  readonly reason?: string;
}

export interface BudgetCheckpointParams {
  readonly taskId: string;
  readonly chatId: string;
  readonly userId?: string;
  /** Where the owner was talking: the resume replays the request there (PendingTaskCheckpoint). */
  readonly channelType?: string;
  readonly conversationId?: string;
  readonly lastUserMessage: string;
  /** OUTPUT tokens actually spent by the run at the stop. */
  readonly used: number;
  /** The OUTPUT-token cap the run was under (Infinity when it stopped on cost, not tokens). */
  readonly budget: number;
  /** Files the run already created/modified — the retry must not start cold. */
  readonly touchedFiles?: readonly string[];
}

/** Rolling per-epoch crash checkpoint (background continue path only). */
export interface EpochCheckpointParams {
  readonly taskId: string;
  readonly chatId: string;
  readonly userId?: string;
  readonly channelType?: string;
  readonly conversationId?: string;
  readonly lastUserMessage: string;
  readonly epoch: number;
  /** Files the epoch's successful mutation steps touched — the checkpoint's
   *  actual payload (the schema declared it; no writer populated it). */
  readonly touchedFiles?: readonly string[];
}

export interface DispatchReflectionParams {
  readonly mode: RunnerModeLike;
  readonly agentState: AgentState;
  readonly decision: "CONTINUE" | "REPLAN" | "DONE" | "DONE_WITH_SUGGESTIONS";
  readonly responseText: string | undefined;
  readonly chatId: string;
  readonly session: unknown;
  /** The run's scope, lent to a sub-agent the handler starts (loop recovery's delegate). */
  readonly runScope?: ParentRunScope;
}

export interface ReflectionDispatchResult {
  readonly agentState: AgentState;
  /** True when the dispatch resolved to a terminal DONE (→ spine emits run.ending + breaks). */
  readonly terminal: boolean;
  readonly reason?: string;
  /** The blocked turn asked something only a person can answer. */
  readonly awaitsAnswer?: boolean;
  /** step5-parity: true when the dispatched handler (verifier/loop-recovery interventions)
   *  converted the model's DONE into a continuation/replan — the spine must NOT break on the
   *  parse-time ledger "done" verdict in that case (v1's applyVerdict honored the handler). */
  readonly extendRequested?: boolean;
}

export interface ParseReflectionDecisionParams {
  readonly agentState: AgentState;
  readonly responseText: string | undefined;
  readonly providerName: string;
  readonly modelId?: string;
}

export interface ParsedReflectionDecision {
  readonly decision: "CONTINUE" | "REPLAN" | "DONE" | "DONE_WITH_SUGGESTIONS";
  /** True when a heuristic overrode the model's stated decision (DONE→CONTINUE / DONE→REPLAN). */
  readonly wasOverride: boolean;
}

export interface DispatchEndTurnParams {
  readonly mode: RunnerModeLike;
  readonly agentState: AgentState;
  readonly responseText: string | undefined;
  readonly chatId: string;
  readonly session: unknown;
  /** The run's scope, lent to a sub-agent the handler starts (loop recovery's delegate). */
  readonly runScope?: ParentRunScope;
}

export interface EndTurnDispatchResult {
  readonly agentState: AgentState;
  readonly finalText: string;
  /** step5-parity (closes "the one end-turn fidelity gap"): true when the handler converted a
   *  genuine end_turn into a continuation (verifier partial-closure/replan) — the handler already
   *  re-pushed the continuation gate onto the session; the spine continues instead of breaking. */
  readonly continueRun?: boolean;
  /** Set when the handler settled the turn as something other than a clean completion —
   *  a terminal_failure boundary (an honest "could not do it" report) settles "failed" so the
   *  task boundary can tell it apart from success. Absent = keep the spine's default. */
  readonly terminalStatus?: "failed" | "blocked";
  /** The blocked turn asked something only a person can answer. */
  readonly awaitsAnswer?: boolean;
}

export interface PlanPhaseParams {
  readonly mode: RunnerModeLike;
  readonly agentState: AgentState;
  readonly responseText: string | undefined;
  readonly providerName: string;
  readonly modelId?: string;
  readonly chatId: string;
  /** How many of the response's tool calls run. v1's plan-review gate fired only on a text-only
   *  PLANNING response (`response.toolCalls.length === 0`, orchestrator.ts ~5812); the port needs the count
   *  to replicate that guard (PlanPhaseParams otherwise carries only `responseText`). A write the
   *  phase refuses runs nothing, so it is not counted: counted, it skipped the review the user
   *  asked for (the spine's PhaseCallSplit.runnable, agent-core/engine/phase-write-access.ts). */
  readonly toolCallCount: number;
}

/**
 * Optional yield from the plan phase:
 *  - `show_plan`    — emit the plan + continue (in-loop plan presentation).
 *  - `ask_user`     — interactive emit+continue / background block.
 *  - `plan_review`  — (Step 3 / 3.5) interactive plan-review gate: present the plan + TERMINATE the
 *                     run (the user approves on the next message). The spine renders `visibleText`
 *                     once (as a `show_plan` event) and ends the run with a happy terminal reason.
 *  - `goal_handoff` — (Step 3 / 3.6) interactive goal-block detected: the goal was submitted to the
 *                     background task manager; render the ack `visibleText` once + TERMINATE the run
 *                     (so the goal does NOT also execute inline → no double-run).
 */
export type PlanPhaseYield =
  | { readonly kind: "show_plan"; readonly visibleText: string }
  | { readonly kind: "ask_user"; readonly question: string; readonly visibleText: string }
  | { readonly kind: "plan_review"; readonly visibleText: string }
  | { readonly kind: "goal_handoff"; readonly visibleText: string };

export interface PlanPhaseResult {
  readonly agentState: AgentState;
  readonly yield?: PlanPhaseYield;
}

export interface GoalDecompositionParams {
  readonly agentState: AgentState;
  readonly responseText: string | undefined;
  readonly chatId: string;
  /** The run's cancel signal; a cancelled run stops planning (TSK-16). */
  readonly signal?: AbortSignal;
}

export interface SynthesizedFinal {
  readonly text: string;
  readonly summary: string;
}

export interface ResultProjectionParams {
  readonly state: AgentState;
  readonly final: SynthesizedFinal;
  readonly toolTrace: readonly { toolName: string; toolCallId: string; success: boolean; resultText?: string }[];
  readonly touchedFiles: readonly string[];
  readonly status: TerminalStatus;
  readonly reason?: string;
  readonly usage?: WorkerUsageEvent;
  readonly cancelReason?: CancelReason;
}

export interface AgentRunResultProjection {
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
}

/** The tool-execution callback the spine threads into executeAndTrackTools (closes over `this`). */
export type ExecuteToolCallsFn = (...args: unknown[]) => Promise<unknown>;

export interface OrchestratorPort {
  // ════ Per-run setup (prologue; NOT per-iteration) ══════════════════════════════════
  /**
   * Assemble the whole per-run context the spine carries: system prompt, session, journal,
   * autonomy bundle, health tracker, metrics start. Wraps v1's buildSystemPromptWithContext +
   * createAutonomyBundle + metricsRecorder.startTask + createMemoryRefresher. The spine never
   * reaches into these; it threads the returned RunSetup through the loop.
   */
  setupRun(request: AgentRunSetupInput): Promise<RunSetup>;

  /**
   * Establish the v1-parity task-execution ALS scope around the ENTIRE run, so deep readers
   * (goal-decomposition taskRunId, artifact-eval identityKey) see the context v1 set inside
   * runBackgroundTask. The spine wraps its whole run in this; the port owns the scope because the
   * spine cannot import the orchestrator's AsyncLocalStorage. v2-only (Step 0 / gap #1).
   */
  withRunTaskContext<T>(input: AgentRunSetupInput, fn: () => Promise<T>): Promise<T>;

  /** The policy seed (v1 config defaults) for resolveRunBudgetPolicy. Read-only. */
  buildPolicySeed(): PolicySeed;

  // ════ Per-iteration prep (gauntlet #2–#6, minus the call) ══════════════════════════
  /**
   * Rebuild strategy, pinned assignment and tool defs, and the turn context: the phase section
   * (buildPhasePromptSection), role prompt and health-awareness, sent after the last user turn.
   * activePrompt is the run's system prompt, the same bytes on every step (turn-context.ts). The
   * currentProvider it returns is the one FallbackChain selected (task-aware build happens
   * INSIDE here).
   */
  prepareIteration(params: PrepareIterationParams): PreparedIteration;
  /** Test seam: the run context this port closes over (undefined before setupRun). */
  debugRunContext?: () => unknown;

  /** Session compaction (gauntlet #5). Puts back any mid-run recall it dropped (recall-ledger.ts). */
  maybeCompactSession(
    session: unknown,
    providerName: string,
    modelId?: string,
    systemPrompt?: string,
    /** JSON chars of the tool schemas this turn carries (they count against the window too). */
    toolChars?: number,
  ): void;

  /** Context-window trim for non-interactive (gauntlet #4). Puts back any mid-run recall it dropped (recall-ledger.ts). */
  trimContextWindow(session: { messages: unknown[] }, mode: "interactive" | "background"): void;

  // ════ Accounting / trace (gauntlet #8–#9) ══════════════════════════════════════════
  /** Execution trace record. */
  recordExecutionTrace(params: RecordExecutionTraceParams): void;

  /**
   * Success accounting. Threads provider usage into v1's recorder AND forwards to the
   * request.onUsage sink. `modelId` is the concrete model of the assignment that served
   * the turn — the budget DB's per-model attribution depends on it.
   */
  recordProviderUsage(
    providerName: string,
    usage: ProviderResponse["usage"] | undefined,
    modelId?: string,
  ): void;

  /**
   * audited 2026-09-02: tell the port which chain member actually served the turn
   * (ProviderResponse.servedBy) so every phase outcome and trace built from the
   * iteration's assignment is attributed to the server, not the router's pick.
   * Optional: ports without an assignment to annotate may omit it.
   */
  noteServedBy?(servedBy: ProviderServedBy | undefined): void;

  /** Persist the budget-exceeded checkpoint (gauntlet #9 stop path). */
  saveBudgetExceededCheckpoint(params: BudgetCheckpointParams): Promise<void>;

  /**
   * Persist the ROLLING per-epoch checkpoint on the background continue path.
   *
   * Only two writers existed before (budget_exceeded, manual_pause), so a hard
   * exit mid-epoch — provider outage killing the process, OOM, SIGKILL — left
   * NO checkpoint while startup recovery told the user the task "will continue
   * from the strongest checkpoint". Calling this at every continue-rollover
   * bounds crash loss to at most one epoch. Optional: ports without a
   * checkpoint store may omit it.
   */
  saveRollingCheckpoint?(params: EpochCheckpointParams): Promise<void>;

  // ════ THE verdict bridge — the health/failure half of VerdictInput ═════════════════
  /**
   * Build the FAILURE/HEALTH half of VerdictInput from a provider THROW or EMPTY response. The
   * single place v1's failure-classification (benign? provider-stall? typed CancelReason?) is
   * honored. Records the failure into the IterationHealthTracker (so the FailureLedger's
   * HealthCore adapter sees it) and returns the partial contribution the spine merges with its
   * clock/budget half. Returns INPUT, not a verdict — the ledger.verdict call stays in the spine
   * so there is exactly one gate site.
   */
  classifyFailureForVerdict(params: ClassifyFailureParams): FailureVerdictContribution;

  /** Record a REAL (non-probe) success into the health tracker — clears the failure run. */
  recordHealthSuccess(provider: string): void;

  // ════ Reflection + end-turn terminators (gauntlet #12c, #15, #16) ══════════════════
  /**
   * Parse the model's reflection preamble into {decision, wasOverride} — v1's
   * processReflectionPreamble verbatim. The spine calls this FIRST at a REFLECTING boundary, then
   * threads `decision` into dispatchReflection so the model's own DONE/REPLAN/CONTINUE drives the
   * boundary — not just the control-plane verdict. Side effects (journal + learning metrics) match
   * v1 exactly; the spine only consumes the returned decision.
   */
  parseReflectionDecision(params: ParseReflectionDecisionParams): Promise<ParsedReflectionDecision>;

  /**
   * Dispatch the reflection decision (DONE / REPLAN / CONTINUE) for the active mode. Returns the
   * new AgentState (handlers RETURN newState, never mutate — the loop is sole writer) plus
   * whether this is a terminal DONE. Visible-text side effects (sendMarkdown) are the port's
   * concern; the spine only consumes the returned state + terminal flag and emits the matching
   * event.
   */
  dispatchReflection(params: DispatchReflectionParams): Promise<ReflectionDispatchResult>;

  /**
   * Handle end_turn / no-tool terminal for the active mode (gauntlet #16). Returns the terminal
   * AgentState + the visible final text.
   */
  dispatchEndTurn(params: DispatchEndTurnParams): Promise<EndTurnDispatchResult>;

  /**
   * Plan-review / autonomous-plan transition (gauntlet #15). Returns new state + an optional
   * yield directive: show_plan (emit + continue) or ask_user (interactive: emit + continue;
   * background: yield "blocked"). The spine routes the yield directive through handleYield.
   */
  handlePlanPhase(params: PlanPhaseParams): Promise<PlanPhaseResult>;

  /** Goal detection in PLANNING (interactive only, gauntlet #13/#14). Returns new state. */
  decomposeGoalsIfPlanning(params: GoalDecompositionParams): Promise<AgentState>;

  // ════ Tool execution (gauntlet #18) ════════════════════════════════════════════════
  /**
   * The bound executeToolCalls closure threaded into the free executeAndTrackTools helper. Its
   * sixth positional argument is the spine's split of the turn's calls (PhaseCallSplit): only
   * the runnable calls run, and a refused one is answered in the session and nowhere else.
   */
  readonly executeToolCalls: ExecuteToolCallsFn;
  /**
   * The phase rule, as the orchestrator's tool-call gate applies it: whether a call of `toolName`
   * made in `phase` is refused. The spine splits each model turn's calls with it, once, before
   * anything reads them (agent-core/engine/phase-write-access.ts splitCallsByPhase).
   */
  phaseRefuses(toolName: string, phase: AgentPhase): boolean;

  // ════ Limits / config (read-only) ══════════════════════════════════════════════════
  getInteractiveIterationLimit(): number;
  getBackgroundEpochIterationLimit(): number;
  canAutoContinueBackgroundEpoch(completedEpochCount: number): boolean;
  /** Interactive counterpart — off unless the run was asked to work to a finish line. */
  canAutoContinueInteractiveEpoch(completedEpochCount: number): boolean;
  /**
   * GAP3 — replicate v1 runBackgroundTask's end-of-epoch side effects at the spine's background
   * epoch boundary (v1 @ a3de7d1 orchestrator.ts ~4587-4623). The spine's rollover was a bare `epoch++`, so on
   * a multi-epoch background run none of these fired: phase-outcome telemetry under-counted, the
   * taskPlanner's budget window never reset (planner drift), and the loop-detector amnesty never
   * fired (a healthy long task could trip loop-detection). NON-INTERACTIVE ONLY (interactive is a
   * single epoch — maxEpochs=1, no rollover). Called EXACTLY ONCE per epoch boundary:
   *  - `continued === true`  (auto-continue into the next epoch): records a "continued" phase
   *     outcome, persists execution memory, resets the planner budget window, and amnesties the
   *     loop detector IFF the epoch produced mutations (else preserves its accumulated state).
   *  - `continued === false` (epoch budget exhausted → the spine breaks): records a "blocked"
   *     phase outcome + persists execution memory (so telemetry/memory still fire on the stop path),
   *     and performs NONE of the continue-only resets.
   * Uses the SAME identityKey/executionJournal/taskPlanner/controlLoopTracker the run carries (from
   * runCtx) — never fresh ones. `agentState` supplies the phase + telemetry (v1 read `bgAgentState`).
   * The spine-local `consecutiveMaxTokens` reset on continue stays spine-side (a port cannot touch a
   * spine local).
   */
  onEpochRollover(continued: boolean, epoch: number, agentState: AgentState): Promise<void> | void;
  getLiveInteractiveTokenBudget(): number;
  /** The live output-token cap with the -1→∞ unbounded sentinel resolved — what a mid-task raise re-reads. */
  getLiveOutputTokenCap(): number;
  /**
   * 3.3 — render the SPECIFIC `token_budget_exceeded` notice (with {used, budget}) on the interactive
   * token-budget stop, v1 parity (runAgentLoop:5491). Called by the spine ONLY on an interactive
   * `budget-exhausted:tokens` terminal — instead of the generic `provider_abort`. The port renders
   * inline (it owns the cumulative-output counter + the session), exactly as v1 did in the loop body;
   * the checkpoint is already saved by the spine. `budget-exhausted:tokens` is in the interactive
   * skip-set so the resilience adapter does NOT also render an abort on top.
   *
   * A mid-task `/token` RAISE is now honored live via {@link onBudgetConfigChanged} — the interactive
   * run subscribes to runtime budget-config changes and raises its control-plane Budget cap in place,
   * so the per-iteration gate observes the new headroom on the next tick (no restart / re-seed).
   */
  renderInteractiveBudgetExceeded(): Promise<void>;

  /**
   * Subscribe to a runtime interactive budget-config change (the `/token` command / portal settings →
   * UnifiedBudgetManager.updateConfig). The listener fires on every change; the interactive runner
   * re-reads {@link buildPolicySeed}().outputTokenCap and raises its live Budget cap (raise-only).
   * Returns an unsubscribe function to call in the run's finally; a no-op unsubscribe when no budget
   * manager is wired. Interactive-only by the caller (background epochs seed their own caps per epoch).
   */
  onBudgetConfigChanged(listener: () => void): () => void;

  // ════ Intent ack (≤2s contract, §6) ════════════════════════════════════════════════
  /**
   * Fast-path intent classification for the ack contract. Resolves to a short summary; the spine
   * races it against a 2s fallback that derives the first clause of the prompt.
   */
  classifyIntent(prompt: string): Promise<string>;

  // ════ Terminal (gauntlet #23) ═══════════════════════════════════════════════════════
  /**
   * Assemble the terminal visible text from final state (KEEP synthesizeUserFacingResponse /
   * the v1 finalVisibleResponse assembly). Pure read of state + session transcript.
   *
   * `terminal` (GAP4) is the spine's terminal reason/status. On a control-plane VERDICT-STOP
   * (budget/timeout/persistent-failure/ask_user) the run breaks BEFORE any dispatch handler
   * appends a visible assistant message, so the transcript read-back is empty — without the
   * reason the impl falls back to a bare "Task completed." (a FALSE success). When the read-back
   * is empty the impl uses `terminal.reason` to surface the real (localized) stop reason instead.
   */
  synthesizeFinal(
    state: AgentState,
    mode: RunnerModeLike,
    terminal?: { readonly reason?: string; readonly status?: TerminalStatus },
  ): SynthesizedFinal;

  /**
   * Durably persist the terminal state (execution memory + journal snapshot + recordMetricEnd).
   * The fire-and-forget-with-barrier target: kicked at run.ending, JOINED at the terminal.
   * `cancelReason` (when present) is the task token's typed reason; a BENIGN cancel (e.g. a mid-run
   * user /cancel) makes the impl record the metric as a non-COMPLETE terminal (v1 parity — a cancel
   * must never be counted as a successful completion in metrics/learning).
   */
  persistTerminal(
    state: AgentState,
    setup: RunSetup,
    cancelReason?: CancelReason,
    /** The spine's REAL terminal status ("failed" when the run threw before finalizing) — the
     *  join-settle parity source (v1 read finalStatus, :4884); AgentState.phase never reaches
     *  COMPLETE in production, so it must NOT be derived from the state. */
    terminalStatus?: TerminalStatus,
    /** The spine's terminal reason ("max-iterations", "epoch-budget-exhausted", a verdict label…)
     *  so the recorded metric can distinguish a budget-stopped run (partial) from a completion. */
    terminalReason?: string,
  ): Promise<void>;

  /**
   * Project the terminal state + collected effects into the structured AgentRunResult fields the
   * worker path needs. Replaces __workerCollector: the spine accumulates the trace as events fly;
   * this turns the final state + accumulated trace into the result by value. Pure.
   */
  buildResultProjection(params: ResultProjectionParams): AgentRunResultProjection;
}
