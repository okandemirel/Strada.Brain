/**
 * Agent Core v2 — engine run setup (relocation Step 7; blueprint: project_v2_engine_relocation).
 *
 * The run-bootstrap cluster: COMPOSE the per-run setup helpers into the {@link PortRunSetup} the
 * spine threads + the {@link EngineRunContext} the port closes over (setupAgentCoreRun), plus its
 * cohesive sub-helpers (loadRunPersonalization, resolvePersonaContent, computeVaultContext) and the
 * per-iteration context-window trim (trimContextWindowForRun). Moved VERBATIM from orchestrator.ts;
 * mutual calls stay INTERNAL (localFn), so SetupDeps carries only leaf services/config + the few
 * genuinely-external shell callbacks (buildFreshRunSession, buildFixedSupervisorExecutionStrategy,
 * maybeUpdateUserProfileFromPrompt, getTaskExecutionContext, settleRunResponse) and the
 * ContextBuilderDeps getter (buildSystemPromptWithContext is called on it directly, mirroring the
 * shell's getSupervisorRoutingContext seam).
 *
 * Import rule (cycle safety): orchestrator-FREE leaves only — see engine-deps.ts.
 */

import type { Session } from "../../agents/orchestrator-session-manager.js";
import { assignedRunProvider, withAssignment } from "../../agents/providers/selection/chosen-provider.js";
import { RecallLedger } from "../../agents/recall-ledger.js";
import type { UserProfile } from "../../memory/unified/user-profile-store.js";
import { resolveAutonomousModeWithDefault } from "../../memory/unified/user-profile-store.js";
import type { ProgressLanguage } from "../../tasks/progress-signals.js";
import type { TaskUsageEvent } from "../../tasks/types.js";
import type { IterationHealthTracker } from "../../agents/iteration-health-tracker.js";
import type { IterationHealthCoreAdapter } from "../control/iteration-health-core-adapter.js";
import type { AgentRunSetupInput, RunSetup as PortRunSetup } from "../runner/orchestrator-port.js";
import type { IAIProvider } from "../../agents/providers/provider.interface.js";
import type { EngineRunContext } from "./engine-deps.js";
import type { ReflectionDeps } from "./reflection.js";
import {
  getInteractiveIterationLimit,
  getBackgroundEpochIterationLimit,
  type BudgetDeps,
} from "./budget.js";
import {
  buildSystemPromptWithContext as buildSystemPromptWithContextHelper,
  type ContextBuilderDeps,
} from "../../agents/orchestrator-context-builder.js";
import { buildVaultProjectContext } from "../../agents/context/strada-knowledge.js";
import {
  resolveConversationOwner,
  resolveIdentityKey,
  resolveConversationScope,
} from "../../agents/orchestrator-text-utils.js";
import { canonicalizeProviderName } from "../../agents/providers/provider-identity.js";
import { conformanceAppliesTo, createAutonomyBundle } from "../../agents/orchestrator-autonomy-tracker.js";
import { conformanceProjectPath } from "../../agents/autonomy/strada-conformance.js";
import { currentRunDesignDoc } from "../../agents/autonomy/run-design-doc.js";
import { getRecommendedMaxMessages, type ModelIntelligenceLookup } from "../../agents/providers/provider-knowledge.js";
import { getLogger } from "../../utils/logger.js";
import type { StradaDepsStatus } from "../../config/strada-deps.js";
import type { IEmbeddingProvider } from "../../rag/rag.interface.js";
import type { InstinctRetriever } from "../../agents/instinct-retriever.js";
import type { SoulLoader } from "../../agents/soul/index.js";
import type { MonitorLifecycle } from "../../dashboard/monitor-lifecycle.js";
import type { VaultRegistry } from "../../vault/vault-registry.js";
import type { SupervisorExecutionStrategy } from "../../agents/orchestrator-supervisor-routing.js";
import { instinctScopeKey, instinctUserIdOf } from "./instinct-scope.js";

