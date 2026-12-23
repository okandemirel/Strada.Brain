import { describe, expect, it, vi } from "vitest";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join, relative, resolve, sep } from "node:path";
import type { Config } from "../config/config.js";
import {
  finalizeChannelStartupStage,
  initializeDaemonHeartbeatStage,
  initializeDeploymentStage,
  initializeGoalContextStage,
  initializeKnowledgeStage,
  initializeMemoryConsolidationStage,
  initializeMultiAgentDelegationStage,
  initializeRuntimeIntelligenceStage,
  initializeRuntimeStateStage,
  initializeSessionRuntimeStage,
  initializeTaskRuntimeStage,
  initializeToolChainStage,
  initializeToolRegistryStage,
  loadDaemonTriggersStage,
  registerDashboardPostBootStage,
  verifyEmbeddingProviderConnection,
} from "./bootstrap-stages.js";
import { isTransientEmbeddingVerificationError } from "./bootstrap.js";
import { CachedEmbeddingProvider } from "../rag/embeddings/embedding-cache.js";
import { createLogger } from "../utils/logger.js";
import type * as winston from "winston";

function createMockLogger(): winston.Logger {
  return {
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    debug: vi.fn(),
  } as unknown as winston.Logger;
}

// Absolute, under the run's temp root: the stages open real SQLite files here
// (campaigns.db, dynamic-profiles.db) and no test closes them. No afterAll rm:
// on Windows deleting an open SQLite file is EBUSY, and the global teardown
// removes the run root once the workers have exited.
const MEMORY_DIR = mkdtempSync(join(tmpdir(), "bootstrap-stages-memory-"));

function makeConfig(overrides: Partial<Config> = {}): Config {
  return {
    anthropicApiKey: undefined,
    openaiApiKey: undefined,
    openaiAuthMode: "api-key",
    openaiChatgptAuthFile: undefined,
    openaiSubscriptionAccessToken: undefined,
    openaiSubscriptionAccountId: undefined,
    deepseekApiKey: undefined,
    qwenApiKey: undefined,
    kimiApiKey: undefined,
    minimaxApiKey: undefined,
    groqApiKey: undefined,
    mistralApiKey: undefined,
    togetherApiKey: undefined,
    fireworksApiKey: undefined,
    geminiApiKey: "gem-key",
    providerChain: "gemini",
    telegram: { allowedUserIds: [] },
    discord: { allowedUserIds: [], allowedRoleIds: [] },
    slack: { socketMode: true },
    teams: { allowedUserIds: [], allowOpenAccess: false },
    security: {
      requireEditConfirmation: true,
      readOnlyMode: false,
      systemAuth: { requireMfa: false },
    },
    tasks: {
      concurrencyLimit: 2,
      messageBurstWindowMs: 5000,
      messageBurstMaxMessages: 4,
    },
    interaction: {
      mode: "silent-first",
      heartbeatAfterMs: 120000,
      heartbeatIntervalMs: 300000,
      escalationPolicy: "hard-blockers-only",
    },
    unityProjectPath: "/Users/test/Game",
    strada: {
      coreRepoUrl: "https://example.invalid/core.git",
      modulesRepoUrl: "https://example.invalid/modules.git",
    },
    dashboard: { enabled: true, port: 3100 },
    websocketDashboard: { enabled: false, port: 3001 },
    prometheus: { enabled: false, port: 9090 },
    modelIntelligence: {
      enabled: true,
      refreshHours: 24,
      dbPath: join(MEMORY_DIR, "model-intelligence.db"),
      providerSourcesPath: "docs/provider-sources",
    },
    memory: {
      enabled: true,
      dbPath: MEMORY_DIR,
    } as Config["memory"],
    rag: {
      enabled: true,
      provider: "auto",
      contextMaxTokens: 4000,
    },
    streamingEnabled: true,
    shellEnabled: true,
    llmStreamInitialTimeoutMs: 30000,
    llmStreamStallTimeoutMs: 120000,
    rateLimit: {
      enabled: false,
    } as Config["rateLimit"],
    web: { port: 3000 },
    logLevel: "info",
    logFile: "strada.log",
    pluginDirs: [],
    bayesian: {} as Config["bayesian"],
    goalMaxDepth: 3,
    toolChain: {} as Config["toolChain"],
    crossSession: {} as Config["crossSession"],
    agentName: "Strada",
    language: "en",
    daemon: {} as Config["daemon"],
    reRetrieval: {} as Config["reRetrieval"],
    notification: {} as Config["notification"],
    quietHours: {} as Config["quietHours"],
    digest: {} as Config["digest"],
    agent: {
      enabled: false,
      defaultBudgetUsd: 5,
      maxConcurrent: 3,
      idleTimeoutMs: 60000,
      maxMemoryEntries: 1000,
    },
    delegation: {
      enabled: false,
      maxDepth: 2,
      maxConcurrentPerParent: 2,
      tiers: {
        local: "ollama:llama3.3",
        cheap: "deepseek:deepseek-chat",
        standard: "gemini:gemini-2.5-pro",
        premium: "claude:sonnet",
      },
      types: [],
      verbosity: "normal",
    },
    deployment: {
      enabled: false,
      testCommand: "npm test",
      targetBranch: "main",
      requireCleanGit: true,
      testTimeoutMs: 60000,
      executionTimeoutMs: 600000,
      cooldownMinutes: 30,
      notificationUrgency: "medium",
    },
    autonomousDefaultHours: 4,
    routing: { preset: "balanced", phaseSwitching: true },
    consensus: { mode: "auto", threshold: 0.7, maxProviders: 2 },
    autoUpdate: {
      enabled: true,
      intervalHours: 6,
      idleTimeoutMin: 5,
      channel: "latest",
      notify: true,
      autoRestart: true,
    },
    // loadConfig always builds this section; the task runtime stage warns when it is missing.
    campaign: { scopeGate: "off", maxRequirementRows: 400 },
    ...overrides,
  } as Config;
}

