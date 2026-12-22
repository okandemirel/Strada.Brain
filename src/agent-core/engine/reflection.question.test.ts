/**
 * A question asked at the REFLECTING boundary is a question too. Only the
 * end-turn path said so, and a background run that asked while reflecting
 * settled as a bare "blocked": retried as a failure, never read a reply.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../agents/orchestrator-intervention-pipeline.js", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../agents/orchestrator-intervention-pipeline.js")>()),
  resolveDraftClarificationIntervention: vi.fn(),
  resolveVerifierIntervention: vi.fn(),
}));
vi.mock("../../agents/orchestrator-clarification.js", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../agents/orchestrator-clarification.js")>()),
  decideUserVisibleBoundary: vi.fn(),
}));
vi.mock("./render.js", () => ({
  emitVisibleBoundary: vi.fn(async (_d: unknown, _c: unknown, _s: unknown, text: string) => ({ text, marked: false })),
  sanitizeBlockedVisibleText: vi.fn((_d: unknown, text: string) => ({ text, marked: false })),
}));

import {
  resolveDraftClarificationIntervention,
  resolveVerifierIntervention,
} from "../../agents/orchestrator-intervention-pipeline.js";
import { decideUserVisibleBoundary } from "../../agents/orchestrator-clarification.js";
import { AgentPhase, createInitialState, transitionPhase } from "../../agents/agent-state.js";
import { portDispatchReflection, type ReflectionDeps } from "./reflection.js";
import type { EngineRunContext } from "./engine-deps.js";

const clarification = vi.mocked(resolveDraftClarificationIntervention);
const verifier = vi.mocked(resolveVerifierIntervention);
const boundary = vi.mocked(decideUserVisibleBoundary);

const deps = {
  sessionManager: {
    getPendingSelfManagedWriteRejectionVisibleText: () => null,
    formatBoundaryVisibleText: (b: { visibleText: string }) => b.visibleText,
    appendVisibleAssistantMessage: () => {},
    persistSessionToMemory: async () => {},
    getVisibleTranscript: () => [],
  },
  buildInterventionDeps: () => ({ stripInternalDecisionMarkers: (text: string) => text }),
  progressAssessmentEnabled: false,
  buildStructuredProgressSignal: (_p: unknown, _t: unknown, s: unknown) => s,
  getClarificationContext: () => ({}),
  synthesizeUserFacingResponse: async () => "synthesized",
  recordPhaseOutcome: () => {},
} as unknown as ReflectionDeps;

function runCtx(): EngineRunContext {
  return {
    chatId: "c",
    identityKey: "u",
    requestText: "build the orchard game",
    session: { messages: [] },
    executionStrategy: { task: {}, reviewer: {} },
    executionJournal: { recordVerifierResult: () => {} },
    selfVerification: { getState: () => ({ touchedFiles: new Set(), hasCompilableChanges: false }) },
    stradaConformance: { unmetDeliveryConditions: () => [] },
    lastAssignment: { providerName: "p", modelId: "m" },
    lastToolNames: [],
    systemPrompt: "s",
    emitProgress: () => {},
  } as unknown as EngineRunContext;
}

function reflect(decision: "DONE" | "CONTINUE") {
  const agentState = transitionPhase(
    transitionPhase(createInitialState("build the orchard game"), AgentPhase.EXECUTING),
    AgentPhase.REFLECTING,
  );
  return portDispatchReflection(
    deps,
    { mode: "background", agentState, decision, responseText: "Seeds or seasons?", chatId: "c", session: { messages: [] } } as never,
    runCtx(),
  );
}

const question = { kind: "ask_user", message: "Seeds or seasons?" } as const;
const none = { kind: "none" } as never;
const passed = { kind: "approve", result: { decision: "approve", summary: "ok" } } as never;
const planReview = { kind: "plan_review", visibleText: "Here is the plan. Proceed?" } as never;

describe("a question asked at the REFLECTING boundary", () => {
  beforeEach(() => {
    clarification.mockReset().mockResolvedValue(none);
    verifier.mockReset().mockResolvedValue(passed);
    boundary.mockReset().mockReturnValue(none);
  });
  afterEach(() => vi.clearAllMocks());

  it.each(["DONE", "CONTINUE"] as const)("says it asked (%s)", async (decision) => {
    clarification.mockResolvedValue(question as never);

    const out = await reflect(decision);

    expect(out).toMatchObject({ terminal: true, reason: "blocked", awaitsAnswer: true });
  });

  it("counts a plan put up for review, before and after the answer is written out", async () => {
    boundary.mockReturnValue(planReview);
    expect(await reflect("DONE")).toMatchObject({ reason: "blocked", awaitsAnswer: true });

    boundary.mockReset().mockReturnValueOnce(none).mockReturnValue(planReview);
    expect(await reflect("DONE")).toMatchObject({ reason: "blocked", awaitsAnswer: true });
  });

  it("is not claimed for a run that reports it could not finish", async () => {
    boundary.mockReturnValue({ kind: "terminal_failure", visibleText: "I could not build it." } as never);

    const out = await reflect("DONE");

    expect(out.reason).toBe("failed");
    expect(out.awaitsAnswer).toBeUndefined();
  });
});
