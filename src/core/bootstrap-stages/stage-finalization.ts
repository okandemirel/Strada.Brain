import { chosenProvider } from "../../agents/providers/selection/chosen-provider.js";
import type * as winston from "winston";
import type { Config } from "../../config/config.js";
import type { ProviderManager } from "../../agents/providers/provider-manager.js";
import type { DashboardServer } from "../../dashboard/server.js";
import type { LearningStorage } from "../../learning/index.js";
import type { IChannelAdapter } from "../../channels/channel.interface.js";
import type { Orchestrator } from "../../agents/orchestrator.js";
import type { StradaDepsStatus } from "../../config/strada-deps.js";
import type { BootReport } from "../../common/capability-contract.js";
import { ToolRegistry } from "../tool-registry.js";
import { ProviderHealthRegistry } from "../../agents/providers/provider-health.js";
import { SoulLoader } from "../../agents/soul/index.js";
import { resolveRuntimePaths } from "../../common/runtime-paths.js";
import { buildBootReport, summarizeBootReport } from "../boot-report.js";
import { describeRetiredSetting } from "../../config/retired-settings.js";
import type {
  BootstrapEmbeddingStatus,
  RuntimeIntelligenceStageDeps,
  RuntimeIntelligenceStageResult,
  DashboardPostBootStageDeps,
} from "./bootstrap-stages-types.js";

