/**
 * Agent Core v2 — the OrchestratorPort assembly (relocation Step 9, FINAL; blueprint:
 * project_v2_engine_relocation). createAgentCorePort wires the relocated engine methods + the few
 * shell-owned callbacks into the OrchestratorPort object the V2AgentRunner drives, and builds the
 * shared per-run FailureLedger tracker (runHealth/runHealthAdapter — the SAME instance threaded into
 * BOTH createHealthCore and setupRun's runCtx; the v2-background-livelock fix). Moved VERBATIM from
 * orchestrator.ts. The AgentEngine's own facade methods are called directly (engine.X); the shell
 * residue (buildTaskAwareProvider / maybeCompactSession / saveBudgetExceededCheckpoint /
 * withTaskExecutionContext / portOnEpochRollover / recordInRunTrajectoryCredit /
 * mapTerminalReasonToMessageKey / createGateway) is injected via PortDeps.
 *
 * Import rule (cycle safety): AgentEngine is a TYPE-only import (erased) — no runtime cycle with
 * agent-engine.ts, which imports createAgentCorePort as a value.
 */

import { getLoggerSafe } from "../../utils/logger.js";
import { noteRunResult } from "../../agents/providers/selection/model-verdicts.js";
import { runEvidence } from "../../agents/providers/selection/run-evidence.js";
import type { TaskAwareOptions } from "../../agents/providers/selection/task-aware-provider.js";
import type { AgentEngine } from "./agent-engine.js";
import type { ToolTurnDeps } from "./tool-turn.js";
import type { EngineRunContext } from "./engine-deps.js";
import { IterationHealthTracker } from "../../agents/iteration-health-tracker.js";
import { IterationHealthCoreAdapter } from "../control/iteration-health-core-adapter.js";
import { AgentPhase } from "../../agents/agent-state.js";
import type { AgentState, StepResult } from "../../agents/agent-state.js";
import type { Session } from "../../agents/orchestrator-session-manager.js";
import type { MessageContent } from "../../agents/providers/provider-core.interface.js";
import type { IAIProvider } from "../../agents/providers/provider.interface.js";
import type { TaskClassification } from "../routing/routing-types.js";
import { resolveIdentityKey } from "../../agents/orchestrator-text-utils.js";
import { randomUUID } from "node:crypto";
import { firstClause } from "../../agents/orchestrator-loop-shared.js";
import { getResilienceMessage, type MessageKey } from "../../agents/resilience-messages.js";
import { terminalKeyOf } from "../../agents/autonomy/terminal-outcome.js";
import type { ModelGateway } from "../model/model-gateway.js";
import type { PolicySeed } from "../control/policy.js";
import type { HealthCore } from "../control/failure-ledger.js";
import { isBenign, type CancelReason } from "../control/index.js";
import { runBudget } from "../control/budget-scope.js";
import type { TerminalStatus } from "../runner/index.js";
import type {
  OrchestratorPort,
  AgentRunSetupInput,
  RunSetup as PortRunSetup,
  PrepareIterationParams,
  PreparedIteration as PortPreparedIteration,
  ClassifyFailureParams,
  FailureVerdictContribution,
  DispatchReflectionParams,
  ReflectionDispatchResult,
  DispatchEndTurnParams,
  EndTurnDispatchResult,
  ParseReflectionDecisionParams,
  ParsedReflectionDecision,
  PlanPhaseParams,
  PlanPhaseResult,
  ResultProjectionParams,
  AgentRunResultProjection,
  SynthesizedFinal,
  ExecuteToolCallsFn,
} from "../runner/orchestrator-port.js";
import { instinctScopeKey } from "./instinct-scope.js";
import { restrictToProgressTools } from "../../agents/autonomy/control-loop-tracker.js";
import { isNodeScopedTask, selectNodeTools } from "../../agents/autonomy/node-tool-offer.js";

/** Runs whose narrowed node offer has been logged (one line per run, not per turn). */
const nodeOfferLogged = new WeakSet<object>();
import { getLogger } from "../../utils/logger.js";