/**
 * The dependency slice the run-setup cluster reads. Extends {@link ReflectionDeps} + {@link BudgetDeps}
 * so the overlapping services (sessionManager, userProfileStore, providerManager, dmPolicy, taskManager,
 * metricsRecorder, defaultLanguage, progressAssessmentEnabled, iteration-limits) are inherited IDENTICALLY
 * — no "declared differently" conflict when composed into EngineDeps. Adds only the setup-specific leaves.
 *
 * SETTER-BACKED deps are LAZY GETTERS (monitorLifecycle/stradaDeps are mutated after the engine is
 * constructed — setMonitorLifecycle / runtime checkStradaDeps — so a by-value capture would freeze the
 * ctor-time value; taskManager is already lazy via ReflectionDeps).
 */
export interface SetupDeps extends ReflectionDeps, BudgetDeps {
  readonly soulLoader: SoulLoader | null;
  readonly vaultRegistry?: VaultRegistry;
  readonly embeddingProvider?: IEmbeddingProvider;
  readonly instinctRetriever: InstinctRetriever | null;
  readonly modelIntelligence?: ModelIntelligenceLookup;
  readonly autonomousDefaultEnabled: boolean;
  readonly autonomousDefaultHours: number;
  readonly conformanceEnabled?: boolean;
  readonly conformanceFrameworkPathsOnly?: boolean;
  readonly loopFingerprintThreshold?: number;
  readonly loopFingerprintWindow?: number;
  readonly loopDensityThreshold?: number;
  readonly loopDensityWindow?: number;
  readonly loopMaxRecoveryEpisodes?: number;
  readonly loopStaleAnalysisThreshold?: number;
  readonly loopHardCapReplan?: number;
  readonly loopHardCapBlock?: number;
  readonly currentSessionInstinctIds: Map<string, string[]>;
  /** LAZY: setter-backed (setMonitorLifecycle after ctor). */
  monitorLifecycle(): MonitorLifecycle | null;
  /** LAZY: re-assigned at runtime (checkStradaDeps). */
  stradaDeps(): StradaDepsStatus | undefined;
  /** Absolute project root, for checks that need to read the project on disk. */
  projectPath?(): string | undefined;
  /** The ContextBuilderDeps seam (mirrors getSupervisorRoutingContext) — buildSystemPromptWithContext runs on it. */
  getContextBuilderContext(): ContextBuilderDeps;
  buildFreshRunSession(request: AgentRunSetupInput, queryText: string, supportsVision: boolean): Session;
  buildFixedSupervisorExecutionStrategy(
    prompt: string,
    identityKey: string,
    providerName: string,
    modelId: string | undefined,
    provider: IAIProvider,
  ): SupervisorExecutionStrategy;
  maybeUpdateUserProfileFromPrompt(
    chatId: string,
    identityKey: string,
    queryText: string,
    userId: string | undefined,
    channelType?: string,
  ): Promise<void>;
  getTaskExecutionContext(): { readonly identityKey?: string; readonly taskRunId?: string } | undefined;
  /**
   * LRN-20b — at the run's teardown: stage a background run's final response
   * (warning footer + attribution) for the task system that delivers it, and
   * forget the run's warnings. Optional: a deps object without it records none.
   */
  settleRunResponse?(chatId: string, toolExecMode: "interactive" | "background" | "delegated"): void;
  /**
   * ROUND 12 #9 — "THIS GUIDANCE IS NOW IN THE PROMPT", reported at the moment it
   * goes in.
   *
   * The credit ledger records WHEN a run was shown a rule, and its leak measure
   * ("N run(s) applied it AFTER it was retired") only means anything while that
   * timestamp is the prompt's and not a queue's. The engine is the only place
   * that knows the moment: the prologue's retrieval below, and the mid-run
   * re-retrieval in the tool turn. The shell forwards it to
   * LearningPipeline.noteGuidanceShown.
   *
   * Optional: a deps object that does not supply it keeps the previous behaviour
   * (the ledger then dates the exposure from the tool event's own in-run
   * timestamp — later than the truth, but never the processing clock).
   */
  noteGuidanceShown?(chatId: string, instinctIds: readonly string[], taskRunId?: string): void;
  /**
   * The error-learning hooks, when the host has a learning pipeline.
   *
   * The bundle's ErrorRecoveryEngine is the one this engine calls `analyze()` on,
   * so it is the one that has to hold the hooks; startup used to enable learning
   * on a separate engine no run ever touched. Optional — a host without learning
   * returns undefined and recovery simply does not learn.
   */
  errorLearningHooks?(): import("../../learning/hooks/error-learning-hooks.js").ErrorLearningHooks | undefined;
  /**
   * audited 2026-09-02: run teardown for the learning pipeline's per-run credit
   * ledger — cleared at the same point currentSessionInstinctIds is, so the next
   * run on this chatId can credit the same instincts again.
   *
   * D40 (audit 04.2b): the ledger's credit is now SETTLED here, from the run's
   * terminal verdict, instead of being applied by whichever tool result came
   * first. `terminal` is that verdict — omit it only where the run's ending is
   * genuinely unknown (the pipeline then falls back to the evidence it observed).
   *
   * Round 10 #13: `taskRunId` names WHICH run is ending — sibling wave nodes
   * share one chatId, and without it the first to finish settled its sibling's
   * credit too.
   */
  clearRunInstinctCredits(chatId: string, terminal?: { readonly success: boolean }, taskRunId?: string): void;
}

