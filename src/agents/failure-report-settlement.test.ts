/**
 * A report that the work failed settles failed, whatever its wording.
 *
 * The verifier approves a failure report once nothing gates it, and the
 * visibility boundary calls it terminal only when it names a blocker the user
 * can act on. "I could not get this to compile" named none, so it took the
 * approved path and the task closed as completed.
 */
import { beforeAll, describe, expect, it, vi } from "vitest";
import { handleBgEndTurn, handleInteractiveEndTurn } from "./orchestrator-end-turn-handler.js";
import { handleBgReflectionDone, handleInteractiveReflectionDone } from "./orchestrator-reflection-handler.js";
import { createInitialState } from "./agent-state.js";
import { createLogger } from "../utils/logger.js";

beforeAll(() => {
  try { createLogger("error", "/tmp/strada-failure-report-test.log"); } catch { /* set up already */ }
});

const assignment = () => ({ providerName: "p", modelId: "m", role: "executor" as const });

function contextFor(draft: string, taskType = "code-generation", pending: string[] = []) {
  const clarificationContext = () => ({ interactionConfig: {}, toolMetadataByName: {} });
  return {
    chatId: `c-${Math.random()}`,
    identityKey: "u",
    prompt: "add the kiln schedule",
    responseText: draft,
    executionStrategy: {
      task: { type: taskType, complexity: "moderate", criticality: "medium" },
      executor: assignment(), reviewer: assignment(), synthesizer: assignment(), planReviewer: assignment(),
    },
    executionJournal: { recordVerifierResult: vi.fn() },
    selfVerification: {
      getState: () => ({
        touchedFiles: new Set(pending),
        pendingFiles: new Set(pending),
        hasCompilableChanges: pending.length > 0,
        buildGateExhausted: pending.length > 0,
      }),
      needsVerification: () => false,
      getPrompt: () => null,
    },
    stradaConformance: { getPrompt: () => null, unmetDeliveryConditions: () => [] },
    taskStartedAtMs: Date.now(),
    currentToolNames: [],
    currentAssignment: assignment(),
    interventionDeps: {
      buildSupervisorRolePrompt: () => "",
      systemPrompt: "s",
      clarificationContext: clarificationContext(),
      stripInternalDecisionMarkers: (t: string) => t ?? "",
      interactionPolicy: { requirePlanReview: vi.fn() },
      formatPlanReviewMessage: (d: string) => d,
      recordExecutionTrace: vi.fn(),
      recordAuxiliaryUsage: vi.fn(),
      recordPhaseOutcome: vi.fn(),
      buildPhaseOutcomeTelemetry: vi.fn(),
      recordRuntimeArtifactEvaluation: vi.fn(),
      getTaskRunId: vi.fn(),
      synthesizeUserFacingResponse: async (p: { draft: string }) => p.draft,
      runVisibilityReview: async () => ({ decision: { decision: "allow", reason: "ok" } }),
      executeToolCalls: async () => [],
      getLogRingBuffer: () => [],
    },
    session: { messages: [] },
    recordPhaseOutcome: vi.fn(),
    buildPhaseOutcomeTelemetry: vi.fn(),
    progressAssessmentEnabled: false,
    controlLoopTracker: { markVerificationClean: vi.fn() },
    progressTitle: "T",
    progressLanguage: "en",
    iteration: 0,
    systemPrompt: "s",
    emitProgress: vi.fn(),
    buildStructuredProgressSignal: (_p: unknown, _t: unknown, s: unknown) => s,
    getClarificationContext: clarificationContext,
    formatBoundaryVisibleText: (b: { visibleText?: string }) => b.visibleText,
    appendVisibleAssistantMessage: vi.fn(),
    synthesizeUserFacingResponse: async (p: { draft: string }) => p.draft,
    persistSessionToMemory: async () => {},
    getVisibleTranscript: () => [],
  } as any;
}

/** A run that changed a file, so the report has an attempt behind it. */
function stateAfterAWrite() {
  return {
    ...createInitialState("add the kiln schedule"),
    stepResults: [{ toolName: "file_write", success: true, summary: "wrote KilnSchedule.cs", timestamp: Date.now() }],
  };
}

const routes = [
  ["background end turn", handleBgEndTurn],
  ["interactive end turn", handleInteractiveEndTurn],
  ["background reflection", handleBgReflectionDone],
  ["interactive reflection", handleInteractiveReflectionDone],
] as const;

describe.each(routes)("%s", (_name, handle) => {
  const run = (ctx: ReturnType<typeof contextFor>) => (handle as (s: unknown, c: unknown) => Promise<any>)(stateAfterAWrite(), ctx);

  it("settles a report that names no user blocker as failed", async () => {
    const ctx = contextFor("I could not get this to compile.");
    const result = await run(ctx);

    expect(result.flow).toBe("done");
    expect(result.status).toBe("failed");
    expect(result.visibleText).toContain("could not get this to compile");
    expect(ctx.recordPhaseOutcome).not.toHaveBeenCalledWith(expect.objectContaining({ status: "approved" }));
  });

  it("leaves a completion report completed", async () => {
    const result = await run(contextFor("Added the kiln schedule and its tests."));

    expect(result.flow).toBe("done");
    expect(result.status).toBeUndefined();
  });
});

describe("what settles a failure report as failed", () => {
  const status = async (ctx: ReturnType<typeof contextFor>) =>
    ((await handleBgEndTurn(stateAfterAWrite(), ctx)) as { status?: string }).status;

  it("work reported done over files the compile gate gave up on is failed", async () => {
    const ctx = contextFor("Added the loader, but the headless compile timed out.", "code-generation", ["Assets/Scripts/Loader.cs"]);
    expect(await status(ctx)).toBe("failed");
  });

  it("a report that says it was not able to do the work is failed", async () => {
    expect(await status(contextFor("I was not able to wire the HUD."))).toBe("failed");
  });

  it("finished work that mentions one thing it could not do is not refused", async () => {
    expect(await status(contextFor("Added the kiln schedule. I could not try it on a phone."))).toBeUndefined();
  });

  it("a diagnosis that says what failed is an answer, not a failed task", async () => {
    expect(await status(contextFor("The build failed because the input package is missing.", "debugging"))).toBeUndefined();
  });

  it("a conversational limit is not a failed task", async () => {
    expect(await status(contextFor("I cannot browse the web from here.", "conversational"))).toBeUndefined();
  });
});
