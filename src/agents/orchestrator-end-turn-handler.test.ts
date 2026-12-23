/**
 * Basic tests for orchestrator-end-turn-handler.ts
 *
 * These tests verify the EndTurnLoopAction discriminated union and
 * the handler functions' core behavior using minimal stubs.
 */

import { describe, it, expect, vi, beforeAll } from "vitest";
import { handleBgEndTurn, handleInteractiveEndTurn } from "./orchestrator-end-turn-handler.js";
import type { BgEndTurnContext, InteractiveEndTurnContext } from "./orchestrator-end-turn-handler.js";
import { AgentPhase, createInitialState } from "./agent-state.js";
import { createLogger } from "../utils/logger.js";

beforeAll(() => {
  try { createLogger("error", "/tmp/strada-end-turn-test.log"); } catch { /* already initialized */ }
});

// ─── Stub factories ────────────────────────────────────────────────────────────

function makeMinimalAssignment() {
  return {
    providerName: "test-provider",
    modelId: "test-model",
    role: "executor" as const,
  } as any;
}

function makeMinimalStrategy() {
  return {
    task: { type: "code_generation", criticality: "normal" },
    executor: makeMinimalAssignment(),
    reviewer: makeMinimalAssignment(),
    synthesizer: makeMinimalAssignment(),
    planReviewer: makeMinimalAssignment(),
  } as any;
}

function makeMinimalSession() {
  return {
    messages: [] as any[],
    createdAt: Date.now(),
    lastActiveAt: Date.now(),
  } as any;
}

function makeMinimalSelfVerification() {
  return {
    getState: () => ({
      touchedFiles: new Set<string>(),
      lastBuildOk: true,
      lastVerificationAt: null,
    }),
  } as any;
}

function makeMinimalInterventionDeps() {
  return {
    getReviewerAssignment: vi.fn().mockReturnValue(makeMinimalAssignment()),
    classifyTask: vi.fn().mockReturnValue({ type: "code_generation", criticality: "normal" }),
    buildSupervisorRolePrompt: vi.fn().mockReturnValue(""),
    systemPrompt: "test system prompt",
    clarificationContext: { interactionConfig: {}, toolMetadataByName: {} },
    stripInternalDecisionMarkers: vi.fn((t: string) => t ?? ""),
    interactionPolicy: { requirePlanReview: vi.fn() },
    formatPlanReviewMessage: vi.fn((d: string) => `Plan: ${d}`),
    recordExecutionTrace: vi.fn(),
    recordAuxiliaryUsage: vi.fn(),
    recordPhaseOutcome: vi.fn(),
    buildPhaseOutcomeTelemetry: vi.fn(),
    recordRuntimeArtifactEvaluation: vi.fn(),
    getTaskRunId: vi.fn(),
    synthesizeUserFacingResponse: vi.fn(async (p: any) => p.draft || ""),
    runCompletionReviewStages: vi.fn(async () => ({ stages: [], finalDecision: "approve" })),
    runVisibilityReview: vi.fn(async () => ({ decision: { decision: "allow", reason: "safe to surface" } })),
    executeToolCalls: vi.fn(async () => []),
    getLogRingBuffer: vi.fn(() => []),
    buildStructuredProgressSignal: vi.fn((_p, _t, s) => s),
  } as any;
}

// ─── BG End Turn Tests ─────────────────────────────────────────────────────────