/**
 * Tokens of vault (codebase) context per turn. The block is injected into
 * every worker turn, node or not, so its size is configurable. Floor 500;
 * unset = 4 000.
 */
export function vaultContextBudgetTokens(env: NodeJS.ProcessEnv = process.env): number {
  const raw = Math.floor(Number(env["VAULT_CONTEXT_BUDGET_TOKENS"]));
  return Number.isFinite(raw) && raw >= 500 ? raw : 4_000;
}

export async function computeVaultContext(deps: SetupDeps, userMessage: string): Promise<string> {
    if (!deps.vaultRegistry) return "";
    try {
      return await buildVaultProjectContext({
        vaultRegistry: deps.vaultRegistry,
        userMessage,
        contextBudget: vaultContextBudgetTokens(),
      });
    } catch (err) {
      getLogger().warn("Vault context enrichment failed", { err });
      return "";
    }
  }

export async function resolvePersonaContent(deps: SetupDeps, profile: UserProfile | null): Promise<string | undefined> {
    if (profile?.activePersona && profile.activePersona !== "default" && deps.soulLoader) {
      return (await deps.soulLoader.getProfileContent(profile.activePersona)) ?? undefined;
    }
    return undefined;
  }

  /**
   * Step 0 / gap #6 — v1's worker-prologue personalization (runBackgroundTask :3291-3350): load the
   * user profile (drives persona + autonomous mode), debounced touch, prompt-derived profile update,
   * autonomous-mode restore (a dmPolicy side-effect), a once-computed embedding (reused by the prompt
   * build), and the per-user persona override. Returns the pieces the prompt build consumes.
   */
export async function loadRunPersonalization(
    deps: SetupDeps,
    chatId: string,
    identityKey: string,
    queryText: string,
    userId: string | undefined,
    channelType?: string,
  ): Promise<{
    profile: UserProfile | null;
    personaContent: string | undefined;
    preComputedEmbedding: number[] | undefined;
  }> {
    let profile = deps.userProfileStore?.getProfile(identityKey) ?? null;
    if (deps.userProfileStore && profile) {
      const lastTouch = deps.sessionManager.persistTimeMap.get(`touch:${identityKey}`) ?? 0;
      if (Date.now() - lastTouch > 60_000) {
        deps.userProfileStore.touchLastSeen(identityKey);
        deps.sessionManager.persistTimeMap.set(`touch:${identityKey}`, Date.now());
      }
    }
    // The caller's channel, so a directive sentence is judged by who said it.
    await deps.maybeUpdateUserProfileFromPrompt(chatId, identityKey, queryText, userId, channelType);
    profile = deps.userProfileStore?.getProfile(identityKey) ?? profile;

    if (deps.dmPolicy && deps.userProfileStore) {
      try {
        const autonomousState = await resolveAutonomousModeWithDefault(deps.userProfileStore, identityKey, {
          enabled: deps.autonomousDefaultEnabled,
          hours: deps.autonomousDefaultHours,
        });
        deps.dmPolicy.initFromProfile(
          chatId,
          autonomousState.enabled
            ? { autonomousMode: true, autonomousExpiresAt: autonomousState.expiresAt }
            : { autonomousMode: false },
          userId,
        );
      } catch {
        // Autonomous-mode restoration failure is non-fatal.
      }
    }

    let preComputedEmbedding: number[] | undefined;
    if (deps.embeddingProvider && queryText) {
      try {
        const batch = await deps.embeddingProvider.embed([queryText]);
        preComputedEmbedding = batch.embeddings[0];
      } catch {
        // Embedding failure is non-fatal; downstream embeds on demand.
      }
    }

    const personaContent = await resolvePersonaContent(deps, profile);

    return { profile, personaContent, preComputedEmbedding };
  }

  /**
   * COMPOSE the existing per-run setup helpers (the same callees the inline loop preamble calls)
   * into the {@link PortRunSetup} the spine threads + the {@link EngineRunContext} the
   * port closes over. Mirrors runAgentLoop's prologue (orchestrator.ts ~4790-4894).
   */