export async function initializeRuntimeIntelligenceStage(
  params: {
    config: Config;
    logger: winston.Logger;
    providerManager: ProviderManager;
    learningStorage?: LearningStorage;
  },
  deps: RuntimeIntelligenceStageDeps = {},
): Promise<RuntimeIntelligenceStageResult> {
  let modelIntelligence: import("../../agents/providers/model-intelligence.js").ModelIntelligenceService | undefined;
  if (params.config.modelIntelligence.enabled) {
    try {
      const { ModelIntelligenceService } = await import("../../agents/providers/model-intelligence.js");
      modelIntelligence = deps.createModelIntelligenceService?.({
        refreshHours: params.config.modelIntelligence.refreshHours,
        providerSourcesPath: params.config.modelIntelligence.providerSourcesPath,
      }) ?? new ModelIntelligenceService({
        refreshHours: params.config.modelIntelligence.refreshHours,
        providerSourcesPath: params.config.modelIntelligence.providerSourcesPath,
      });
      await modelIntelligence.initialize(params.config.modelIntelligence.dbPath, {
        refreshOnInitialize: true,
      });
      params.providerManager.setModelCatalog?.(modelIntelligence);
      params.logger.info("ModelIntelligenceService initialized", {
        dbPath: params.config.modelIntelligence.dbPath,
        refreshHours: params.config.modelIntelligence.refreshHours,
      });
    } catch (error) {
      params.logger.warn("ModelIntelligenceService initialization failed", {
        error: error instanceof Error ? error.message : String(error),
      });
    }
  }

  // Tier 2 dynamic behavioral profiles (telemetry-blended per-model scoring).
  // Persistence is best-effort: a SQLite failure degrades to in-memory-only
  // accumulation (the static baseline still carries routing), never blocks boot.
  let dynamicProfiles: import("../../agents/providers/dynamic-behavioral-profiles.js").DynamicBehavioralProfileStore | undefined;
  let dynamicProfilePersistence: import("../../agents/providers/dynamic-profile-persistence.js").SqliteDynamicProfilePersistence | undefined;
  try {
    const { DynamicBehavioralProfileStore } = await import("../../agents/providers/dynamic-behavioral-profiles.js");
    try {
      const { SqliteDynamicProfilePersistence } = await import("../../agents/providers/dynamic-profile-persistence.js");
      const { join, dirname } = await import("node:path");
      const dir = dirname(params.config.modelIntelligence.dbPath) || ".";
      dynamicProfilePersistence = new SqliteDynamicProfilePersistence(join(dir, "dynamic-profiles.db"));
    } catch (error) {
      params.logger.warn("Dynamic profile persistence unavailable — in-memory only", {
        error: error instanceof Error ? error.message : String(error),
      });
    }
    dynamicProfiles = new DynamicBehavioralProfileStore(dynamicProfilePersistence);
    await dynamicProfiles.initialize();
  } catch {
    // Non-fatal — dynamic profiles disabled; static baselines carry routing.
  }

  let providerRouter: import("../../agent-core/routing/provider-router.js").ProviderRouter | undefined;
  try {
    const { ProviderRouter } = await import("../../agent-core/routing/provider-router.js");
    const { TrajectoryPhaseSignalRetriever } = await import("../../agent-core/routing/trajectory-phase-signal-retriever.js");
    const trajectoryPhaseSignalRetriever = params.learningStorage
      ? (deps.createTrajectoryPhaseSignalRetriever?.(params.learningStorage)
        ?? new TrajectoryPhaseSignalRetriever(params.learningStorage))
      : undefined;
    providerRouter = deps.createProviderRouter?.(
      params.providerManager,
      params.config.routing.preset,
      {
        modelIntelligence,
        trajectoryPhaseSignalRetriever,
        dynamicProfiles,
      },
    ) ?? new ProviderRouter(params.providerManager, params.config.routing.preset, {
      phaseSwitching: params.config.routing.phaseSwitching,
      modelIntelligence,
      trajectoryPhaseSignalRetriever,
      dynamicProfiles,
      // audited 2026-09-02: the router never consulted runtime health, so a
      // provider in an 8h quota cooldown kept winning the route.
      providerHealth: ProviderHealthRegistry.getInstance(),
    });
    params.logger.info("ProviderRouter initialized", { preset: params.config.routing.preset });
  } catch {
    // Non-fatal — routing disabled
  }

  let consensusManager: import("../../agent-core/routing/consensus-manager.js").ConsensusManager | undefined;
  let confidenceEstimator: import("../../agent-core/routing/confidence-estimator.js").ConfidenceEstimator | undefined;
  try {
    const { ConsensusManager } = await import("../../agent-core/routing/consensus-manager.js");
    consensusManager = deps.createConsensusManager?.({
      mode: params.config.consensus.mode,
      threshold: params.config.consensus.threshold,
      maxProviders: params.config.consensus.maxProviders,
    }) ?? new ConsensusManager({
      mode: params.config.consensus.mode,
      threshold: params.config.consensus.threshold,
      maxProviders: params.config.consensus.maxProviders,
    });
    const { ConfidenceEstimator } = await import("../../agent-core/routing/confidence-estimator.js");
    confidenceEstimator = deps.createConfidenceEstimator?.() ?? new ConfidenceEstimator();
    params.logger.info("ConsensusManager initialized", { mode: params.config.consensus.mode });
  } catch {
    // Non-fatal — consensus disabled
  }

  return {
    modelIntelligence,
    providerRouter,
    consensusManager,
    confidenceEstimator,
    dynamicProfiles,
    dynamicProfilePersistence,
  };
}