describe("handleBgEndTurn", () => {
  it("returns done with clarification ask_user message", async () => {
    const agentState = createInitialState();
    const ctx: BgEndTurnContext = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: "draft text",
      responseUsage: undefined,
      executionStrategy: makeMinimalStrategy(),
      executionJournal: {
        recordVerifierResult: vi.fn(),
      } as any,
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {} as any,
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: {
        ...makeMinimalInterventionDeps(),
        // Override to return ask_user
      },
      session: makeMinimalSession(),
      usageHandler: undefined,
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      progressAssessmentEnabled: false,
      controlLoopTracker: { markVerificationClean: vi.fn() } as any,
      workerCollector: undefined,
      progressTitle: "Test",
      progressLanguage: "en" as any,
      iteration: 0,
      workspaceLease: undefined,
      systemPrompt: "test",
      emitProgress: vi.fn(),
      buildStructuredProgressSignal: vi.fn((_p, _t, s) => s) as any,
      getClarificationContext: () => ({ interactionConfig: {}, toolMetadataByName: {} }) as any,
      formatBoundaryVisibleText: vi.fn((b) => b.visibleText),
      appendVisibleAssistantMessage: vi.fn(),
      synthesizeUserFacingResponse: vi.fn(async (p) => p.draft),
      persistSessionToMemory: vi.fn(async () => {}),
      getVisibleTranscript: vi.fn(() => []),
    };

    // Mock the clarification pipeline to return ask_user
    const originalModule = await import("./orchestrator-intervention-pipeline.js");
    vi.spyOn(originalModule, "resolveDraftClarificationIntervention").mockResolvedValueOnce({
      kind: "ask_user",
      message: "What do you mean?",
    } as any);

    const result = await handleBgEndTurn(agentState, ctx);

    expect(result.flow).toBe("done");
    if (result.flow === "done") {
      expect(result.visibleText).toBe("What do you mean?");
      expect(result.status).toBe("blocked");
      expect(result.awaitsAnswer).toBe(true);
    }

    vi.restoreAllMocks();
  });

  it("passes daemonMode=true into background loop recovery", async () => {
    const agentState = createInitialState();
    const ctx: BgEndTurnContext = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: "draft text",
      responseUsage: undefined,
      executionStrategy: makeMinimalStrategy(),
      executionJournal: { recordVerifierResult: vi.fn() } as any,
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {} as any,
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: makeMinimalInterventionDeps(),
      session: makeMinimalSession(),
      usageHandler: undefined,
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      progressAssessmentEnabled: false,
      controlLoopTracker: { markVerificationClean: vi.fn() } as any,
      workerCollector: undefined,
      progressTitle: "Test",
      progressLanguage: "en" as any,
      iteration: 0,
      workspaceLease: undefined,
      systemPrompt: "test",
      daemonMode: true,
      emitProgress: vi.fn(),
      buildStructuredProgressSignal: vi.fn((_p, _t, s) => s) as any,
      getClarificationContext: () => ({ interactionConfig: {}, toolMetadataByName: {} }) as any,
      formatBoundaryVisibleText: vi.fn((b) => b.visibleText),
      appendVisibleAssistantMessage: vi.fn(),
      synthesizeUserFacingResponse: vi.fn(async (p) => p.draft),
      persistSessionToMemory: vi.fn(async () => {}),
      getVisibleTranscript: vi.fn(() => []),
    };

    const originalModule = await import("./orchestrator-intervention-pipeline.js");
    vi.spyOn(originalModule, "resolveDraftClarificationIntervention").mockResolvedValueOnce({
      kind: "continue",
      gate: "Keep going.",
    } as any);
    const recoverySpy = vi.spyOn(originalModule, "handleBackgroundLoopRecovery").mockResolvedValueOnce({
      action: "blocked",
      message: "Stopped.",
    } as any);

    await handleBgEndTurn(agentState, ctx);

    expect(recoverySpy).toHaveBeenCalledWith(
      expect.objectContaining({ daemonMode: true }),
      expect.anything(),
    );

    vi.restoreAllMocks();
  });

  it("routes final visibility rejection through background loop recovery", async () => {
    const agentState = createInitialState();
    const ctx: BgEndTurnContext = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: "draft text",
      responseUsage: undefined,
      executionStrategy: makeMinimalStrategy(),
      executionJournal: { recordVerifierResult: vi.fn() } as any,
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {} as any,
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: makeMinimalInterventionDeps(),
      session: makeMinimalSession(),
      usageHandler: undefined,
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      progressAssessmentEnabled: false,
      controlLoopTracker: { markVerificationClean: vi.fn() } as any,
      workerCollector: undefined,
      progressTitle: "Test",
      progressLanguage: "en" as any,
      iteration: 0,
      workspaceLease: undefined,
      systemPrompt: "test",
      daemonMode: true,
      emitProgress: vi.fn(),
      buildStructuredProgressSignal: vi.fn((_p, _t, s) => s) as any,
      getClarificationContext: () => ({ interactionConfig: {}, toolMetadataByName: {} }) as any,
      formatBoundaryVisibleText: vi.fn((b) => b.visibleText),
      appendVisibleAssistantMessage: vi.fn(),
      synthesizeUserFacingResponse: vi.fn(async () => "handoff draft"),
      persistSessionToMemory: vi.fn(async () => {}),
      getVisibleTranscript: vi.fn(() => []),
    };

    const originalModule = await import("./orchestrator-intervention-pipeline.js");
    const clarificationModule = await import("./orchestrator-clarification.js");
    vi.spyOn(originalModule, "resolveDraftClarificationIntervention").mockResolvedValueOnce({
      kind: "none",
    } as any);
    vi.spyOn(originalModule, "resolveVerifierIntervention").mockResolvedValueOnce({
      kind: "approve",
      result: { summary: "ok" },
    } as any);
    vi.spyOn(clarificationModule, "decideUserVisibleBoundary")
      .mockReturnValueOnce({ kind: "final_answer" } as any)
      .mockReturnValueOnce({
        kind: "internal_continue",
        gate: "[VISIBILITY LOOP] Continue internally.",
      } as any);
    const recoverySpy = vi.spyOn(originalModule, "handleBackgroundLoopRecovery").mockResolvedValueOnce({
      action: "continue",
      gate: "[VISIBILITY LOOP] Continue internally.",
    } as any);

    const result = await handleBgEndTurn(agentState, ctx);

    expect(recoverySpy).toHaveBeenCalledWith(
      expect.objectContaining({
        daemonMode: true,
        kind: "visibility_internal_continue",
      }),
      expect.anything(),
    );
    expect(result.flow).toBe("continue");
    expect((ctx.session as any).messages).toContainEqual({
      role: "user",
      content: "[VISIBILITY LOOP] Continue internally.",
      systemTurn: true,
    });

    vi.restoreAllMocks();
  });
});