export async function setupAgentCoreRun(
    deps: SetupDeps,
    request: AgentRunSetupInput,
    // Shared with the FailureLedger's core (createAgentCorePort) so the ledger's verdict rules read the
    // SAME tracker the spine records into — the v2-background-livelock fix. One run = one tracker.
    iterationHealth: IterationHealthTracker,
    healthAdapter: IterationHealthCoreAdapter,
  ): Promise<{ setup: PortRunSetup; runCtx: EngineRunContext }> {
    const chatId = request.chatId;
    const isInteractive = request.mode === "interactive"; // gap #3/#7/#8 share this branch
    // Step 0 / gap #5 — resolve the run identity the way v1's prologue does (resolveIdentityKey at
    // :3057/:2201): userId/conversationId key multi-user + cross-channel sessions, profiles, and
    // provider selection. The prior `identityKey = chatId` mis-keyed every non-default-channel run.
    // gap #1: the run scope (withRunTaskContext) already resolved + established this identity, so
    // reuse it to avoid a duplicate resolve; fall back for any path that calls setupRun outside a
    // scope (e.g. direct unit tests).
    const identityKey =
      deps.getTaskExecutionContext()?.identityKey ??
      resolveIdentityKey(
        chatId,
        request.userId,
        request.conversationId,
        deps.userProfileStore,
        request.channelType,
      );
    const queryText = request.prompt;
    // step5-parity (v1 @ a3de7d1 runWorkerTask :3567-3583): a supervisor-assigned provider pin
    // (request.assignedProvider/assignedModel) materializes the pinned provider as THE run
    // provider and a fixed all-roles strategy; an unmaterializable pin warns and falls back.
    const fixedProviderName =
      canonicalizeProviderName(request.assignedProvider)
      ?? request.assignedProvider?.trim().toLowerCase();
    const fixedModelId = request.assignedModel?.trim() || undefined;
    // Strict BARE materialization (getPrimaryProviderByName): (a) the existence probe is real —
    // getProviderByName builds a resilient chain for almost any name, so the "unmaterializable
    // pin" warn below could never fire and a bogus pin silently ran the default chain under the
    // pinned name (trio security catch); (b) a pin must be the bare provider, consistent with
    // buildTaskAwareProvider's hard-pin branch (never a chain that could fall over to a sibling).
    // A run that was assigned a chosen model keeps what it stood in for behind it.
    const assigned = fixedProviderName
      ? assignedRunProvider(deps.providerManager, request.taskRunId, fixedProviderName, fixedModelId)
      : undefined;
    let fixedProvider = assigned?.provider ?? (fixedProviderName
      ? (deps.providerManager as {
          getPrimaryProviderByName?: (name: string, model?: string) => IAIProvider | null;
        }).getPrimaryProviderByName?.(fixedProviderName, fixedModelId) ?? null
      : null);
    // A pin is BARE by design (no chain) — which also means a pin to a
    // provider sitting in a quota/credential cooldown has no fallback at all:
    // the node burns its attempts against a dead endpoint and dies (measured
    // in a live campaign: plan nodes pinned to a quota-exhausted provider).
    // Health-check the pin at materialization and drop it to the chain when
    // the provider is cooled.
    if (fixedProvider && fixedProviderName) {
      try {
        const { ProviderHealthRegistry } = await import("../../agents/providers/provider-health.js");
        if (!ProviderHealthRegistry.getInstance().isAvailable(fixedProviderName)) {
          getLogger().warn("Provider pin dropped: pinned provider is in cooldown — using the fallback chain", {
            assignedProvider: fixedProviderName,
            chatId,
          });
          fixedProvider = null;
        }
      } catch {
        // Health lookup is best-effort; an unavailable registry keeps the pin.
      }
    }
    if (request.assignedProvider && fixedProviderName && !fixedProvider) {
      getLogger().warn("Delegated worker provider pin could not be materialized; using fallback provider", {
        assignedProvider: request.assignedProvider,
        canonicalProvider: fixedProviderName,
        assignedModel: fixedModelId,
        chatId,
      });
    }
    const fallbackProvider = fixedProvider ?? deps.providerManager.getProvider(identityKey);
    const fixedExecutionStrategy =
      fixedProviderName && fixedProvider
        ? withAssignment(deps.buildFixedSupervisorExecutionStrategy(queryText, identityKey, fixedProviderName, fixedModelId, fixedProvider), assigned?.substitution)
        : undefined;
    // Step 0 / gap #3 — worker/background/delegated runs get a FRESH session built from userContent
    // (v1 parity: runBackgroundTask :3278-3289), so parallel runs on one chatId never collide on a
    // shared persistent session and attachments/vision are seeded. Interactive keeps the persistent
    // session (the chat continues across messages).
    const session: Session =
      isInteractive
        ? deps.sessionManager.getOrCreateSession(chatId)
        : deps.buildFreshRunSession(request, queryText, fallbackProvider.capabilities.vision);
    // v1 parity (runBackgroundTask :3213): derive the conversation scope from the request, not the
    // (possibly-shared/fresh) session — a fresh worker session carries no scope field.
    const conversationScope = resolveConversationScope(chatId, request.conversationId);

    // v1 parity (runBackgroundTask :3549-3550, deletion-map risk catch): a worker/sub-goal run
    // carrying a parent monitorScope joins the PARENT whole-goal episode — its Kanban card nests
    // under the parent workspace instead of spraying a sibling root. The v2 path dropped
    // request.monitorScope entirely; without this the supervisor-bridge workers are monitor-silent
    // on the now-default v2 route. The joinEpisode CALL fires at the END of setup (after the last
    // throwing await) so a setup failure never leaves a dangling joined card (trio catch);
    // joinEpisodeEnd fires from persistTerminal's finally (v1: finally :4894).
    const workerMonitorScope = request.monitorScope?.trim() || undefined;
    const joinsParentEpisode = Boolean(workerMonitorScope) && workerMonitorScope !== conversationScope;

    // Step 0 / gap #6 — load v1's worker-prologue personalization (profile, persona, autonomous-mode
    // restore, pre-computed embedding) before the prompt build (runBackgroundTask :3291-3350).
    const { profile, personaContent, preComputedEmbedding } = await loadRunPersonalization(deps, 
      chatId,
      identityKey,
      queryText,
      request.userId,
      request.channelType,
    );

    const vaultContext = await computeVaultContext(deps, queryText);
    const {
      systemPrompt: builtSystemPrompt,
      initialContentHashes,
      projectWorldSummary,
      projectWorldFingerprint,
    } = await buildSystemPromptWithContextHelper(deps.getContextBuilderContext(), {
      chatId,
      conversationScope,
      identityKey,
      channelType: request.channelType,
      // step5-parity: v1's INTERACTIVE prologue threaded userId so dmPolicy.isAutonomousActive
      // resolves userId-keyed prefs and the AUTONOMOUS MODE directive renders in the prompt
      // (the skip-confirmation BEHAVIOR worked either way; only the prompt layer was blind).
      // Interactive-ONLY, exactly as v1: the background/worker prologue never passed it
      // (a3de7d1 :3693-3703), so worker prompts must not inherit the directive (trio catch).
      userId: isInteractive ? request.userId : undefined,
      // item 3.9 (audit 05.cap / 13F4 / D66): automatic recall is scoped to the
      // person on every route. `userId` above is interactive-only because it drives
      // the autonomous-mode directive; a worker run must not inherit that directive,
      // but its recall must still be this user's and no one else's.
      recallUserId: request.userId,
      prompt: queryText,
      personaContent,
      vaultContext,
      profile,
      preComputedEmbedding,
    });
    // gap #6 — instinct injection (v1 runBackgroundTask :3377-3388): augment the system prompt with
    // retrieved learned insights AND capture them so the spine can seed state.learnedInsights — that
    // field IS read on the v2 path (prepareIteration → buildPhasePromptSection renders the PLANNING
    // prompt's "### Learned Patterns" block from it), so BOTH carriers must be populated to match v1.
    let systemPrompt = builtSystemPrompt;
    let learnedInsights: readonly string[] = [];
    // GAP1 (self-learning attribution): capture the retrieved instincts' IDs and stash them per-session
    // so emitToolResult tags every v2 tool:result with appliedInstinctIds (v1 parity: runAgentLoop
    // :5189-5191). WITHOUT this the v2 path is open-loop — instincts are created but never reinforced
    // (learning-pipeline.ts:333 is gated on appliedInstinctIds.length>0). Cleared on teardown in
    // persistTerminal (symmetric to v1's runAgentLoop finally :6232-6234).
    let matchedInstinctIds: string[] = [];
    // item 3.1: retrieval happens for this user - user-scoped learning is theirs
    // alone. A delegated run's user is "sub-agent"; its instinctOwner names the
    // caller (InstinctOwner). Recall, profile and DM policy keep request.userId.
    const instinctUserId = instinctUserIdOf(request);
    if (deps.instinctRetriever) {
      try {
        const insightResult = await deps.instinctRetriever.getInsightsForTask(
          queryText,
          undefined,
          instinctUserId,
        );
        matchedInstinctIds = insightResult.matchedInstinctIds;
        if (insightResult.insights.length > 0) {
          learnedInsights = insightResult.insights;
          systemPrompt += `\n\n## Learned Insights\n${insightResult.insights.join("\n")}\n`;
        }
      } catch {
        // Non-fatal.
      }
    }
    // audited 2026-09-02: scoped to the RUN, not the chat. Every supervisor
    // wave node runs on the one Orchestrator with the one chatId, so a
    // chatId-keyed set meant concurrent nodes overwrote each other and
    // self-learning credited the last node's instincts with every node's
    // outcome.
    deps.currentSessionInstinctIds.set(
      instinctScopeKey(chatId, deps.getTaskExecutionContext()?.taskRunId),
      matchedInstinctIds,
    );
    // ROUND 12 #9: the guidance is IN THE PROMPT as of the append above, and this
    // is the moment the credit ledger's exposure column must carry. Reported for
    // exactly what was rendered (the retriever returns ids only for insights it
    // formatted), which is the same rule the error-recovery hooks apply.
    if (matchedInstinctIds.length > 0) {
      deps.noteGuidanceShown?.(chatId, matchedInstinctIds, deps.getTaskExecutionContext()?.taskRunId);
    }

    const lastUserMessage = deps.sessionManager.extractLastUserMessage(session) || queryText;
    // RECOVERY LEARNS ON THE ENGINE THE RUN ACTUALLY USES. The scope is the one
    // the credit ledger keys by (chatId as the session, the live run id), so a
    // recovery exposure sits beside the guidance exposures of the same run
    // instead of under a scope nothing queries.
    const errorLearningHooks = deps.errorLearningHooks?.();
    const toolMetadataByName = deps.getContextBuilderContext().toolMetadataByName;
    const bundle = createAutonomyBundle({
      prompt: lastUserMessage,
      ...(errorLearningHooks === undefined
        ? {}
        : {
            errorLearning: {
              hooks: errorLearningHooks,
              sessionId: chatId,
              resolveTaskRunId: () => deps.getTaskExecutionContext()?.taskRunId,
              // Recovery guidance is chosen for this run's user, never from
              // another user's private rules (retrieval only: no write reads it).
              userId: instinctUserId,
            },
          }),
      // Step 0 / gap #8 — v1 workers use the background-epoch iteration budget (runBackgroundTask
      // :3407); only interactive uses the interactive limit. The prior v2 prologue used the
      // interactive limit for ALL modes, giving workers the wrong autonomy-bundle budget.
      iterationBudget:
        isInteractive
          ? getInteractiveIterationLimit(deps)
          : getBackgroundEpochIterationLimit(deps),
      stradaDeps: deps.stradaDeps(),
      // The lease, when there is one. Tools are given
      // `workspacePath ?? projectPath` (orchestrator.ts:3981), so a run with a
      // lease writes into a temp copy and the source root only receives it at
      // commit. A guard pointed at the source root therefore reads the state
      // the run started from for the whole run: it cannot see the module the
      // run just created, the test it just wrote, or the scene it just
      // assembled. It has to read the same tree the tools are writing to.
      projectPath: conformanceProjectPath(request.workspaceLease?.path, deps.projectPath?.()),
      // A campaign task's GDD (set by the executor around the whole task, so a
      // supervisor node or a delegate inherits it). Left to discovery, the
      // guard reads whichever markdown is largest under docs/, which need not
      // be this campaign's design document.
      designDoc: currentRunDesignDoc(),
      projectWorldSummary,
      projectWorldFingerprint,
      includeControlLoopTracker: true,
      previousJournalSnapshot: session.lastJournalSnapshot,
      conformanceEnabled: conformanceAppliesTo(request, deps.conformanceEnabled),
      conformanceFrameworkPathsOnly: deps.conformanceFrameworkPathsOnly,
      // v1 parity (trio catch): the documented loop-detection knobs configure the
      // ControlLoopTracker on the v2 route exactly as the deleted loops threaded them.
      loopFingerprintThreshold: deps.loopFingerprintThreshold,
      loopFingerprintWindow: deps.loopFingerprintWindow,
      loopDensityThreshold: deps.loopDensityThreshold,
      loopDensityWindow: deps.loopDensityWindow,
      loopMaxRecoveryEpisodes: deps.loopMaxRecoveryEpisodes,
      loopStaleAnalysisThreshold: deps.loopStaleAnalysisThreshold,
      loopHardCapReplan: deps.loopHardCapReplan,
      loopHardCapBlock: deps.loopHardCapBlock,
      // The live registry map: a writer the lists do not name (an MCP tool such
      // as unity_import_asset_package) still ends a read-only streak.
      toolMetadata: (toolName) => toolMetadataByName.get(toolName),
      progressAssessmentEnabled: deps.progressAssessmentEnabled,
    });

    // item 3.9: the in-run refresher recalls for this person, this chat and this
    // project — it used to be built with no identity at all.
    const memoryRefresher = deps.sessionManager.createMemoryRefresher(initialContentHashes, chatId, {
      userId: request.userId,
      instinctOwner: request.instinctOwner,
      projectId: deps.projectPath?.(),
    });
    // Step 0 / gap #7 — label the metric by the actual run mode (v1 parity: runBackgroundTask uses
    // "subtask" for delegated sub-agents else "background"; interactive stays "interactive") + thread
    // parentTaskId for sub-agent lineage. The prior hardcoded "interactive" mislabeled every
    // worker/background/delegated run and dropped the parent link.
    const metricId = deps.metricsRecorder?.startTask({
      sessionId: chatId,
      taskDescription: lastUserMessage.slice(0, 200),
      taskType:
        isInteractive
          ? "interactive"
          : request.parentMetricId
            ? "subtask"
            : "background",
      parentTaskId: request.parentMetricId,
      // GAP1: attribute the metric to the retrieved instincts (v1 parity: runAgentLoop :5198-5203).
      instinctIds: matchedInstinctIds,
    });

    // iterationHealth + healthAdapter are now passed in (shared with the FailureLedger's core) — the
    // v2-background-livelock fix. Previously created here as a SEPARATE instance the ledger never saw.
    const onUsage = request.onUsage as ((usage: TaskUsageEvent) => void) | undefined;
    const runCtx: EngineRunContext = {
      onUsage,
      iterationHealth,
      healthAdapter,
      session,
      requestText: lastUserMessage,
      chatId,
      metricId,
      toolExecMode:
        isInteractive
          ? "interactive"
          : request.mode === "supervisor-node"
            ? "delegated" // v1 parity: supervisor-node workers run as the "delegated" tool-exec mode
            : "background",
      workspaceLease: request.workspaceLease,
      workspaceLeaseRetained: request.workspaceLeaseRetained,
      goalContext: request.goalContext,
      realTreeRun: request.workspacePolicy === "none",
      executionJournal: bundle.executionJournal,
      selfVerification: bundle.selfVerification,
      stradaConformance: bundle.stradaConformance,
      errorRecovery: bundle.errorRecovery,
      taskPlanner: bundle.taskPlanner,
      controlLoopTracker: bundle.controlLoopTracker ?? undefined,
      systemPrompt,
      goalsDecomposed: false,
      identityKey,
      userId: request.userId,
      // An interactive run continues the chat's session, whose owner processMessage keeps
      // (and clears once a second person speaks). Any other run's transcript is this one
      // request's, so its speaker owns it under the same rule.
      memoryOwnerId: isInteractive
        ? session.memoryOwnerId
        : resolveConversationOwner(request.userId, request.conversationId),
      channelType: request.channelType,
      attachments: request.attachments,
      conversationScope,
      projectWorldFingerprint,
      executionStrategy: undefined,
      lastAssignment: undefined,
      lastToolNames: [],
      lastProviderCapabilities: undefined,
      cumulativeOutputTokens: 0,
      taskStartedAtMs: Date.now(),
      progressLanguage: deps.defaultLanguage as ProgressLanguage,
      progressTitle: queryText.replace(/\s+/g, " ").trim().slice(0, 80) || "Task",
      emitProgress: () => {
        /* worker/background progress is surfaced via the V2 event bus, not this v1 sink */
      },
      // v1 parity: worker/background runs get a live collector so the SHARED handlers
      // (end-turn verifier :452, reflection, tool-exec delegation :91) accumulate
      // verifierResult / childWorkerResults exactly as they did for runWorkerTask; the
      // result projection reads them back. Interactive stays collector-less (as v1).
      workerCollector: isInteractive ? undefined : { toolTrace: [], childWorkerResults: [] },
      // audited 2026-09-02: hardcoded `undefined` although `profile` (loaded above, carrying the
      // store's `language`) is in scope — every reader (worker terminal text in synthesizeFinal,
      // the interactive empty-response fallback) fell back to the daemon default language.
      profileLanguage: profile?.language,
      joinsParentEpisode,
      workerMonitorScope,
      memoryRefresher,
      recallLedger: new RecallLedger(),
      fixedExecutionStrategy,
      plainLoopStepIndex: 0, // BUG#1 P2: per-run tool-batch counter for the plain-loop live step DAG.
    };

    const setup: PortRunSetup = {
      systemPrompt,
      session: session as unknown as PortRunSetup["session"],
      executionJournal: bundle.executionJournal,
      memoryRefresher,
      identityKey,
      fallbackProvider,
      iterationHealth,
      metricId: metricId ?? "",
      enableGoalDetection: deps.taskManager() != null,
      learnedInsights,
      instinctUserId,
    };

    // The join is the LAST setup step (no throwing awaits remain) — see the derivation comment
    // above; a joined card is now guaranteed to be settled by persistTerminal's finally.
    if (joinsParentEpisode) {
      deps.monitorLifecycle()?.joinEpisode(conversationScope, queryText, workerMonitorScope);
    }

    return { setup, runCtx };
  }

  /**
   * Provider-aware context-window trim for the v2 run. Mirrors runAgentLoop's trim (orchestrator.ts
   * ~4669): trimSession to the recommended max messages, then persist the trimmed tail to memory.
   * Idempotent across iterations (trimSession is a no-op when already within bounds).
   */
export function trimContextWindowForRun(
    deps: SetupDeps,
    session: Session,
    _mode: "interactive" | "background",
    runCtx: EngineRunContext,
  ): void {
    const providerInfo = deps.providerManager.getActiveInfo?.(runCtx.identityKey);
    const providerName = providerInfo?.providerName ?? deps.providerManager.getProvider(runCtx.identityKey).name;
    const trimmed = deps.sessionManager.trimSession(
      session,
      getRecommendedMaxMessages(
        providerName,
        providerInfo?.model,
        deps.modelIntelligence,
        deps.providerManager.getProviderCapabilities?.(providerName, providerInfo?.model),
        providerName,
      ),
    );
    if (trimmed.length > 0) {
      void deps.sessionManager.persistSessionToMemory(
        runCtx.chatId,
        trimmed,
        /* force */ true,
        undefined,
        { userId: runCtx.memoryOwnerId },
      );
    }
  }