export function registerDashboardPostBootStage(
  params: {
    dashboard?: Pick<DashboardServer,
      "registerAgentServices"
      | "registerConsolidationDeploymentServices"
      | "registerExtendedServices"
      | "setProviderRouter">;
    agentManager?: import("../../agents/multi/agent-manager.js").AgentManager;
    agentBudgetTracker?: import("../../agents/multi/agent-budget-tracker.js").AgentBudgetTracker;
    daemonContext?: import("../../daemon/daemon-cli.js").DaemonContext;
    toolRegistry: ToolRegistry;
    taskManager: import("../../tasks/task-manager.js").TaskManager;
    orchestrator: Orchestrator;
    soulLoader: SoulLoader;
    config: Config;
    providerManager: ProviderManager;
    userProfileStore?: import("../../memory/unified/user-profile-store.js").UserProfileStore;
    embeddingStatus: BootstrapEmbeddingStatus;
    stradaDeps: StradaDepsStatus;
    bootReport: BootReport;
    providerRouter?: import("../../agent-core/routing/provider-router.js").ProviderRouter;
  },
  deps: DashboardPostBootStageDeps = {},
): void {
  if (!params.dashboard) {
    return;
  }

  if (params.agentManager) {
    params.dashboard.registerAgentServices({
      agentManager: params.agentManager,
      agentBudgetTracker: params.agentBudgetTracker,
    });
  }

  if (params.daemonContext) {
    params.dashboard.registerConsolidationDeploymentServices({
      consolidationEngine: params.daemonContext.consolidationEngine,
      deploymentExecutor: params.daemonContext.deploymentExecutor,
      readinessChecker: params.daemonContext.readinessChecker,
    });
  }

  const flatConfig = deps.flattenConfig?.(params.config) ?? (() => {
    const flat: Record<string, unknown> = {};
    const flatten = (obj: Record<string, unknown>, prefix = "") => {
      for (const [k, v] of Object.entries(obj)) {
        if (typeof v === "function") continue;
        const key = prefix ? `${prefix}.${k}` : k;
        if (v && typeof v === "object" && !Array.isArray(v) && !(v instanceof Date)) {
          flatten(v as Record<string, unknown>, key);
        } else {
          flat[key] = v;
        }
      }
    };
    flatten(params.config as unknown as Record<string, unknown>);
    return flat;
  })();

  params.dashboard.registerExtendedServices({
    toolRegistry: {
      getAllTools: () => params.toolRegistry.getToolInventory(),
    },
    taskManager: params.taskManager,
    orchestratorSessions: params.orchestrator,
    soulLoader: params.soulLoader,
    configSnapshot: () => flatConfig,
    llmProvider: chosenProvider(params.providerManager, "analysis"),
    providerManager: {
      listAvailable: () => params.providerManager.listAvailable().map((provider) => ({
        ...provider,
        configured: true,
        models: [provider.defaultModel],
      })),
      listExecutionCandidates: (identityKey?: string) =>
        params.providerManager.listExecutionCandidates(identityKey).map((provider) => ({
          ...provider,
          configured: true,
          models: [provider.defaultModel],
        })),
      listAvailableWithModels: async () => {
        const results = await params.providerManager.listAvailableWithModels();
        return results.map((provider) => ({
          ...provider,
          configured: true,
          activeModel: provider.defaultModel,
        }));
      },
      describeAvailable: () => params.providerManager.describeAvailable(),
      getProviderCapabilities: (name: string, model?: string) =>
        params.providerManager.getProviderCapabilities(name, model),
      getActiveInfo: (chatId: string) => {
        const info = params.providerManager.getActiveInfo(chatId);
        return info ? {
          provider: info.providerName,
          providerName: info.providerName,
          model: info.model,
          isDefault: info.isDefault,
          selectionMode: info.selectionMode,
          executionPolicyNote: info.executionPolicyNote,
        } : null;
      },
      setPreference: async (
        chatId: string,
        provider: string,
        model?: string,
        selectionMode?: "strada-preference-bias" | "strada-hard-pin",
      ) => {
        params.providerManager.setPreference(chatId, provider, model, selectionMode);
      },
      refreshCatalog: async () => params.providerManager.refreshModelCatalog(),
      getModelCatalogFreshness: (name: string) =>
        params.providerManager.getModelCatalogFreshness(name),
    },
    userProfileStore: params.userProfileStore,
    embeddingStatusProvider: {
      getStatus: () => ({ ...params.embeddingStatus }),
    },
    stradaDeps: params.stradaDeps,
    bootReport: params.bootReport,
  });

  if (params.providerRouter) {
    params.dashboard.setProviderRouter(params.providerRouter);
  }
}

