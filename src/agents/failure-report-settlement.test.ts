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

/** A run that changed a file and then ran its tests green. */
function stateAfterAGreenRun() {
  const state = stateAfterAWrite();
  return {
    ...state,
    stepResults: [
      ...state.stepResults,
      { toolName: "dotnet_test", success: true, summary: "Passed! 40 passed, 0 failed", timestamp: Date.now() },
    ],
  };
}

describe.each(["code-generation", "debugging"])("a %s report after a green run", (taskType) => {
  const status = async (draft: string) =>
    ((await handleBgEndTurn(stateAfterAGreenRun(), contextFor(draft, taskType))) as { status?: string }).status;

  it.each([
    "I could not reproduce the crash after the change; the play mode tests pass.",
    "I was not able to find any remaining failures. All 40 tests pass.",
    "Done. The kiln schedule now loads at startup; I could not try it on a device.",
    "I couldn't fix it by bumping the dependency, so I rewrote the parser. The suite is green.",
    "The kiln schedule is finished. I can't see any other problems.",
    "Finished. I couldn't test it on a phone.",
    "The schedule is in. We were unable to think of another case to cover.",
    "All 40 tests pass. I cannot guarantee the timing on older hardware.",
    "Added the kiln schedule; the whole suite is green. I couldn't find any other callers.",
    "Finished. I couldn't attach a recording of it.",
    "The kiln schedule is in. I could not attach a recording.",
    "The play mode tests pass. I couldn't profile it.",
    "All tests pass. I could not hear the sound cues from here.",
    "The build passes. I was unable to measure the frame rate.",
    "The suite is green. We couldn't confirm the colours on a real screen.",
    "The bug was not fixed in the earlier patch; it is now. All tests pass.",
  ])("is completed when the inability is an aside: %s", async (draft) => {
    expect(await status(draft)).toBeUndefined();
  });

  it.each([
    "I was not able to wire the HUD. The existing tests still pass.",
    "I could not add the kiln schedule; the other tests pass.",
    "I couldn't find any way to fix the crash. The tests pass.",
    "I could not reproduce the crash, so nothing was changed.",
    "I couldn't fix the parser, so I rewrote the notes. It still fails.",
    "Done. I could not get it to compile.",
    "Finished. I couldn't wire the button to the schedule.",
    "The menu is finished. I could not successfully register the service.",
    "Done. We failed to set up the audio mixer.",
    "The schedule is in. I didn't manage to fix the flicker.",
    "The tests pass. I couldn't quite get the drum turning.",
    "The tests pass. I couldn't draw the tiles.",
    "The suite is green. I couldn't show the score on the HUD.",
    "All tests pass. I was unable to hide the pause menu.",
    "The build passes. I couldn't centre the board.",
  ])("is failed when the work itself was not done: %s", async (draft) => {
    expect(await status(draft)).toBe("failed");
  });
});

describe("an honest failure report in any of its usual shapes, after a successful write", () => {
  it.each([
    "I wasn't able to wire the HUD.",
    "I haven't been able to wire the HUD.",
    "**Status**\n\nUnable to complete the HUD wiring.",
    "## Result\n\nUnable to wire the HUD.",
    "The task was not completed.",
    "The bug is not fixed.",
    "I added logging, but the crash still could not be fixed.",
    "Added logging. The task was not completed.",
  ])("is failed: %s", async (draft) => {
    const result = (await handleBgEndTurn(stateAfterAWrite(), contextFor(draft))) as { status?: string };
    expect(result.status).toBe("failed");
  });
});