/** The shell residue the port assembly injects (the engine facade methods are called directly). */
export interface PortDeps extends ToolTurnDeps {
  /**
   * audited 2026-09-02: settle the goal tree this run decomposed. Interactive
   * trees were upserted 'executing' at decomposition and never given a terminal
   * status, so pruneOldTrees could never reclaim them and getInterruptedTrees
   * reported finished turns as interrupted work.
   */
  settleGoalTree(conversationScope: string, status: TerminalStatus): void;
  buildTaskAwareProvider(
    primaryName: string,
    task?: TaskClassification,
    phase?: string,
    options?: TaskAwareOptions,
  ): IAIProvider | null;
  maybeCompactSession(session: Session, providerName: string, modelId?: string, systemPrompt?: string, toolChars?: number): void;
  saveBudgetExceededCheckpoint(params: {
    taskId: string;
    chatId: string;
    lastUserMessage: string;
    used: number;
    budget: number;
  }): Promise<void>;
  saveRollingCheckpoint(params: {
    taskId: string;
    chatId: string;
    userId?: string;
    lastUserMessage: string;
    epoch: number;
    touchedFiles?: readonly string[];
  }): Promise<void>;
  /** Drop the checkpoint a finished run saved. Absent without a checkpoint store. */
  clearRunCheckpoint?(taskId: string): Promise<void>;
  withTaskExecutionContext<T>(
    context: { chatId: string; conversationId?: string; userId?: string; identityKey: string; taskRunId: string; delegated?: boolean },
    run: () => Promise<T>,
  ): Promise<T>;
  portOnEpochRollover(continued: boolean, epoch: number, agentState: AgentState, runCtx: EngineRunContext): void;
  recordInRunTrajectoryCredit(params: {
    chatId: string;
    sessionId: string;
    taskDescription: string;
    success: boolean;
    finalOutput?: string;
    stepResults: readonly StepResult[];
  }): void;
  mapTerminalReasonToMessageKey(reason: string | undefined, status: TerminalStatus | undefined): MessageKey | undefined;
  createGateway(): ModelGateway;
  /** The tool-call gate's phase rule (the orchestrator's phaseRefuses); the port hands it to the spine. */
  phaseRefuses(toolName: string, phase: AgentPhase): boolean;
}

/**
 * Extract the text from a visible assistant message. The interactive path always has a plain string,
 * but a worker/background answer can be `MessageContent[]`; in that case join ONLY the `text` blocks
 * (a final answer must not leak serialized tool_use/tool_result/image blocks). Returns "" when there
 * is no genuine text to surface. Moved VERBATIM from orchestrator.ts.
 */
function extractAssistantText(content: string | MessageContent[] | null | undefined): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .filter((block): block is Extract<MessageContent, { type: "text" }> => block.type === "text")
    .map((block) => block.text)
    .join("\n");
}

