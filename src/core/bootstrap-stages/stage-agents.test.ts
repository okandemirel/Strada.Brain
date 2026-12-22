/**
 * Characterization tests for stage-agents.ts
 *
 * Tests focus on the injectable `deps` seam — each stage function accepts a
 * factory-injection object so real sub-systems never have to boot.
 */
import { describe, it, expect, vi } from "vitest";
import type { Config } from "../../config/config.js";
import type * as winston from "winston";
import {
  initializeMultiAgentDelegationStage,
  initializeMemoryConsolidationStage,
  initializeDeploymentStage,
} from "./stage-agents.js";
import { installUsageLedgerHarness } from "../../tests/helpers/usage-ledger-harness.js";
import { waitingPersonOf } from "../../agents/orchestrator-write-gate.js";

// The real rate limiter (usage-ledger harness) logs through the process logger.
vi.mock("../../utils/logger.js", () => {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => log, getLoggerSafe: () => log };
});

// =============================================================================
// SHARED HELPERS
// =============================================================================

function createMockLogger(): winston.Logger {
  return {
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    debug: vi.fn(),
  } as unknown as winston.Logger;
}

/**
 * Minimal config that has agent disabled so tests that want to exercise the
 * early-return path don't need to spin up any real sub-system.
 */
function makeConfig(overrides: Partial<Config> = {}): Config {
  return {
    agent: { enabled: false, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 },
    delegation: { enabled: false, maxDepth: 2, maxConcurrentPerParent: 2, tiers: { local: "o:l3", cheap: "d:d-chat", standard: "g:g-pro", premium: "c:sonnet" }, types: [], verbosity: "normal" },
    deployment: { enabled: false, testCommand: "npm test", targetBranch: "main", requireCleanGit: true, testTimeoutMs: 60000, executionTimeoutMs: 600000, cooldownMinutes: 30, notificationUrgency: "medium" },
    memory: { consolidation: { enabled: false, threshold: 0.85, idleMinutes: 30 }, decay: { exemptDomains: [] }, unified: { dimensions: 384 }, dbPath: "/tmp/test-mem" } as Config["memory"],
    unityProjectPath: "/tmp/game",
    security: { readOnlyMode: false, requireEditConfirmation: true, systemAuth: { requireMfa: false } },
    streamingEnabled: true,
    llmStreamInitialTimeoutMs: 30000,
    llmStreamStallTimeoutMs: 120000,
    language: "en",
    tasks: { concurrencyLimit: 2, messageBurstWindowMs: 5000, messageBurstMaxMessages: 4 },
    strada: { coreRepoUrl: "https://x.invalid/core.git", modulesRepoUrl: "https://x.invalid/modules.git" },
    ...overrides,
  } as Config;
}

// =============================================================================
// MODULE: initializeMultiAgentDelegationStage
// =============================================================================

describe("initializeMultiAgentDelegationStage — agent disabled", () => {
  it("returns an empty object (no agentManager) when config.agent.enabled is false", async () => {
    const result = await initializeMultiAgentDelegationStage({
      config: makeConfig({ agent: { enabled: false } as Config["agent"] }),
      logger: createMockLogger(),
      daemonMode: false,
      // All remaining required params are not reached when agent.enabled is false.
      // Cast to satisfy the TS signature without providing real instances.
    } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]);

    expect(result).toEqual({});
    expect(result.agentManager).toBeUndefined();
    expect(result.agentBudgetTracker).toBeUndefined();
    expect(result.delegationManager).toBeUndefined();
  });
});

