import { describe, it, expect, beforeEach, vi, afterEach } from "vitest";
import { ProviderRouter } from "./provider-router.js";
import type { ProviderManagerRef } from "./provider-router.js";
import type { TaskClassification, PhaseOutcome, PhaseOutcomeStatus } from "./routing-types.js";
import type { ProviderCapabilities } from "../../agents/providers/provider.interface.js";
import type { TrajectoryPhaseSignalRetriever } from "./trajectory-phase-signal-retriever.js";
import { DynamicBehavioralProfileStore } from "../../agents/providers/dynamic-behavioral-profiles.js";
import * as providerKnowledge from "../../agents/providers/provider-knowledge.js";

/* ------------------------------------------------------------------ */
/*  Helpers                                                           */
/* ------------------------------------------------------------------ */

function createMockManager(
  providers: Array<{
    name: string;
    label: string;
    defaultModel: string;
    capabilities?: ProviderCapabilities;
    catalogUpdatedAt?: number;
    catalogFreshnessScore?: number;
    catalogAgeMs?: number;
    catalogStale?: boolean;
    officialAlignmentScore?: number;
    capabilityDriftReasons?: string[];
  }>,
  executionPools: Record<string, string[]> = {},
): ProviderManagerRef {
  return {
    listAvailable: () => providers.map(({ capabilities: _capabilities, ...provider }) => provider),
    listExecutionCandidates: (identityKey?: string) => {
      const allowed = identityKey ? executionPools[identityKey] : undefined;
      const scopedProviders = allowed
        ? providers.filter((provider) => allowed.includes(provider.name))
        : providers;
      return scopedProviders.map((provider) => ({
        ...provider,
        capabilities: provider.capabilities ?? null,
      }));
    },
    describeAvailable: () => providers.map((provider) => ({
      ...provider,
      capabilities: provider.capabilities ?? null,
    })),
    getCatalogSnapshot: (identityKey?: string) => ({
      generatedAt: 123,
      assignmentVersion: identityKey === "user-1" ? 7 : 3,
      stale: false,
      degraded: false,
      health: {
        stale: false,
        degraded: false,
        freshnessScore: 0.91,
        alignmentScore: 0.88,
        updatedAt: 123,
      },
      activeProvider: identityKey === "user-1" ? "beta" : "alpha",
      activeModel: identityKey === "user-1" ? "beta-model" : "alpha-model",
      providers: providers.map((provider) => ({
        name: provider.name,
        label: provider.label,
        defaultModel: provider.defaultModel,
        model: provider.defaultModel,
        active: identityKey ? provider.name === (identityKey === "user-1" ? "beta" : "alpha") : false,
        catalogUpdatedAt: provider.catalogUpdatedAt,
        catalogFreshnessScore: provider.catalogFreshnessScore,
        catalogAgeMs: provider.catalogAgeMs,
        catalogStale: provider.catalogStale,
        officialAlignmentScore: provider.officialAlignmentScore,
        capabilityDriftReasons: provider.capabilityDriftReasons ?? [],
      })),
    }),
    isAvailable: (name: string) => providers.some((p) => p.name === name),
  };
}

const SINGLE_PROVIDER = [
  {
    name: "ollama",
    label: "Ollama (Local)",
    defaultModel: "llama3.3",
    capabilities: {
      maxTokens: 4096,
      streaming: true,
      structuredStreaming: false,
      toolCalling: true,
      vision: false,
      systemPrompt: true,
      contextWindow: 8_000,
      thinkingSupported: false,
      specialFeatures: ["local_inference"],
    },
  },
];

const MULTI_PROVIDERS = [
  {
    name: "ollama",
    label: "Ollama (Local)",
    defaultModel: "llama3.3",
    capabilities: {
      maxTokens: 4096,
      streaming: true,
      structuredStreaming: false,
      toolCalling: true,
      vision: false,
      systemPrompt: true,
      contextWindow: 8_000,
      thinkingSupported: false,
      specialFeatures: ["local_inference"],
    },
  },
  {
    name: "claude",
    label: "Anthropic Claude",
    defaultModel: "claude-sonnet-4-6-20250514",
    capabilities: {
      maxTokens: 8192,
      streaming: true,
      structuredStreaming: false,
      toolCalling: true,
      vision: true,
      systemPrompt: true,
      contextWindow: 1_000_000,
      thinkingSupported: true,
      specialFeatures: ["prompt_caching", "adaptive_thinking"],
    },
  },
  {
    name: "groq",
    label: "Groq",
    defaultModel: "llama-3.3-70b-versatile",
    capabilities: {
      maxTokens: 8192,
      streaming: true,
      structuredStreaming: false,
      toolCalling: true,
      vision: false,
      systemPrompt: true,
      contextWindow: 128_000,
      thinkingSupported: false,
      specialFeatures: ["fast_inference"],
    },
  },
  {
    name: "deepseek",
    label: "DeepSeek",
    defaultModel: "deepseek-chat",
    capabilities: {
      maxTokens: 8192,
      streaming: true,
      structuredStreaming: false,
      toolCalling: true,
      vision: false,
      systemPrompt: true,
      contextWindow: 128_000,
      thinkingSupported: true,
      specialFeatures: ["reasoning", "context_caching"],
    },
  },
];

