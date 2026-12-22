/**
 * Agent Core v2 — engine tool turn (relocation Step 8; blueprint: project_v2_engine_relocation).
 *
 * portExecuteToolTurn is the port's bound FULL TOOL TURN: it decodes the spine's positional args,
 * runs the tool batch (executeAndTrackTools), marks the control-loop tracker, runs consensus,
 * records step results + the PAOR REFLECTING transition, pushes the tool-result content blocks,
 * refreshes memory mid-run, and builds the per-batch progress signal. Moved VERBATIM from
 * orchestrator.ts. The RCE-sensitive tool-execution PRIMITIVES (executeToolCalls / emitToolResult)
 * and the batch-progress classifier stay in the shell and are injected as callbacks — this module
 * ORCHESTRATES a turn; it does not re-home the write gate.
 *
 * Import rule (cycle safety): orchestrator-FREE leaves only — see engine-deps.js.
 */

import { getLoggerSafe } from "../../utils/logger.js";
import { readOnlyStreakGate } from "../../agents/autonomy/control-loop-tracker.js";
import type { AgentState } from "../../agents/agent-state.js";
import { createInitialState } from "../../agents/agent-state.js";
import type { ToolCall, ToolResult, ConversationMessage } from "../../agents/providers/provider.interface.js";
import type {
  SupervisorAssignment,
  SupervisorExecutionStrategy,
} from "../../agents/orchestrator-supervisor-routing.js";
import { resolveConsensusReviewAssignment as resolveConsensusReviewAssignmentHelper } from "../../agents/orchestrator-supervisor-routing.js";
import type { TaskProgressSignal } from "../../tasks/types.js";
import type { ProgressLanguage } from "../../tasks/progress-signals.js";
import type { ToolExecutionOptions } from "../../agents/orchestrator-intervention-pipeline.js";
import type { ErrorSignature } from "../../learning/error-signature.js";
import {
  executeAndTrackTools,
  runConsensusIfAvailable,
  refreshMemoryIfNeeded,
} from "../../agents/orchestrator-loop-shared.js";
import {
  recordStepResultsAndCheckReflection,
  buildToolResultContentBlocks,
} from "../../agents/orchestrator-loop-utils.js";
import { recordExecutionTrace, recordPhaseOutcome, consensusUsageSink } from "./accounting.js";
import type { EngineRunContext } from "./engine-deps.js";
import type { ParentRunScope } from "../runner/agent-runner.js";
import type { SetupDeps } from "./setup.js";
import { instinctScopeKey } from "./instinct-scope.js";
import { allCallsRun, type PhaseCallSplit } from "./phase-write-access.js";
import { recordToolArgs } from "../../agents/tool-args-record.js";

/** v1 parity: the PAOR reflection cadence on the agent-core route (orchestrator const copy). */
const REFLECT_INTERVAL_AGENT_CORE = 3;

