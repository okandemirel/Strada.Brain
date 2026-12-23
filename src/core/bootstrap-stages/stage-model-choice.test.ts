/**
 * Every place the boot stages build asks the chooser: each stage is run as
 * bootstrap runs it, and what it built is used with a chooser that records
 * what it was asked.
 */

import { EventEmitter } from "node:events";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type * as winston from "winston";
import type { ChoiceRequest, ModelPick, SeatModel } from "../../agents/providers/selection/model-chooser.js";
import { assignmentOf, installModelSelector, ModelSelector } from "../../agents/providers/selection/model-selector.js";
import type { IAIProvider } from "../../agents/providers/provider.interface.js";
import { createLogger } from "../../utils/logger.js";
import type { TaggedGoalNode } from "../../supervisor/supervisor-types.js";
import type { Config } from "../config/config.js";
import { initializeMemoryConsolidationStage } from "./stage-agents.js";
import { registerDashboardPostBootStage } from "./stage-finalization.js";
import { initializeGoalContextStage, initializeToolChainStage } from "./stage-goals.js";
import { initializeSessionRuntimeStage, initializeTaskRuntimeStage } from "./stage-runtime.js";
import { initializeSupervisorStage } from "./stage-supervisor.js";

// The stages open a log file and SQLite databases here and not every one is
// closed; the global teardown removes the run root.
const root = mkdtempSync(join(tmpdir(), "stage-model-choice-"));
createLogger("error", join(root, "test.log"));

const reply = () => ({ text: '{"verdict":"approve"}', toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } });
const provider = (name: string): IAIProvider => ({
  name,
  capabilities: { vision: true } as IAIProvider["capabilities"],
  chat: vi.fn(async () => reply()) as unknown as IAIProvider["chat"],
});

let asked: Array<ChoiceRequest & { trial: boolean }>;
let offer: SeatModel | undefined;
const cleanups: Array<() => void | Promise<void>> = [];
beforeEach(() => {
  asked = [];
  offer = undefined;
  const answer = (trial: boolean) => (request: ChoiceRequest): ModelPick | undefined => {
    asked.push({ ...request, trial });
    return offer && { ...offer, newcomer: true, accountListedModel: true, why: "test" };
  };
  cleanups.push(installModelSelector(new ModelSelector({ choose: answer(false), trial: answer(true), standing: () => ({ label: "unproven", n: 0, price: "unknown" }) }, () => {}, Date.now)));
});
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
  vi.unstubAllEnvs();
});

function manager() {
  const seats = [{ name: "alpha", defaultModel: "a-1" }, { name: "beta", defaultModel: "b-1" }];
  return {
    listAvailable: () => seats,
    listRoutable: () => seats,
    listExecutionCandidates: () => seats,
    getProviderCapabilities: () => ({ toolCalling: true }),
    getActiveInfo: () => ({ providerName: "alpha", model: "a-1" }),
    getProvider: () => provider("alpha"),
    getProviderByName: (name: string) => provider(name),
    getPrimaryProviderByName: (name: string) => provider(name),
    getVisionProvider: () => ({ name: "alpha", model: "a-1", provider: provider("alpha") }),
    buildPickedProvider: vi.fn((pick: ModelPick) => provider(`picked-${pick.seat}`)),
  };
}

const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() } as unknown as winston.Logger;
const say = (target: IAIProvider) => target.chat("system", [{ role: "user", content: "hello" }], []);