describe("handleBgEndTurn: a plan held for approval waits on a person", () => {
  const context = (): BgEndTurnContext => ({
    chatId: "test-chat",
    identityKey: "test-user",
    prompt: "test prompt",
    responseText: "draft text",
    executionStrategy: makeMinimalStrategy(),
    executionJournal: { recordVerifierResult: vi.fn() },
    selfVerification: makeMinimalSelfVerification(),
    stradaConformance: {},
    taskStartedAtMs: Date.now(),
    currentToolNames: [],
    currentAssignment: makeMinimalAssignment(),
    interventionDeps: makeMinimalInterventionDeps(),
    session: makeMinimalSession(),
    recordPhaseOutcome: vi.fn(),
    buildPhaseOutcomeTelemetry: vi.fn(),
    progressAssessmentEnabled: false,
    controlLoopTracker: { markVerificationClean: vi.fn() },
    progressTitle: "Test",
    progressLanguage: "en",
    iteration: 0,
    systemPrompt: "test",
    emitProgress: vi.fn(),
    buildStructuredProgressSignal: vi.fn((_p: unknown, _t: unknown, s: unknown) => s),
    getClarificationContext: () => ({ interactionConfig: {}, toolMetadataByName: {} }),
    formatBoundaryVisibleText: vi.fn((b: { visibleText: string }) => b.visibleText),
    appendVisibleAssistantMessage: vi.fn(),
    synthesizeUserFacingResponse: vi.fn(async () => "handoff draft"),
    persistSessionToMemory: vi.fn(async () => {}),
    getVisibleTranscript: vi.fn(() => []),
  }) as unknown as BgEndTurnContext;

  /** The turn's action when the boundary reads `kinds`, before and after synthesis. */
  async function endTurn(...kinds: string[]) {
    const pipeline = await import("./orchestrator-intervention-pipeline.js");
    const clarification = await import("./orchestrator-clarification.js");
    vi.spyOn(pipeline, "resolveDraftClarificationIntervention").mockResolvedValueOnce({ kind: "none" } as any);
    vi.spyOn(pipeline, "resolveVerifierIntervention").mockResolvedValueOnce({ kind: "approve", result: { summary: "ok" } } as any);
    const boundary = vi.spyOn(clarification, "decideUserVisibleBoundary");
    for (const kind of kinds) boundary.mockReturnValueOnce({ kind, visibleText: "Plan: three steps." } as any);
    const ctx = context();
    const result = await handleBgEndTurn(createInitialState(), ctx);
    recorded = vi.mocked(ctx.recordPhaseOutcome).mock.calls.map(([params]) => params);
    vi.restoreAllMocks();
    return result;
  }
  let recorded: Array<{ status: string; awaitsOwner?: boolean }> = [];

  it("is recorded as waiting on the owner, which a failure report is not", async () => {
    await endTurn("final_answer", "plan_review");
    expect(recorded).toEqual([expect.objectContaining({ status: "blocked", awaitsOwner: true })]);
    await endTurn("final_answer", "terminal_failure");
    expect(recorded).toEqual([expect.objectContaining({ status: "failed", awaitsOwner: false })]);
  });

  it.each([["the first boundary", ["plan_review"]], ["the boundary after synthesis", ["final_answer", "plan_review"]]])(
    "at %s",
    async (_where, kinds) => {
      expect(await endTurn(...kinds)).toMatchObject({ flow: "done", status: "blocked", awaitsAnswer: true });
    },
  );

  it.each([["terminal_failure"], ["final_answer", "terminal_failure"]])("a failure report does not (%s)", async (...kinds) => {
    expect(await endTurn(...kinds)).toMatchObject({ flow: "done", status: "failed", awaitsAnswer: false });
  });
});