/**
 * BUG#1 P2 — SUPPRESSION GUARD (engine half). `true` iff this run has NO parent/supervisor board it
 * would double-drive. This is the FIRST of a TWO-STAGE guard: the engine excludes supervisor sub-node
 * workers + parent-episode rollup workers here, and MonitorLifecycle.stepBatch applies the SECOND,
 * authoritative stage — it no-ops when the episode board was already re-rooted as a decomposed goal
 * tree (goalDecomposed/goalRestructured). See stepBatch for why the decomposition check MUST live in
 * MonitorLifecycle, not here.
 *
 * What each clause excludes — and, IMPORTANTLY, what it does NOT:
 *   - `!goalContext`      — excludes supervisor sub-node workers that carry goalContext {rootId,nodeId}
 *                           (bootstrap.ts createSupervisorExecuteNodeBridge stamps it) AND every
 *                           delegated child linked to a supervisor tree. It is NOT a complete supervisor
 *                           fence: in the FRESH-decompose path SupervisorBrain.execute decomposes into a
 *                           LOCAL tree but never writes it back into dispatchContext.goalTree
 *                           (supervisor-brain.ts:364), so the bridge stamps NO goalContext → such a
 *                           worker CAN pass this clause. That is fine — those workers present a parent
 *                           monitorScope (joinsParentEpisode below) and/or run on a board the supervisor
 *                           already flipped to a goal tree; the AUTHORITATIVE suppression is the dagKind
 *                           check in MonitorLifecycle.stepBatch, not this engine gate. (The supervisor
 *                           ROOT never reaches portExecuteToolTurn — it returns early in the bg-executor.)
 *   - `!joinsParentEpisode` — excludes a re-scoped worker that joined a PARENT episode (goalDecomposed/
 *                           supervisor owned); it must not seed a step DAG onto a board it does not own.
 *                           This catches the fresh-decompose supervisor worker above (it carries the
 *                           parent monitorScope), plus any future non-supervisor rollup.
 *
 * So this engine gate is a FIRST-STAGE filter, deliberately not a complete supervisor/decomposition
 * fence. The DECOMPOSITION check is deliberately NOT here (it was `goalsDecomposed === false`, a BUG
 * that made this feature DEAD): the spine flips runCtx.goalsDecomposed true UNCONDITIONALLY on the
 * first PLANNING turn (port.ts decomposeGoalsIfPlanning sets it BEFORE deciding whether anything
 * actually decomposes), and PLANNING runs BEFORE the first EXECUTING tool turn — so goalsDecomposed is
 * already true on EVERY run by the time portExecuteToolTurn fires, plain or decomposed. Whether the
 * board is ACTUALLY a goal tree is authoritatively known only by MonitorLifecycle (it alone received
 * goalDecomposed for a REAL tree — runProactiveGoalDecomposition returns early without touching the
 * monitor when goalDecomposer.shouldDecompose is false), so that check lives in stepBatch (dagKind).
 */
/**
 * What the shell reviewer should be told the task is.
 *
 * A worker's session holds no user turn — it was handed a task, not a
 * conversation — so the user-message lookup returns "" and the reviewer was
 * given "Task: (not provided)". Measured: it then refused commands with "Task
 * not provided; cannot verify alignment with the stated task", a reviewer
 * failing for want of its one required input rather than because anything was
 * wrong, at the cost of a turn each time.
 */
export function reviewTaskPrompt(
  lastUserMessage: string | undefined,
  taskDescription: string | undefined,
): string {
  return lastUserMessage || taskDescription || "";
}

export function isPlainLoop(runCtx: EngineRunContext): boolean {
  return runCtx.goalContext === undefined && runCtx.joinsParentEpisode === false;
}

/** Human-readable label for a plain-loop batch node: the batch's tool names (deduped, capped). */
export function summarizePlainLoopBatch(toolCalls: readonly ToolCall[]): string {
  const names = [...new Set(toolCalls.map((tc) => tc.name).filter(Boolean))];
  if (names.length === 0) return "Working…";
  const shown = names.slice(0, 3).join(", ");
  return names.length > 3 ? `${shown} +${names.length - 3}` : shown;
}

/** What the port's bound tool turn returns: the trace rows + the PAOR-advanced state. */
export interface AgentCoreToolTurnResult {
  readonly trace: ReadonlyArray<{
    toolName: string;
    toolCallId: string;
    success: boolean;
    errorCategory?: string;
    touchedFiles?: readonly string[];
    resultText?: string;
  }>;
  readonly advancedState: AgentState;
  readonly progressSignal?: TaskProgressSignal;
}

/**
 * The dependency slice the tool turn reads. Extends {@link SetupDeps} so the already-injected
 * services (sessionManager, consensusManager, confidenceEstimator, providerRouter, providerManager,
 * taskClassifier, currentSessionInstinctIds, getSupervisorRoutingContext,
 * + the accounting fns) are inherited; adds only the 3 shell-owned callbacks the turn delegates to.
 */
export interface ToolTurnDeps extends SetupDeps {
  executeToolCalls(
    chatId: string,
    toolCalls: ToolCall[],
    options?: ToolExecutionOptions,
  ): Promise<ToolResult[]>;
  emitToolResult(
    chatId: string,
    tc: { name: string; input: unknown },
    tr: { content: string; isError?: boolean; metadata?: Record<string, unknown> },
    errorSignature?: ErrorSignature,
  ): void;
  buildToolBatchProgressSignal(params: {
    prompt: string;
    title: string;
    toolCalls: readonly ToolCall[];
    language?: ProgressLanguage;
  }): TaskProgressSignal;
  /**
   * BUG#1 P2 — emit ONE live plain-loop step-DAG node for a tool batch. The shell wires this to
   * MonitorLifecycle.stepBatch (under the active episode root); a cycle-safe callback because the
   * engine must not import workspaceBus / MonitorLifecycle directly (the tool-turn import rule).
   * The engine calls it ONLY when its suppression guard admits a plain loop (no supervisor, no
   * goal-tree/decomposition), so it can never collide with the supervisor node-id stream.
   */
  emitPlainLoopStep(params: {
    conversationScope: string;
    monitorScope?: string;
    batchIndex: number;
    toolLabel: string;
    /** Whether the batch this one supersedes ended with every call failing. */
    priorBatchFailed?: boolean;
  }): void;
}