// ollama prices at $0 (src/common/cost-model.ts), so free seats first (task #101)
// routes every task to it while it is live. The cases that measure scoring
// between seats (preset weights, reflection diversity, the health gate) run on
// the priced seats; provider-router-free-seats.test.ts holds the free-first rule.
const PRICED_PROVIDERS = MULTI_PROVIDERS.filter((provider) => provider.name !== "ollama");

const planningTask: TaskClassification = {
  type: "planning",
  complexity: "complex",
  criticality: "high",
};

const simpleTask: TaskClassification = {
  type: "simple-question",
  complexity: "trivial",
  criticality: "low",
};

const codeGenTask: TaskClassification = {
  type: "code-generation",
  complexity: "moderate",
  criticality: "medium",
};

const PARITY_PROVIDERS = [
  {
    name: "alpha",
    label: "Alpha",
    defaultModel: "alpha-model",
    capabilities: {
      maxTokens: 8192,
      streaming: true,
      structuredStreaming: false,
      toolCalling: true,
      vision: false,
      systemPrompt: true,
      contextWindow: 128_000,
      thinkingSupported: true,
      specialFeatures: ["reasoning"],
    },
  },
  {
    name: "beta",
    label: "Beta",
    defaultModel: "beta-model",
    capabilities: {
      maxTokens: 8192,
      streaming: true,
      structuredStreaming: false,
      toolCalling: true,
      vision: false,
      systemPrompt: true,
      contextWindow: 128_000,
      thinkingSupported: true,
      specialFeatures: ["reasoning"],
    },
  },
];

/* ------------------------------------------------------------------ */
/*  Tests                                                             */
/* ------------------------------------------------------------------ */