describe("the supervisor stage", () => {
  const node = (id: string, task: string) => ({
    id, task, dependsOn: [], capabilityProfile: { primary: ["code-gen"], preference: "speed", confidence: 0.5 },
  }) as unknown as TaggedGoalNode;

  function built() {
    let options: { providerAssigner: { assignNodes: Function }; verifyNode: Function } | undefined;
    initializeSupervisorStage(
      {
        config: { supervisor: { enabled: true, triageProvider: "alpha" }, streamingEnabled: false } as unknown as Config,
        logger,
        providerManager: manager() as never,
        goalDecomposer: { setDecompositionContext: vi.fn() } as never,
      },
      { createSupervisorBrain: (given) => { options = given as never; return {} as never; } },
    );
    return options!;
  }

  it("asks for each node of a run, trying a newcomer only on every fifth unflagged one", () => {
    offer = { seat: "gamma", model: "g-1" };
    const nodes = [
      ...Array.from({ length: 5 }, (_, i) => node(`n${i}`, `Create the lantern counter part ${i}`)),
      ...Array.from({ length: 6 }, (_, i) => node(`c${i}`, `Create the critical lantern counter part ${i}`)),
    ];

    const assigned = built().providerAssigner.assignNodes(nodes, 1, { taskRunId: "task-1", chatId: "chat-1" }) as TaggedGoalNode[];

    expect(assigned.every((entry) => entry.assignedProvider === "gamma" && entry.assignedModel === "g-1")).toBe(true);
    expect(asked.map((request) => request.trial)).toEqual([false, false, false, false, true, false, false, false, false, false, false]);
    expect(assignmentOf("task-1:n4")).toMatchObject({ assigned: true, pick: { seat: "gamma", model: "g-1" }, baseline: { model: "a-1" } });
  });

  it("asks for a reviewing node as an unmeasured role, never as a trial", () => {
    built().providerAssigner.assignNodes(
      [node("r1", "Review the lantern counter code")], 1, { taskRunId: "task-3", chatId: "chat-1" },
    );
    expect(asked).toMatchObject([{ role: "unmeasured", kind: "review", trial: false }]);
  });

  it("assigns as before when the chooser names nothing", () => {
    const nodes = [node("n1", "Create the lantern counter")];
    const assigner = built().providerAssigner;
    expect(assigner.assignNodes(nodes, 1, { taskRunId: "task-2", chatId: "chat-1" })).toEqual(assigner.assignNodes(nodes, 1));
    expect(assignmentOf("task-2:n1")).toBeUndefined();
  });

  it("asks for the verifier", async () => {
    await built().verifyNode(
      { nodeId: "n1", status: "ok", output: "done", artifacts: [], toolResults: [], provider: "alpha", model: "a-1" },
      { chatId: "chat-1" },
    );
    expect(asked).toMatchObject([{ role: "unmeasured", kind: "review", trial: false }]);
  });
});

describe("the task runtime stage", () => {
  async function booted() {
    const project = mkdtempSync(join(root, "project-"));
    const taskManager = Object.assign(new EventEmitter(), { recoverOnStartup: vi.fn(), findLatestUserChat: vi.fn() });
    const result = await initializeTaskRuntimeStage(
      {
        daemonMode: false,
        config: {
          unityProjectPath: project,
          memory: { enabled: true, dbPath: join(project, "memory") },
          tasks: { concurrencyLimit: 1, messageBurstWindowMs: 0, messageBurstMaxMessages: 1 },
          autoUpdate: { enabled: false },
          streamingEnabled: false,
          interaction: {},
          language: "en",
        } as unknown as Config,
        logger,
        orchestrator: { setTaskManager: vi.fn(), setCommandGate: vi.fn() } as never,
        providerManager: manager() as never,
        channel: { name: "invented", sendMarkdown: vi.fn(async () => {}) } as never,
        dmPolicy: {} as never,
        soulLoader: {} as never,
        activityRegistry: { getActiveChatIds: vi.fn(() => []) } as never,
        startupNotices: [],
      },
      {
        createTaskStorage: () => ({ initialize: vi.fn() }) as never,
        createBackgroundExecutor: () =>
          ({ setTaskManager: vi.fn(), setCampaignDesignDocs: vi.fn(), setWorkspaceCommittedListener: vi.fn() }) as never,
        createTaskManager: () => taskManager as never,
        createCommandHandler: () => ({
          setProviderRouter: vi.fn(), setProjectPath: vi.fn(), setCampaignManager: vi.fn(),
          setRealTreeGuardian: vi.fn(), commandGate: vi.fn(),
        }) as never,
        createMessageRouter: () => ({ setCampaignManager: vi.fn() }) as never,
        createProgressReporter: vi.fn(),
      },
    );
    cleanups.push(async () => {
      result.realTreeGuardian?.stop();
      await result.campaignManager?.dispose();
    });
    return result.campaignManager as unknown as {
      planner: { provider: IAIProvider };
      styleAnalysis: { provider: IAIProvider };
      visionProvider: { provider: IAIProvider };
      acceptanceAuthor: { pickWriter(models: string[]): unknown };
    };
  }

  it("asks for the planner, the style analysis, the vision seat and the writer, none of them a trial", async () => {
    const campaign = await booted();
    await say(campaign.planner.provider);
    await say(campaign.styleAnalysis.provider);
    await say(campaign.visionProvider.provider);
    campaign.acceptanceAuthor.pickWriter(["a-1"]);

    expect(asked.map(({ kind, role, trial, vision }) => [kind, role, trial, vision ?? false])).toEqual([
      ["planning", "worker", false, false],
      ["analysis", "worker", false, false],
      ["analysis", "worker", false, true],
      ["review", "unmeasured", false, false],
    ]);
  });

  it("asks for the session summarizer", async () => {
    let held: IAIProvider | undefined;
    await initializeSessionRuntimeStage(
      { config: {} as Config, logger, providerManager: manager() as never, channel: {} as never,
        memoryManager: { getUserProfileStore: () => undefined, getTaskExecutionStore: () => ({}) } as never },
      {
        createSoulLoader: () => ({ initialize: async () => {} }) as never,
        isAgentDbAdapter: (() => true) as never,
        createSessionSummarizer: (given: IAIProvider) => { held = given; return {} as never; },
        createDMPolicy: () => ({}) as never,
      },
    );
    await say(held!);
    expect(asked).toMatchObject([{ kind: "analysis", trial: false }]);
  });
});