// ─── Interactive End Turn Tests ────────────────────────────────────────────────

describe("handleInteractiveEndTurn", () => {
  it.each([["ask_user", "blocked", true], ["terminal_failure", "failed", false]])(
    "records a %s surfaced to the user with whether it waits on the owner",
    async (kind, status, awaitsOwner) => {
      const ctx = {
        chatId: "test-chat",
        identityKey: "test-user",
        prompt: "test prompt",
        responseText: "draft text",
        executionStrategy: makeMinimalStrategy(),
        executionJournal: { recordVerifierResult: vi.fn() },
        selfVerification: makeMinimalSelfVerification(),
        stradaConformance: {},
        taskStartedAtMs: Date.now(),
        currentToolNames: [],
        currentAssignment: makeMinimalAssignment(),
        interventionDeps: makeMinimalInterventionDeps(),
        session: makeMinimalSession(),
        recordPhaseOutcome: vi.fn(),
        buildPhaseOutcomeTelemetry: vi.fn(),
        systemPrompt: "test",
        defaultLanguage: "en",
      } as unknown as InteractiveEndTurnContext;
      const pipeline = await import("./orchestrator-intervention-pipeline.js");
      vi.spyOn(pipeline, "resolveDraftClarificationIntervention").mockResolvedValueOnce({ kind: "none" } as any);
      vi.spyOn(pipeline, "resolveVerifierIntervention").mockResolvedValueOnce({ kind: "approve", result: { summary: "ok" } } as any);
      vi.spyOn(pipeline, "resolveVisibleDraftDecision").mockResolvedValueOnce({ kind, visibleText: "Which one?", reason: "asked" } as any);

      await handleInteractiveEndTurn(createInitialState(), ctx);

      expect(ctx.recordPhaseOutcome).toHaveBeenCalledWith(expect.objectContaining({ status, awaitsOwner }));
      vi.restoreAllMocks();
    },
  );

  it("returns done with empty response fallback when responseText is undefined", async () => {
    const agentState = createInitialState();
    const ctx: InteractiveEndTurnContext = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: undefined,
      responseUsage: undefined,
      executionStrategy: makeMinimalStrategy(),
      executionJournal: {
        recordVerifierResult: vi.fn(),
      } as any,
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {} as any,
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: makeMinimalInterventionDeps(),
      session: makeMinimalSession(),
      usageHandler: undefined,
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      systemPrompt: "test",
      defaultLanguage: "en",
      profileLanguage: undefined,
    };

    // Mock clarification to return passthrough (no intervention)
    const originalModule = await import("./orchestrator-intervention-pipeline.js");
    vi.spyOn(originalModule, "resolveDraftClarificationIntervention").mockResolvedValueOnce({
      kind: "passthrough",
    } as any);
    vi.spyOn(originalModule, "resolveVerifierIntervention").mockResolvedValueOnce({
      kind: "approve",
      result: { approved: true, summary: "ok", stages: [] },
    } as any);

    const result = await handleInteractiveEndTurn(agentState, ctx);

    expect(result.flow).toBe("done");
    if (result.flow === "done") {
      expect(result.visibleText).toContain("I wasn't able to generate a response");
    }

    vi.restoreAllMocks();
  });

  it("returns done with fallback in Turkish when profileLanguage is tr", async () => {
    const agentState = createInitialState();
    const ctx: InteractiveEndTurnContext = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: undefined,
      responseUsage: undefined,
      executionStrategy: makeMinimalStrategy(),
      executionJournal: {
        recordVerifierResult: vi.fn(),
      } as any,
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {} as any,
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: makeMinimalInterventionDeps(),
      session: makeMinimalSession(),
      usageHandler: undefined,
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      systemPrompt: "test",
      defaultLanguage: "en",
      profileLanguage: "tr",
    };

    const originalModule = await import("./orchestrator-intervention-pipeline.js");
    vi.spyOn(originalModule, "resolveDraftClarificationIntervention").mockResolvedValueOnce({
      kind: "passthrough",
    } as any);
    vi.spyOn(originalModule, "resolveVerifierIntervention").mockResolvedValueOnce({
      kind: "approve",
      result: { approved: true, summary: "ok", stages: [] },
    } as any);

    const result = await handleInteractiveEndTurn(agentState, ctx);

    expect(result.flow).toBe("done");
    if (result.flow === "done") {
      expect(result.visibleText).toContain("yeniden ifade");
    }

    vi.restoreAllMocks();
  });

  it("returns continue when clarification returns internal continue gate", async () => {
    const agentState = createInitialState();
    const ctx: InteractiveEndTurnContext = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: "some draft",
      responseUsage: undefined,
      executionStrategy: makeMinimalStrategy(),
      executionJournal: {
        recordVerifierResult: vi.fn(),
      } as any,
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {} as any,
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: makeMinimalInterventionDeps(),
      session: makeMinimalSession(),
      usageHandler: undefined,
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      systemPrompt: "test",
      defaultLanguage: "en",
      profileLanguage: undefined,
    };

    const originalModule = await import("./orchestrator-intervention-pipeline.js");
    vi.spyOn(originalModule, "resolveDraftClarificationIntervention").mockResolvedValueOnce({
      kind: "continue",
      gate: "Please continue working on this.",
    } as any);

    const result = await handleInteractiveEndTurn(agentState, ctx);

    expect(result.flow).toBe("continue");
    // Session should have the gate message pushed
    expect(ctx.session.messages).toHaveLength(2); // assistant + user gate
    expect(ctx.session.messages[1].content).toBe("Please continue working on this.");

    vi.restoreAllMocks();
  });

  it("routes clarification internal-continue through loop recovery when tracker is present", async () => {
    const agentState = createInitialState();
    const ctx: InteractiveEndTurnContext = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: "some draft",
      responseUsage: undefined,
      executionStrategy: makeMinimalStrategy(),
      executionJournal: {
        recordVerifierResult: vi.fn(),
      } as any,
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {} as any,
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: makeMinimalInterventionDeps(),
      session: makeMinimalSession(),
      usageHandler: undefined,
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      systemPrompt: "test",
      defaultLanguage: "en",
      profileLanguage: undefined,
      progressAssessmentEnabled: false,
      controlLoopTracker: {
        getConsecutiveTextOnlyGates: vi.fn().mockReturnValue(1),
        recordGate: vi.fn().mockReturnValue(null),
        markRecoveryAttempt: vi.fn().mockReturnValue(1),
        hardCapReplan: 5,
        hardCapBlock: 8,
      } as any,
    };

    const originalModule = await import("./orchestrator-intervention-pipeline.js");
    vi.spyOn(originalModule, "resolveDraftClarificationIntervention").mockResolvedValueOnce({
      kind: "continue",
      gate: "Please continue working on this.",
    } as any);
    vi.spyOn(originalModule, "handleBackgroundLoopRecovery").mockResolvedValueOnce({
      action: "replan",
      gate: "[LOOP RECOVERY] Switch to tool execution.",
      summary: "Clarification loop detected.",
    } as any);

    const result = await handleInteractiveEndTurn(agentState, ctx);

    expect(result.flow).toBe("continue");
    if (result.flow === "continue") {
      expect(result.newState.phase).toBe(AgentPhase.REPLANNING);
    }
    expect(ctx.session.messages[1].content).toBe("[LOOP RECOVERY] Switch to tool execution.");

    vi.restoreAllMocks();
  });

  it("hands the run's scope to loop recovery, so its delegate runs inside the run", async () => {
    const agentState = createInitialState();
    const parentRun = { signal: new AbortController().signal } as unknown as NonNullable<InteractiveEndTurnContext["parentRun"]>;
    const ctx: InteractiveEndTurnContext = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: "some draft",
      responseUsage: undefined,
      executionStrategy: makeMinimalStrategy(),
      executionJournal: {
        recordVerifierResult: vi.fn(),
      } as any,
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {} as any,
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: makeMinimalInterventionDeps(),
      session: makeMinimalSession(),
      usageHandler: undefined,
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      systemPrompt: "test",
      defaultLanguage: "en",
      profileLanguage: undefined,
      progressAssessmentEnabled: false,
      parentRun,
      controlLoopTracker: {
        getConsecutiveTextOnlyGates: vi.fn().mockReturnValue(1),
        recordGate: vi.fn().mockReturnValue(null),
        markRecoveryAttempt: vi.fn().mockReturnValue(1),
        hardCapReplan: 5,
        hardCapBlock: 8,
      } as any,
      runTextConsensusIfCritical: vi.fn(async () => {}),
    };

    const originalModule = await import("./orchestrator-intervention-pipeline.js");
    vi.spyOn(originalModule, "resolveDraftClarificationIntervention").mockResolvedValueOnce({
      kind: "continue",
      gate: "Please continue working on this.",
    } as any);
    const recoverySpy = vi.spyOn(originalModule, "handleBackgroundLoopRecovery").mockResolvedValueOnce({
      action: "replan",
      gate: "[LOOP RECOVERY] Switch to tool execution.",
      summary: "Clarification loop detected.",
    } as any);

    await handleInteractiveEndTurn(agentState, ctx);

    expect(recoverySpy.mock.calls[0]![0].parentRun).toBe(parentRun);

    vi.restoreAllMocks();
  });
});