export async function portExecuteToolTurn(
    deps: ToolTurnDeps,
    args: unknown[],
    runCtx: EngineRunContext,
  ): Promise<AgentCoreToolTurnResult> {
    // The turn's calls as the spine split them by phase (the 6th arg; ./phase-write-access.ts).
    // `toolCalls` is the calls that run, and every step below reads only it and their results; a
    // refused call is in the assistant turn the model made and answered there, and nowhere else.
    const calls = (args[5] as PhaseCallSplit | undefined) ?? allCallsRun(args[0] as ToolCall[]);
    const toolCalls = [...calls.runnable];
    const agentState = (args[2] as AgentState | undefined) ?? createInitialState("");
    const chatId = runCtx.chatId;
    const session = runCtx.session;
    const assignment = runCtx.lastAssignment as SupervisorAssignment;
    const strategy = runCtx.executionStrategy as SupervisorExecutionStrategy;
    // The run's request, pinned at setup: the session's last user-role message is a tool result
    // or a gate note after the first tool turn (EngineRunContext.requestText).
    const requestText = runCtx.requestText;

    // Clean verdicts before this batch; SelfVerification.track counts them as the tools run.
    const cleanVerdictsBefore = runCtx.selfVerification.getCleanVerdictCount();

    // STEP A — assistant-message push + executeToolCalls (CORRECT arg order) + autonomy tracking.
    // D2 fix: the spine threads the assistant's pre-tool text as the 4th positional arg; v1 pushes
    // response.text onto the session before the tool results (executeAndTrackTools does the push).
    const responseText = (args[3] as string | undefined) ?? "";
    // The spine's 5th arg: the run's cancel signal + the budget/clock its sub-agents open inside.
    const runScope = args[4] as ParentRunScope | undefined;
    const { toolResults } = await executeAndTrackTools({
      chatId,
      responseText,
      toolCalls,
      split: calls,
      session: session as { messages: ConversationMessage[] },
      executeToolCalls: (c, tc, opts) => deps.executeToolCalls(c, tc, opts),
      executeOptions: {
        mode: runCtx.toolExecMode, // #3 fix: was hardcoded "background" (broke the interactive route)
        // v1 parity (flip trio-review catch): the v1 INTERACTIVE loop threads userId (@ :6350)
        // so identity-keyed gates (dm-policy autonomy prefs, `${userId}:${chatId}` keys) resolve
        // the USER's stored prefs, not the chat-scoped fallback — critical on multi-user channels
        // where userId != chatId. The v1 background/worker loop does NOT thread it (@ :4642), so
        // keep byte-parity per route; unconditional threading is its own decision post-deletion.
        userId: runCtx.toolExecMode === "interactive" ? runCtx.userId : undefined,
        // memory-user-scope: memory_search recalls for the run's person on every route, as
        // automatic recall does (setup's recallUserId); the parity above is about autonomy prefs.
        recallUserId: runCtx.userId,
        // A worker's session holds no user turn — it was given a task, not a
        // conversation — so extractLastUserMessage returns "" and the shell
        // reviewer was handed "Task: (not provided)". Measured: it then refused
        // commands with "Task not provided; cannot verify alignment with the
        // stated task", which is a reviewer failing for lack of the one input
        // it needs rather than because anything was wrong. The task description
        // is right there in agent state, and is already used for drift
        // detection twenty lines below.
        taskPrompt: reviewTaskPrompt(requestText, agentState.taskDescription),
        sessionMessages: session.messages,
        onUsage: runCtx.onUsage,
        identityKey: runCtx.identityKey,
        strategy,
        agentState,
        touchedFiles: [...runCtx.selfVerification.getState().touchedFiles],
        workspaceLease: runCtx.workspaceLease, // #1: scopes tools to the worktree (v1 parity @ :7175)
        goalContext: runCtx.goalContext, // supervisor-tree linkage for delegated child tasks
        // A /cancel reached the spine and stopped there: a delegate or swarm call kept its
        // sub-agents running to their own timeouts. Tools now carry the run's signal and scope.
        signal: runScope?.signal,
        parentRun: runScope,
      },
      trackingParams: {
        taskPlanner: runCtx.taskPlanner,
        selfVerification: runCtx.selfVerification,
        stradaConformance: runCtx.stradaConformance,
        errorRecovery: runCtx.errorRecovery,
        executionJournal: runCtx.executionJournal,
        agentPhase: agentState.phase,
        providerName: assignment.providerName,
        modelId: assignment.modelId,
        emitToolResult: (c, tc, tr, sig) => deps.emitToolResult(c, tc, tr, sig),
        workerCollector: runCtx.workerCollector ?? undefined,
      },
    });

    // Gate text raised by this turn. It rides in the SAME user message as the tool results,
    // after them: a separate user message between tool_use and tool_result broke the pairing
    // every provider requires (ORC-5).
    const turnNotes: string[] = [];

    // STEP B — control-loop tracker mark (per call), as v1 does.
    if (runCtx.controlLoopTracker) {
      const resultsById = new Map(toolResults.map((r) => [r.toolCallId, r]));
      for (const tc of toolCalls) {
        // Fingerprint the call, not just the tool: reading forty different
        // files is progress, reading one file forty times is not. The result
        // rides along so a check polled with the same answer every time is
        // seen as the stall it is.
        const result = resultsById.get(tc.id);
        runCtx.controlLoopTracker.markToolExecution(
          tc.name,
          `${tc.name}:${JSON.stringify(tc.input ?? {}).slice(0, 300)}`,
          result ? `${result.isError === true ? "error" : "ok"}:${result.content}` : undefined,
        );
      }
      // A clean verification of changes this run made is verified progress:
      // the tracker's streak and stall episodes restart from it. It was only
      // ever called at epoch rollover (AUT-21). A check with no change since
      // the last reset earns nothing, or a periodic build would keep a
      // reading run at level 1 forever.
      const cleanVerdicts = runCtx.selfVerification.getCleanVerdictCount();
      if (cleanVerdicts > cleanVerdictsBefore && runCtx.controlLoopTracker.hadMutationsSinceLastReset()) {
        runCtx.controlLoopTracker.markVerificationClean(agentState.iteration);
      }
      // The tracker's own read-only-stall check sits inside recordGate(), which
      // runs only once something else raises a gate. A run that does nothing
      // but read raises nothing, so the stall went unseen for 108 calls against
      // a threshold of 8. Ask here, where every tool turn passes.
      const stall = runCtx.controlLoopTracker.takeUnreportedReadOnlyStall();
      if (stall) {
        getLoggerSafe()?.warn("Read-only stall", {
          chatId: runCtx.chatId,
          calls: stall.calls,
          reason: stall.reason,
        });
        // A warning nobody reads is not an intervention: the model is told —
        // and from the second streak on, handed a write-only tool list.
        const level = runCtx.controlLoopTracker.getReadOnlyStreakReports();
        turnNotes.push(readOnlyStreakGate(stall, level));
        if (level >= 2) runCtx.restrictToProgressTools = true;
      }
    }

    // STEP D — consensus (non-fatal; gated on the managers existing). It reviews a step that ran:
    // a turn whose every call the phase refused did nothing to review, and an empty call list
    // would have made it review any task, not only a critical one.
    if (deps.consensusManager && deps.confidenceEstimator && deps.providerRouter && toolCalls.length > 0) {
      const consensusVerdict = await runConsensusIfAvailable({
        consensusManager: deps.consensusManager,
        confidenceEstimator: deps.confidenceEstimator,
        providerManager: deps.providerManager,
        taskClassifier: deps.taskClassifier,
        prompt: requestText,
        responseText,
        toolCalls,
        currentAssignment: assignment,
        currentProviderCapabilities: runCtx.lastProviderCapabilities ?? ({} as never),
        agentState,
        executionStrategy: strategy,
        identityKey: runCtx.identityKey,
        chatId,
        logLabel: "agent-core",
        onUsage: consensusUsageSink(deps, runCtx),
        resolveConsensusReviewAssignment: (r, c, k) => resolveConsensusReviewAssignmentHelper(deps.getSupervisorRoutingContext(), r, c, k),
        recordExecutionTrace: (p) => recordExecutionTrace(deps, p),
        recordPhaseOutcome: (p) => recordPhaseOutcome(deps, p),
      }).catch(() => {
        /* non-fatal */
        return undefined;
      });
      // ACTIONABLE disagreement: the tools already ran (this hook is post-
      // execution), so the lever is the NEXT iteration — put the reviewer's
      // objection in front of the model as a message it must address, instead
      // of a warn-log nobody reads (audited 2026-08-30: advisory-only).
      if (consensusVerdict && !consensusVerdict.agreed) {
        turnNotes.push(
          "[CONSENSUS REVIEWER OBJECTION] A second model reviewed the last critical step and disagreed: " +
            `${(consensusVerdict.reasoning ?? "no reasoning returned").slice(0, 600)}\n` +
            "Address this objection explicitly before proceeding: re-verify the result, and correct course if the objection holds.",
        );
      }
    }

    // STEP E — record step results + PAOR transition (the REAL transition; returns new state).
    // A turn in which nothing ran took no step.
    const step =
      toolCalls.length > 0
        ? recordStepResultsAndCheckReflection({
            agentState,
            toolCalls,
            toolResults,
            reflectInterval: REFLECT_INTERVAL_AGENT_CORE,
          })
        : { agentState, shouldReflect: false };

    // STEP E.5 — BUG#1 P2: live plain-loop step DAG. Model each tool batch as a node so the plain
    // interactive/background loop drives per-node monitor status (executing→completed) instead of
    // one static "executing" card for the whole run. NON-FATAL: a monitor emit must never fail the
    // tool turn. TWO-STAGE suppression: isPlainLoop here excludes supervisor sub-node + parent-rollup
    // workers (they carry goalContext / joinsParentEpisode); MonitorLifecycle.stepBatch then applies
    // the AUTHORITATIVE decomposition guard (no-op when the board is a real goal tree). Both are needed
    // — the decomposition state is NOT reliably on runCtx at tool-turn time (goalsDecomposed flips true
    // in PLANNING for every run), only MonitorLifecycle knows the board was actually re-rooted a tree.
    if (isPlainLoop(runCtx) && runCtx.conversationScope) {
      const batchIndex = runCtx.plainLoopStepIndex;
      runCtx.plainLoopStepIndex = batchIndex + 1; // SINGLE source: `step-<batchIndex>` for BOTH events.
      try {
        deps.emitPlainLoopStep({
          conversationScope: runCtx.conversationScope,
          monitorScope: runCtx.workerMonitorScope,
          batchIndex,
          toolLabel: summarizePlainLoopBatch(toolCalls),
          // HOW THE BATCH BEFORE THIS ONE ENDED. The monitor marked the
          // previous node `completed` whatever its tools did, so a failed
          // build read as a finished step (Codex 2026-09-13 AG#16). A batch
          // in which every call failed did not succeed.
          priorBatchFailed: toolResults.length > 0 && toolResults.every((r) => r.isError === true),
        });
      } catch {
        /* non-fatal — monitor is best-effort */
      }
    }

    // STEP C+F — content blocks pushed AFTER the REFLECTING transition (E first).
    const stateCtx = runCtx.taskPlanner.getStateInjection();
    // Reuse the centralizing helper (single source for the user-facing health string + the guard).
    const providerHealthContext = runCtx.iterationHealth.buildHealthSummary();
    // Every call the model made is answered, in its order: a refused one by its refusal, the
    // others by their results, which come back in the order of the calls that ran.
    let ranIndex = 0;
    const answers = calls.asMade.flatMap((tc) => {
      const answer = calls.refusals.get(tc.id) ?? toolResults[ranIndex++];
      return answer ? [answer] : [];
    });
    const blocks = buildToolResultContentBlocks(stateCtx, step.agentState, answers, {
      providerHealthContext,
      notes: turnNotes,
    });
    session.messages.push({
      role: "user",
      content: (blocks.length === 1 && stateCtx ? stateCtx : blocks) as unknown as ConversationMessage["content"],
    } as ConversationMessage);

    // STEP G — memory refresh (non-fatal; appends what it recalled to the turn just pushed, and
    // reassigns state). step5-parity: the run's MemoryRefresher threads through runCtx so mid-run
    // re-retrieval fires exactly as the v1 loops did (it was passed null — "opt-in" — which
    // silently killed re-retrieval on v2). The recall goes into the history, not the system
    // prompt, which stays the same bytes for the provider's prefix cache (turn-context.ts); the
    // run's recall ledger puts it back whenever a trim or compaction drops it (recall-ledger.ts).
    const isInteractiveTurn = runCtx.toolExecMode === "interactive";
    const mem = await refreshMemoryIfNeeded({
      memoryRefresher: runCtx.memoryRefresher,
      iteration: step.agentState.iteration,
      // Interactive asks about the request pinned at setup. It used to re-scan the session, but
      // the tool-result turn was pushed just above, so the query was "" or a gate note on every
      // tool turn (measured: tool-turn.memory-refresh-query.test.ts). Background/delegated pins the
      // STABLE task prompt (v1 @ a3de7d1 :4756) so drift detection never runs against planner boilerplate.
      queryContext: isInteractiveTurn ? requestText : agentState.taskDescription || requestText,
      chatId,
      agentState: step.agentState,
      // v1 interactive parity (trio catch, a3de7d1 :6444-6452): surface refreshed instinct IDs —
      // dedupe+cap into the run's set (the final response's attribution reads it, LRN-20b). v1's
      // background loop passed no callback; keep that asymmetry.
      ...(isInteractiveTurn
        ? {
            onNewInstinctIds: (ids: string[]) => {
              // audited 2026-09-02: same run scope the prologue stashed under.
              const key = instinctScopeKey(chatId, deps.getTaskExecutionContext()?.taskRunId);
              const current = deps.currentSessionInstinctIds.get(key) ?? [];
              const merged = [...new Set([...current, ...ids])].slice(0, 200);
              deps.currentSessionInstinctIds.set(key, merged);
              // ROUND 12 #9: these ids entered the prompt NOW (the recall is
              // appended to the turn just pushed, below), and
              // from here on every tool:result claims them. Report the NEW ones:
              // anything the prologue already showed keeps its earlier exposure
              // (noteGuidanceShown is earliest-wins).
              deps.noteGuidanceShown?.(chatId, ids, deps.getTaskExecutionContext()?.taskRunId);
            },
          }
        : {}),
    });
    if (mem.recalled) runCtx.recallLedger.add(session.messages, mem.recalled);

    const trace = toolCalls.map((tc, i) => {
      const tr = toolResults[i];
      const touched = (tr?.metadata?.touchedFiles as string[] | undefined) ?? undefined;
      return {
        toolName: tc.name,
        toolCallId: tc.id,
        success: !(tr?.isError ?? false),
        errorCategory: tr?.isError ? "tool-error" : undefined,
        touchedFiles: touched,
        // The tool's own words. Without this the projection stamped
        // summary:"" on every trace entry and deriveTestVerdict — the
        // mechanical red/green gate — read empty evidence on EVERY run
        // (audited 2026-09-02: tasks.verification_json was never written).
        resultText: typeof tr?.content === "string" ? tr.content.slice(0, 4000) : "",
        // What the call was made with: the node gate reads a demanded argument here.
        args: recordToolArgs(tc.input),
      };
    });

    // v1 parity (bg loop :4687): the per-tool-batch structured progress signal (kind + toolNames
    // + files, localized). v1 emitProgress'd it inline; the port RETURNS it so the spine emits it
    // as a `narrative` bus event — the background io adapter unwraps it back into the v1
    // TaskProgressUpdate stream. Non-fatal: a classification error must never fail the tool turn.
    // It names what the batch did, so a batch in which nothing ran reports no progress.
    let progressSignal: TaskProgressSignal | undefined;
    try {
      progressSignal = toolCalls.length === 0 ? undefined : deps.buildToolBatchProgressSignal({
        prompt: agentState.taskDescription || requestText,
        title: runCtx.progressTitle,
        toolCalls,
        language: runCtx.progressLanguage,
      });
    } catch {
      progressSignal = undefined;
    }

    return { trace, advancedState: mem.agentState, progressSignal };
  }