describe("the goal context stage", () => {
  it("asks for the decomposer's planning model", async () => {
    let held: IAIProvider | undefined;
    initializeGoalContextStage(
      { config: { memory: { dbPath: root } } as unknown as Config, logger, providers: manager() as never },
      {
        createGoalStorage: () => ({ initialize: vi.fn(), pruneOldTrees: vi.fn() }) as never,
        createGoalDecomposer: (given: IAIProvider) => { held = given; return {} as never; },
        detectInterruptedTrees: () => [],
      },
    );
    await say(held!);
    expect(asked).toMatchObject([{ kind: "planning", trial: false }]);
  });
});

describe("the tool chain and dashboard stages", () => {
  it("ask for the chain synthesizer", async () => {
    let held: IAIProvider | undefined;
    await initializeToolChainStage(
      {
        config: { toolChain: { enabled: true, maxAgeDays: 30 } } as unknown as Config,
        logger,
        learningStorage: {} as never,
        learningEventBus: { on: vi.fn() } as never,
        toolRegistry: {} as never,
        providerManager: manager() as never,
        orchestrator: {} as never,
      },
      {
        createChainDetector: () => ({}) as never,
        createChainSynthesizer: () => ({ setProvider: (given: IAIProvider) => { held = given; } }) as never,
        createChainValidator: () => ({}) as never,
        createChainManager: () => ({ start: async () => {} }) as never,
      },
    );
    await say(held!);
    expect(asked).toMatchObject([{ kind: "analysis", trial: false }]);
  });

  it("ask for the dashboard's model", async () => {
    let held: IAIProvider | undefined;
    registerDashboardPostBootStage({
      dashboard: {
        registerExtendedServices: (services: { llmProvider: IAIProvider }) => { held = services.llmProvider; },
        setProviderRouter: vi.fn(),
      } as never,
      config: {} as Config,
      providerManager: manager() as never,
      toolRegistry: {} as never,
      taskManager: {} as never,
      orchestrator: {} as never,
      soulLoader: {} as never,
      embeddingStatus: {} as never,
      stradaDeps: {} as never,
      bootReport: {} as never,
    });
    await say(held!);
    expect(asked).toMatchObject([{ kind: "analysis", trial: false }]);
  });
});

describe("the memory consolidation stage", () => {
  async function summarize(): Promise<void> {
    let options: { summarizeWithLLM(texts: string[]): Promise<unknown> } | undefined;
    await initializeMemoryConsolidationStage(
      {
        config: {
          memory: { dbPath: root, unified: { dimensions: 4 }, consolidation: { enabled: true, idleMinutes: 10, threshold: 0.8, modelTier: "cheap" }, decay: { exemptDomains: [] } },
        } as unknown as Config,
        logger,
        memoryManager: {} as never,
        providerManager: manager() as never,
        learningEventBus: { emit: vi.fn() } as never,
        daemonContext: {} as never,
      },
      {
        isAgentDbAdapter: (() => true) as never,
        getConsolidationInternals: (() => ({ sqliteDb: {}, entries: [], hnswStore: {} })) as never,
        createMemoryConsolidationEngine: ((given: never) => { options = given; return {}; }) as never,
      },
    );
    await options!.summarizeWithLLM(["a", "b"]);
  }

  it("asks for the summarizer", async () => {
    await summarize();
    expect(asked).toMatchObject([{ kind: "analysis", trial: false }]);
  });

  it("leaves a tier set in the environment as it is", async () => {
    vi.stubEnv("DELEGATION_TIER_CHEAP", "alpha:a-1");
    await summarize();
    expect(asked).toEqual([]);
  });
});