export async function finalizeChannelStartupStage(params: {
  beforeChannelConnect?: (() => Promise<void> | void) | undefined;
  channel: IChannelAdapter;
  logger: winston.Logger;
  config: Config;
  channelType: string;
  daemonMode: boolean;
  providerHealthy?: boolean;
  embeddingStatus: BootstrapEmbeddingStatus;
  deploymentWired: boolean;
  alertingWired: boolean;
  backupWired: boolean;
  stradaMcpRuntime?: ReturnType<ToolRegistry["getStradaMcpRuntimeStatus"]>;
  /** Why Strada.MCP did not load (refused by the trust gate, or threw). */
  stradaMcpLoadFailure?: ReturnType<ToolRegistry["getStradaMcpLoadFailure"]>;
  /** The boot's dependency scan, for the Strada.Modules line. */
  stradaDeps?: StradaDepsStatus;
  primaryProviderSupportsStreaming?: boolean;
  /** Whether a SupervisorBrain was actually constructed this boot. */
  supervisorWired?: boolean;
  /** Whether an AgentManager / DelegationManager was built (daemon mode only). */
  multiAgentWired: boolean;
  delegationWired: boolean;
  /** What the vaults registered this boot actually retrieve with (plan 3.10). */
  vaultRetrieval?: { registered: number; semantic: boolean };
  startupNotices: string[];
  moduleUrl: string;
}): Promise<BootReport> {
  if (params.beforeChannelConnect) {
    await params.beforeChannelConnect();
  }
  await params.channel.connect();
  params.logger.info("Strada Brain is running!");

  // Prove the gates fire before trusting them for a whole campaign
  // (measured 2026-09-07: two were dead, every test green).
  try {
    const { probeGateLiveness, summarizeGateLiveness } = await import("../gate-liveness.js");
    const liveness = summarizeGateLiveness(probeGateLiveness());
    params.logger.info(liveness.summary);
    for (const dead of liveness.dead) {
      params.logger.error(dead);
      params.startupNotices.push(dead);
    }
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    params.logger.error("Gate liveness probe itself failed", { error: detail });
    params.startupNotices.push(`GATE DEAD: liveness probe crashed — ${detail}`);
  }

  // Multi-agent is built only in daemon mode. With the daemon off it was
  // silently skipped while the config, and the report, said it was on.
  if (params.config.agent.enabled && !params.multiAgentWired) {
    params.startupNotices.push(params.daemonMode
      ? "Multi-agent orchestration is enabled but was not built this boot; chats run on the single-agent path."
      : "Multi-agent orchestration and delegation are enabled (MULTI_AGENT_ENABLED=true) but are built only in daemon mode, and STRADA_DAEMON_ENABLED=false: chats run on the single-agent path, without per-chat agents or delegate tools.");
  }

  // A setting a release stopped reading is named here, not silently ignored.
  for (const name of params.config.retiredSettings ?? []) {
    params.startupNotices.push(describeRetiredSetting(name));
  }

  const runtimePaths = resolveRuntimePaths({ moduleUrl: params.moduleUrl });
  const bootReport = buildBootReport({
    config: params.config,
    installRoot: runtimePaths.installRoot,
    channelType: params.channelType,
    channelHealthy: params.channel.isHealthy(),
    daemonMode: params.daemonMode,
    providerHealthy: params.providerHealthy,
    embeddingStatus: params.embeddingStatus,
    deploymentWired: params.deploymentWired,
    alertingWired: params.alertingWired,
    backupWired: params.backupWired,
    stradaMcpRuntime: params.stradaMcpRuntime ?? undefined,
    stradaMcpLoadFailure: params.stradaMcpLoadFailure ?? null,
    ...(params.stradaDeps ? { stradaDeps: params.stradaDeps } : {}),
    primaryProviderSupportsStreaming: params.primaryProviderSupportsStreaming,
    supervisorWired: params.supervisorWired,
    multiAgentWired: params.multiAgentWired,
    delegationWired: params.delegationWired,
    ...(params.vaultRetrieval ? { vaultRetrieval: params.vaultRetrieval } : {}),
    startupNotices: params.startupNotices,
  });

  params.logger.info("Boot report", {
    summary: summarizeBootReport(bootReport),
    stages: bootReport.stages.map((stage) => ({
      id: stage.id,
      status: stage.status,
    })),
  });
  if (params.startupNotices.length > 0) {
    const uniqueNotices = [...new Set(params.startupNotices)];
    for (const notice of uniqueNotices) {
      params.logger.warn(`Startup notice: ${notice}`);
    }
  }

  return bootReport;
}