export function createAgentCorePort(
  engine: AgentEngine,
  deps: PortDeps,
): {
    port: OrchestratorPort;
    gateway: ModelGateway;
    seed: PolicySeed;
    createHealthCore: () => HealthCore;
  } {
    // The closure cell the runCtx-bound methods read lazily. setupRun populates it before the
    // first per-iteration call; the spine never touches it.
    const cell: { ctx: EngineRunContext | undefined } = { ctx: undefined };
    let rolledCheckpointId: string | undefined;
    const ctx = (): EngineRunContext => {
      if (!cell.ctx) throw new Error("AgentCorePort: setupRun must run before this method");
      return cell.ctx;
    };

    // BUG FIX (v2 background livelock): the FailureLedger's health core (createHealthCore, consumed by
    // controlPlane.openRun) MUST be the SAME IterationHealthTracker the spine records into via the port
    // (runCtx.iterationHealth/healthAdapter). openRun runs BEFORE setupRun builds runCtx, so the shared
    // per-run instance is created HERE and threaded into BOTH. Without this the ledger read a permanently
    // EMPTY tracker → rule 5 (5-consecutive-failure abort), rule 7 (ask_user), and the stale-failure
    // retry were ALL dead → background runs LIVELOCKED under persistent provider failure instead of
    // aborting (v1 aborted via a task-scoped consecutiveProviderFailures). One run = one port = one tracker.
    const runHealth = new IterationHealthTracker();
    const runHealthAdapter = new IterationHealthCoreAdapter(runHealth, "");

    const portImpl: OrchestratorPort = {
      // ── A. setup / seed ──────────────────────────────────────────────────────────────────
      setupRun: async (request: AgentRunSetupInput): Promise<PortRunSetup> => {
        const built = await engine.setupAgentCoreRun(request, runHealth, runHealthAdapter);
        cell.ctx = built.runCtx;
        return built.setup;
      },
      // Step 0 / gap #1 — wrap the v2 run in v1's task-execution ALS scope (mirrors runBackgroundTask
      // :3214-3225). Resolves the SAME ctx v1 builds {chatId, conversationId, userId, identityKey,
      // taskRunId}; the per-run readers (decomposeGoalsIfPlanning taskRunId, recordEvaluation
      // identityKey) then see it instead of `undefined`. taskRunId mirrors v1's fallback chain.
      withRunTaskContext: <T>(input: AgentRunSetupInput, fn: () => Promise<T>): Promise<T> => {
        const identityKey = resolveIdentityKey(
          input.chatId,
          input.userId,
          input.conversationId,
          deps.userProfileStore,
          input.channelType,
        );
        const taskRunId =
          input.taskRunId?.trim() ||
          deps.getTaskExecutionContext()?.taskRunId ||
          `taskrun_${randomUUID()}`; // v1-parity token (runBackgroundTask :3218 / handleMessage :3059)
        return deps.withTaskExecutionContext(
          {
            chatId: input.chatId,
            conversationId: input.conversationId,
            userId: input.userId,
            identityKey,
            taskRunId,
            delegated: input.mode === "supervisor-node" || undefined,
          },
          fn,
        );
      },
      buildPolicySeed: () => engine.buildPolicySeed(),
      // Test seam: the run context this port closes over (undefined before setupRun).
      debugRunContext: () => cell.ctx,

      // ── B. per-iteration prep ────────────────────────────────────────────────────────────
      prepareIteration: (params: PrepareIterationParams): PortPreparedIteration => {
        let prepared = engine.prepareIteration({
          prompt: params.prompt,
          identityKey: params.identityKey,
          agentState: params.agentState,
          executionJournal: params.executionJournal,
          // The run's prompt as setupRun built it (runCtx.systemPrompt). It no longer changes
          // mid-run: STEP G's memory refresh appends its recall to the history instead, so the
          // prompt stays the same bytes for the provider's prefix cache (turn-context.ts).
          systemPrompt: ctx().systemPrompt,
          fallbackProvider: params.fallbackProvider,
          toolTurnAffinity: params.toolTurnAffinity,
          enableGoalDetection: params.enableGoalDetection,
          iterationHealth: params.iterationHealth,
          // step5-parity: the supervisor provider pin (all roles on the pinned provider+model).
          fixedExecutionStrategy: ctx().fixedExecutionStrategy,
        });
        // ADAPT: capture the last strategy/assignment/toolNames so the handler contexts can read
        // them (they are loop-locals in v1; here the port threads them through runCtx).
        const c = ctx();
        if (c.restrictToProgressTools) {
          // One turn with nothing left to read (see restrictToProgressTools).
          c.restrictToProgressTools = false;
          const restricted = restrictToProgressTools(prepared.currentToolDefinitions);
          getLogger().warn("Tool list restricted to progress tools for one turn after repeated read-only streaks", {
            chatId: c.chatId,
            offered: restricted.map((t) => t.name),
          });
          prepared = { ...prepared, currentToolDefinitions: restricted, currentToolNames: restricted.map((t) => t.name) };
        }
        // NODE-SCOPED OFFER. A plan node's worker sees the tools its task
        // names, their families, and the core — not the whole registry
        // (measured 2026-09-10 14:34: 106 tools, 73 352 chars of schema on
        // every turn). Execution still resolves from the full registry, so a
        // tool the model names anyway runs. Logged once per run.
        if (isNodeScopedTask(params.agentState.taskDescription)) {
          const offer = selectNodeTools(params.agentState.taskDescription, prepared.currentToolDefinitions);
          if (offer.narrowed) {
            if (!nodeOfferLogged.has(c)) {
              nodeOfferLogged.add(c);
              getLogger().info("Node tool offer narrowed to what the node names", {
                chatId: c.chatId,
                named: offer.named,
                offered: offer.offered.length,
                withheld: offer.withheld,
              });
            }
            prepared = { ...prepared, currentToolDefinitions: offer.offered, currentToolNames: offer.offered.map((t) => t.name) };
          }
        }
        c.executionStrategy = prepared.executionStrategy;
        c.lastAssignment = prepared.currentAssignment;
        c.lastToolNames = prepared.currentToolNames;
        // RAW provider capabilities (v1 parity :4705 — v1 reads capabilities off the unwrapped
        // assignment provider even though the CALL goes through the resilient wrap below).
        c.lastProviderCapabilities = prepared.currentProvider.capabilities;
        // v1 parity (deletion-map risk catch): BOTH v1 loops wrap the assignment provider with
        // buildTaskAwareProvider before the LLM call (:3980 background / :5561 interactive) — a
        // router-ranked multi-provider resilient chain (primary first), honoring a hard pin or a
        // supervisor node pin via `pinned`. The spine consumed prepared.currentProvider RAW, silently
        // dropping the in-call fallback chain on the now-default v2 path. Wrap here so every
        // gateway call gets the identical resilient provider v1 used.
        const resilientProvider =
          deps.buildTaskAwareProvider(
            prepared.currentAssignment.providerName,
            prepared.executionStrategy.task,
            params.agentState.phase,
            {
              modelId: prepared.currentAssignment.modelId,
              identityKey: params.identityKey,
              // The PIN, not "one provider in the strategy": a soft preference that routed every
              // role to one provider must still fail over within the turn.
              pinned: prepared.executionStrategy.providerPinned === true,
              substitution: prepared.currentAssignment.substitution,
            },
          ) ?? prepared.currentProvider;
        return { ...prepared, currentProvider: resilientProvider } as PortPreparedIteration; // currentToolDefinitions is GatewayToolDefinition[]
      },
      // Both drop turns from the head of the history; what a memory refresh recalled into a dropped
      // turn goes back on the turn about to be sent (recall-ledger.ts).
      maybeCompactSession: (session, providerName, modelId, systemPrompt, toolChars) => {
        deps.maybeCompactSession(session as Session, providerName, modelId, systemPrompt, toolChars);
        ctx().recallLedger.restore((session as Session).messages);
      },
      trimContextWindow: (session, mode) => {
        engine.trimContextWindowForRun(session as unknown as Session, mode, ctx());
        ctx().recallLedger.restore((session as unknown as Session).messages);
      },

      // ── C. accounting / trace ──────────────────────────────────────────────────────────────
      recordExecutionTrace: (params) =>
        engine.recordExecutionTrace({
          chatId: params.chatId,
          identityKey: params.identityKey,
          assignment: params.assignment,
          phase: params.phase,
          task: params.task,
          taskRunId: params.taskRunId,
          reason: params.reason,
        }),
      recordProviderUsage: (providerName, usage, modelId) => {
        const c = ctx();
        engine.recordProviderUsage(providerName, usage, c.onUsage, modelId); // CURRY onUsage
        c.cumulativeOutputTokens += usage?.outputTokens ?? 0; // 3.3: feed the interactive budget gate (output-only)
      },
      // audited 2026-09-02: every handler context reads runCtx.lastAssignment for its phase
      // outcomes; stamp the member that served this turn on it so those outcomes are
      // attributed to the server, not the router's pick. lastAssignment is re-set from
      // prepareIteration each step, so a stamp never outlives its turn.
      noteServedBy: (servedBy) => {
        const c = ctx();
        if (c.lastAssignment) c.lastAssignment = { ...c.lastAssignment, servedBy };
      },
      saveBudgetExceededCheckpoint: (params) => deps.saveBudgetExceededCheckpoint(params),
      saveRollingCheckpoint: (params) => {
        rolledCheckpointId = params.taskId;
        return deps.saveRollingCheckpoint(params);
      },

      // ── D. the verdict bridge (ADAPT: record into tracker, RETURN INPUT, no verdict) ─────────
      classifyFailureForVerdict: (params: ClassifyFailureParams): FailureVerdictContribution =>
        engine.classifyAgentCoreFailure(params, ctx()),
      recordHealthSuccess: (_provider: string) => {
        // v1 success pair: the ledger half (bgFailureLedger.recordSuccess(provider,"real")) is the
        // spine's concern; the port owns the tracker half. Through the ADAPTER (the ledger's
        // HealthCore), not the raw tracker: only the adapter resets the backoff it replays, and
        // the failure half (classifyAgentCoreFailure) already records through it.
        ctx().healthAdapter.recordSuccess();
      },

      // ── E. reflection + end-turn (COMPOSE handler + ADAPT union→DTO) ─────────────────────────
      dispatchReflection: (params: DispatchReflectionParams): Promise<ReflectionDispatchResult> =>
        engine.portDispatchReflection(params, ctx()),
      parseReflectionDecision: (
        params: ParseReflectionDecisionParams,
      ): Promise<ParsedReflectionDecision> => engine.portParseReflectionDecision(params, ctx()),
      dispatchEndTurn: (params: DispatchEndTurnParams): Promise<EndTurnDispatchResult> =>
        engine.portDispatchEndTurn(params, ctx()),
      handlePlanPhase: (params: PlanPhaseParams): Promise<PlanPhaseResult> =>
        engine.portHandlePlanPhase(params, ctx()),
      decomposeGoalsIfPlanning: async (params) => {
        // H2: once-per-run guard (rationale on EngineRunContext.goalsDecomposed).
        const c = ctx();
        if (c.goalsDecomposed) return params.agentState;
        // A run that IS a node of an existing plan does not plan again — and
        // does not claim the once-per-run flag: review 2026-09-08 (880e2977)
        // showed that flag makes the run's finally settle the tree under its
        // conversation scope, which for a worker is the PARENT's persisted
        // tree — settled "completed" by the first node to finish.
        // Measured in a live campaign: sub-goal workers each started in
        // PLANNING and re-decomposed their own task text into a fresh tree
        // under a new root, costing minutes per worker, and each new tree
        // overwrote the parent's entry in activeGoalTrees. The parent planner
        // already decided this node's shape; the worker executes it.
        if (c.realTreeRun) {
          // One agent on the real tree: no plan, no nodes (see EngineRunContext.realTreeRun).
          getLoggerSafe().info("Real-tree run skips goal decomposition — one agent, no plan", {
            chatId: params.chatId,
          });
          return params.agentState;
        }
        if (c.goalContext) {
          getLoggerSafe().info("Sub-goal worker skips goal decomposition — it is a node of an existing plan", {
            chatId: params.chatId,
            rootId: c.goalContext.rootId,
            nodeId: c.goalContext.nodeId,
          });
          return params.agentState;
        }
        c.goalsDecomposed = true;
        return deps.runProactiveGoalDecomposition({
          // SCOPE-KEY ALIGNMENT (BUG#1 P2 HIGH): key the decomposition off the RESOLVED conversation
          // scope, not the raw chatId. The monitor episode + stepBatch + requestStart/End all key off
          // resolveConversationScope(chatId, conversationId) (= runCtx.conversationScope), and
          // activeGoalTrees cleanup deletes by session.conversationScope (also resolved). Passing raw
          // chatId here flipped monitorLifecycle.goalDecomposed's dagKind on a DIFFERENT map entry than
          // stepBatch reads → on the web channel (conversationId=profileId≠chatId) the goal-tree
          // suppression missed and the plain-loop step DAG collided with the goal tree. It ALSO leaked
          // the tree (set by chatId, deleted by resolved scope). runCtx already carries the resolved
          // scope (used for joinEpisodeEnd at :377).
          conversationScope: c.conversationScope ?? params.chatId,
          userMessage: deps.sessionManager.extractLastUserMessage(c.session),
          chatId: params.chatId,
          session: c.session,
          agentState: params.agentState,
          signal: params.signal,
          // The plan's calls are this run's spend, billed like its model turns (task #67).
          onUsage: c.onUsage,
        });
      },

      // ── F. tool execution (the bound FULL TOOL TURN; see portExecuteToolTurn) ────────────────
      executeToolCalls: (async (...args: unknown[]) =>
        engine.portExecuteToolTurn(args, ctx())) as ExecuteToolCallsFn,
      phaseRefuses: (toolName, phase) => deps.phaseRefuses(toolName, phase),

      // ── G. limits / config (1:1) ─────────────────────────────────────────────────────────────
      getInteractiveIterationLimit: () => engine.getInteractiveIterationLimit(),
      getBackgroundEpochIterationLimit: () => engine.getBackgroundEpochIterationLimit(),
      canAutoContinueBackgroundEpoch: (n) => engine.canAutoContinueBackgroundEpoch(n),
      canAutoContinueInteractiveEpoch: (n) => engine.canAutoContinueInteractiveEpoch(n),
      onEpochRollover: (continued, epoch, agentState) =>
        deps.portOnEpochRollover(continued, epoch, agentState, ctx()),
      getLiveInteractiveTokenBudget: () => engine.getLiveInteractiveTokenBudget(),
      getLiveOutputTokenCap: () => engine.getLiveOutputTokenCap(),
      renderInteractiveBudgetExceeded: () => {
        // The gate stopped on the run's Budget, which every call of the run debits — decomposition,
        // reviews and consensus as well as model turns (task #87): the notice reports that spend.
        const c = ctx();
        c.cumulativeOutputTokens = runBudget()?.spentOutputTokens() ?? c.cumulativeOutputTokens;
        return engine.portRenderInteractiveBudgetExceeded(c);
      },
      // Mid-task /token raise: bridge the run to UnifiedBudgetManager config changes (no-op when unwired).
      onBudgetConfigChanged: (listener) =>
        deps.unifiedBudgetManager()?.onConfigUpdated?.(listener) ?? (() => {}),

      // ── H. GAP: classifyIntent → mirror the spine's first-clause fallback ────────────────────
      classifyIntent: async (prompt: string) => firstClause(prompt),

      // ── Terminal ─────────────────────────────────────────────────────────────────────────────
      synthesizeFinal: (_state: AgentState, _mode, terminal): SynthesizedFinal => {
        // GAP: PURE read of the already-synthesized transcript (synthesizeUserFacingResponse is
        // async+impure and would re-bill; the visible text was assembled by the dispatch handlers).
        const c = ctx();
        const transcript = deps.sessionManager.getVisibleTranscript(c.session);
        const lastVisible = [...transcript].reverse().find((m) => m.role === "assistant");
        // GAP4: extract the text from the last visible assistant message — handle BOTH a plain
        // string AND structured/multimodal MessageContent[] (join the text blocks; ignore image/
        // tool blocks). The interactive path always has a string here (dispatch → markdown).
        const readBack = extractAssistantText(lastVisible?.content).trim();
        if (readBack) return { text: readBack, summary: readBack }; // happy path — verbatim, no regress.
        // No visible read-back. This is the VERDICT-STOP terminal shape (budget/timeout/persistent
        // failure/ask_user broke epochLoop BEFORE any dispatch handler appended a visible message),
        // OR a genuinely clean completion that emitted no text. A bare "Task completed." on a STOP is
        // a FALSE success → surface the real, localized stop reason instead (GAP4). Only a clean
        // terminal (done/end_turn/plan-review/goal-handoff/benign-cancel) keeps the neutral fallback.
        const messageKey = deps.mapTerminalReasonToMessageKey(terminal?.reason, terminal?.status);
        if (messageKey) {
          // Language: worker/background sets profileLanguage=undefined → defaults to this.defaultLanguage
          // (EN unless configured) — matches portRenderInteractiveBudgetExceeded's resolution. The
          // interactive path never reaches here (it has a read-back via dispatch).
          const language = (c.profileLanguage ?? deps.defaultLanguage) as string;
          const text = getResilienceMessage(messageKey, language);
          return { text, summary: text };
        }
        const text = "Task completed.";
        return { text, summary: text };
      },
      persistTerminal: async (
        state: AgentState,
        _setup,
        cancelReason?: CancelReason,
        terminalStatus?: TerminalStatus,
        terminalReason?: string,
      ) => {
        const c = ctx();
        // A BENIGN cancel (mid-run user /cancel, daemon winddown, …) must NOT be recorded as a
        // successful completion — that polluted metrics + the learning signal. v1 recorded the
        // terminal phase (its catch transitioned to FAILED on the `signal.aborted` re-throw, so the
        // finally recorded FAILED, never COMPLETE).
        const cancelled = cancelReason !== undefined && isBenign(cancelReason);
        // audited 2026-09-02: this recorded AgentPhase.COMPLETE for EVERY non-cancel terminal and a
        // literal hitMaxIterations:false, so a run that ended on a failing verdict, a blocked
        // milestone, or an exhausted iteration budget was booked as completion_status "success"
        // (metrics CLI, daemon digest, learning-stats all read it) and "partial" was unreachable.
        // The spine's real terminal status and reason — already in scope for joinEpisodeEnd
        // below — now decide the recorded phase and the iteration-budget flag.
        const failedVerdict = terminalStatus === "failed" || terminalStatus === "blocked";
        const terminatedByIterationBudget =
          terminalReason === "max-iterations" || terminalReason === "epoch-budget-exhausted";
        // audited 2026-09-02: terminalStatus "completed" is NOT proof of a completion. The spine
        // also carries it for runs an arbiter cut short — every graceful ledger stop (token/cost
        // budget, wall-clock hard timeout, task inactivity, a spent provider-stall budget) and the
        // interactive max-tokens runaway abort — because flipping the TASK terminal there would
        // change how background-executor settles a live campaign task. The METRIC is under no such
        // constraint, and booking a cut-short run COMPLETE is what still let the metrics CLI, the
        // daemon digest and learning-stats count those runs as completion_status "success".
        // An interactive reflection that settled blocked or had its write refused, and the
        // interactive iteration budget, keep "completed" too; a hand-kept list of arbiter reasons
        // missed them, and each such run was booked a clean success with a step row replay offers
        // as one. The terminal key reads every reason the spine writes, from the table the task's
        // verification already uses; a reason it does not recognize, with a clean status, still
        // reads "done", so nothing outside that closed table is recorded differently.
        const endedDone = terminalKeyOf(terminalReason, terminalStatus) === "done";
        // The run's outcome, read from the spine's typed terminal. AgentState.phase never reaches
        // COMPLETE in production, so it cannot answer this; one value feeds the metric, the
        // recorded trajectory and the instinct-credit settle so they cannot disagree about a run.
        const runSucceeded = !cancelled && !failedVerdict && endedDone;
        try {
        // A rolled-over run that finished its work has nothing left to replay: the row it
        // saved would otherwise answer a later "continue". Every other ending keeps it.
        if (runSucceeded && rolledCheckpointId !== undefined) {
          await deps.clearRunCheckpoint?.(rolledCheckpointId)?.catch((error: unknown) => {
            getLoggerSafe().warn("Checkpoint of a finished run could not be cleared", { chatId: c.chatId, error: String(error) });
          });
        }
        engine.recordMetricEnd(c.metricId, {
          agentPhase: runSucceeded ? AgentPhase.COMPLETE : AgentPhase.FAILED,
          iterations: state.iteration,
          toolCallCount: state.stepResults.length,
          hitMaxIterations: terminatedByIterationBudget,
          terminatedByIterationBudget,
        });
        // Step 3 / gap #6 — execution-journal continuity (v1 parity: runAgentLoop finally :6061-6062,
        // runBackgroundTask finally :4509-4510). v1 wrote the journal to execution memory + snapshotted
        // it onto the session on every terminal path; the v2 prologue READS session.lastJournalSnapshot
        // (setupAgentCoreRun) as previousJournalSnapshot for cross-turn continuity, so WITHOUT this
        // write-back every v2 turn after the first reads a stale snapshot — silent multi-turn memory
        // corruption. Runs on the same normal-terminal path as persistSessionToMemory below (v2 failures
        // are verdicts, not throws, so this covers every path the spine actually takes).
        deps.sessionManager.persistExecutionMemory(c.identityKey, c.executionJournal);
        c.session.lastJournalSnapshot = c.executionJournal.snapshot();
        await deps.sessionManager.persistSessionToMemory(
          c.chatId,
          deps.sessionManager.getVisibleTranscript(c.session),
          true,
          undefined,
          { userId: c.memoryOwnerId },
        );
        // The run's step-bearing trajectory, plus Issue #22 (SIBLING A) credit when that flag is on.
        // MUST run BEFORE the currentSessionInstinctIds.delete below (the participating set is read
        // inside). A failed, blocked or cut-short run is recorded as a failure with no reinforcement.
        // A benign cancel (a user /cancel, a winddown, a sibling that already won) is not recorded:
        // the run never reached an outcome of its own, and booked as a failure it became a replay
        // "avoid repeating" warning for a task that never failed. (#22's sole writer under flag-on —
        // the route-level endTask record is suppressed when the flag is on; see endTask's
        // suppressTrajectoryRecord.) A learning write that throws must not skip the teardown below.
        if (!cancelled) {
          try {
            deps.recordInRunTrajectoryCredit({
              chatId: c.chatId,
              sessionId: c.chatId,
              taskDescription: state.taskDescription,
              success: runSucceeded,
              stepResults: state.stepResults,
            });
          } catch (error) {
            getLoggerSafe().warn("In-run trajectory record failed", {
              chatId: c.chatId,
              error: error instanceof Error ? error.message : String(error),
            });
          }
        }
        // audited 2026-09-02: the tree decomposed by THIS run (goalsDecomposed
        // is the once-per-run guard above) gets the run's real terminal status;
        // a benign cancel settles failed, as the metric above does. Trees a
        // "resume" reply placed in activeGoalTrees are not this run's to settle.
        if (c.goalsDecomposed) {
          deps.settleGoalTree(
            c.conversationScope ?? c.chatId,
            cancelled ? "failed" : (terminalStatus ?? "completed"),
          );
        }
        // GAP1 teardown — symmetric to v1's runAgentLoop finally (:6232-6234): clear the per-session
        // instinct IDs so a later, unrelated emitToolResult on this chatId cannot mis-attribute to a
        // prior run's instincts, and prevent the Map growing unbounded. Runs from the spine's finally
        // on EVERY exit (happy or throw), exactly once per run.
        // audited 2026-09-02: this run's set, not the chat's — a sibling wave
        // node finishing first used to delete the set its siblings were still
        // being attributed to.
        // LRN-20b: a background run's answer is sent after this, by the task
        // system; its footer and attribution are staged first, while the run's
        // instinct set is still here to read.
        deps.settleRunResponse?.(c.chatId, c.toolExecMode);
        deps.currentSessionInstinctIds.delete(
          instinctScopeKey(c.chatId, deps.getTaskExecutionContext()?.taskRunId),
        );
        // audited 2026-09-02: the pipeline's per-run credit ledger ends with the run too.
        // D40 (audit 04.2b): the ledger is SETTLED here, from this run's REAL
        // terminal verdict — the same three signals the recorded metric phase is
        // built from above — so an instinct is never reinforced for a run that
        // failed, was cancelled, or was cut short by an arbiter.
        // Round 10 #13: settle THIS run (the same taskRunId the instinct-scope key
        // above uses), not the whole chat — siblings settle their own.
        deps.clearRunInstinctCredits(
          c.chatId,
          { success: runSucceeded },
          deps.getTaskExecutionContext()?.taskRunId,
        );
        } finally {
          // audited 2026-09-02: SelfVerification publishes into a process-wide
          // map that prefers ANY currently-failing entry, and nothing retired a
          // verifier when its run ended — so a finished run's last red compile,
          // naming files nobody has any more, outranked every live worker's
          // green one for the whole ten-minute staleness window. A run that is
          // over has no current build state. In the finally so a persistence
          // throw above cannot leave the publication behind.
          c.selfVerification.dispose();
          // v1 parity (runBackgroundTask finally :4894-4896): settle the joined worker card WITHOUT
          // marking the parent whole-goal episode terminal — the episode stays open until the ROOT
          // run's requestEnd. In a FINALLY so a persistence throw above can never leave the card
          // dangling "executing" (trio catch). failed mirrors v1's workerRequestFailed (:4884:
          // finalStatus failed/blocked → true) from the spine's REAL terminal status — NOT from
          // state.phase, which never reaches COMPLETE in production (trio HIGH catch); a benign
          // cancel also settles as failed (v1: the abort catch transitioned FAILED).
          if (c.joinsParentEpisode && c.conversationScope) {
            deps.monitorLifecycle()?.joinEpisodeEnd(
              c.conversationScope,
              cancelled || terminalStatus === "failed" || terminalStatus === "blocked",
              c.workerMonitorScope,
            );
          }
        }
      },
      buildResultProjection: (params: ResultProjectionParams): AgentRunResultProjection => {
        const projection = engine.buildResultProjection(params, ctx());
        const run = deps.getTaskExecutionContext()?.taskRunId;
        if (run) noteRunResult(run, runEvidence(params.final.text ?? "", projection.toolTrace, projection.touchedFiles));
        return projection;
      },
    };
    const port: OrchestratorPort = Object.freeze(portImpl);

    return {
      port,
      // silentStream's 8th param is typed `runClock?: RunClock`; the gateway's SilentStreamPort
      // types it `runClock: unknown` (carrying no control-plane dependency). The bodies are
      // identical — the cast localizes the variance mismatch to this one line. Phase 1c: the
      // gateway now FORWARDS the run's RunClock (req.runClock) into that slot; this real method
      // narrows the `unknown` back to RunClock and re-arms call liveness per chunk (v1 parity).
      gateway: deps.createGateway(),
      seed: engine.buildPolicySeed(),
      // Returns the SHARED per-run adapter (see the bug-fix note above) — the SAME instance the spine
      // records failures/successes into via the port, so the ledger's verdict rules read live health.
      createHealthCore: () => runHealthAdapter,
    };
  }
