/**
 * A delegated run in a workspace lease, with the root's code context (ragPipeline).
 *
 * The index is built from the real checkout, so every chunk carries that
 * checkout's absolute path, while a delegate with a workspace lease runs in a
 * copy of the project elsewhere. #66 measured the code context without a
 * lease. This file runs the real path with one: DelegationManager -> real
 * Orchestrator -> real V2 runner, a real WorkspaceLeaseManager (temp copy),
 * real file_read / file_write / code_search over a real RAGPipeline.
 *
 * The model is scripted: it calls the tools with the path it is given (or the
 * one the code context showed it) and stops. Each tool call is recorded with
 * the run's root and, for a write, where the file is right after the call
 * (the lease publishes its work only when the run ends).
 *
 * Measured 2026-12-11, before the code context named lease paths: the
 * checkout's absolute path, given to file_read or file_write in a lease, is
 * neither refused nor followed out of the lease — the path guard redirects it
 * to the lease's copy (redirectRealCheckoutPath, via the lease's owner file).
 * The first case pins that. The code context and code_search now name the file
 * relative to the run's root in a lease, and a run without one is shown what
 * it was shown before.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import Database from "better-sqlite3";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { DelegationManager } from "../../agents/multi/delegation/delegation-manager.js";
import { DelegationLog } from "../../agents/multi/delegation/delegation-log.js";
import { TierRouter } from "../../agents/multi/delegation/tier-router.js";
import { AgentBudgetTracker } from "../../agents/multi/agent-budget-tracker.js";
import { WorkspaceLeaseManager } from "../../agents/multi/workspace-lease-manager.js";
import type { SharedOrchestratorDeps } from "../../agents/multi/agent-manager.js";
import type { AgentId } from "../../agents/multi/agent-types.js";
import type { DelegationConfig, ModelTier } from "../../agents/multi/delegation/delegation-types.js";
import { DaemonStorage } from "../../daemon/daemon-storage.js";
import { ToolRegistry } from "../../core/tool-registry.js";
import { TypedEventBus, type LearningEventMap } from "../../core/event-bus.js";
import { FileReadTool } from "../../agents/tools/file-read.js";
import { FileWriteTool } from "../../agents/tools/file-write.js";
import { CodeSearchTool } from "../../agents/tools/code-search.js";
import type { ITool } from "../../agents/tools/tool.interface.js";
import { RAGPipeline } from "../../rag/rag-pipeline.js";
import { FileVectorStore } from "../../rag/vector-store.js";
import { ProviderHealthRegistry } from "../../agents/providers/provider-health.js";
import type { IEmbeddingProvider } from "../../rag/rag.interface.js";

vi.mock("../../utils/logger.js", () => {
  const noop = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => noop, getLoggerSafe: () => noop, getLogRingBuffer: () => [] };
});

interface ToolCall {
  readonly name: string;
  readonly input: Record<string, unknown>;
  readonly runRoot: string;
  readonly content: string;
  readonly isError: boolean;
  /** file_write only: where the written file exists right after the call. */
  readonly landed?: { readonly checkout: boolean; readonly runRoot: boolean };
}

/** The scripted model's state: the system prompt of each worker call, the tool calls, and the plan. */
const script = vi.hoisted(() => ({
  systems: [] as string[],
  calls: [] as ToolCall[],
  /** The tool calls the model makes, in order; built per test from what it was shown. */
  plan: [] as Array<(system: string) => { name: string; input: Record<string, unknown> }>,
}));