describe("ProviderRouter", () => {
  describe("single provider", () => {
    it("returns the only available provider directly", () => {
      const manager = createMockManager(SINGLE_PROVIDER);
      const router = new ProviderRouter(manager, "balanced");

      const decision = router.resolve(planningTask);

      expect(decision.provider).toBe("ollama");
      expect(decision.reason).toBe("only available provider");
    });

    it("keeps zero-overhead fast path without scanning replay storage", () => {
      const manager = createMockManager(SINGLE_PROVIDER);
      const retriever: TrajectoryPhaseSignalRetriever = {
        getSignalsForTask: () => {
          throw new Error("replay scan should not run for a single provider");
        },
        getSignalForProvider: () => null,
      };
      const router = new ProviderRouter(manager, "balanced", {
        trajectoryPhaseSignalRetriever: retriever,
      });

      const decision = router.resolve(planningTask, "planning", {
        taskDescription: "Fix the Unity editor crash during 100-level generation",
        projectWorldFingerprint: "root tiki arrows modules castle systems 9",
      });

      expect(decision.provider).toBe("ollama");
      expect(decision.reason).toBe("only available provider");
    });
  });

  describe("multi-provider selection", () => {
    it("selects a capable provider for planning tasks", () => {
      const manager = createMockManager(PRICED_PROVIDERS);
      const router = new ProviderRouter(manager, "performance");

      const decision = router.resolve(planningTask);

      // Claude has best reasoning/nuanced strengths for planning
      expect(decision.provider).toBe("claude");
      expect(decision.reason).toContain("planning");
    });

    it("selects a cheap provider for simple questions in budget mode", () => {
      const manager = createMockManager(PRICED_PROVIDERS);
      const router = new ProviderRouter(manager, "budget");

      const decision = router.resolve(simpleTask);

      // Budget mode favors cheap providers (ollama or groq)
      expect(["ollama", "groq"]).toContain(decision.provider);
      expect(decision.reason).toContain("cost-effective");
    });

    it("prefers fresher and more aligned catalog telemetry when providers are otherwise close", () => {
      const manager = createMockManager([
        {
          ...PARITY_PROVIDERS[0]!,
          catalogUpdatedAt: Date.now() - 30 * 60 * 1000,
          catalogFreshnessScore: 0.98,
          officialAlignmentScore: 0.95,
          catalogStale: false,
        },
        {
          ...PARITY_PROVIDERS[1]!,
          catalogUpdatedAt: Date.now() - 9 * 24 * 60 * 60 * 1000,
          catalogFreshnessScore: 0.28,
          officialAlignmentScore: 0.35,
          catalogStale: true,
          capabilityDriftReasons: ["default-model-missing-from-official-catalog"],
        },
      ]);
      const router = new ProviderRouter(manager, "balanced");

      const decision = router.resolve(planningTask, "planning");

      expect(decision.provider).toBe("alpha");
      expect(decision.catalogSignal).toEqual(expect.objectContaining({
        freshnessScore: 0.98,
        alignmentScore: 0.95,
        stale: false,
      }));
    });

    it("exposes catalog assignment metadata through resolveWithCatalog", () => {
      const manager = createMockManager(SINGLE_PROVIDER);
      const router = new ProviderRouter(manager, "balanced");

      const decision = router.resolveWithCatalog(planningTask, "planning", {
        identityKey: "user-1",
      });

      expect(decision).toEqual(expect.objectContaining({
        provider: "ollama",
        model: "llama3.3",
        assignmentVersion: 7,
        reason: expect.any(String),
      }));
      expect(decision.catalog).toEqual(expect.objectContaining({
        stale: false,
        degraded: false,
        freshnessScore: expect.any(Number),
        alignmentScore: expect.any(Number),
      }));
    });
  });

  describe("routing decisions", () => {
    it("records routing decisions", () => {
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      router.resolve(planningTask, undefined, { identityKey: "user-1" });
      router.resolve(simpleTask, undefined, { identityKey: "user-1" });
      router.resolve(codeGenTask, undefined, { identityKey: "user-2" });

      const decisions = router.getRecentDecisions(10);
      expect(decisions).toHaveLength(3);
      expect(decisions[0]!.task.type).toBe("planning");
      expect(decisions[1]!.task.type).toBe("simple-question");
      expect(decisions[2]!.task.type).toBe("code-generation");

      const userOneDecisions = router.getRecentDecisions(10, "user-1");
      expect(userOneDecisions).toHaveLength(2);
      expect(userOneDecisions.every((decision) => decision.identityKey === "user-1")).toBe(true);
    });

    it("limits stored decisions to max", () => {
      const manager = createMockManager(SINGLE_PROVIDER);
      const router = new ProviderRouter(manager, "balanced");

      for (let i = 0; i < 110; i++) {
        router.resolve(simpleTask);
      }

      const decisions = router.getRecentDecisions(200);
      expect(decisions.length).toBeLessThanOrEqual(100);
    });

    it("records runtime execution traces separately from routing intent", () => {
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      router.recordExecutionTrace({
        provider: "kimi",
        model: "kimi-for-coding",
        role: "executor",
        phase: "executing",
        source: "tool-turn-affinity",
        reason: "kept the active tool-turn provider pinned to preserve provider-specific tool context",
        task: codeGenTask,
        timestamp: 1,
        identityKey: "user-1",
      });
      router.recordExecutionTrace({
        provider: "gemini",
        model: "gemini-2.5-pro",
        role: "reviewer",
        phase: "clarification-review",
        source: "clarification-review",
        reason: "reviewed whether a user-facing clarification was truly necessary",
        task: planningTask,
        timestamp: 2,
        identityKey: "user-2",
      });

      const traces = router.getRecentExecutionTraces(10);
      expect(traces).toHaveLength(2);
      expect(traces[0]).toEqual(expect.objectContaining({
        provider: "kimi",
        model: "kimi-for-coding",
        role: "executor",
        phase: "executing",
        source: "tool-turn-affinity",
      }));
      expect(traces[1]).toEqual(expect.objectContaining({
        provider: "gemini",
        role: "reviewer",
        phase: "clarification-review",
        source: "clarification-review",
      }));
      expect(router.getRecentExecutionTraces(10, "user-1")).toEqual([
        expect.objectContaining({
          provider: "kimi",
          identityKey: "user-1",
        }),
      ]);
    });

    it("records phase outcomes separately from execution traces", () => {
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      router.recordPhaseOutcome({
        provider: "reviewer",
        model: "review-model",
        role: "reviewer",
        phase: "completion-review",
        source: "completion-review",
        status: "replanned",
        reason: "Verifier review requested a new approach.",
        task: planningTask,
        timestamp: 3,
        identityKey: "user-1",
      });
      router.recordPhaseOutcome({
        provider: "synth",
        model: "synth-model",
        role: "synthesizer",
        phase: "synthesis",
        source: "synthesis",
        status: "approved",
        reason: "Synthesis produced the final response.",
        task: codeGenTask,
        timestamp: 4,
        identityKey: "user-2",
      });

      expect(router.getRecentPhaseOutcomes(10)).toEqual([
        expect.objectContaining({
          provider: "reviewer",
          status: "replanned",
        }),
        expect.objectContaining({
          provider: "synth",
          status: "approved",
        }),
      ]);
      expect(router.getRecentPhaseOutcomes(10, "user-1")).toEqual([
        expect.objectContaining({
          provider: "reviewer",
          identityKey: "user-1",
        }),
      ]);
    });

    it("builds an adaptive phase scoreboard and prefers providers with cleaner runtime history", () => {
      const manager = createMockManager(PARITY_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      router.recordPhaseOutcome({
        provider: "beta",
        role: "planner",
        phase: "planning",
        source: "supervisor-strategy",
        status: "approved",
        reason: "Produced a clean plan.",
        task: planningTask,
        timestamp: 10,
        identityKey: "user-1",
      });
      router.recordPhaseOutcome({
        provider: "beta",
        role: "planner",
        phase: "planning",
        source: "supervisor-strategy",
        status: "approved",
        reason: "Follow-up planning also stayed clean.",
        task: planningTask,
        timestamp: 11,
        identityKey: "user-1",
      });
      router.recordPhaseOutcome({
        provider: "alpha",
        role: "planner",
        phase: "planning",
        source: "supervisor-strategy",
        status: "replanned",
        reason: "The plan had to be replaced.",
        task: planningTask,
        timestamp: 12,
        identityKey: "user-1",
      });

      const scoreboard = router.getPhaseScoreboard(10, "user-1");
      expect(scoreboard[0]).toEqual(expect.objectContaining({
        provider: "beta",
        phase: "planning",
        score: expect.any(Number),
        sampleSize: 2,
        verifierCleanRate: expect.any(Number),
        rollbackRate: expect.any(Number),
        repeatedWorldContextCount: expect.any(Number),
      }));
      expect(scoreboard.find((entry) => entry.provider === "beta")!.score).toBeGreaterThan(
        scoreboard.find((entry) => entry.provider === "alpha")!.score,
      );

      const decision = router.resolve(planningTask, "planning", { identityKey: "user-1" });
      expect(decision.provider).toBe("beta");
      expect(decision.reason).toContain("phase score");
    });

    it("penalizes rollback-heavy and verifier-dirty histories even when raw approvals look similar", () => {
      const manager = createMockManager(PARITY_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      router.recordPhaseOutcome({
        provider: "alpha",
        role: "reviewer",
        phase: "completion-review",
        source: "completion-review",
        status: "approved",
        reason: "Approved, but only after several retries.",
        task: planningTask,
        timestamp: 1,
        identityKey: "user-2",
        telemetry: {
          verifierDecision: "approve",
          retryCount: 4,
          rollbackDepth: 2,
          inputTokens: 1200,
          outputTokens: 500,
          failureFingerprint: "same failure path",
          projectWorldFingerprint: "root project a modules castle systems 9",
        },
      });
      router.recordPhaseOutcome({
        provider: "alpha",
        role: "reviewer",
        phase: "completion-review",
        source: "completion-review",
        status: "replanned",
        reason: "Verifier reopened the same failing path.",
        task: planningTask,
        timestamp: 2,
        identityKey: "user-2",
        telemetry: {
          verifierDecision: "replan",
          retryCount: 5,
          rollbackDepth: 3,
          inputTokens: 1500,
          outputTokens: 600,
          failureFingerprint: "same failure path",
          projectWorldFingerprint: "root project a modules castle systems 9",
        },
      });
      router.recordPhaseOutcome({
        provider: "beta",
        role: "reviewer",
        phase: "completion-review",
        source: "completion-review",
        status: "approved",
        reason: "Verifier cleared the path cleanly.",
        task: planningTask,
        timestamp: 3,
        identityKey: "user-2",
        telemetry: {
          verifierDecision: "approve",
          retryCount: 0,
          rollbackDepth: 0,
          inputTokens: 400,
          outputTokens: 200,
          projectWorldFingerprint: "root project a modules combat systems 4",
        },
      });
      router.recordPhaseOutcome({
        provider: "beta",
        role: "reviewer",
        phase: "completion-review",
        source: "completion-review",
        status: "approved",
        reason: "Stayed clean on the follow-up pass.",
        task: planningTask,
        timestamp: 4,
        identityKey: "user-2",
        telemetry: {
          verifierDecision: "approve",
          retryCount: 0,
          rollbackDepth: 0,
          inputTokens: 350,
          outputTokens: 150,
          projectWorldFingerprint: "root project a modules ui systems 3",
        },
      });

      const scoreboard = router.getPhaseScoreboard(10, "user-2");
      const alpha = scoreboard.find((entry) => entry.provider === "alpha");
      const beta = scoreboard.find((entry) => entry.provider === "beta");

      expect(alpha).toBeDefined();
      expect(beta).toBeDefined();
      expect(beta!.score).toBeGreaterThan(alpha!.score);
      expect(alpha!.rollbackRate).toBeGreaterThan(beta!.rollbackRate);
      expect(alpha!.repeatedFailureCount).toBeGreaterThan(beta!.repeatedFailureCount);
      expect(alpha!.repeatedWorldContextCount).toBeGreaterThanOrEqual(beta!.repeatedWorldContextCount);
      expect(alpha!.avgRetryCount).toBeGreaterThan(beta!.avgRetryCount);
    });

    it("uses persisted trajectory replay signals for task-specific phase bias", () => {
      const manager = createMockManager(PARITY_PROVIDERS);
      const retriever: TrajectoryPhaseSignalRetriever = {
        getSignalsForTask: () => [
          {
            provider: "beta",
            phase: "synthesis",
            sampleSize: 3,
            sameWorldMatches: 2,
            successCount: 3,
            failureCount: 0,
            verdictSampleSize: 2,
            verdictScore: 0.91,
            latestTimestamp: 20,
            score: 0.86,
          },
          {
            provider: "alpha",
            phase: "synthesis",
            sampleSize: 2,
            sameWorldMatches: 2,
            successCount: 0,
            failureCount: 2,
            verdictSampleSize: 1,
            verdictScore: 0.22,
            latestTimestamp: 21,
            score: 0.18,
          },
        ],
        getSignalForProvider: () => null,
      };
      const router = new ProviderRouter(manager, "balanced", {
        trajectoryPhaseSignalRetriever: retriever,
      });

      const decision = router.resolve(planningTask, "synthesis", {
        identityKey: "user-3",
        taskDescription: "Fix the Unity editor crash during 100-level generation",
        projectWorldFingerprint: "root tiki arrows modules castle systems 9",
      });

      expect(decision.provider).toBe("beta");
      expect(decision.reason).toContain("replay score");
      expect(decision.reason).toContain("persisted trajectories");
      expect(decision.reason).toContain("verdict");
      expect(decision.replaySignal).toEqual({
        phase: "synthesis",
        score: 0.86,
        sampleSize: 3,
        sameWorldMatches: 2,
        verdictSampleSize: 2,
        verdictScore: 0.91,
        latestTimestamp: 20,
      });
    });
  });

  describe("preset switching", () => {
    it("changes behavior when preset is switched", () => {
      const manager = createMockManager(PRICED_PROVIDERS);
      const router = new ProviderRouter(manager, "budget");

      const budgetDecision = router.resolve(codeGenTask);

      router.setPreset("performance");
      const perfDecision = router.resolve(codeGenTask);

      // Budget favors cheap providers, performance favors capable ones
      // At minimum the weights must have changed
      const weights = router.getWeights();
      expect(weights.costWeight).toBe(0.0);
      expect(weights.capabilityWeight).toBe(0.6);

      // The selected providers should differ (budget → cheap, performance → capable)
      // ollama or groq for budget, claude for performance
      expect(
        budgetDecision.provider !== perfDecision.provider ||
          budgetDecision.reason !== perfDecision.reason,
      ).toBe(true);
    });
  });

  describe("phase diversity", () => {
    it("boosts diversity for reflecting phase", () => {
      const manager = createMockManager(PRICED_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      // First resolve sets lastExecutingProvider
      const execDecision = router.resolve(codeGenTask);
      const executingProvider = execDecision.provider;

      // Reflecting phase should prefer a different provider
      const reflectDecision = router.resolve(codeGenTask, "reflecting");

      // With boosted diversity, the reflecting provider should differ
      // from the executing provider (unless scores are overwhelmingly in favor)
      expect(reflectDecision.provider).not.toBe(executingProvider);
    });

    it("does not crash when reflecting with no previous provider", () => {
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      const decision = router.resolve(codeGenTask, "reflecting");
      expect(decision.provider).toBeDefined();
    });
  });

  describe("identity-scoped execution pools", () => {
    it("routes within the identity-specific execution pool instead of every configured provider", () => {
      const manager = createMockManager(MULTI_PROVIDERS, {
        "chat-1": ["ollama", "groq"],
      });
      const router = new ProviderRouter(manager, "performance");

      const decision = router.resolve(planningTask, undefined, { identityKey: "chat-1" });

      expect(["ollama", "groq"]).toContain(decision.provider);
      expect(decision.provider).not.toBe("claude");
      expect(decision.provider).not.toBe("deepseek");
    });
  });

  describe("per-identity diversity isolation (FIX #10)", () => {
    it("does not let tenant A's last provider bias tenant B's diversity scoring", () => {
      // PARITY_PROVIDERS are scored identically, so the diversity prior is the
      // only tiebreaker. On a fresh router with no prior, a reflecting-phase
      // resolve breaks the tie toward the first provider ("alpha").
      const control = new ProviderRouter(createMockManager(PARITY_PROVIDERS), "balanced");
      const controlProvider = control.resolve(planningTask, "reflecting", {
        identityKey: "tenant-b",
      }).provider;
      expect(controlProvider).toBe("alpha");

      // Now reuse ONE shared router across two tenants. Tenant A resolves first,
      // pinning "alpha" as A's last executing provider. Under the old global
      // state, this would boost diversity AWAY from "alpha" for tenant B and
      // flip B's reflecting pick to "beta" — cross-tenant contamination.
      const shared = new ProviderRouter(createMockManager(PARITY_PROVIDERS), "balanced");
      const tenantALast = shared.resolve(planningTask, undefined, {
        identityKey: "tenant-a",
      }).provider;
      expect(tenantALast).toBe("alpha");

      const tenantBDecision = shared.resolve(planningTask, "reflecting", {
        identityKey: "tenant-b",
      });

      // Tenant B sees its OWN (empty) prior, not tenant A's — identical to control.
      expect(tenantBDecision.provider).toBe(controlProvider);
      expect(tenantBDecision.provider).toBe("alpha");
    });

    it("still applies the diversity prior within a single identity", () => {
      // Sanity: scoping must not disable diversity — within one tenant the
      // last provider is still avoided in the reflecting phase.
      const router = new ProviderRouter(createMockManager(PARITY_PROVIDERS), "balanced");
      const first = router.resolve(planningTask, undefined, { identityKey: "tenant-a" });
      expect(first.provider).toBe("alpha");
      const reflect = router.resolve(planningTask, "reflecting", { identityKey: "tenant-a" });
      expect(reflect.provider).not.toBe("alpha");
    });
  });

  describe("role-agnostic phase bias (FIX #11)", () => {
    it("does not let a provider's reviewer history leak into its executor routing bias", () => {
      // Build phase history for "alpha" in the "executing" phase under TWO roles:
      //  - executor outcomes that are uniformly BAD (failed)
      //  - reviewer outcomes that are uniformly GREAT (approved, clean verifier)
      // Phase scores are aggregated role-agnostically, so the reviewer wins do
      // NOT mask the executor failures when routing the executing phase.
      const buildRouter = () => new ProviderRouter(createMockManager(PARITY_PROVIDERS), "balanced");

      // Reference router: ONLY alpha's bad executor history in "executing".
      const executorOnly = buildRouter();
      for (let i = 0; i < 4; i++) {
        executorOnly.recordPhaseOutcome({
          provider: "alpha",
          role: "executor",
          phase: "executing",
          source: "supervisor-strategy",
          status: "failed",
          reason: "executor run failed",
          task: codeGenTask,
          timestamp: 100 + i,
          identityKey: "tenant-x",
        });
      }
      const executorOnlyScore = executorOnly
        .getPhaseScoreboard(10, "tenant-x")
        .find((entry) => entry.provider === "alpha" && entry.phase === "executing")!;

      // Reference router: ONLY alpha's great reviewer history in "executing".
      // This is the score the OLD bug would have leaked into executor routing.
      const reviewerOnly = buildRouter();
      for (let i = 0; i < 4; i++) {
        reviewerOnly.recordPhaseOutcome({
          provider: "alpha",
          role: "reviewer",
          phase: "executing",
          source: "supervisor-strategy",
          status: "approved",
          reason: "reviewer pass was clean",
          task: codeGenTask,
          timestamp: 200 + i,
          identityKey: "tenant-x",
          telemetry: { verifierDecision: "approve", retryCount: 0, rollbackDepth: 0 },
        });
      }
      const reviewerOnlyScore = reviewerOnly
        .getPhaseScoreboard(10, "tenant-x")
        .find((entry) => entry.provider === "alpha" && entry.phase === "executing")!;

      // Mixed router: same bad executor history PLUS strong reviewer history in
      // the same provider+phase. Reviewer wins must not inflate the executing score.
      const mixed = buildRouter();
      for (let i = 0; i < 4; i++) {
        mixed.recordPhaseOutcome({
          provider: "alpha",
          role: "executor",
          phase: "executing",
          source: "supervisor-strategy",
          status: "failed",
          reason: "executor run failed",
          task: codeGenTask,
          timestamp: 100 + i,
          identityKey: "tenant-x",
        });
      }
      for (let i = 0; i < 4; i++) {
        mixed.recordPhaseOutcome({
          provider: "alpha",
          role: "reviewer",
          phase: "executing",
          source: "supervisor-strategy",
          status: "approved",
          reason: "reviewer pass was clean",
          task: codeGenTask,
          timestamp: 200 + i,
          identityKey: "tenant-x",
          telemetry: { verifierDecision: "approve", retryCount: 0, rollbackDepth: 0 },
        });
      }

      const alphaRows = mixed
        .getPhaseScoreboard(20, "tenant-x")
        .filter((entry) => entry.provider === "alpha" && entry.phase === "executing");

      // Grouping is role-agnostic: exactly ONE alpha row for the executing phase
      // (not one-per-role), so getProviderPhaseScore can no longer pick a
      // best-scoring reviewer row while routing the executor.
      expect(alphaRows).toHaveLength(1);
      const blended = alphaRows[0]!;
      expect(blended.sampleSize).toBe(8); // 4 executor + 4 reviewer, merged

      // The blended score sits STRICTLY BETWEEN the pure-executor score and the
      // pure-reviewer score: reviewer wins are folded in, but they no longer
      // stand in for executor reliability the way the old best-role row did.
      expect(blended.score).toBeGreaterThan(executorOnlyScore.score);
      expect(blended.score).toBeLessThan(reviewerOnlyScore.score);
    });
  });

  describe("snapshot memoization", () => {
    let snapshotSpy: ReturnType<typeof vi.spyOn>;

    beforeEach(() => {
      snapshotSpy = vi.spyOn(providerKnowledge, "getProviderIntelligenceSnapshot");
    });

    afterEach(() => {
      snapshotSpy.mockRestore();
    });

    it("calls the snapshot factory at most N times for N providers in resolve()", () => {
      const n = MULTI_PROVIDERS.length;
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      router.resolve(planningTask);

      expect(snapshotSpy.mock.calls.length).toBeLessThanOrEqual(n);
    });

    it("produces the same provider selection with and without spy instrumentation", () => {
      // Baseline (no spy active yet — previous test restored it)
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "performance");

      // First call goes through the real implementation
      const firstDecision = router.resolve(planningTask);

      // Second call should hit memo for all snapshots but produce an identical selection
      // (reset lastExecutingProvider by creating a fresh router to isolate diversity score)
      const router2 = new ProviderRouter(manager, "performance");
      const secondDecision = router2.resolve(planningTask);

      expect(firstDecision.provider).toBe(secondDecision.provider);
    });

    it("calls the snapshot factory at most N times for N providers in resolveRanked()", () => {
      const n = MULTI_PROVIDERS.length;
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      router.resolveRanked(planningTask);

      expect(snapshotSpy.mock.calls.length).toBeLessThanOrEqual(n);
    });

    it("resolveRanked ordering is unchanged across two calls on the same fixture", () => {
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      const first = router.resolveRanked(codeGenTask);
      // Reset spy count between calls
      snapshotSpy.mockClear();
      const second = router.resolveRanked(codeGenTask);

      expect(first).toEqual(second);
    });
  });

  describe("resolveRanked", () => {
    it("returns all providers sorted by score descending", () => {
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      const ranked = router.resolveRanked(planningTask);

      expect(ranked.length).toBe(MULTI_PROVIDERS.length);
      // All provider names should be present
      for (const provider of MULTI_PROVIDERS) {
        expect(ranked).toContain(provider.name);
      }
    });

    it("returns single provider for single-provider scenarios", () => {
      const manager = createMockManager(SINGLE_PROVIDER);
      const router = new ProviderRouter(manager, "balanced");

      const ranked = router.resolveRanked(planningTask);

      expect(ranked).toEqual(["ollama"]);
    });

    it("does not record a decision (side-effect free)", () => {
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      router.resolveRanked(planningTask);

      expect(router.getRecentDecisions(10)).toHaveLength(0);
    });

    it("respects phase-aware weight adjustment", () => {
      const manager = createMockManager(MULTI_PROVIDERS);
      const router = new ProviderRouter(manager, "balanced");

      // First resolve normally to set lastExecutingProvider
      router.resolve(planningTask);

      const normalRanked = router.resolveRanked(planningTask, "executing");
      const reflectingRanked = router.resolveRanked(planningTask, "reflecting");

      // Both should have all providers
      expect(normalRanked.length).toBe(MULTI_PROVIDERS.length);
      expect(reflectingRanked.length).toBe(MULTI_PROVIDERS.length);
    });
  });
});

describe("ProviderRouter — dynamic behavioral profiles (Tier 2)", () => {
  function phaseOutcome(provider: string, model: string, status: PhaseOutcomeStatus, ts: number): PhaseOutcome {
    return {
      provider, model, role: "executor", phase: "executing", source: "supervisor-strategy",
      status, reason: "test",
      task: { type: "code-generation", complexity: "moderate", criticality: "medium" },
      timestamp: ts,
    };
  }

  it("feeds recorded outcomes into per-model rankings, best first", () => {
    const store = new DynamicBehavioralProfileStore();
    const manager = createMockManager([
      { name: "claude", label: "Claude", defaultModel: "claude-opus-4-8" },
      { name: "groq", label: "Groq", defaultModel: "groq-fast" },
    ]);
    const router = new ProviderRouter(manager, "balanced", { dynamicProfiles: store });

    for (let i = 0; i < 20; i++) {
      router.recordPhaseOutcome(phaseOutcome("claude", "claude-opus-4-8", "approved", 1000 + i));
      router.recordPhaseOutcome(phaseOutcome("groq", "groq-fast", "failed", 1000 + i));
    }
    const ranked = router.getDynamicModelRankings("implementation");
    const claudeModel = ranked.find((r) => r.model === "claude-opus-4-8");
    const groqModel = ranked.find((r) => r.model === "groq-fast");
    expect(claudeModel).toBeDefined();
    expect(groqModel).toBeDefined();
    expect(claudeModel!.score).toBeGreaterThan(groqModel!.score);
  });

  it("prunes de-supported models via the live-models map", () => {
    const store = new DynamicBehavioralProfileStore();
    const manager = createMockManager([{ name: "claude", label: "Claude", defaultModel: "claude-opus-4-8" }]);
    const router = new ProviderRouter(manager, "balanced", { dynamicProfiles: store });
    for (let i = 0; i < 10; i++) {
      router.recordPhaseOutcome(phaseOutcome("claude", "claude-opus-4-8", "approved", 1000 + i));
      router.recordPhaseOutcome(phaseOutcome("claude", "claude-old", "approved", 1000 + i));
    }
    const live = new Map<string, ReadonlySet<string>>([["claude", new Set(["claude-opus-4-8"])]]);
    const models = router.getDynamicModelRankings("implementation", live)
      .filter((r) => r.model).map((r) => r.model);
    expect(models).toContain("claude-opus-4-8");
    expect(models).not.toContain("claude-old");
  });

  it("returns empty rankings + snapshots when no dynamic store is wired", () => {
    const manager = createMockManager([{ name: "claude", label: "Claude", defaultModel: "claude-opus-4-8" }]);
    const router = new ProviderRouter(manager, "balanced");
    router.recordPhaseOutcome(phaseOutcome("claude", "claude-opus-4-8", "approved", 1000));
    expect(router.getDynamicModelRankings("implementation")).toEqual([]);
    expect(router.getDynamicProfileSnapshots()).toEqual([]);
  });
});

// audited 2026-09-02: provider-health.ts's header named ProviderRouter as a health
// consumer, but the router only ever filtered on credential presence. A provider in
// an 8h quota cooldown kept winning resolve() and was stamped into the supervisor
// assignment while the chain silently answered from a sibling — usage, phase
// telemetry and the router's own reliability learning were then credited to a
// provider that produced nothing.
describe("ProviderRouter — provider health gate", () => {
  it("drops a provider in cooldown from the candidate pool", () => {
    const manager = createMockManager(PRICED_PROVIDERS);
    // Without health, "performance" + planning picks claude (see the multi-provider suite).
    const baseline = new ProviderRouter(manager, "performance").resolve(planningTask);
    expect(baseline.provider).toBe("claude");

    const cooled = new Set(["claude"]);
    const router = new ProviderRouter(manager, "performance", {
      providerHealth: { isAvailable: (name) => !cooled.has(name) },
    });
    const decision = router.resolve(planningTask);
    expect(decision.provider).not.toBe("claude");
    expect(MULTI_PROVIDERS.map((p) => p.name)).toContain(decision.provider);
  });

  it("collapses to the single live provider when every other one is cooling", () => {
    const manager = createMockManager(MULTI_PROVIDERS);
    const router = new ProviderRouter(manager, "performance", {
      providerHealth: { isAvailable: (name) => name === "ollama" },
    });
    const decision = router.resolve(planningTask);
    expect(decision.provider).toBe("ollama");
    expect(decision.reason).toBe("only available provider");
  });

  it("keeps the full pool (and says so) when every candidate is cooling, rather than routing to nobody", () => {
    const manager = createMockManager(MULTI_PROVIDERS);
    const router = new ProviderRouter(manager, "performance", {
      providerHealth: { isAvailable: () => false },
    });
    const decision = router.resolve(planningTask);
    expect(decision.provider).toBe("claude");
    expect(decision.reason).toMatch(/every candidate is cooling/i);
  });

  it("applies the health gate inside an explicit allowedProviderNames pool too", () => {
    const manager = createMockManager(MULTI_PROVIDERS);
    const router = new ProviderRouter(manager, "performance", {
      providerHealth: { isAvailable: (name) => name !== "claude" },
    });
    const decision = router.resolve(planningTask, undefined, {
      allowedProviderNames: ["claude", "groq"],
    });
    expect(decision.provider).toBe("groq");
  });
});