describe("bootstrap-stages", () => {
  it("opens its stage databases inside the run's temp root, not the checkout", () => {
    // The stages open real SQLite files under these paths (campaigns.db,
    // dynamic-profiles.db) relative to the process cwd — the checkout, in a
    // test run (measured 2026-10-11: <repo>/.strada-memory/ after a run).
    const runRoot = process.env["STRADA_VITEST_TMP_ROOT"]!;
    const config = makeConfig();
    for (const dbPath of [config.memory.dbPath, config.modelIntelligence.dbPath]) {
      const rel = relative(runRoot, resolve(dbPath));
      expect(rel.startsWith("..") || isAbsolute(rel), `${dbPath} resolves outside ${runRoot}`).toBe(false);
    }
  });

  it("keeps live embeddings active for transient verification failures", async () => {
    const logger = createMockLogger();
    const provider = {
      embed: vi.fn().mockRejectedValue(new Error("fetch failed")),
    } as any;

    const result = await verifyEmbeddingProviderConnection(
      provider,
      {
        state: "active",
        ragEnabled: true,
        configuredProvider: "auto",
        verified: false,
        usingHashFallback: false,
      },
      logger,
      isTransientEmbeddingVerificationError,
    );

    expect(result.cachedEmbeddingProvider).toBe(provider);
    expect(result.embeddingStatus).toMatchObject({
      state: "active",
      verified: false,
      usingHashFallback: false,
    });
    expect(result.embeddingStatus.notice).toContain("retrying on demand");
  });

  // memory-rag#5: a model neither the model table nor the preset lists gets a
  // guessed size, and every vector index is built at it. Verification embedded
  // a probe, ignored its length and said verified, so each insert failed on
  // the size while the status read active/verified.
  it("adopts the size the provider's vectors really have and says so", async () => {
    createLogger("error", join(MEMORY_DIR, "verify-size.log"));
    const logger = createMockLogger();
    const inner = {
      name: "ollama:qwen3-embedding",
      dimensions: 16,
      embed: vi.fn(async (texts: string[]) => ({
        embeddings: texts.map(() => new Array(32).fill(0.1)),
        usage: { totalTokens: 1 },
      })),
    };
    const provider = new CachedEmbeddingProvider(inner);

    const result = await verifyEmbeddingProviderConnection(
      provider,
      {
        state: "active",
        ragEnabled: true,
        configuredProvider: "ollama",
        activeDimensions: 16,
        verified: false,
        usingHashFallback: false,
      },
      logger,
      isTransientEmbeddingVerificationError,
    );

    expect(result.cachedEmbeddingProvider).toBe(provider);
    expect(provider.dimensions).toBe(32);
    expect(result.embeddingStatus).toMatchObject({ verified: true, activeDimensions: 32 });
    expect(result.embeddingStatus.notice).toMatch(/16.*32/);
  });

  it("falls back to hash embeddings for non-transient verification failures", async () => {
    const logger = createMockLogger();
    const provider = {
      embed: vi.fn().mockRejectedValue(new Error("OpenAI API error 401: invalid_api_key")),
    } as any;

    const result = await verifyEmbeddingProviderConnection(
      provider,
      {
        state: "active",
        ragEnabled: true,
        configuredProvider: "openai",
        verified: false,
        usingHashFallback: false,
      },
      logger,
      isTransientEmbeddingVerificationError,
    );

    expect(result.cachedEmbeddingProvider).toBeUndefined();
    expect(result.embeddingStatus).toMatchObject({
      state: "degraded",
      verified: false,
      usingHashFallback: true,
    });
    expect(result.embeddingStatus.notice).toContain("falling back to hash embeddings");
  });

  it("aggregates rag and learning notices in the knowledge stage", async () => {
    const pipeline = { _tag: "rag" } as any;
    const learningPipeline = { _tag: "learning" } as any;
    const result = await initializeKnowledgeStage({
      config: makeConfig(),
      logger: createMockLogger(),
      cachedEmbeddingProvider: undefined,
      startupNotices: ["provider notice"],
    }, {
      initializeRAG: vi.fn().mockResolvedValue({
        pipeline,
        notice: "rag notice",
      }),
      initializeLearning: vi.fn().mockResolvedValue({
        pipeline: learningPipeline,
        taskPlanner: {} as any,
        errorRecovery: {} as any,
        notices: ["learning notice"],
      }),
    });

    expect(result.ragPipeline).toBe(pipeline);
    expect(result.learningResult.pipeline).toBe(learningPipeline);
    expect(result.startupNotices).toEqual([
      "provider notice",
      "rag notice",
      "learning notice",
    ]);
  });

  it("runs channel handoff before connect and emits a boot report", async () => {
    const logger = createMockLogger();
    const callOrder: string[] = [];
    const channel = {
      connect: vi.fn().mockImplementation(async () => {
        callOrder.push("connect");
      }),
      isHealthy: vi.fn().mockReturnValue(true),
    } as any;

    const bootReport = await finalizeChannelStartupStage({
      beforeChannelConnect: async () => {
        callOrder.push("handoff");
      },
      channel,
      logger,
      config: makeConfig(),
      channelType: "web",
      daemonMode: false,
      providerHealthy: true,
      embeddingStatus: {
        state: "active",
        ragEnabled: true,
        configuredProvider: "auto",
        verified: true,
        usingHashFallback: false,
      },
      deploymentWired: false,
      alertingWired: false,
      backupWired: false,
      multiAgentWired: false,
      delegationWired: false,
      startupNotices: ["provider warning"],
      moduleUrl: import.meta.url,
    });

    expect(callOrder).toEqual(["handoff", "connect"]);
    expect(bootReport.channelType).toBe("web");
    expect(logger.info).toHaveBeenCalledWith(
      "Boot report",
      expect.objectContaining({
        summary: expect.any(String),
      }),
    );
    expect(logger.warn).toHaveBeenCalledWith(
      "Startup notice: provider warning",
    );
  });

  // WP-0.1 construction site: the boot report can only name a refused
  // Strada.MCP and the Strada.Modules state if the boot hands both over.
  it("puts a refused Strada.MCP and the Strada.Modules state into the boot report", async () => {
    const logger = createMockLogger();
    const channel = { connect: vi.fn(async () => {}), isHealthy: vi.fn(() => true) } as any;

    const bootReport = await finalizeChannelStartupStage({
      channel,
      logger,
      config: makeConfig(),
      channelType: "web",
      daemonMode: false,
      providerHealthy: true,
      embeddingStatus: { state: "active", ragEnabled: true, configuredProvider: "auto", verified: true, usingHashFallback: false },
      deploymentWired: false,
      alertingWired: false,
      backupWired: false,
      multiAgentWired: false,
      delegationWired: false,
      stradaMcpLoadFailure: { refused: true, detail: "inside the Unity project; set STRADA_MCP_ALLOW_PROJECT_LOCAL=true" },
      stradaDeps: {
        coreInstalled: true,
        corePath: "/games/test/Packages/Submodules/Strada.Core",
        modulesInstalled: false,
        modulesPath: null,
        modulesCheckout: { path: "/work/Strada.Modules", source: "sibling-checkout", version: "1.0.0", commit: "abc1234" },
        mcpInstalled: true,
        mcpPath: "/games/test/Packages/Submodules/Strada.MCP",
        mcpVersion: "1.0.0",
        warnings: [],
      },
      startupNotices: [],
      moduleUrl: import.meta.url,
    });

    const mcp = bootReport.capabilities.find((c) => c.id === "strada-mcp-runtime");
    expect(mcp?.status).toBe("degraded");
    expect(mcp?.detail).toMatch(/refused/i);
    expect(bootReport.capabilities.find((c) => c.id === "strada-modules")?.detail).toContain(
      "available (sibling abc1234), not installed in the project",
    );
  });

  it("is handed the Strada.MCP load failure and the dependency scan by bootstrap", async () => {
    // Slice the call, not the file: a mention elsewhere would pass while the
    // boot report never received either.
    const { readFileSync } = await import("node:fs");
    const source = readFileSync(join(import.meta.dirname, "bootstrap.ts"), "utf8");
    const at = source.indexOf("await finalizeChannelStartupStage({");
    const call = source.slice(at, source.indexOf("});", at));

    expect(at, "bootstrap never finalizes the boot report").toBeGreaterThan(-1);
    expect(call).toContain("stradaMcpLoadFailure: toolRegistry.getStradaMcpLoadFailure()");
    expect(call).toMatch(/\bstradaDeps[,:]/);
  });

  it("says multi-agent was skipped when the daemon-off boot never built it", async () => {
    // Multi-agent is constructed only in daemon mode; the boot said nothing
    // and the report called it active while chats ran single-agent.
    const logger = createMockLogger();
    const channel = { connect: vi.fn(async () => {}), isHealthy: vi.fn(() => true) } as any;
    const config = makeConfig();
    const bootReport = await finalizeChannelStartupStage({
      channel,
      logger,
      config: { ...config, agent: { ...config.agent, enabled: true } } as typeof config,
      channelType: "web",
      daemonMode: false,
      embeddingStatus: {
        state: "active",
        ragEnabled: true,
        configuredProvider: "auto",
        verified: true,
        usingHashFallback: false,
      },
      deploymentWired: false,
      alertingWired: false,
      backupWired: false,
      multiAgentWired: false,
      delegationWired: false,
      startupNotices: [],
      moduleUrl: import.meta.url,
    });

    expect(bootReport.capabilities.find((c) => c.id === "multi-agent")?.status).toBe("inactive");
    expect(logger.warn).toHaveBeenCalledWith(expect.stringMatching(/^Startup notice: Multi-agent .*STRADA_DAEMON_ENABLED=false/));
  });

  it("names each retired setting the environment still sets", async () => {
    // GOAL_MAX_PARALLEL and its siblings lost their reader with the GoalExecutor;
    // setting one changed nothing and nothing said so.
    const logger = createMockLogger();
    const channel = { connect: vi.fn(async () => {}), isHealthy: vi.fn(() => true) } as any;
    const bootReport = await finalizeChannelStartupStage({
      channel,
      logger,
      config: { ...makeConfig(), retiredSettings: ["GOAL_MAX_PARALLEL"] } as Config,
      channelType: "web",
      daemonMode: true,
      embeddingStatus: {
        state: "active",
        ragEnabled: true,
        configuredProvider: "auto",
        verified: true,
        usingHashFallback: false,
      },
      deploymentWired: false,
      alertingWired: false,
      backupWired: false,
      multiAgentWired: false,
      delegationWired: false,
      startupNotices: [],
      moduleUrl: import.meta.url,
    });

    expect(logger.warn).toHaveBeenCalledWith(
      expect.stringMatching(/^Startup notice: GOAL_MAX_PARALLEL is set but no longer read: .*SUPERVISOR_MAX_PARALLEL_NODES/),
    );
    expect(bootReport.startupNotices.some((n) => n.startsWith("GOAL_MAX_PARALLEL is set but no longer read"))).toBe(true);
  });

  it("initializes runtime state and wires learning context", () => {
    const logger = createMockLogger();
    const metricsStorage = {
      initialize: vi.fn(),
    } as any;
    const metricsRecorder = {
      _tag: "metrics-recorder",
    } as any;
    const identityManager = {
      initialize: vi.fn(),
      recordBoot: vi.fn(),
      setProjectContext: vi.fn(),
      updateUptime: vi.fn(),
      flush: vi.fn(),
      getState: vi.fn().mockReturnValue({ bootCount: 7 }),
      wasCrash: vi.fn().mockReturnValue(false),
    } as any;
    const runtimeArtifactManager = { _tag: "runtime-artifacts" } as any;
    const instinctRetriever = { _tag: "instincts" } as any;
    const replayRetriever = { _tag: "replays" } as any;
    const pipeline = {
      getRuntimeArtifactManager: vi.fn().mockReturnValue(undefined),
      setProjectPath: vi.fn(),
      setPromotionThreshold: vi.fn(),
      tickEvolution: vi.fn(),
    } as any;

    const result = initializeRuntimeStateStage({
      config: makeConfig({
        crossSession: {
          scopeFilter: "project",
          maxAgeDays: 30,
          recencyBoost: 0.2,
          scopeBoost: 0.5,
          promotionThreshold: 0.75,
        } as Config["crossSession"],
      }),
      logger,
      learningResult: {
        pipeline,
        storage: { _tag: "learning-storage" } as any,
        patternMatcher: { _tag: "pattern-matcher" } as any,
        taskPlanner: {} as any,
        errorRecovery: {} as any,
        notices: [],
      },
      metricsStorage: undefined,
      metricsRecorder: undefined,
    }, {
      createMetricsStorage: vi.fn().mockReturnValue(metricsStorage),
      createMetricsRecorder: vi.fn().mockReturnValue(metricsRecorder),
      createIdentityManager: vi.fn().mockReturnValue(identityManager),
      createRuntimeArtifactManager: vi.fn().mockReturnValue(runtimeArtifactManager),
      createInstinctRetriever: vi.fn().mockReturnValue(instinctRetriever),
      createTrajectoryReplayRetriever: vi.fn().mockReturnValue(replayRetriever),
    });

    expect(result.metricsStorage).toBe(metricsStorage);
    expect(result.metricsRecorder).toBe(metricsRecorder);
    expect(result.identityManager).toBe(identityManager);
    expect(result.runtimeArtifactManager).toBe(runtimeArtifactManager);
    expect(result.instinctRetriever).toBe(instinctRetriever);
    expect(result.trajectoryReplayRetriever).toBe(replayRetriever);
    expect(identityManager.recordBoot).toHaveBeenCalled();
    expect(identityManager.setProjectContext).toHaveBeenCalledWith("/Users/test/Game");
    expect(pipeline.setProjectPath).toHaveBeenCalledWith("/Users/test/Game");
    expect(pipeline.setPromotionThreshold).toHaveBeenCalledWith(0.75);
    // The boot evolution pass runs once, after the project scope and threshold are set.
    expect(pipeline.tickEvolution).toHaveBeenCalledTimes(1);
    expect(pipeline.tickEvolution.mock.invocationCallOrder[0]).toBeGreaterThan(pipeline.setProjectPath.mock.invocationCallOrder[0]);
    expect(pipeline.tickEvolution.mock.invocationCallOrder[0]).toBeGreaterThan(pipeline.setPromotionThreshold.mock.invocationCallOrder[0]);
    if (result.uptimeInterval) {
      clearInterval(result.uptimeInterval);
    }
  });

  it("builds goal context, crash context, and executor config from shared inputs", () => {
    const logger = createMockLogger();
    const goalStorage = {
      initialize: vi.fn(),
      pruneOldTrees: vi.fn(),
    } as any;
    const goalDecomposer = { _tag: "goal-decomposer" } as any;
    const crashContext = {
      wasCrash: true,
      downtimeMs: 1234,
      interruptedTrees: [{ id: "tree-1" }],
      bootCount: 9,
    } as any;
    const identityManager = {
      wasCrash: vi.fn().mockReturnValue(true),
      getState: vi.fn().mockReturnValue({ bootCount: 9 }),
    } as any;

    const result = initializeGoalContextStage({
      config: makeConfig(),
      logger,
      providers: { getProvider: () => ({ name: "mock-provider" }) } as any,
      identityManager,
    }, {
      createGoalStorage: vi.fn().mockReturnValue(goalStorage),
      createGoalDecomposer: vi.fn().mockReturnValue(goalDecomposer),
      detectInterruptedTrees: vi.fn().mockReturnValue([{ id: "tree-1" }] as any),
      buildCrashRecoveryContext: vi.fn().mockReturnValue(crashContext),
    });

    expect(result.goalStorage).toBe(goalStorage);
    expect(result.goalDecomposer).toBe(goalDecomposer);
    expect(result.interruptedGoalTrees).toEqual([{ id: "tree-1" }]);
    expect(result.crashContext).toBe(crashContext);
    // goalExecutorConfig removed — execution unified into supervisor path
    expect(goalStorage.initialize).toHaveBeenCalled();
    expect(goalStorage.pruneOldTrees).toHaveBeenCalled();
    expect(logger.warn).toHaveBeenCalledWith(
      "Unclean shutdown detected",
      expect.objectContaining({
        bootCount: 9,
      }),
    );
  });

  it("hands a failed goal-tree detection to the crash context as unmeasured, not as zero trees", () => {
    // A throwing detection was logged at debug and left [], so the crash notice read
    // "0 goal tree(s)" for a count nobody took.
    const logger = createMockLogger();
    const buildCrash = vi.fn().mockReturnValue(null);
    initializeGoalContextStage({
      config: makeConfig(),
      logger,
      providers: { getProvider: () => ({ name: "mock-provider" }) } as any,
      identityManager: {
        wasCrash: vi.fn().mockReturnValue(true),
        getState: vi.fn().mockReturnValue({ bootCount: 3 }),
      } as any,
    }, {
      createGoalStorage: vi.fn().mockReturnValue({ initialize: vi.fn(), pruneOldTrees: vi.fn() }),
      createGoalDecomposer: vi.fn().mockReturnValue({}),
      detectInterruptedTrees: vi.fn(() => { throw new Error("database is locked"); }),
      buildCrashRecoveryContext: buildCrash,
    });

    expect(buildCrash).toHaveBeenCalledWith(true, { bootCount: 3 }, null);
    expect(logger.warn).toHaveBeenCalledWith(
      "Interrupted goal-tree detection failed",
      expect.objectContaining({ error: "database is locked" }),
    );
  });

  // STREAMING_ENABLED=false reached the model turns only; decomposition kept streaming.
  it("hands STREAMING_ENABLED=false to the goal decomposer it builds", async () => {
    const provider = {
      name: "mock-provider",
      capabilities: { streaming: true },
      chat: vi.fn().mockResolvedValue({ text: '{"nodes":[{"id":"s1","task":"Do it","dependsOn":[]}]}', toolCalls: [] }),
      chatStream: vi.fn().mockRejectedValue(new Error("chatStream() must not be called with streaming disabled")),
    };
    const result = initializeGoalContextStage({
      config: makeConfig({ streamingEnabled: false }),
      logger: createMockLogger(),
      providers: { getProvider: () => provider } as never,
    }, {
      createGoalStorage: vi.fn().mockReturnValue({ initialize: vi.fn(), pruneOldTrees: vi.fn() }),
      detectInterruptedTrees: vi.fn().mockReturnValue([]),
    });

    await result.goalDecomposer!.decomposeProactive("s", "Build the thing in one well-defined step, please");

    expect(provider.chat).toHaveBeenCalledTimes(1);
    expect(provider.chatStream).not.toHaveBeenCalled();
  });

  it("forwards shared dependencies into tool registry initialization", async () => {
    const toolRegistry = {
      initialize: vi.fn().mockResolvedValue(undefined),
    } as any;
    const getIdentityState = vi.fn();
    const getDaemonStatus = vi.fn();

    await initializeToolRegistryStage({
      toolRegistry,
      config: makeConfig(),
      memoryManager: { _tag: "memory" } as any,
      ragPipeline: { _tag: "rag" } as any,
      metrics: { _tag: "metrics" } as any,
      learningStorage: { _tag: "learning" } as any,
      metricsStorage: { _tag: "metrics-storage" } as any,
      getIdentityState,
    }, {
      getDaemonStatus,
    });

    expect(toolRegistry.initialize).toHaveBeenCalledWith(
      expect.any(Object),
      expect.objectContaining({
        getIdentityState,
        getDaemonStatus,
      }),
    );
  });

  it("initializes soul/session runtime around an AgentDB-backed memory manager", async () => {
    const logger = createMockLogger();
    const soulLoader = {
      initialize: vi.fn().mockResolvedValue(undefined),
    } as any;
    const profileStore = { _tag: "profiles" } as any;
    const executionStore = { _tag: "executions" } as any;
    const memoryManager = {
      getUserProfileStore: vi.fn().mockReturnValue(profileStore),
      getTaskExecutionStore: vi.fn().mockReturnValue(executionStore),
    } as any;
    const sessionSummarizer = { _tag: "summaries" } as any;
    const dmPolicy = { _tag: "dm-policy" } as any;
    const providerManager = {
      getProvider: vi.fn().mockReturnValue({ name: "mock-provider" }),
    } as any;

    const result = await initializeSessionRuntimeStage({
      config: makeConfig(),
      logger,
      memoryManager,
      providerManager,
      channel: { name: "web" } as any,
    }, {
      createSoulLoader: vi.fn().mockReturnValue(soulLoader),
      isAgentDbAdapter: vi.fn().mockReturnValue(true),
      createSessionSummarizer: vi.fn().mockReturnValue(sessionSummarizer),
      createDMPolicy: vi.fn().mockReturnValue(dmPolicy),
    });

    expect(soulLoader.initialize).toHaveBeenCalled();
    expect(result.soulLoader).toBe(soulLoader);
    expect(result.userProfileStore).toBe(profileStore);
    expect(result.taskExecutionStore).toBe(executionStore);
    expect(result.sessionSummarizer).toBe(sessionSummarizer);
    expect(result.dmPolicy).toBe(dmPolicy);
    expect(logger.info).toHaveBeenCalledWith("SessionSummarizer wired for session-end summarization");
  });

  it("initializes task runtime, updater, and message routing from shared dependencies", async () => {
    const logger = createMockLogger();
    const taskStorage = {
      initialize: vi.fn(),
    } as any;
    const backgroundExecutor = {
      setTaskManager: vi.fn(),
      setCampaignDesignDocs: vi.fn(),
    } as any;
    const taskManager = {
      recoverOnStartup: vi.fn(),
      on: vi.fn(),
      off: vi.fn(),
    } as any;
    const autoUpdater = {
      setNotifyFn: vi.fn(),
      init: vi.fn().mockResolvedValue(undefined),
      scheduleChecks: vi.fn(),
    } as any;
    const commandHandler = {
      setProviderRouter: vi.fn(),
      setProjectPath: vi.fn(),
      setCampaignManager: vi.fn(),
      setRealTreeGuardian: vi.fn(),
      commandGate: vi.fn(),
    } as any;
    const messageRouter = { _tag: "message-router", setCampaignManager: vi.fn() } as any;
    const daemonEventBus = { _tag: "daemon-bus" } as any;
    const providerRouter = { _tag: "provider-router" } as any;
    const channel = {
      sendMarkdown: vi.fn().mockResolvedValue(undefined),
    } as any;
    const activityRegistry = {
      getActiveChatIds: vi.fn().mockReturnValue([{ chatId: "chat-1" }]),
    } as any;
    const providerManager = {
      getProvider: vi.fn().mockReturnValue({ name: "mock-provider" }),
    } as any;
    const identityManager = {
      incrementTasks: vi.fn(),
    } as any;
    const orchestrator = {
      setTaskManager: vi.fn(),
      setCommandGate: vi.fn(),
    } as any;

    const result = await initializeTaskRuntimeStage({
      daemonMode: true,
      config: makeConfig(),
      logger,
      orchestrator,
      providerManager,
      channel,
      dmPolicy: { _tag: "dm-policy" } as any,
      userProfileStore: { _tag: "profiles" } as any,
      soulLoader: { _tag: "soul-loader" } as any,
      runtimeArtifactManager: { _tag: "artifacts" } as any,
      activityRegistry,
      goalDecomposer: { _tag: "goal-decomposer" } as any,
      goalStorage: { _tag: "goal-storage" } as any,
      learningEventBus: { _tag: "event-bus" } as any,
      identityManager,
      providerRouter: providerRouter as any,
      startupNotices: ["boot notice"],
    }, {
      createTaskStorage: vi.fn().mockReturnValue(taskStorage),
      createDaemonEventBus: vi.fn().mockReturnValue(daemonEventBus),
      createBackgroundExecutor: vi.fn().mockReturnValue(backgroundExecutor),
      createTaskManager: vi.fn().mockReturnValue(taskManager),
      createAutoUpdater: vi.fn().mockReturnValue(autoUpdater),
      createProjectScopeFingerprint: vi.fn().mockReturnValue("scope-123"),
      createCommandHandler: vi.fn().mockReturnValue(commandHandler),
      createMessageRouter: vi.fn().mockReturnValue(messageRouter),
      createProgressReporter: vi.fn(),
    });

    expect(taskStorage.initialize).toHaveBeenCalled();
    expect(backgroundExecutor.setTaskManager).toHaveBeenCalledWith(taskManager);
    expect(orchestrator.setTaskManager).toHaveBeenCalledWith(taskManager);
    expect(orchestrator.setCommandGate).toHaveBeenCalledWith(commandHandler.commandGate);
    expect(taskManager.recoverOnStartup).toHaveBeenCalled();
    expect(taskManager.on).toHaveBeenCalledWith("task:created", expect.any(Function));
    expect(autoUpdater.init).toHaveBeenCalled();
    expect(autoUpdater.scheduleChecks).toHaveBeenCalled();
    expect(commandHandler.setProviderRouter).toHaveBeenCalledWith(providerRouter);
    // The campaign layer came up from these dependencies: the stage swallows a
    // failure there into one warning, and this test passed with the layer
    // disabled under it from the day the layer landed (2026-08-26): its
    // message router mock had no setCampaignManager.
    expect(logger.warn).not.toHaveBeenCalledWith("Campaign layer disabled", expect.anything());
    expect(result.campaignManager).toBeDefined();
    expect(logger.info).toHaveBeenCalledWith("Campaign layer initialized");
    expect(backgroundExecutor.setCampaignDesignDocs).toHaveBeenCalledWith(expect.any(Function));
    expect(messageRouter.setCampaignManager).toHaveBeenCalledWith(result.campaignManager);
    expect(commandHandler.setCampaignManager).toHaveBeenCalledWith(result.campaignManager);
    // The channels' build commands are wired even when no campaign layer or guardian came up.
    expect(commandHandler.setCampaignManager).toHaveBeenCalledTimes(1);
    expect(commandHandler.setRealTreeGuardian).toHaveBeenCalledTimes(1);
    expect(result.daemonEventBus).toBe(daemonEventBus);
    expect(result.taskStorage).toBe(taskStorage);
    expect(result.backgroundExecutor).toBe(backgroundExecutor);
    expect(result.taskManager).toBe(taskManager);
    expect(result.autoUpdater).toBe(autoUpdater);
    expect(result.projectScopeFingerprint).toBe("scope-123");
    expect(result.commandHandler).toBe(commandHandler);
    expect(result.messageRouter).toBe(messageRouter);

    const notifyFn = autoUpdater.setNotifyFn.mock.calls[0][0] as (msg: string) => void;
    notifyFn("update available");
    expect(channel.sendMarkdown).toHaveBeenCalledWith("chat-1", "update available");
    await result.campaignManager?.dispose();
  });

  // owner-commands: the handler it builds asks the channel who a caller is, so
  // the portal's guest is not taken for the owner of the instance.
  it("builds a command handler that asks the channel how a caller stands", async () => {
    const channel = {
      sendText: vi.fn().mockResolvedValue(undefined),
      sendMarkdown: vi.fn().mockResolvedValue(undefined),
      instanceStandingOf: (caller: { userId?: string; channelType?: string }) =>
        caller.channelType === "web"
          ? { facts: { shared: true, ownerProfileId: "owner" }, role: caller.userId === "owner" ? "owner" as const : "guest" as const }
          : undefined,
    } as any;
    const orchestrator = { setTaskManager: vi.fn(), setCommandGate: vi.fn() };
    const { commandHandler } = await initializeTaskRuntimeStage({
      daemonMode: false,
      config: makeConfig(),
      logger: createMockLogger(),
      orchestrator: orchestrator as any,
      providerManager: { getProvider: vi.fn() } as any,
      channel,
      dmPolicy: {} as any,
      userProfileStore: {} as any,
      soulLoader: {} as any,
      runtimeArtifactManager: {} as any,
      activityRegistry: { getActiveChatIds: vi.fn().mockReturnValue([]) } as any,
      goalDecomposer: {} as any,
      goalStorage: {} as any,
      learningEventBus: {} as any,
      identityManager: { incrementTasks: vi.fn() } as any,
      startupNotices: [],
    }, {
      createTaskStorage: vi.fn().mockReturnValue({ initialize: vi.fn() }),
      createDaemonEventBus: vi.fn().mockReturnValue({}),
      createBackgroundExecutor: vi.fn().mockReturnValue({ setTaskManager: vi.fn() }),
      createTaskManager: vi.fn().mockReturnValue({ recoverOnStartup: vi.fn(), on: vi.fn() }),
      createAutoUpdater: vi.fn().mockReturnValue({ setNotifyFn: vi.fn(), init: vi.fn(), scheduleChecks: vi.fn() }),
      createMessageRouter: vi.fn().mockReturnValue({}),
      createProgressReporter: vi.fn(),
    });
    const updateConfig = vi.fn();
    commandHandler.setUnifiedBudgetManager({ updateConfig } as any);

    await commandHandler.handle("chat-g", "token", ["5000"], "guest", "web");
    expect(updateConfig).not.toHaveBeenCalled();
    expect(channel.sendText).toHaveBeenCalledWith("chat-g", expect.stringMatching(/^Refused: guest identity guest may not change this instance's setup/));

    await commandHandler.handle("chat-o", "token", ["5000"], "owner", "web");
    expect(updateConfig).toHaveBeenCalledWith({ interactiveTokenBudget: 5000 });

    // The orchestrator reads "full autonomy please" itself; the stage gives it
    // the rule `/autonomous on` answers to.
    expect(orchestrator.setCommandGate).toHaveBeenCalledTimes(1);
    const gate = orchestrator.setCommandGate.mock.calls[0]![0] as (
      caller: { chatId: string; userId?: string; channelType?: string }, command: string, args: readonly string[],
    ) => Promise<boolean>;
    channel.sendText.mockClear();
    expect(await gate({ chatId: "chat-g", userId: "guest", channelType: "web" }, "autonomous", ["on"])).toBe(true);
    expect(channel.sendText).toHaveBeenCalledWith("chat-g", expect.stringMatching(/^Refused: guest identity guest may not control this instance/));
    expect(await gate({ chatId: "chat-o", userId: "owner", channelType: "web" }, "autonomous", ["on"])).toBe(false);
  });

  it("loads heartbeat triggers into the shared trigger registry and tracks webhook triggers", () => {
    const logger = createMockLogger();
    const triggerRegistry = {
      register: vi.fn(),
      count: vi.fn().mockReturnValue(2),
    } as any;
    const webhookTrigger = { _tag: "webhook-trigger" } as any;
    const createWebhookTrigger = vi.fn().mockReturnValue(webhookTrigger);

    const result = loadDaemonTriggersStage({
      daemonConfig: makeConfig({
        daemon: {
          heartbeat: { heartbeatFile: "HEARTBEAT.md", intervalMs: 1000 },
          triggers: {
            checklistMorningHour: 9,
            checklistAfternoonHour: 14,
            checklistEveningHour: 18,
            defaultDebounceMs: 250,
          },
          timezone: "Europe/Istanbul",
        } as Config["daemon"],
      }).daemon,
      logger,
      triggerRegistry,
      projectRoot: "/workspace",
    }, {
      readFile: vi.fn().mockReturnValue("# heartbeat"),
      parseHeartbeatFile: vi.fn().mockReturnValue([
        { type: "cron", name: "cron-1", action: "Run cron", cron: "0 * * * *" },
        { type: "webhook", name: "hook-1", action: "Run webhook", cooldown: 900 },
        { type: "file-watch", name: "watch-1", action: "Watch", path: "../outside", debounce: 100 },
      ]),
      createCronTrigger: vi.fn().mockReturnValue({ _tag: "cron-trigger" } as any),
      createWebhookTrigger,
      createFileWatchTrigger: vi.fn(),
    });

    // resolve(), as the product does (a drive letter and backslashes on Windows).
    expect(result.heartbeatPath).toBe(resolve("/workspace", "HEARTBEAT.md"));
    expect(result.webhookTriggers.get("hook-1")).toBe(webhookTrigger);
    // The parsed cooldown reaches the webhook constructor (audited 2026-09-02)
    expect(createWebhookTrigger).toHaveBeenCalledWith("hook-1", "Run webhook", 900);
    expect(triggerRegistry.register).toHaveBeenCalledTimes(2);
    expect(logger.warn).toHaveBeenCalledWith(
      "File-watch path outside project root, skipping",
      expect.objectContaining({ trigger: "watch-1" }),
    );
    expect(logger.info).toHaveBeenCalledWith(
      "Daemon triggers loaded",
      expect.objectContaining({
        byType: { cron: 1, webhook: 1 },
      }),
    );
  });

  // Windows 2026-09-26: the root was compared as configured (a string prefix
  // against an unresolved root), so a root with a trailing separator — or, on
  // Windows, a drive-less or forward-slash one — refused its own HEARTBEAT.md
  // and the daemon did not start.
  it("finds the heartbeat and watch paths inside a root given with a trailing separator, and still refuses an escape", () => {
    const daemon = makeConfig({
      daemon: {
        heartbeat: { heartbeatFile: "HEARTBEAT.md", intervalMs: 1000 },
        triggers: { checklistMorningHour: 9, checklistAfternoonHour: 14, checklistEveningHour: 18, defaultDebounceMs: 250 },
        timezone: "",
      } as Config["daemon"],
    }).daemon;
    const createFileWatchTrigger = vi.fn().mockReturnValue({ _tag: "watch" } as any);
    const run = (projectRoot: string, heartbeatFile = "HEARTBEAT.md") =>
      loadDaemonTriggersStage({
        daemonConfig: { ...daemon, heartbeat: { ...daemon.heartbeat, heartbeatFile } },
        logger: createMockLogger(),
        triggerRegistry: { register: vi.fn(), count: vi.fn().mockReturnValue(1) } as any,
        projectRoot,
      }, {
        readFile: vi.fn().mockReturnValue("# heartbeat"),
        parseHeartbeatFile: vi.fn().mockReturnValue([
          { type: "file-watch", name: "watch-in", action: "Watch", path: "Assets", debounce: 100 },
          { type: "file-watch", name: "watch-sibling", action: "Watch", path: "../workspace-other", debounce: 100 },
        ]),
        createFileWatchTrigger,
      });

    const rootWithSeparator = `${resolve("/workspace")}${sep}`;
    expect(run(rootWithSeparator).heartbeatPath).toBe(resolve("/workspace", "HEARTBEAT.md"));
    expect(createFileWatchTrigger).toHaveBeenCalledTimes(1);
    expect(createFileWatchTrigger).toHaveBeenCalledWith(expect.objectContaining({ path: resolve("/workspace", "Assets") }));

    expect(() => run(rootWithSeparator, `..${sep}HEARTBEAT.md`)).toThrow(/outside project root/);
    expect(() => run(rootWithSeparator, resolve("/elsewhere", "HEARTBEAT.md"))).toThrow(/outside project root/);
  });

  it("initializes daemon heartbeat wiring and binds the command handler", () => {
    const logger = createMockLogger();
    const daemonStorage = {
      initialize: vi.fn(),
      getDaemonState: vi.fn().mockReturnValue("true"),
      migrateBudgetSource: vi.fn(),
      getAllBudgetConfig: vi.fn().mockReturnValue({}),
      getBudgetConfig: vi.fn(),
      setBudgetConfig: vi.fn(),
      sumBudgetSince: vi.fn().mockReturnValue(0),
      sumBudgetBySource: vi.fn().mockReturnValue({}),
      sumBudgetForSource: vi.fn().mockReturnValue(0),
      sumBudgetSinceForAgent: vi.fn().mockReturnValue(0),
      getDailyHistory: vi.fn().mockReturnValue([]),
      insertBudgetEntry: vi.fn(),
      insertBudgetEntryWithSource: vi.fn(),
      insertBudgetEntryWithAgent: vi.fn(),
    } as any;
    const triggerRegistry = {
      register: vi.fn(),
      count: vi.fn().mockReturnValue(1),
    } as any;
    const budgetTracker = { _tag: "budget-tracker" } as any;
    const approvalQueue = { _tag: "approval-queue" } as any;
    const securityPolicy = { _tag: "security-policy" } as any;
    const heartbeatLoop = {
      start: vi.fn(),
      stop: vi.fn(),
      isRunning: vi.fn().mockReturnValue(true),
      getDaemonStatus: vi.fn().mockReturnValue({ running: true }),
      setUnifiedBudgetManager: vi.fn(),
    } as any;
    const backgroundExecutor = {
      setDaemonBudgetTracker: vi.fn(),
      setUnifiedBudgetManager: vi.fn(),
    } as any;
    const commandHandler = {
      setHeartbeatLoop: vi.fn(),
    } as any;
    const webhookTrigger = { _tag: "webhook-trigger" } as any;

    const result = initializeDaemonHeartbeatStage({
      config: makeConfig({
        daemon: {
          budget: { dailyBudgetUsd: 5 },
          security: { approvalTimeoutMin: 15, autoApproveTools: ["status"] },
          triggers: {
            checklistMorningHour: 9,
            checklistAfternoonHour: 14,
            checklistEveningHour: 18,
            defaultDebounceMs: 250,
            dedupWindowMs: 1000,
          },
          heartbeat: { heartbeatFile: "HEARTBEAT.md", intervalMs: 1000 },
          timezone: "Europe/Istanbul",
        } as Config["daemon"],
      }),
      logger,
      toolRegistry: {
        getMetadata: vi.fn().mockReturnValue({ readOnly: true }),
      } as any,
      backgroundExecutor,
      taskManager: { _tag: "task-manager" } as any,
      commandHandler,
      daemonEventBus: { _tag: "daemon-event-bus" } as any,
      identityManager: { recordActivity: vi.fn() } as any,
      crashContext: { wasCrash: true } as any,
    }, {
      createDaemonStorage: vi.fn().mockReturnValue(daemonStorage),
      createTriggerRegistry: vi.fn().mockReturnValue(triggerRegistry),
      createBudgetTracker: vi.fn().mockReturnValue(budgetTracker),
      createApprovalQueue: vi.fn().mockReturnValue(approvalQueue),
      createSecurityPolicy: vi.fn().mockReturnValue(securityPolicy),
      readFile: vi.fn().mockReturnValue("# heartbeat"),
      parseHeartbeatFile: vi.fn().mockReturnValue([
        { type: "webhook", name: "hook-1", action: "Run webhook" },
      ]),
      createWebhookTrigger: vi.fn().mockReturnValue(webhookTrigger),
      createTriggerDeduplicator: vi.fn().mockReturnValue({ _tag: "deduplicator" } as any),
      createHeartbeatLoop: vi.fn().mockReturnValue(heartbeatLoop),
    });

    expect(daemonStorage.initialize).toHaveBeenCalled();
    expect(backgroundExecutor.setDaemonBudgetTracker).toHaveBeenCalledWith(budgetTracker);
    expect(heartbeatLoop.start).toHaveBeenCalled();
    expect(commandHandler.setHeartbeatLoop).toHaveBeenCalledWith(expect.objectContaining({
      start: expect.any(Function),
      stop: expect.any(Function),
      isRunning: expect.any(Function),
      getDaemonStatus: expect.any(Function),
      getSecurityPolicy: expect.any(Function),
    }));
    expect(result.daemonStorage).toBe(daemonStorage);
    expect(result.triggerRegistry).toBe(triggerRegistry);
    expect(result.budgetTracker).toBe(budgetTracker);
    expect(result.approvalQueue).toBe(approvalQueue);
    expect(result.securityPolicy).toBe(securityPolicy);
    expect(result.heartbeatLoop).toBe(heartbeatLoop);
    expect(result.webhookTriggers.get("hook-1")).toBe(webhookTrigger);
    // The line names what was measured (the flag) and what actually drives the
    // start (default-on policy) — not a crash-recovery decision the code never makes.
    expect(logger.info).toHaveBeenCalledWith(
      expect.stringMatching(/Daemon starting after crash recovery \(it was running before the crash; the start is the default-on boot policy/),
    );
  });

  it("initializes multi-agent delegation and wires daemon context/dashboard state", async () => {
    const logger = createMockLogger();
    const daemonStorage = {
      getDatabase: vi.fn().mockReturnValue({ _tag: "daemon-db" }),
    } as any;
    const agentRegistry = {
      initialize: vi.fn(),
    } as any;
    const agentBudgetTracker = {
      initialize: vi.fn(),
    } as any;
    const agentManager = {
      setBackgroundTaskSubmitter: vi.fn(),
      setDelegationFactory: vi.fn(),
      getLiveOrchestrator: vi.fn().mockReturnValue({ _tag: "live-orchestrator" }),
    } as any;
    const delegationLog = { _tag: "delegation-log" } as any;
    const tierRouter = { _tag: "tier-router" } as any;
    const delegationManager = { _tag: "delegation-manager" } as any;
    const orchestrator = {
      authorizationStore: () => new Map<string, readonly string[]>(),
      addTool: vi.fn(),
    } as any;
    const daemonContext = {} as any;
    const providerRouter = {
      setTierRouter: vi.fn(),
    } as any;
    const dashboard = {
      registerDelegationServices: vi.fn(),
    } as any;
    const createDelegationTools = vi.fn().mockReturnValue([{ name: "delegate-tool" }] as any);
    const createAgentManager = vi.fn().mockReturnValue(agentManager);
    const createDelegationManager = vi.fn().mockReturnValue(delegationManager);
    const vaultRegistry = { _tag: "vault-registry" } as any;
    const toolMetadata = new Map([["tool-1", { readOnly: false }]]);
    const sharedOrchestratorDeps = { _tag: "shared-orchestrator-deps" } as any;
    const taskManager = {
      submit: vi.fn(),
    } as any;

    const result = await initializeMultiAgentDelegationStage({
      config: makeConfig({
        agent: {
          enabled: true,
          defaultBudgetUsd: 5,
          maxConcurrent: 3,
          idleTimeoutMs: 60000,
          maxMemoryEntries: 1000,
        },
        delegation: {
          enabled: true,
          maxDepth: 2,
          maxConcurrentPerParent: 2,
          tiers: {
            local: "ollama:llama3.3",
            cheap: "deepseek:deepseek-chat",
            standard: "gemini:gemini-2.5-pro",
            premium: "claude:sonnet",
          },
          types: [],
          verbosity: "normal",
        },
        memory: {
          dbPath: MEMORY_DIR,
          unified: { dimensions: 1536 },
        } as Config["memory"],
      }),
      logger,
      daemonMode: true,
      daemonStorage,
      daemonContext,
      taskManager,
      orchestrator,
      learningEventBus: { _tag: "learning-event-bus" } as any,
      providerManager: {
        isAvailable: vi.fn().mockReturnValue(true),
      } as any,
      toolRegistry: {
        getAllTools: vi.fn().mockReturnValue([{ name: "tool-1" }]),
        getMetadataMap: vi.fn().mockReturnValue(toolMetadata),
      } as any,
      channel: { _tag: "channel" } as any,
      metrics: { _tag: "metrics" } as any,
      ragPipeline: { _tag: "rag" } as any,
      rateLimiter: { _tag: "rate-limiter" } as any,
      metricsRecorder: { _tag: "metrics-recorder" } as any,
      goalDecomposer: { _tag: "goal-decomposer" } as any,
      identityManager: {
        getState: vi.fn().mockReturnValue({ bootCount: 1 }),
      } as any,
      cachedEmbeddingProvider: { _tag: "embeddings" } as any,
      soulLoader: { _tag: "soul-loader" } as any,
      dmPolicy: { _tag: "dm-policy" } as any,
      userProfileStore: { _tag: "profiles" } as any,
      providerRouter,
      dashboard,
      stradaDeps: { coreInstalled: true, mcpInstalled: false, warnings: [] } as any,
      vaultRegistry,
      vaultWriteHookBudgetMs: 123,
      sharedOrchestratorDeps,
    }, {
      createAgentRegistry: vi.fn().mockReturnValue(agentRegistry),
      createAgentBudgetTracker: vi.fn().mockReturnValue(agentBudgetTracker),
      createAgentManager,
      createDelegationLog: vi.fn().mockReturnValue(delegationLog),
      createTierRouter: vi.fn().mockReturnValue(tierRouter),
      createDelegationManager,
      createDelegationTools,
      defaultDelegationTypes: [{ name: "delegate_task" }] as any,
    });

    expect(agentRegistry.initialize).toHaveBeenCalled();
    expect(agentBudgetTracker.initialize).toHaveBeenCalled();
    expect(createAgentManager).toHaveBeenCalledWith(expect.objectContaining({
      vaultRegistry,
      vaultWriteHookBudgetMs: 123,
    }));
    expect(createDelegationManager).toHaveBeenCalledWith(expect.objectContaining({
      vaultRegistry,
      vaultWriteHookBudgetMs: 123,
      // A delegate runs the same tools and kind of run as a chat turn.
      toolMetadataByName: toolMetadata,
      sharedOrchestratorDeps,
    }));
    expect(agentManager.setBackgroundTaskSubmitter).toHaveBeenCalledWith(expect.any(Function));
    const submitter = agentManager.setBackgroundTaskSubmitter.mock.calls[0]?.[0];
    expect(typeof submitter).toBe("function");
    submitter?.({
      channelType: "web",
      chatId: "chat-123",
      conversationId: "conv-123",
      userId: "user-123",
      text: "Fix the broken flow",
      attachments: [{ type: "image", name: "shot.png" }],
      timestamp: new Date("2026-03-27T12:00:00.000Z"),
    }, {
      id: "agent-123",
    }, {
      _tag: "agent-orchestrator",
    });
    expect(taskManager.submit).toHaveBeenCalledWith("chat-123", "web", "Fix the broken flow", {
      // The agent whose allowance the task spends travels with it (audit 03.5).
      agentId: "agent-123",
      attachments: [{ type: "image", name: "shot.png" }],
      conversationId: "conv-123",
      userId: "user-123",
      orchestrator: { _tag: "agent-orchestrator" },
    });
    expect(agentManager.setDelegationFactory).toHaveBeenCalledWith(expect.any(Function));
    expect(orchestrator.addTool).toHaveBeenCalledWith({ name: "delegate-tool" });
    expect(providerRouter.setTierRouter).toHaveBeenCalledWith(tierRouter);
    expect(dashboard.registerDelegationServices).toHaveBeenCalledWith(delegationLog, delegationManager);
    expect(daemonContext.agentManager).toBe(agentManager);
    expect(daemonContext.agentBudgetTracker).toBe(agentBudgetTracker);
    expect(daemonContext.delegationManager).toBe(delegationManager);
    expect(daemonContext.delegationLog).toBe(delegationLog);
    expect(daemonContext.tierRouter).toBe(tierRouter);
    expect(result.agentManager).toBe(agentManager);
    expect(result.agentBudgetTracker).toBe(agentBudgetTracker);
    expect(result.delegationManager).toBe(delegationManager);
  });

  it("wires memory consolidation without an embedding provider, but hands it no stand-in embedder (memory-rag#2)", async () => {
    const logger = createMockLogger();
    const heartbeatLoop = {
      setConsolidationEngine: vi.fn(),
    } as any;
    const daemonContext = {} as any;
    const provider = {
      name: "mock-provider",
      chat: vi.fn().mockResolvedValue({ text: "summary" }),
    } as any;
    let engineOptions: any;
    const consolidationEngine = { _tag: "consolidation-engine" } as any;

    const result = await initializeMemoryConsolidationStage({
      config: makeConfig({
        memory: {
          dbPath: MEMORY_DIR,
          unified: { dimensions: 4 },
          consolidation: { enabled: true, idleMinutes: 10, threshold: 0.8 },
          decay: { exemptDomains: ["identity"] },
        } as Config["memory"],
      }),
      logger,
      memoryManager: { _tag: "memory-manager" } as any,
      cachedEmbeddingProvider: undefined,
      providerManager: {
        getProvider: vi.fn().mockReturnValue(provider),
      } as any,
      learningEventBus: { emit: vi.fn() } as any,
      heartbeatLoop,
      daemonContext,
    }, {
      isAgentDbAdapter: vi.fn().mockReturnValue(true),
      getConsolidationInternals: vi.fn().mockReturnValue({
        sqliteDb: { _tag: "sqlite" },
        entries: [],
        hnswStore: { _tag: "hnsw" },
      }),
      createMemoryConsolidationEngine: vi.fn().mockImplementation((options) => {
        engineOptions = options;
        return consolidationEngine;
      }),
    });

    // The SHA-256 stand-in embedded a summary of unrelated memories as noise;
    // without a provider there is nothing to embed with, so the merge fails
    // before it touches a row. The engine stays wired for undo and stats.
    await expect(engineOptions.generateEmbedding("abc")).rejects.toThrow(/embedding provider/);
    expect(logger.warn).toHaveBeenCalledWith(expect.stringContaining("will not merge anything"));
    const summary = await engineOptions.summarizeWithLLM(["a", "b"]);

    expect(summary.summary).toBe("summary");
    expect(provider.chat).toHaveBeenCalled();
    expect(heartbeatLoop.setConsolidationEngine).toHaveBeenCalledWith(consolidationEngine, {
      idleMinutes: 10,
    });
    expect(daemonContext.consolidationEngine).toBe(consolidationEngine);
    expect(result.consolidationEngine).toBe(consolidationEngine);
    expect(logger.info).toHaveBeenCalledWith(
      "Memory consolidation engine initialized",
      expect.objectContaining({
        idleMinutes: 10,
      }),
    );
  });

  it("embeds consolidation summaries with the embedding provider when there is one", async () => {
    const logger = createMockLogger();
    let engineOptions: any;
    const embed = vi.fn().mockResolvedValue({ embeddings: [[0.5, 0.5, 0.5, 0.5]] });

    await initializeMemoryConsolidationStage({
      config: makeConfig({
        memory: {
          dbPath: MEMORY_DIR,
          unified: { dimensions: 4 },
          consolidation: { enabled: true, idleMinutes: 10, threshold: 0.8 },
          decay: { exemptDomains: [] },
        } as Config["memory"],
      }),
      logger,
      memoryManager: { _tag: "memory-manager" } as any,
      cachedEmbeddingProvider: { embed } as any,
      providerManager: { getProvider: vi.fn() } as any,
      heartbeatLoop: { setConsolidationEngine: vi.fn() } as any,
      daemonContext: {} as any,
    }, {
      isAgentDbAdapter: vi.fn().mockReturnValue(true),
      getConsolidationInternals: vi.fn().mockReturnValue({
        sqliteDb: { _tag: "sqlite" },
        entries: [],
        hnswStore: { _tag: "hnsw" },
      }),
      createMemoryConsolidationEngine: vi.fn().mockImplementation((options) => {
        engineOptions = options;
        return { _tag: "consolidation-engine" };
      }),
    });

    expect(await engineOptions.generateEmbedding("abc")).toEqual([0.5, 0.5, 0.5, 0.5]);
    expect(embed).toHaveBeenCalledWith(["abc"]);
    expect(logger.warn).not.toHaveBeenCalledWith(expect.stringContaining("will not merge anything"));
  });

  it("offers undo for merges an earlier version made on histogram vectors, and undoes none itself (memory-rag#2)", async () => {
    const logger = createMockLogger();
    const notices: string[] = [];
    const merges = [
      { logId: "log-3", summaryEntryId: "s3", sourceEntryIds: ["s1", "s2"], timestamp: 3 },
      { logId: "log-2", summaryEntryId: "s2", sourceEntryIds: ["c", "d"], timestamp: 2 },
      { logId: "log-1", summaryEntryId: "s1", sourceEntryIds: ["a", "b"], timestamp: 1 },
    ];
    const engine = {
      findHistogramMerges: vi.fn().mockReturnValue(merges),
      undo: vi.fn(),
    };
    const stage = (onDegraded?: (notice: string) => void) => initializeMemoryConsolidationStage({
      config: makeConfig({
        memory: {
          dbPath: MEMORY_DIR,
          unified: { dimensions: 4 },
          consolidation: { enabled: true, idleMinutes: 10, threshold: 0.8 },
          decay: { exemptDomains: [] },
        } as Config["memory"],
      }),
      logger,
      memoryManager: { _tag: "memory-manager" } as any,
      cachedEmbeddingProvider: undefined,
      providerManager: { getProvider: vi.fn() } as any,
      heartbeatLoop: { setConsolidationEngine: vi.fn() } as any,
      daemonContext: {} as any,
      onDegraded,
    }, {
      isAgentDbAdapter: vi.fn().mockReturnValue(true),
      getConsolidationInternals: vi.fn().mockReturnValue({
        sqliteDb: { _tag: "sqlite" },
        entries: [],
        hnswStore: { _tag: "hnsw" },
      }),
      createMemoryConsolidationEngine: vi.fn().mockReturnValue(engine as any),
    });

    await stage((notice) => notices.push(notice));

    expect(engine.undo).not.toHaveBeenCalled();
    expect(notices).toHaveLength(1);
    expect(notices[0]).toMatch(/3 earlier merges/);
    expect(notices[0]).toContain("memory:consolidation-undo");
    // Newest first: a merge of a summary must be undone before that summary's own.
    expect(notices[0]).toMatch(/log-3.*log-2.*log-1/);
    expect(logger.warn).toHaveBeenCalledWith(
      expect.stringContaining("character-histogram"),
      expect.objectContaining({ logIds: ["log-3", "log-2", "log-1"] }),
    );

    engine.findHistogramMerges.mockReturnValue([]);
    notices.length = 0;
    await stage((notice) => notices.push(notice));
    expect(notices).toEqual([]);
  });

  it("initializes deployment wiring and preserves warning-only script validation", async () => {
    const logger = createMockLogger();
    const readinessChecker = {
      validateScriptPath: vi.fn().mockImplementation(() => {
        throw new Error("bad path");
      }),
    } as any;
    const deploymentExecutor = { _tag: "deployment-executor" } as any;
    const deployTrigger = { _tag: "deploy-trigger" } as any;
    const triggerRegistry = {
      register: vi.fn(),
    } as any;
    const heartbeatLoop = {
      setDeployTrigger: vi.fn(),
      onTaskSettled: vi.fn(),
    } as any;
    const taskManager = {
      on: vi.fn(),
    } as any;
    const daemonContext = {} as any;

    const result = await initializeDeploymentStage({
      config: makeConfig({
        deployment: {
          enabled: true,
          testCommand: "npm test",
          targetBranch: "main",
          requireCleanGit: true,
          testTimeoutMs: 60000,
          executionTimeoutMs: 600000,
          cooldownMinutes: 30,
          notificationUrgency: "medium",
          scriptPath: "deploy.sh",
        } as Config["deployment"],
        daemon: {
          backoff: {
            failureThreshold: 2,
            baseCooldownMs: 1000,
            maxCooldownMs: 10000,
          },
        } as Config["daemon"],
      }),
      logger,
      daemonConfig: makeConfig({
        daemon: {
          backoff: {
            failureThreshold: 2,
            baseCooldownMs: 1000,
            maxCooldownMs: 10000,
          },
        } as Config["daemon"],
      }).daemon,
      daemonStorage: {
        getDatabase: vi.fn().mockReturnValue({ _tag: "daemon-db" }),
      } as any,
      approvalQueue: { _tag: "approval-queue" } as any,
      triggerRegistry,
      heartbeatLoop,
      daemonEventBus: { _tag: "daemon-event-bus" } as any,
      taskManager,
      daemonContext,
    }, {
      createReadinessChecker: vi.fn().mockReturnValue(readinessChecker),
      createDeploymentExecutor: vi.fn().mockReturnValue(deploymentExecutor),
      createDeployCircuitBreaker: vi.fn().mockReturnValue({ _tag: "circuit-breaker" } as any),
      createDeployTrigger: vi.fn().mockReturnValue(deployTrigger),
      registerDeployApprovalBridge: vi.fn(),
    });

    expect(triggerRegistry.register).toHaveBeenCalledWith(deployTrigger);
    expect(heartbeatLoop.setDeployTrigger).toHaveBeenCalledWith(deployTrigger);
    expect(taskManager.on).toHaveBeenCalledTimes(2);
    expect(daemonContext.deploymentExecutor).toBe(deploymentExecutor);
    expect(daemonContext.readinessChecker).toBe(readinessChecker);
    expect(daemonContext.deployTrigger).toBe(deployTrigger);
    expect(logger.warn).toHaveBeenCalledWith(
      "Deployment script path validation failed at startup (will be re-validated at execution time)",
      expect.objectContaining({ scriptPath: "deploy.sh" }),
    );
    expect(logger.info).toHaveBeenCalledWith(
      "Deployment subsystem initialized",
      expect.objectContaining({ targetBranch: "main" }),
    );
    expect(result.deploymentExecutor).toBe(deploymentExecutor);
    expect(result.readinessChecker).toBe(readinessChecker);
    expect(result.deployTrigger).toBe(deployTrigger);
  });

  it("initializes runtime intelligence, routing, and consensus services", async () => {
    const logger = createMockLogger();
    const modelIntelligence = {
      initialize: vi.fn().mockResolvedValue(undefined),
    } as any;
    const trajectoryPhaseSignalRetriever = { _tag: "trajectory-retriever" } as any;
    const providerRouter = { _tag: "provider-router" } as any;
    const consensusManager = { _tag: "consensus-manager" } as any;
    const confidenceEstimator = { _tag: "confidence-estimator" } as any;
    const providerManager = {
      setModelCatalog: vi.fn(),
    } as any;

    const result = await initializeRuntimeIntelligenceStage({
      config: makeConfig(),
      logger,
      providerManager,
      learningStorage: { _tag: "learning-storage" } as any,
    }, {
      createModelIntelligenceService: vi.fn().mockReturnValue(modelIntelligence),
      createTrajectoryPhaseSignalRetriever: vi.fn().mockReturnValue(trajectoryPhaseSignalRetriever),
      createProviderRouter: vi.fn().mockReturnValue(providerRouter),
      createConsensusManager: vi.fn().mockReturnValue(consensusManager),
      createConfidenceEstimator: vi.fn().mockReturnValue(confidenceEstimator),
    });

    expect(modelIntelligence.initialize).toHaveBeenCalledWith(
      join(MEMORY_DIR, "model-intelligence.db"),
      { refreshOnInitialize: true },
    );
    expect(providerManager.setModelCatalog).toHaveBeenCalledWith(modelIntelligence);
    expect(result.modelIntelligence).toBe(modelIntelligence);
    expect(result.providerRouter).toBe(providerRouter);
    expect(result.consensusManager).toBe(consensusManager);
    expect(result.confidenceEstimator).toBe(confidenceEstimator);
    expect(logger.info).toHaveBeenCalledWith(
      "ProviderRouter initialized",
      expect.objectContaining({ preset: "balanced" }),
    );
    expect(logger.info).toHaveBeenCalledWith(
      "ConsensusManager initialized",
      expect.objectContaining({ mode: "auto" }),
    );
  });

  it("initializes tool chain synthesis and wires runtime feedback", async () => {
    const logger = createMockLogger();
    const chainSynthesizer = {
      setProvider: vi.fn(),
    } as any;
    const chainValidator = {
      handleChainExecuted: vi.fn(),
    } as any;
    const chainManager = {
      start: vi.fn().mockResolvedValue(undefined),
      handleChainDeprecated: vi.fn(),
    } as any;
    const learningEventBus = {
      on: vi.fn(),
    } as any;
    const learningQueue = {
      enqueue: vi.fn(),
    } as any;

    const result = await initializeToolChainStage({
      config: makeConfig({
        toolChain: {
          enabled: true,
          maxAgeDays: 30,
          detectionIntervalMs: 120000,
          resilience: {},
        } as Config["toolChain"],
      }),
      logger,
      learningStorage: { _tag: "learning-storage" } as any,
      learningEventBus,
      learningQueue: learningQueue as any,
      learningPipeline: {
        updateInstinctStatus: vi.fn(),
      } as any,
      toolRegistry: { _tag: "tool-registry" } as any,
      providerManager: {
        getProvider: vi.fn().mockReturnValue({ name: "mock-provider" }),
      } as any,
      orchestrator: { addTool: vi.fn(), removeTool: vi.fn(), authorizationStore: () => new Map() } as any,
    }, {
      createChainDetector: vi.fn().mockReturnValue({ _tag: "detector" } as any),
      createChainSynthesizer: vi.fn().mockReturnValue(chainSynthesizer),
      createChainValidator: vi.fn().mockReturnValue(chainValidator),
      createChainManager: vi.fn().mockReturnValue(chainManager),
    });

    expect(chainSynthesizer.setProvider).toHaveBeenCalled();
    expect(chainManager.start).toHaveBeenCalled();
    expect(learningEventBus.on).toHaveBeenCalledWith("chain:executed", expect.any(Function));
    const handler = learningEventBus.on.mock.calls[0][1] as (event: unknown) => void;
    handler({ chainName: "demo" });
    expect(learningQueue.enqueue).toHaveBeenCalled();
    expect(result.chainManager).toBe(chainManager);
    expect(logger.info).toHaveBeenCalledWith("Tool chain synthesis initialized");
  });

  it("registers dashboard post-boot integrations from shared services", () => {
    const dashboard = {
      registerAgentServices: vi.fn(),
      registerConsolidationDeploymentServices: vi.fn(),
      registerExtendedServices: vi.fn(),
      setProviderRouter: vi.fn(),
    } as any;
    const providerManager = {
      listAvailable: vi.fn().mockReturnValue([{ name: "gemini", label: "Gemini", defaultModel: "gemini-2.5-pro" }]),
      listExecutionCandidates: vi.fn().mockReturnValue([{ name: "gemini", label: "Gemini", defaultModel: "gemini-2.5-pro" }]),
      listAvailableWithModels: vi.fn().mockResolvedValue([{ name: "gemini", label: "Gemini", defaultModel: "gemini-2.5-pro" }]),
      describeAvailable: vi.fn().mockReturnValue([]),
      getProviderCapabilities: vi.fn(),
      getActiveInfo: vi.fn().mockReturnValue(null),
      setPreference: vi.fn(),
      refreshModelCatalog: vi.fn(),
      getProvider: vi.fn().mockReturnValue({ name: 'mock', chat: vi.fn() }),
    } as any;

    registerDashboardPostBootStage({
      dashboard,
      agentManager: { _tag: "agent-manager" } as any,
      agentBudgetTracker: { _tag: "agent-budget-tracker" } as any,
      daemonContext: {
        consolidationEngine: { _tag: "consolidation-engine" },
        deploymentExecutor: { _tag: "deployment-executor" },
        readinessChecker: { _tag: "readiness-checker" },
      } as any,
      toolRegistry: {
        getAllTools: vi.fn().mockReturnValue([{ name: "tool-a", description: "Tool A" }]),
        getMetadata: vi.fn().mockReturnValue({ category: "builtin" }),
      } as any,
      taskManager: { _tag: "task-manager" } as any,
      orchestrator: { _tag: "orchestrator", authorizationStore: () => new Map() } as any,
      soulLoader: { _tag: "soul-loader" } as any,
      config: makeConfig(),
      providerManager,
      userProfileStore: { _tag: "profiles" } as any,
      embeddingStatus: {
        state: "active",
        ragEnabled: true,
        configuredProvider: "auto",
        verified: true,
        usingHashFallback: false,
      },
      stradaDeps: { coreInstalled: true, mcpInstalled: false, warnings: [] } as any,
      bootReport: { _tag: "boot-report" } as any,
      providerRouter: { _tag: "provider-router" } as any,
    });

    expect(dashboard.registerAgentServices).toHaveBeenCalled();
    expect(dashboard.registerConsolidationDeploymentServices).toHaveBeenCalled();
    expect(dashboard.registerExtendedServices).toHaveBeenCalled();
    expect(dashboard.registerExtendedServices).toHaveBeenCalledWith(
      expect.objectContaining({ taskManager: expect.objectContaining({ _tag: "task-manager" }) }),
    );
    expect(dashboard.setProviderRouter).toHaveBeenCalled();
  });
});

describe("daemon_was_running after a crash (audited 2026-09-02)", () => {
  // The stored flag has exactly one reader — a log line. start() is
  // unconditional because daemon autonomy is default-on. The old line claimed
  // "auto-restarting after crash recovery" and said NOTHING when the flag was
  // "false" (an explicit /daemon stop before the crash) — the daemon came back
  // silently. The log must name what was measured and what happens.
  it("names the default-on start when the daemon was explicitly stopped before the crash", () => {
    const logger = createMockLogger();
    const daemonStorage = {
      initialize: vi.fn(),
      getDaemonState: vi.fn().mockReturnValue("false"),
      migrateBudgetSource: vi.fn(),
      getAllBudgetConfig: vi.fn().mockReturnValue({}),
      getBudgetConfig: vi.fn(),
      setBudgetConfig: vi.fn(),
      sumBudgetSince: vi.fn().mockReturnValue(0),
      sumBudgetBySource: vi.fn().mockReturnValue({}),
      sumBudgetForSource: vi.fn().mockReturnValue(0),
      sumBudgetSinceForAgent: vi.fn().mockReturnValue(0),
      getDailyHistory: vi.fn().mockReturnValue([]),
      insertBudgetEntry: vi.fn(),
      insertBudgetEntryWithSource: vi.fn(),
      insertBudgetEntryWithAgent: vi.fn(),
    } as any;
    const heartbeatLoop = {
      start: vi.fn(),
      stop: vi.fn(),
      isRunning: vi.fn().mockReturnValue(true),
      getDaemonStatus: vi.fn().mockReturnValue({ running: true }),
      setUnifiedBudgetManager: vi.fn(),
    } as any;

    initializeDaemonHeartbeatStage({
      config: makeConfig({
        daemon: {
          budget: { dailyBudgetUsd: 5 },
          security: { approvalTimeoutMin: 15, autoApproveTools: ["status"] },
          triggers: {
            checklistMorningHour: 9,
            checklistAfternoonHour: 14,
            checklistEveningHour: 18,
            defaultDebounceMs: 250,
            dedupWindowMs: 1000,
          },
          heartbeat: { heartbeatFile: "HEARTBEAT.md", intervalMs: 1000 },
          timezone: "Europe/Istanbul",
        } as Config["daemon"],
      }),
      logger,
      toolRegistry: { getMetadata: vi.fn().mockReturnValue({ readOnly: true }) } as any,
      backgroundExecutor: { setDaemonBudgetTracker: vi.fn(), setUnifiedBudgetManager: vi.fn() } as any,
      taskManager: { _tag: "task-manager" } as any,
      commandHandler: { setHeartbeatLoop: vi.fn() } as any,
      daemonEventBus: { _tag: "daemon-event-bus" } as any,
      identityManager: { recordActivity: vi.fn() } as any,
      crashContext: { wasCrash: true } as any,
    }, {
      createDaemonStorage: vi.fn().mockReturnValue(daemonStorage),
      createTriggerRegistry: vi.fn().mockReturnValue({ register: vi.fn(), count: vi.fn().mockReturnValue(0) } as any),
      createBudgetTracker: vi.fn().mockReturnValue({} as any),
      createApprovalQueue: vi.fn().mockReturnValue({} as any),
      createSecurityPolicy: vi.fn().mockReturnValue({} as any),
      readFile: vi.fn().mockReturnValue("# heartbeat"),
      parseHeartbeatFile: vi.fn().mockReturnValue([]),
      createWebhookTrigger: vi.fn(),
      createTriggerDeduplicator: vi.fn().mockReturnValue({ _tag: "deduplicator" } as any),
      createHeartbeatLoop: vi.fn().mockReturnValue(heartbeatLoop),
    });

    // The daemon does start (default-on policy) — and the log says so, naming the stop.
    expect(heartbeatLoop.start).toHaveBeenCalled();
    expect(logger.info).toHaveBeenCalledWith(
      expect.stringMatching(/explicitly stopped before the crash.*default-on/),
    );
    expect(logger.info).not.toHaveBeenCalledWith(expect.stringMatching(/auto-restarting/));
  });
});