describe("initializeMultiAgentDelegationStage — agent enabled, fully injected via deps", () => {
  it("returns agentManager and agentBudgetTracker from the deps factories", async () => {
    const fakeAgentManager = { setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn() };
    const fakeAgentBudgetTracker = { initialize: vi.fn() };
    const fakeAgentRegistry = { initialize: vi.fn() };
    const fakeDaemonStorage = { getDatabase: vi.fn(() => ({})) };
    const fakeOrchestrator = {
  // The stage shares the root's authorization store with every sub-agent.
  authorizationStore: () => new Map<string, readonly string[]>(), addTool: vi.fn() };
    const fakeChannel = {};
    const fakeToolRegistry = { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) };
    const fakeProviderManager = { isAvailable: vi.fn(() => false) };
    const fakeSoulLoader = {};
    const fakeDmPolicy = {};
    const fakeDaemonContext = {} as Record<string, unknown>;
    const fakeStradaDeps = { coreInstalled: false, modulesInstalled: false, mcpInstalled: false, coreSource: "local", modulesSource: "local", mcpSource: "local" };

    const deps = {
      createAgentRegistry: vi.fn(() => fakeAgentRegistry),
      createAgentBudgetTracker: vi.fn(() => fakeAgentBudgetTracker),
      createAgentManager: vi.fn(() => fakeAgentManager),
    };

    const result = await initializeMultiAgentDelegationStage(
      {
        config: makeConfig({ agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"] }),
        logger: createMockLogger(),
        daemonMode: false,
        daemonStorage: fakeDaemonStorage as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["daemonStorage"],
        daemonContext: fakeDaemonContext as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["daemonContext"],
        taskManager: { submit: vi.fn(), on: vi.fn() } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["taskManager"],
        orchestrator: fakeOrchestrator as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["orchestrator"],
        providerManager: fakeProviderManager as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["providerManager"],
        toolRegistry: fakeToolRegistry as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["toolRegistry"],
        channel: fakeChannel as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["channel"],
        metrics: { getSnapshot: vi.fn(() => ({})) } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["metrics"],
        soulLoader: fakeSoulLoader as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["soulLoader"],
        dmPolicy: fakeDmPolicy as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["dmPolicy"],
        stradaDeps: fakeStradaDeps as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["stradaDeps"],
      },
      deps as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
    );

    expect(result.agentManager).toBe(fakeAgentManager);
    // Measured 2026-08-20: goal decomposition rewrote the user's absolute path
    // out of the sub-goal, so a sub-agent's Orchestrator could derive no
    // authorization and refused the document its task was about. The store has
    // to reach whoever builds an orchestrator.
    expect(
      (deps.createAgentManager.mock.calls[0]![0] as { authorizedPathsStore?: unknown }).authorizedPathsStore,
      "the agent manager was not given the root's authorization store",
    ).toBeDefined();
    expect(result.agentBudgetTracker).toBe(fakeAgentBudgetTracker);
    // delegation disabled → no delegationManager
    expect(result.delegationManager).toBeUndefined();
  });

  it("the background submitter hands the agent's id to the task, so its spend reaches the agent's cap (audit 03.5)", async () => {
    const fakeAgentManager = { setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn() };
    const submit = vi.fn(() => ({ id: "task_of_agent_7" }));
    const deps = {
      createAgentRegistry: vi.fn(() => ({ initialize: vi.fn() })),
      createAgentBudgetTracker: vi.fn(() => ({ initialize: vi.fn() })),
      createAgentManager: vi.fn(() => fakeAgentManager),
    };
    await initializeMultiAgentDelegationStage(
      {
        config: makeConfig({ agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"] }),
        logger: createMockLogger(),
        daemonMode: false,
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["daemonStorage"],
        daemonContext: {} as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["daemonContext"],
        taskManager: { submit, on: vi.fn() } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["taskManager"],
        orchestrator: { authorizationStore: () => new Map<string, readonly string[]>(), addTool: vi.fn() } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["orchestrator"],
        providerManager: { isAvailable: vi.fn(() => false) } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["providerManager"],
        toolRegistry: { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["toolRegistry"],
        channel: {} as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["channel"],
        metrics: { getSnapshot: vi.fn(() => ({})) } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["metrics"],
        soulLoader: {} as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["soulLoader"],
        dmPolicy: {} as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["dmPolicy"],
        stradaDeps: { coreInstalled: false, modulesInstalled: false, mcpInstalled: false, coreSource: "local", modulesSource: "local", mcpSource: "local" } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["stradaDeps"],
      },
      deps as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
    );
    const submitter = fakeAgentManager.setBackgroundTaskSubmitter.mock.calls[0]![0] as (m: unknown, a: unknown, o: unknown) => void;
    submitter({ chatId: "c1", channelType: "cli", text: "do it", userId: "u1" }, { id: "agent_7" }, {});
    expect(submit).toHaveBeenCalledWith("c1", "cli", "do it", expect.objectContaining({ agentId: "agent_7", userId: "u1" }));
    // REQUIRE_EDIT_CONFIRMATION: the sender is the one this task may ask.
    expect(waitingPersonOf("task_of_agent_7")).toEqual({ userId: "u1" });
  });

  it("calls agentRegistry.initialize() during stage boot", async () => {
    const fakeAgentManager = { setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn() };
    const fakeAgentBudgetTracker = { initialize: vi.fn() };
    const fakeAgentRegistry = { initialize: vi.fn() };
    const fakeDaemonStorage = { getDatabase: vi.fn(() => ({})) };
    const fakeOrchestrator = { addTool: vi.fn(), authorizationStore: () => new Map<string, readonly string[]>() };
    const fakeToolRegistry = { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) };
    const fakeProviderManager = { isAvailable: vi.fn(() => false) };
    const fakeDaemonContext = {} as Record<string, unknown>;
    const fakeStradaDeps = { coreInstalled: false, modulesInstalled: false, mcpInstalled: false, coreSource: "local", modulesSource: "local", mcpSource: "local" };

    const deps = {
      createAgentRegistry: vi.fn(() => fakeAgentRegistry),
      createAgentBudgetTracker: vi.fn(() => fakeAgentBudgetTracker),
      createAgentManager: vi.fn(() => fakeAgentManager),
    };

    await initializeMultiAgentDelegationStage(
      {
        config: makeConfig({ agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"] }),
        logger: createMockLogger(),
        daemonMode: false,
        daemonStorage: fakeDaemonStorage as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["daemonStorage"],
        daemonContext: fakeDaemonContext as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["daemonContext"],
        taskManager: { submit: vi.fn(), on: vi.fn() } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["taskManager"],
        orchestrator: fakeOrchestrator as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["orchestrator"],
        providerManager: fakeProviderManager as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["providerManager"],
        toolRegistry: fakeToolRegistry as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["toolRegistry"],
        channel: {} as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["channel"],
        metrics: { getSnapshot: vi.fn(() => ({})) } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["metrics"],
        soulLoader: {} as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["soulLoader"],
        dmPolicy: {} as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["dmPolicy"],
        stradaDeps: fakeStradaDeps as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[0]["stradaDeps"],
      },
      deps as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
    );

    expect(fakeAgentRegistry.initialize).toHaveBeenCalledTimes(1);
    expect(fakeAgentBudgetTracker.initialize).toHaveBeenCalledTimes(1);
  });

  it("hands the process's provider router to the agent manager (N-2)", async () => {
    type StageParams = Parameters<typeof initializeMultiAgentDelegationStage>[0];
    // Chat turns in multi-agent mode run on the manager's orchestrators; without
    // the router they never routed and `/routing info` stayed empty.
    const providerRouter = { setTierRouter: vi.fn() };
    const createAgentManager = vi.fn((_options: unknown) => ({
      setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn(),
    }));
    await initializeMultiAgentDelegationStage(
      {
        config: makeConfig({ agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"] }),
        logger: createMockLogger(),
        daemonMode: false,
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as StageParams["daemonStorage"],
        daemonContext: {} as unknown as StageParams["daemonContext"],
        taskManager: { submit: vi.fn(), on: vi.fn() } as unknown as StageParams["taskManager"],
        orchestrator: { authorizationStore: () => new Map<string, readonly string[]>(), addTool: vi.fn() } as unknown as StageParams["orchestrator"],
        providerManager: { isAvailable: vi.fn(() => false) } as unknown as StageParams["providerManager"],
        toolRegistry: { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) } as unknown as StageParams["toolRegistry"],
        channel: {} as unknown as StageParams["channel"],
        metrics: { getSnapshot: vi.fn(() => ({})) } as unknown as StageParams["metrics"],
        soulLoader: {} as unknown as StageParams["soulLoader"],
        dmPolicy: {} as unknown as StageParams["dmPolicy"],
        stradaDeps: { coreInstalled: false } as unknown as StageParams["stradaDeps"],
        providerRouter,
      },
      {
        createAgentRegistry: vi.fn(() => ({ initialize: vi.fn() })),
        createAgentBudgetTracker: vi.fn(() => ({ initialize: vi.fn() })),
        createAgentManager,
      } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
    );

    const options = createAgentManager.mock.calls[0]![0] as { providerRouter?: unknown };
    expect(options.providerRouter).toBe(providerRouter);
  });

  it("hands the task checkpoint store to the agent manager, whose orchestrators run chat tasks", async () => {
    type StageParams = Parameters<typeof initializeMultiAgentDelegationStage>[0];
    // Only the root orchestrator had the store; a budget- or provider-stopped
    // chat task on a per-agent orchestrator wrote no checkpoint to resume.
    const taskCheckpointStore = { save: vi.fn() } as unknown as StageParams["taskCheckpointStore"];
    const createAgentManager = vi.fn((_options: unknown) => ({
      setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn(),
    }));
    await initializeMultiAgentDelegationStage(
      {
        config: makeConfig({ agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"] }),
        logger: createMockLogger(),
        daemonMode: false,
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as StageParams["daemonStorage"],
        daemonContext: {} as unknown as StageParams["daemonContext"],
        taskManager: { submit: vi.fn(), on: vi.fn() } as unknown as StageParams["taskManager"],
        orchestrator: { authorizationStore: () => new Map<string, readonly string[]>(), addTool: vi.fn() } as unknown as StageParams["orchestrator"],
        providerManager: { isAvailable: vi.fn(() => false) } as unknown as StageParams["providerManager"],
        toolRegistry: { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) } as unknown as StageParams["toolRegistry"],
        channel: {} as unknown as StageParams["channel"],
        metrics: { getSnapshot: vi.fn(() => ({})) } as unknown as StageParams["metrics"],
        soulLoader: {} as unknown as StageParams["soulLoader"],
        dmPolicy: {} as unknown as StageParams["dmPolicy"],
        stradaDeps: { coreInstalled: false } as unknown as StageParams["stradaDeps"],
        taskCheckpointStore,
      },
      {
        createAgentRegistry: vi.fn(() => ({ initialize: vi.fn() })),
        createAgentBudgetTracker: vi.fn(() => ({ initialize: vi.fn() })),
        createAgentManager,
      } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
    );

    const options = createAgentManager.mock.calls[0]![0] as { taskCheckpointStore?: unknown };
    expect(options.taskCheckpointStore).toBe(taskCheckpointStore);
  });

  it("hands STREAMING_ENABLED to the agent and delegation managers (N-3)", async () => {
    type StageParams = Parameters<typeof initializeMultiAgentDelegationStage>[0];
    const createAgentManager = vi.fn((_options: unknown) => ({
      setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn(),
      getDefaultAgentCapUsd: () => 5,
    }));
    const createDelegationManager = vi.fn((_options: unknown) => ({ delegate: vi.fn() }));
    await initializeMultiAgentDelegationStage(
      {
        config: makeConfig({
          streamingEnabled: false,
          agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"],
          delegation: {
            enabled: true, maxDepth: 2, maxConcurrentPerParent: 2,
            tiers: { local: "o:l3", cheap: "d:d-chat", standard: "g:g-pro", premium: "c:sonnet" },
            types: [{ name: "code_review", tier: "cheap", timeoutMs: 60000, maxIterations: 10 }],
            verbosity: "normal",
          } as Config["delegation"],
        }),
        logger: createMockLogger(),
        daemonMode: false,
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as StageParams["daemonStorage"],
        daemonContext: {} as unknown as StageParams["daemonContext"],
        taskManager: { submit: vi.fn(), on: vi.fn() } as unknown as StageParams["taskManager"],
        orchestrator: { authorizationStore: () => new Map<string, readonly string[]>(), addTool: vi.fn() } as unknown as StageParams["orchestrator"],
        providerManager: { isAvailable: vi.fn(() => false) } as unknown as StageParams["providerManager"],
        toolRegistry: { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) } as unknown as StageParams["toolRegistry"],
        channel: {} as unknown as StageParams["channel"],
        metrics: { getSnapshot: vi.fn(() => ({})) } as unknown as StageParams["metrics"],
        soulLoader: {} as unknown as StageParams["soulLoader"],
        dmPolicy: {} as unknown as StageParams["dmPolicy"],
        stradaDeps: { coreInstalled: false } as unknown as StageParams["stradaDeps"],
      },
      {
        createAgentRegistry: vi.fn(() => ({ initialize: vi.fn(), getById: vi.fn(() => undefined) })),
        createAgentBudgetTracker: vi.fn(() => ({ initialize: vi.fn() })),
        createAgentManager,
        createDelegationLog: vi.fn(() => ({})),
        createTierRouter: vi.fn(() => ({})),
        createDelegationManager,
      } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
    );

    expect((createAgentManager.mock.calls[0]![0] as { streamingEnabled?: boolean }).streamingEnabled).toBe(false);
    expect((createDelegationManager.mock.calls[0]![0] as { streamingEnabled?: boolean }).streamingEnabled).toBe(false);
  });

  it("hands the root's code index to the delegation manager, whose delegates inject its context (#66)", async () => {
    // Measured on a real model (docs/memory entry 2026-12-11): the owner chose to pass it.
    type StageParams = Parameters<typeof initializeMultiAgentDelegationStage>[0];
    const ragPipeline = { search: vi.fn(), formatContext: vi.fn() } as unknown as NonNullable<StageParams["ragPipeline"]>;
    const createDelegationManager = vi.fn((_options: unknown) => ({ delegate: vi.fn() }));
    await initializeMultiAgentDelegationStage(
      {
        config: makeConfig({
          agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"],
          delegation: {
            enabled: true, maxDepth: 2, maxConcurrentPerParent: 2,
            tiers: { local: "o:l3", cheap: "d:d-chat", standard: "g:g-pro", premium: "c:sonnet" },
            types: [{ name: "code_review", tier: "cheap", timeoutMs: 60000, maxIterations: 10 }],
            verbosity: "normal",
          } as Config["delegation"],
        }),
        logger: createMockLogger(),
        daemonMode: false,
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as StageParams["daemonStorage"],
        daemonContext: {} as unknown as StageParams["daemonContext"],
        taskManager: { submit: vi.fn(), on: vi.fn() } as unknown as StageParams["taskManager"],
        orchestrator: { authorizationStore: () => new Map<string, readonly string[]>(), addTool: vi.fn() } as unknown as StageParams["orchestrator"],
        providerManager: { isAvailable: vi.fn(() => false) } as unknown as StageParams["providerManager"],
        toolRegistry: { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) } as unknown as StageParams["toolRegistry"],
        channel: {} as unknown as StageParams["channel"],
        soulLoader: {} as unknown as StageParams["soulLoader"],
        dmPolicy: {} as unknown as StageParams["dmPolicy"],
        stradaDeps: { coreInstalled: false } as unknown as StageParams["stradaDeps"],
        ragPipeline,
      } as StageParams,
      {
        createAgentRegistry: vi.fn(() => ({ initialize: vi.fn(), getById: vi.fn(() => undefined) })),
        createAgentBudgetTracker: vi.fn(() => ({ initialize: vi.fn() })),
        createAgentManager: vi.fn(() => ({
          setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn(),
          getDefaultAgentCapUsd: () => 5,
        })),
        createDelegationLog: vi.fn(() => ({})),
        createTierRouter: vi.fn(() => ({})),
        createDelegationManager,
      } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
    );

    expect((createDelegationManager.mock.calls[0]![0] as { ragPipeline?: unknown }).ragPipeline).toBe(ragPipeline);
  });

  describe("per-agent memory embedder", () => {
    type StageParams = Parameters<typeof initializeMultiAgentDelegationStage>[0];
    type MemoryConfigSeen = {
      dimensions: number;
      embedding?: {
        dimensions: number;
        embeddingProvider?: (text: string) => Promise<number[]>;
        embeddingProviderBatch?: (texts: string[]) => Promise<number[][]>;
        embeddingProviderId?: string;
      };
    };

    async function memoryConfigFor(cachedEmbeddingProvider: unknown): Promise<MemoryConfigSeen> {
      const createAgentManager = vi.fn((_options: unknown) => ({
        setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn(),
      }));
      await initializeMultiAgentDelegationStage(
        {
          config: makeConfig({ agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"] }),
          logger: createMockLogger(),
          daemonMode: false,
          daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as StageParams["daemonStorage"],
          daemonContext: {} as unknown as StageParams["daemonContext"],
          taskManager: { submit: vi.fn(), on: vi.fn() } as unknown as StageParams["taskManager"],
          orchestrator: { authorizationStore: () => new Map<string, readonly string[]>(), addTool: vi.fn() } as unknown as StageParams["orchestrator"],
          providerManager: { isAvailable: vi.fn(() => false) } as unknown as StageParams["providerManager"],
          toolRegistry: { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) } as unknown as StageParams["toolRegistry"],
          channel: {} as unknown as StageParams["channel"],
          metrics: { getSnapshot: vi.fn(() => ({})) } as unknown as StageParams["metrics"],
          soulLoader: {} as unknown as StageParams["soulLoader"],
          dmPolicy: {} as unknown as StageParams["dmPolicy"],
          stradaDeps: { coreInstalled: false } as unknown as StageParams["stradaDeps"],
          cachedEmbeddingProvider: cachedEmbeddingProvider as StageParams["cachedEmbeddingProvider"],
        },
        {
          createAgentRegistry: vi.fn(() => ({ initialize: vi.fn() })),
          createAgentBudgetTracker: vi.fn(() => ({ initialize: vi.fn() })),
          createAgentManager,
        } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
      );
      return (createAgentManager.mock.calls[0]![0] as { memoryConfig: MemoryConfigSeen }).memoryConfig;
    }

    it("hands agent memories the root memory's embedder: its size, both forms and its provenance id", async () => {
      // Agent memories were opened with no provider, so they only ever held
      // hash-fallback vectors.
      const embed = vi.fn(async (texts: string[]) => ({
        embeddings: texts.map(() => [0.5, -0.5, 0.25, -0.25]),
        usage: { totalTokens: texts.length },
      }));
      const provider = { name: "fake", modelId: "fake-embed", dimensions: 4, embed };

      const memoryConfig = await memoryConfigFor(provider);

      expect(memoryConfig.dimensions).toBe(384);
      expect(memoryConfig.embedding?.dimensions).toBe(4);
      expect(memoryConfig.embedding?.embeddingProviderId).toBe("fake:fake-embed:4d");
      await expect(memoryConfig.embedding?.embeddingProvider?.("one")).resolves.toEqual([0.5, -0.5, 0.25, -0.25]);
      await expect(memoryConfig.embedding?.embeddingProviderBatch?.(["a", "b"])).resolves.toHaveLength(2);
      expect(embed).toHaveBeenCalledWith(["one"]);
      expect(embed).toHaveBeenCalledWith(["a", "b"]);
    });

    it("without an embedding provider agent memories stay as they were: no embedder, configured size", async () => {
      const memoryConfig = await memoryConfigFor(undefined);
      expect(memoryConfig.dimensions).toBe(384);
      expect(memoryConfig.embedding).toBeUndefined();
    });
  });
});

describe("initializeMultiAgentDelegationStage — the root orchestrator's delegations", () => {
  type StageParams = Parameters<typeof initializeMultiAgentDelegationStage>[0];
  type ExecutableTool = { name: string; execute: (input: Record<string, unknown>, context: object) => Promise<unknown> };

  /** One boot of the stage; the delegation manager is a fake that records each request. */
  async function boot() {
    const delegate = vi.fn(async (_request: { parentAgentId: string }) => ({ content: "ok", metadata: {} }));
    const createDelegationManager = vi.fn((_options: unknown) => ({ delegate }));
    const addTool = vi.fn();
    await initializeMultiAgentDelegationStage(
      {
        config: makeConfig({
          agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 } as Config["agent"],
          delegation: {
            enabled: true, maxDepth: 2, maxConcurrentPerParent: 2,
            tiers: { local: "o:l3", cheap: "d:d-chat", standard: "g:g-pro", premium: "c:sonnet" },
            types: [{ name: "code_review", tier: "cheap", timeoutMs: 60000, maxIterations: 10 }],
            verbosity: "normal",
          } as Config["delegation"],
        }),
        logger: createMockLogger(),
        daemonMode: false,
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as StageParams["daemonStorage"],
        daemonContext: {} as unknown as StageParams["daemonContext"],
        taskManager: { submit: vi.fn(), on: vi.fn() } as unknown as StageParams["taskManager"],
        orchestrator: { authorizationStore: () => new Map<string, readonly string[]>(), addTool } as unknown as StageParams["orchestrator"],
        providerManager: { isAvailable: vi.fn(() => false) } as unknown as StageParams["providerManager"],
        toolRegistry: { getAllTools: vi.fn(() => []), getMetadataMap: vi.fn(() => new Map()) } as unknown as StageParams["toolRegistry"],
        channel: {} as unknown as StageParams["channel"],
        metrics: { getSnapshot: vi.fn(() => ({})) } as unknown as StageParams["metrics"],
        soulLoader: {} as unknown as StageParams["soulLoader"],
        dmPolicy: {} as unknown as StageParams["dmPolicy"],
        stradaDeps: { coreInstalled: false, modulesInstalled: false } as unknown as StageParams["stradaDeps"],
      },
      {
        createAgentRegistry: vi.fn(() => ({ initialize: vi.fn(), getById: vi.fn(() => undefined) })),
        createAgentBudgetTracker: vi.fn(() => ({ initialize: vi.fn() })),
        createAgentManager: vi.fn(() => ({
          setBackgroundTaskSubmitter: vi.fn(), setTaskManager: vi.fn(), setDelegationFactory: vi.fn(),
          getDefaultAgentCapUsd: () => 5,
        })),
        createDelegationLog: vi.fn(() => ({})),
        createTierRouter: vi.fn(() => ({})),
        createDelegationManager,
      } as unknown as Parameters<typeof initializeMultiAgentDelegationStage>[1],
    );
    const tool = addTool.mock.calls.map(([t]) => t as ExecutableTool).find((t) => t.name === "delegate_code_review")!;
    const options = createDelegationManager.mock.calls[0]![0] as { getAgentBudgetCap: (id: string) => number | undefined };
    const parentFor = async (chatId: string): Promise<string> => {
      await tool.execute({ task: "review OrchardLedger.cs" }, { chatId, projectPath: "/tmp/game", workingDirectory: "/tmp/game", readOnly: false });
      return delegate.mock.calls.at(-1)![0].parentAgentId;
    };
    return { parentFor, options };
  }

  it("books each chat's delegations under one parent id that survives a restart, under the default agent cap", async () => {
    const first = await boot();
    const chatA = await first.parentFor("chat-A");
    const chatB = await first.parentFor("chat-B");
    const restarted = await boot();

    expect(await restarted.parentFor("chat-A")).toBe(chatA);
    // Each chat has its own concurrency pool and cap instead of one shared, uncapped one.
    expect(chatB).not.toBe(chatA);
    expect(first.options.getAgentBudgetCap(chatA)).toBe(5);
  });
});

// =============================================================================
// MODULE: initializeMemoryConsolidationStage
// =============================================================================

describe("initializeMemoryConsolidationStage — consolidation disabled", () => {
  it("returns empty object when consolidation is disabled in config", async () => {
    const result = await initializeMemoryConsolidationStage({
      config: makeConfig({ memory: { consolidation: { enabled: false } } as Config["memory"] }),
      logger: createMockLogger(),
      memoryManager: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["memoryManager"],
      providerManager: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["providerManager"],
      heartbeatLoop: { setConsolidationEngine: vi.fn() },
      daemonContext: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["daemonContext"],
    });
    expect(result).toEqual({});
    expect(result.consolidationEngine).toBeUndefined();
  });

  it("returns empty object when no memoryManager", async () => {
    const result = await initializeMemoryConsolidationStage({
      config: makeConfig({ memory: { consolidation: { enabled: true, threshold: 0.85, idleMinutes: 30 } } as Config["memory"] }),
      logger: createMockLogger(),
      memoryManager: undefined,
      providerManager: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["providerManager"],
      heartbeatLoop: { setConsolidationEngine: vi.fn() },
      daemonContext: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["daemonContext"],
    });
    expect(result).toEqual({});
  });

  it("returns empty object when memoryManager is not an AgentDBAdapter", async () => {
    const result = await initializeMemoryConsolidationStage(
      {
        config: makeConfig({ memory: { consolidation: { enabled: true, threshold: 0.85, idleMinutes: 30 } } as Config["memory"] }),
        logger: createMockLogger(),
        memoryManager: { store: vi.fn() } as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["memoryManager"],
        providerManager: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["providerManager"],
        heartbeatLoop: { setConsolidationEngine: vi.fn() },
        daemonContext: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["daemonContext"],
      },
      {
        // Not an AgentDBAdapter
        isAgentDbAdapter: async () => false,
      },
    );
    expect(result).toEqual({});
  });

  it("uses the factory from deps.createMemoryConsolidationEngine when provided", async () => {
    const fakeEngine = { getStats: vi.fn() };
    const heartbeatLoop = { setConsolidationEngine: vi.fn() };

    const result = await initializeMemoryConsolidationStage(
      {
        config: makeConfig({
          memory: {
            consolidation: { enabled: true, threshold: 0.85, idleMinutes: 30 },
            unified: { dimensions: 384 },
            dbPath: "/tmp/test-mem",
            decay: { exemptDomains: [] },
          } as Config["memory"],
        }),
        logger: createMockLogger(),
        memoryManager: {
          getAgentDBMemory: vi.fn(() => ({
            getConsolidationInternals: vi.fn(() => ({ sqliteDb: {}, entries: [], hnswStore: {} })),
          })),
        } as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["memoryManager"],
        providerManager: { getProvider: vi.fn(() => ({ chat: vi.fn(), name: "test" })) } as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["providerManager"],
        heartbeatLoop,
        daemonContext: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["daemonContext"],
      },
      {
        isAgentDbAdapter: async () => true,
        getConsolidationInternals: () => ({ sqliteDb: {}, entries: [], hnswStore: {} }),
        createMemoryConsolidationEngine: () => Promise.resolve(fakeEngine) as Promise<typeof fakeEngine>,
      } as unknown as Parameters<typeof initializeMemoryConsolidationStage>[1],
    );

    expect(result.consolidationEngine).toBe(fakeEngine);
    expect(heartbeatLoop.setConsolidationEngine).toHaveBeenCalledWith(fakeEngine, expect.objectContaining({ idleMinutes: 30 }));
  });

  it("hands the engine the memory's HNSW write mutex so Phase 3 serializes against storeEntry (audited 2026-09-02)", async () => {
    // getConsolidationInternals deliberately returns hnswWriteMutex and the
    // engine accepts it, but the options literal dropped it — so every
    // production engine ran hnsw.remove/upsert bare while a concurrent
    // storeEntry (or the mutex-held compaction rebuild) wrote the same
    // non-thread-safe index.
    const hnswWriteMutex = { withLock: vi.fn(async (fn: () => Promise<void>) => fn()) };
    let engineOptions: { hnswWriteMutex?: unknown } | undefined;

    await initializeMemoryConsolidationStage(
      {
        config: makeConfig({
          memory: {
            consolidation: { enabled: true, threshold: 0.85, idleMinutes: 30 },
            unified: { dimensions: 384 },
            dbPath: "/tmp/test-mem",
            decay: { exemptDomains: [] },
          } as Config["memory"],
        }),
        logger: createMockLogger(),
        memoryManager: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["memoryManager"],
        providerManager: { getProvider: vi.fn(() => ({ chat: vi.fn(), name: "test" })) } as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["providerManager"],
        heartbeatLoop: { setConsolidationEngine: vi.fn() },
        daemonContext: {} as unknown as Parameters<typeof initializeMemoryConsolidationStage>[0]["daemonContext"],
      },
      {
        isAgentDbAdapter: async () => true,
        getConsolidationInternals: () => ({ sqliteDb: {}, entries: [], hnswStore: {}, hnswWriteMutex }),
        createMemoryConsolidationEngine: (options: unknown) => {
          engineOptions = options as { hnswWriteMutex?: unknown };
          return Promise.resolve({ getStats: vi.fn() });
        },
      } as unknown as Parameters<typeof initializeMemoryConsolidationStage>[1],
    );

    expect(engineOptions?.hnswWriteMutex).toBe(hnswWriteMutex);
  });
});

describe("initializeMemoryConsolidationStage — what a summary costs and which model writes it", () => {
  type StageParams = Parameters<typeof initializeMemoryConsolidationStage>[0];
  type Summarize = (texts: string[]) => Promise<{ summary: string; cost: number; model: string }>;

  function providerAnswering(name: string) {
    return {
      name,
      chat: vi.fn(async () => ({
        text: `summary from ${name}`,
        toolCalls: [],
        stopReason: "end_turn",
        usage: { inputTokens: 200_000, outputTokens: 50_000, totalTokens: 250_000 },
        servedBy: { provider: "deepseek", model: "deepseek-chat" },
      })),
    };
  }

  async function summarizerFor(extra: Partial<StageParams>, consolidation: Record<string, unknown> = {}): Promise<Summarize> {
    let summarize: Summarize | undefined;
    await initializeMemoryConsolidationStage(
      {
        config: makeConfig({
          memory: {
            consolidation: { enabled: true, threshold: 0.85, idleMinutes: 30, modelTier: "cheap", ...consolidation },
            unified: { dimensions: 384 },
            dbPath: "/tmp/test-mem",
            decay: { exemptDomains: [] },
          } as unknown as Config["memory"],
        }),
        logger: createMockLogger(),
        memoryManager: {} as StageParams["memoryManager"],
        providerManager: {
          getProvider: vi.fn(() => providerAnswering("default")),
          getProviderByName: vi.fn(() => null),
        } as unknown as StageParams["providerManager"],
        heartbeatLoop: { setConsolidationEngine: vi.fn() },
        daemonContext: {} as StageParams["daemonContext"],
        ...extra,
      },
      {
        isAgentDbAdapter: async () => true,
        getConsolidationInternals: () => ({ sqliteDb: {}, entries: [], hnswStore: {} }),
        createMemoryConsolidationEngine: (options: { summarizeWithLLM: Summarize }) => {
          summarize = options.summarizeWithLLM;
          return Promise.resolve({ getStats: vi.fn() });
        },
      } as unknown as Parameters<typeof initializeMemoryConsolidationStage>[1],
    );
    return summarize!;
  }

  it("prices each summary and books it as daemon spend, instead of reporting $0", async () => {
    // The real process ledger (task #72): the summary used to book the cost
    // ledger itself and reach neither /api/metrics nor the rate limiter's wall.
    const ledger = installUsageLedgerHarness();
    try {
      const summarize = await summarizerFor({});

      const result = await summarize(["a", "b"]);

      // deepseek: $0.14 in / $0.28 out per 1M tokens.
      const expected = (200_000 * 0.14 + 50_000 * 0.28) / 1_000_000;
      expect(result.cost).toBeCloseTo(expected, 10);
      expect(result.model).toBe("deepseek-chat");
      // Once each: metrics, the rate limiter's daily total, the cost ledger.
      expect(ledger.counted()).toEqual({ input: 200_000, output: 50_000, dailyTokens: 250_000 });
      expect(ledger.booked).toHaveLength(1);
      expect(ledger.booked[0]!.amount).toBeCloseTo(result.cost, 10);
      expect(ledger.booked[0]).toMatchObject({
        source: "daemon",
        metadata: { model: "deepseek-chat", tokensIn: 200_000, tokensOut: 50_000, triggerName: "memory-consolidation" },
      });
    } finally {
      ledger.uninstall();
    }
  });

  it("summarizes on the provider MEMORY_CONSOLIDATION_MODEL_TIER names in the tier map", async () => {
    const cheap = providerAnswering("cheap-seat");
    const getProviderByName = vi.fn(() => cheap);
    const getProvider = vi.fn(() => providerAnswering("default"));
    const summarize = await summarizerFor({
      providerManager: { getProvider, getProviderByName } as unknown as StageParams["providerManager"],
      tierRouter: { resolveProviderSpec: vi.fn((tier: string) => (tier === "local" ? "ollama:llama3" : "deepseek:deepseek-chat")) },
    }, { modelTier: "local" });

    const result = await summarize(["a", "b"]);

    expect(getProviderByName).toHaveBeenCalledWith("ollama", "llama3");
    expect(cheap.chat).toHaveBeenCalledTimes(1);
    expect(getProvider).not.toHaveBeenCalled();
    expect(result.summary).toBe("summary from cheap-seat");
  });
});

// =============================================================================
// MODULE: initializeDeploymentStage
// =============================================================================

describe("initializeDeploymentStage — deployment disabled", () => {
  it("returns empty object when deployment.enabled is false", async () => {
    const result = await initializeDeploymentStage({
      config: makeConfig({ deployment: { enabled: false } as Config["deployment"] }),
      logger: createMockLogger(),
      daemonConfig: { backoff: { failureThreshold: 3, baseCooldownMs: 10000, maxCooldownMs: 300000 } } as Config["daemon"],
      daemonStorage: { getDatabase: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonStorage"],
      approvalQueue: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["approvalQueue"],
      triggerRegistry: { register: vi.fn() },
      heartbeatLoop: { setDeployTrigger: vi.fn(), onTaskSettled: vi.fn() },
      daemonEventBus: { emit: vi.fn(), on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonEventBus"],
      taskManager: { on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["taskManager"],
      daemonContext: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonContext"],
    });
    expect(result).toEqual({});
    expect(result.deploymentExecutor).toBeUndefined();
    expect(result.readinessChecker).toBeUndefined();
    expect(result.deployTrigger).toBeUndefined();
  });
});

describe("initializeDeploymentStage — fully injected via deps", () => {
  it("returns deploymentExecutor and readinessChecker from deps factories", async () => {
    const fakeReadinessChecker = { validateScriptPath: vi.fn() };
    const fakeDeploymentExecutor = { getStats: vi.fn(() => ({})), getHistory: vi.fn(() => []) };
    const fakeCircuitBreaker = {};
    const fakeDeployTrigger = {};
    const fakeHeartbeatLoop = { setDeployTrigger: vi.fn(), onTaskSettled: vi.fn() };
    const fakeDaemonContext = {} as Record<string, unknown>;
    const fakeApprovalQueue = {};
    const fakeTriggerRegistry = { register: vi.fn() };
    const fakeTaskManager = { on: vi.fn() };
    const fakeEventBus = { emit: vi.fn(), on: vi.fn() };

    const result = await initializeDeploymentStage(
      {
        config: makeConfig({ deployment: { enabled: true, testCommand: "npm test", targetBranch: "main", requireCleanGit: true, testTimeoutMs: 60000, executionTimeoutMs: 600000, cooldownMinutes: 30, notificationUrgency: "medium" } as Config["deployment"] }),
        logger: createMockLogger(),
        daemonConfig: { backoff: { failureThreshold: 3, baseCooldownMs: 10000, maxCooldownMs: 300000 } } as Config["daemon"],
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonStorage"],
        approvalQueue: fakeApprovalQueue as unknown as Parameters<typeof initializeDeploymentStage>[0]["approvalQueue"],
        triggerRegistry: fakeTriggerRegistry,
        heartbeatLoop: fakeHeartbeatLoop,
        daemonEventBus: fakeEventBus as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonEventBus"],
        taskManager: fakeTaskManager as unknown as Parameters<typeof initializeDeploymentStage>[0]["taskManager"],
        daemonContext: fakeDaemonContext as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonContext"],
      },
      {
        createReadinessChecker: vi.fn(() => fakeReadinessChecker),
        createDeploymentExecutor: vi.fn(() => fakeDeploymentExecutor),
        createDeployCircuitBreaker: vi.fn(() => fakeCircuitBreaker),
        createDeployTrigger: vi.fn(() => fakeDeployTrigger),
        registerDeployApprovalBridge: vi.fn(),
      } as unknown as Parameters<typeof initializeDeploymentStage>[1],
    );

    expect(result.deploymentExecutor).toBe(fakeDeploymentExecutor);
    expect(result.readinessChecker).toBe(fakeReadinessChecker);
    expect(result.deployTrigger).toBe(fakeDeployTrigger);
  });

  it("registers the deploy trigger and wires heartbeat hooks", async () => {
    const fakeTrigger = {};
    const fakeHeartbeatLoop = { setDeployTrigger: vi.fn(), onTaskSettled: vi.fn() };
    const fakeTriggerRegistry = { register: vi.fn() };
    const fakeTaskManager = { on: vi.fn() };

    await initializeDeploymentStage(
      {
        config: makeConfig({ deployment: { enabled: true, testCommand: "npm test", targetBranch: "main", requireCleanGit: true, testTimeoutMs: 60000, executionTimeoutMs: 600000, cooldownMinutes: 30, notificationUrgency: "medium" } as Config["deployment"] }),
        logger: createMockLogger(),
        daemonConfig: { backoff: { failureThreshold: 3, baseCooldownMs: 10000, maxCooldownMs: 300000 } } as Config["daemon"],
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonStorage"],
        approvalQueue: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["approvalQueue"],
        triggerRegistry: fakeTriggerRegistry,
        heartbeatLoop: fakeHeartbeatLoop,
        daemonEventBus: { emit: vi.fn(), on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonEventBus"],
        taskManager: fakeTaskManager as unknown as Parameters<typeof initializeDeploymentStage>[0]["taskManager"],
        daemonContext: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonContext"],
      },
      {
        createReadinessChecker: vi.fn(() => ({ validateScriptPath: vi.fn() })),
        createDeploymentExecutor: vi.fn(() => ({})),
        createDeployCircuitBreaker: vi.fn(() => ({})),
        createDeployTrigger: vi.fn(() => fakeTrigger),
        registerDeployApprovalBridge: vi.fn(),
      } as unknown as Parameters<typeof initializeDeploymentStage>[1],
    );

    expect(fakeTriggerRegistry.register).toHaveBeenCalledTimes(1);
    expect(fakeHeartbeatLoop.setDeployTrigger).toHaveBeenCalledWith(fakeTrigger);
    // task:completed and task:failed hooks wired
    expect(fakeTaskManager.on).toHaveBeenCalledWith("task:completed", expect.any(Function));
    expect(fakeTaskManager.on).toHaveBeenCalledWith("task:failed", expect.any(Function));
  });

  it("returns empty object gracefully when factory throws", async () => {
    const result = await initializeDeploymentStage(
      {
        config: makeConfig({ deployment: { enabled: true, testCommand: "npm test", targetBranch: "main", requireCleanGit: true, testTimeoutMs: 60000, executionTimeoutMs: 600000, cooldownMinutes: 30, notificationUrgency: "medium" } as Config["deployment"] }),
        logger: createMockLogger(),
        daemonConfig: { backoff: { failureThreshold: 3, baseCooldownMs: 10000, maxCooldownMs: 300000 } } as Config["daemon"],
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonStorage"],
        approvalQueue: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["approvalQueue"],
        triggerRegistry: { register: vi.fn() },
        heartbeatLoop: { setDeployTrigger: vi.fn(), onTaskSettled: vi.fn() },
        daemonEventBus: { emit: vi.fn(), on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonEventBus"],
        taskManager: { on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["taskManager"],
        daemonContext: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonContext"],
      },
      {
        createReadinessChecker: vi.fn(() => { throw new Error("disk full"); }),
      } as unknown as Parameters<typeof initializeDeploymentStage>[1],
    );
    // The stage catches errors and returns {}
    expect(result).toEqual({});
  });
});

describe("initializeDeploymentStage — the executor reports the deploy breaker", () => {
  it("deploy:status reads the breaker the trigger trips, not a constant CLOSED", async () => {
    const { default: Database } = await import("better-sqlite3");
    const { CircuitBreaker } = await import("../../daemon/resilience/circuit-breaker.js");
    const db = new Database(":memory:");
    const breaker = new CircuitBreaker(1, 60_000, 60_000);
    const daemonContext = {} as Record<string, unknown>;
    try {
      const result = await initializeDeploymentStage(
        {
          config: makeConfig({ deployment: { enabled: true, testCommand: "npm test", targetBranch: "main", requireCleanGit: true, testTimeoutMs: 60000, executionTimeoutMs: 600000, cooldownMinutes: 30, notificationUrgency: "medium" } as Config["deployment"] }),
          logger: createMockLogger(),
          daemonConfig: { backoff: { failureThreshold: 1, baseCooldownMs: 60_000, maxCooldownMs: 60_000 } } as Config["daemon"],
          daemonStorage: { getDatabase: vi.fn(() => db) } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonStorage"],
          approvalQueue: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["approvalQueue"],
          triggerRegistry: { register: vi.fn() },
          heartbeatLoop: { setDeployTrigger: vi.fn(), onTaskSettled: vi.fn() },
          daemonEventBus: { emit: vi.fn(), on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonEventBus"],
          taskManager: { on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["taskManager"],
          daemonContext: daemonContext as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonContext"],
        },
        {
          createReadinessChecker: vi.fn(() => ({ validateScriptPath: vi.fn() })),
          createDeployCircuitBreaker: vi.fn(() => breaker),
          createDeployTrigger: vi.fn(() => ({})),
          registerDeployApprovalBridge: vi.fn(),
        } as unknown as Parameters<typeof initializeDeploymentStage>[1],
      );
      expect(result.deploymentExecutor!.getStats().circuitBreakerState).toBe("CLOSED");

      breaker.recordFailure();

      expect(result.deploymentExecutor!.getStats().circuitBreakerState).toBe("OPEN");
      expect(daemonContext.deploymentExecutor).toBe(result.deploymentExecutor);
    } finally {
      db.close();
    }
  });
});

describe("initializeDeploymentStage — scripts that cannot run are named at startup", () => {
  it("checks the post-verify and rollback scripts too, and says why each cannot run", async () => {
    const logger = createMockLogger();
    const validateScriptPath = vi.fn((scriptPath: string) => {
      if (scriptPath !== "scripts/deploy.sh") throw new Error(`Script not found or not executable: "${scriptPath}"`);
    });
    await initializeDeploymentStage(
      {
        config: makeConfig({
          deployment: {
            enabled: true, testCommand: "npm test", targetBranch: "main", requireCleanGit: true, testTimeoutMs: 60000,
            executionTimeoutMs: 600000, cooldownMinutes: 30, notificationUrgency: "medium",
            scriptPath: "scripts/deploy.sh", postScriptPath: "scripts/verify.sh", rollbackScriptPath: "scripts/rollback.sh",
          } as Config["deployment"],
        }),
        logger,
        daemonConfig: { backoff: { failureThreshold: 3, baseCooldownMs: 10000, maxCooldownMs: 300000 } } as Config["daemon"],
        daemonStorage: { getDatabase: vi.fn(() => ({})) } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonStorage"],
        approvalQueue: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["approvalQueue"],
        triggerRegistry: { register: vi.fn() },
        heartbeatLoop: { setDeployTrigger: vi.fn(), onTaskSettled: vi.fn() },
        daemonEventBus: { emit: vi.fn(), on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonEventBus"],
        taskManager: { on: vi.fn() } as unknown as Parameters<typeof initializeDeploymentStage>[0]["taskManager"],
        daemonContext: {} as unknown as Parameters<typeof initializeDeploymentStage>[0]["daemonContext"],
      },
      {
        createReadinessChecker: vi.fn(() => ({ validateScriptPath })),
        createDeploymentExecutor: vi.fn(() => ({})),
        createDeployCircuitBreaker: vi.fn(() => ({})),
        createDeployTrigger: vi.fn(() => ({})),
        registerDeployApprovalBridge: vi.fn(),
      } as unknown as Parameters<typeof initializeDeploymentStage>[1],
    );

    // A rollback runs only after a failure: an unrunnable one was found then.
    expect(validateScriptPath.mock.calls.map(([scriptPath]) => scriptPath)).toEqual([
      "scripts/deploy.sh", "scripts/verify.sh", "scripts/rollback.sh",
    ]);
    const warned = vi.mocked(logger.warn).mock.calls
      .filter(([message]) => String(message).startsWith("Deployment script path validation failed at startup"))
      .map(([, meta]) => meta);
    expect(warned).toEqual([
      { setting: "DEPLOY_POST_SCRIPT_PATH", scriptPath: "scripts/verify.sh", reason: 'Script not found or not executable: "scripts/verify.sh"' },
      { setting: "DEPLOY_ROLLBACK_SCRIPT_PATH", scriptPath: "scripts/rollback.sh", reason: 'Script not found or not executable: "scripts/rollback.sh"' },
    ]);
  });
});