describe("handleInteractiveEndTurn: a replan nobody reviewed", () => {
  it.each([
    [undefined, "replanned"],
    [true, "continued"],
  ])("with reviewUnavailable=%s the turn is recorded %s", async (reviewUnavailable, status) => {
    const recordPhaseOutcome = vi.fn();
    const ctx = {
      chatId: "test-chat",
      identityKey: "test-user",
      prompt: "test prompt",
      responseText: "some draft",
      executionStrategy: makeMinimalStrategy(),
      executionJournal: { recordVerifierResult: vi.fn() },
      selfVerification: makeMinimalSelfVerification(),
      stradaConformance: {},
      taskStartedAtMs: Date.now(),
      currentToolNames: [],
      currentAssignment: makeMinimalAssignment(),
      interventionDeps: makeMinimalInterventionDeps(),
      session: makeMinimalSession(),
      controlLoopTracker: {},
      recordPhaseOutcome,
      buildPhaseOutcomeTelemetry: vi.fn(),
      emitProgress: vi.fn(),
      buildStructuredProgressSignal: vi.fn(),
      runTextConsensusIfCritical: vi.fn(async () => {}),
      systemPrompt: "test",
      defaultLanguage: "en",
    } as unknown as InteractiveEndTurnContext;
    const pipeline = await import("./orchestrator-intervention-pipeline.js");
    vi.spyOn(pipeline, "resolveDraftClarificationIntervention").mockResolvedValueOnce({ kind: "none" } as any);
    vi.spyOn(pipeline, "resolveVerifierIntervention").mockResolvedValueOnce({
      kind: "continue",
      gate: "Verify first.",
      result: { summary: "unverified" },
    } as any);
    vi.spyOn(pipeline, "handleBackgroundLoopRecovery").mockResolvedValueOnce({
      action: "replan",
      gate: "[LOOP RECOVERY]",
      reviewUnavailable,
    });

    await handleInteractiveEndTurn(createInitialState(), ctx);

    expect(recordPhaseOutcome).toHaveBeenCalledWith(expect.objectContaining({ status }));
    vi.restoreAllMocks();
  });
});