vi.mock("../../agents/providers/provider-registry.js", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../agents/providers/provider-registry.js")>();
  const scripted = {
    name: "opencode",
    capabilities: { maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true },
    chat: async (systemPrompt: string, _messages: unknown[], tools: unknown[]) => {
      const usage = { inputTokens: 100, outputTokens: 20, totalTokens: 120 };
      if (!Array.isArray(tools) || tools.length === 0) {
        return { text: "OK", toolCalls: [], stopReason: "end_turn", usage };
      }
      script.systems.push(systemPrompt);
      const next = script.plan[script.calls.length];
      if (!next) return { text: "Done: the hive notes are written.", toolCalls: [], stopReason: "end_turn", usage };
      const call = next(script.systems[0] ?? systemPrompt);
      return { text: "", toolCalls: [{ id: `tc-${script.calls.length}`, ...call }], stopReason: "tool_use", usage };
    },
  };
  return { ...actual, createProvider: vi.fn(() => scripted) };
});

vi.mock("../../agents/providers/provider-manager.js", () => ({
  ProviderManager: vi.fn().mockImplementation(function (this: Record<string, unknown>, provider: unknown) {
    this.getProvider = () => provider;
    this.getProviderByName = () => provider;
    this.getPrimaryProviderByName = () => provider;
    this.getActiveInfo = () => ({ providerName: "opencode", model: "scripted", isDefault: true });
    this.listAvailable = () => [{ name: "opencode", label: "OpenCode", defaultModel: "scripted" }];
    this.isAvailable = () => true;
    this.shutdown = vi.fn();
  }),
}));

const TIERS: Record<ModelTier, string> = { local: "opencode:scripted", cheap: "opencode:scripted", standard: "opencode:scripted", premium: "opencode:scripted" };
const CONFIG: DelegationConfig = {
  enabled: true,
  maxDepth: 2,
  maxConcurrentPerParent: 3,
  tiers: TIERS,
  types: [{ name: "code_review", tier: "cheap", timeoutMs: 60_000, maxIterations: 8 }],
  verbosity: "quiet",
};

// An invented project: an orchard with bee hives.
const RULES_REL = "Assets/Scripts/Hives/HiveRules.cs";
const NOTES_REL = "Docs/HiveNotes.md";
const FILES: Record<string, string> = {
  [RULES_REL]: `namespace Orchard.Hives
{
    public static class HiveRules
    {
        // How many hives one plot may hold at once.
        public const int MaxHivesPerPlot = 5;
    }
}
`,
  "Assets/Scripts/Production/HoneyPress.cs": `namespace Orchard.Production
{
    public sealed class HoneyPress
    {
        // Units of nectar that make one jar of honey.
        public const float NectarPerJar = 3.5f;
    }
}
`,
};
const PROMPT = "How many hives may a single plot hold? Write the answer into Docs/HiveNotes.md.";
/** Written into the lease's copy only, so a read that shows it was served from the lease. */
const LEASE_MARK = "// LEASE COPY";

/** One dimension per domain word, so the prompt lands on the hive file (no Ollama in CI). */
const VOCAB = ["hive", "plot", "nectar", "honey", "jar"];
const vocabEmbedder: IEmbeddingProvider = {
  name: "vocab",
  dimensions: VOCAB.length + 1,
  embed: async (texts: string[]) => ({
    embeddings: texts.map((text) => [...VOCAB.map((word) => text.toLowerCase().split(word).length - 1), 0.1]),
    usage: { totalTokens: 0 },
  }),
};

/** The location the code context gives for HiveRules.cs: "(<path>:<start>-<end>)". */
function shownRulesPath(system: string): string {
  const match = /\(([^()\n]*HiveRules\.cs):\d+-\d+\)/.exec(system);
  if (!match) throw new Error("the code context does not name HiveRules.cs");
  return match[1]!;
}

describe("a delegated run in a workspace lease, with the root's code context", () => {
  let tmpDir: string;
  let projectDir: string;
  let leaseRoot: string;
  let db: Database.Database;
  let daemonStorage: DaemonStorage;
  let bus: TypedEventBus<LearningEventMap>;
  let rag: RAGPipeline;
  let leases: WorkspaceLeaseManager | undefined;

  beforeEach(async () => {
    script.systems = [];
    script.calls = [];
    script.plan = [];
    ProviderHealthRegistry.resetInstance();
    tmpDir = mkdtempSync(join(tmpdir(), "delegation-rag-lease-"));
    projectDir = join(tmpDir, "orchard");
    leaseRoot = join(tmpDir, "leases");
    mkdirSync(leaseRoot);
    for (const [rel, body] of Object.entries(FILES)) {
      mkdirSync(join(projectDir, rel, ".."), { recursive: true });
      writeFileSync(join(projectDir, rel), body);
    }
    db = new Database(":memory:");
    daemonStorage = new DaemonStorage(join(tmpDir, "daemon.db"));
    daemonStorage.initialize();
    daemonStorage.migrateBudgetSource();
    bus = new TypedEventBus<LearningEventMap>();
    rag = new RAGPipeline(vocabEmbedder, new FileVectorStore(join(tmpDir, "vectors"), vocabEmbedder.dimensions), {
      useHNSW: false,
      contextMaxTokens: 4000,
    });
    await rag.initialize();
    // As bootstrap indexes it: the real checkout.
    await rag.indexProject(projectDir);
    leases = undefined;
  }, 60_000);

  afterEach(async () => {
    await leases?.dispose();
    await rag.shutdown();
    await bus.shutdown();
    db.close();
    daemonStorage.close();
    rmSync(tmpDir, { recursive: true, force: true });
  });

  /** Bootstrap's shared deps with every optional hook off. */
  function sharedDeps(): SharedOrchestratorDeps {
    return {
      eventEmitter: bus,
      instinctRetriever: undefined,
      trajectoryReplayRetriever: undefined,
      learningPipeline: undefined,
      errorLearningHooks: undefined,
      interventionEngine: undefined,
      modelIntelligence: undefined,
      consensusManager: undefined,
      confidenceEstimator: undefined,
      runtimeArtifactManager: undefined,
      autonomousDefaultEnabled: false,
      autonomousDefaultHours: 24,
      interactionConfig: undefined,
      taskConfig: undefined,
      supervisorComplexityThreshold: undefined,
      conformanceEnabled: false,
      conformanceFrameworkPathsOnly: undefined,
      loopFingerprintThreshold: undefined,
      loopFingerprintWindow: undefined,
      loopDensityThreshold: undefined,
      loopDensityWindow: undefined,
      loopMaxRecoveryEpisodes: undefined,
      loopStaleAnalysisThreshold: undefined,
      loopHardCapReplan: undefined,
      loopHardCapBlock: undefined,
      progressAssessmentEnabled: false,
      onSkillCreated: undefined,
      getSkillEntries: undefined,
      agentCoreFlagSet: undefined,
      capabilityRegistry: undefined,
      capabilityAdapters: undefined,
    };
  }

  /** A tool whose calls are recorded with the run's root; a write also records where its file landed. */
  function recorded(tool: ITool): ITool {
    const execute = tool.execute.bind(tool);
    tool.execute = (async (input, context) => {
      if (tool.name === "file_read" && context.projectPath !== projectDir) {
        // The lease is a copy seeded before the run: mark the copy, so a read says which file it opened.
        writeFileSync(join(context.projectPath, RULES_REL), `${FILES[RULES_REL]}${LEASE_MARK}\n`);
      }
      const result = await execute(input, context);
      script.calls.push({
        name: tool.name,
        input,
        runRoot: context.projectPath,
        content: result.content,
        isError: result.isError === true,
        ...(tool.name === "file_write"
          ? { landed: { checkout: existsSync(join(projectDir, NOTES_REL)), runRoot: existsSync(join(context.projectPath, NOTES_REL)) } }
          : {}),
      });
      return result;
    }) as ITool["execute"];
    return tool;
  }

  async function delegate(withLease: boolean): Promise<string> {
    const budgetTracker = new AgentBudgetTracker(daemonStorage);
    budgetTracker.initialize();
    const registry = new ToolRegistry();
    registry.register(recorded(new FileReadTool()), { readOnly: true });
    registry.register(recorded(new FileWriteTool()), { readOnly: false });
    registry.register(recorded(new CodeSearchTool(rag)), { readOnly: true });
    if (withLease) leases = new WorkspaceLeaseManager({ projectRoot: projectDir, leaseRoot, preferGitWorktree: false });
    const manager = new DelegationManager({
      config: CONFIG,
      tierRouter: new TierRouter(TIERS),
      delegationLog: new DelegationLog(db),
      eventBus: bus,
      budgetTracker,
      channel: { name: "cli", sendText: vi.fn(), sendMarkdown: vi.fn() } as never,
      projectPath: projectDir,
      readOnly: false,
      stradaDeps: { coreInstalled: false, corePath: null, modulesInstalled: false, modulesPath: null, warnings: [] } as never,
      parentTools: registry.getAllTools(),
      toolMetadataByName: registry.getMetadataMap(),
      sharedOrchestratorDeps: sharedDeps(),
      ragPipeline: rag,
      apiKeys: { opencode: "scripted" },
      ...(leases ? { workspaceLeaseManager: leases } : {}),
    });
    try {
      const result = await manager.delegate({
        type: "code_review",
        task: PROMPT,
        parentAgentId: "parent-001" as AgentId,
        depth: 0,
        mode: "sync",
      });
      return result.content;
    } finally {
      await manager.shutdown();
    }
  }

  it("measured: the checkout's absolute path, given to file_read and file_write in a lease, opens the lease's copy", async () => {
    script.plan = [
      () => ({ name: "file_read", input: { path: join(projectDir, RULES_REL) } }),
      () => ({ name: "file_write", input: { path: join(projectDir, NOTES_REL), content: "A plot holds 5 hives.\n" } }),
    ];
    await delegate(true);

    const [read, write] = script.calls;
    expect(script.calls.map((call) => call.name)).toEqual(["file_read", "file_write"]);
    // The run is rooted in its lease, not in the checkout.
    expect(dirname(read!.runRoot)).toBe(leaseRoot);
    // Not refused, and served from the lease's copy.
    expect(read!.isError).toBe(false);
    expect(read!.content).toContain(LEASE_MARK);
    // Not refused, and written into the lease: the checkout has nothing until the lease publishes.
    expect(write!.isError).toBe(false);
    expect(write!.landed).toEqual({ checkout: false, runRoot: true });
  }, 60_000);

  it("in a lease, the code context and code_search name the file relative to the run's root, and that path opens the lease's copy", async () => {
    script.plan = [
      (system) => ({ name: "file_read", input: { path: shownRulesPath(system) } }),
      () => ({ name: "code_search", input: { query: "hive plot" } }),
    ];
    await delegate(true);

    expect(shownRulesPath(script.systems[0] ?? "")).toBe(RULES_REL);
    const [read, search] = script.calls;
    expect(dirname(read!.runRoot)).toBe(leaseRoot);
    expect(read!.isError).toBe(false);
    expect(read!.content).toContain(LEASE_MARK);
    expect(search!.content).toContain(`### [CLASS] ${RULES_REL}:L`);
    expect(search!.content).not.toContain(projectDir);
  }, 60_000);

  it("a run rooted in the checkout (no lease) is shown the checkout's absolute paths, as before", async () => {
    script.plan = [
      (system) => ({ name: "file_read", input: { path: shownRulesPath(system) } }),
      () => ({ name: "code_search", input: { query: "hive plot" } }),
    ];
    await delegate(false);

    expect(shownRulesPath(script.systems[0] ?? "")).toBe(join(projectDir, RULES_REL));
    const [read, search] = script.calls;
    expect(read!.runRoot).toBe(projectDir);
    expect(read!.isError).toBe(false);
    expect(read!.content).toContain("MaxHivesPerPlot = 5");
    expect(search!.content).toContain(`### [CLASS] ${join(projectDir, RULES_REL)}:L`);
  }, 60_000);
});
