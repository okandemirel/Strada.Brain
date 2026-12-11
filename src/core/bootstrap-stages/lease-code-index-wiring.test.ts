/**
 * The shared code index reaches the lease managers production builds.
 *
 * A lease's commit updates the code index only when its manager was given one
 * (src/agents/multi/lease-code-index.ts). Bootstrap builds two managers: the
 * runtime stage's, which the background executor's tasks publish from, and
 * the agents stage's, which delegates publish from. Tested but never wired is
 * this codebase's recurring failure, so each manager here is the one the stage
 * itself built, taken from the options it hands its consumer, and the index
 * is a recording one handed to the stage as its ragPipeline.
 */

import { afterEach, describe, expect, it, vi } from "vitest";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { randomUUID } from "node:crypto";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type * as winston from "winston";
import type { Config } from "../../config/config.js";
import type { IRAGPipeline } from "../../rag/rag.interface.js";
import type { WorkspaceLeaseManager } from "../../agents/multi/workspace-lease-manager.js";
import { writeLeaseSeed } from "../../agents/multi/workspace-lease-manager.js";
import { applyUndo } from "../../agents/multi/workspace-change-review.js";
import { initializeTaskRuntimeStage } from "./stage-runtime.js";
import { initializeMultiAgentDelegationStage } from "./stage-agents.js";
import { workspaceLeaseManagerOrNone } from "./workspace-lease-setup.js";

vi.mock("../../utils/logger.js", () => {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => log, getLoggerSafe: () => log, getLogRingBuffer: () => [] };
});

const REL = join("Assets", "Scripts", "Pantry", "SpiceRack.cs");
const SOURCE = "namespace Pantry\n{\n    public static class SpiceRack\n    {\n        public const int Jars = 24;\n    }\n}\n";

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
  vi.unstubAllEnvs();
});

function mockLogger(): winston.Logger {
  return { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() } as unknown as winston.Logger;
}

/** A project, its own lease root (WORKSPACE_LEASE_ROOT, as a golden run sets it), and a recording index. */
function setup() {
  const root = mkdtempSync(join(tmpdir(), "lease-index-wiring-"));
  cleanups.push(() => rmSync(root, { recursive: true, force: true }));
  const project = join(root, "pantry");
  mkdirSync(join(project, "Assets"), { recursive: true });
  vi.stubEnv("WORKSPACE_LEASE_ROOT", join(root, "leases"));
  const ragPipeline = {
    indexFile: vi.fn(async (_file: string, _content: string) => 1),
    removeFile: vi.fn(async (_file: string) => {}),
  };
  return { root, project, ragPipeline, asPipeline: ragPipeline as unknown as IRAGPipeline };
}

/** Publish one new C# file through `manager` and return what the index was handed. */
async function publishThrough(manager: WorkspaceLeaseManager | undefined) {
  expect(manager, "the stage built a lease manager").toBeDefined();
  cleanups.push(() => manager!.dispose());
  const lease = await manager!.acquireLease({ forceTempCopy: true });
  mkdirSync(join(lease.path, dirname(REL)), { recursive: true });
  writeFileSync(join(lease.path, REL), SOURCE);
  const result = await lease.commit();
  await lease.release();
  expect(result.written).toEqual([REL]);
}

describe("the code index reaches the lease managers the stages build", () => {
  it("the runtime stage: a task lease's publication is indexed under the project's path", async () => {
    const { root, project, ragPipeline, asPipeline } = setup();
    const config = {
      unityProjectPath: project,
      memory: { enabled: true, dbPath: join(root, "memory") },
      tasks: { concurrencyLimit: 1, messageBurstWindowMs: 0, messageBurstMaxMessages: 1 },
      autoUpdate: { enabled: false },
      streamingEnabled: true,
      autonomousDefaultEnabled: false,
      autonomousDefaultHours: 1,
      interaction: {},
      language: "en",
    } as unknown as Config;
    const createBackgroundExecutor = vi.fn((_options: { workspaceLeaseManager?: WorkspaceLeaseManager }) =>
      ({ setTaskManager: vi.fn(), setCampaignDesignDocs: vi.fn(), setWorkspaceCommittedListener: vi.fn() }) as never);
    const result = await initializeTaskRuntimeStage(
      {
        daemonMode: false,
        config,
        logger: mockLogger(),
        orchestrator: { setTaskManager: vi.fn(), setCommandGate: vi.fn() } as never,
        providerManager: {
          getProvider: vi.fn(() => ({ name: "invented-chain" })),
          listExecutionCandidates: vi.fn(() => []),
          getProviderByName: vi.fn(() => ({ name: "invented" })),
        } as never,
        channel: { name: "invented", sendMarkdown: vi.fn(async () => {}) } as never,
        dmPolicy: {} as never,
        soulLoader: {} as never,
        activityRegistry: { getActiveChatIds: vi.fn(() => []) } as never,
        startupNotices: [],
        ragPipeline: asPipeline,
      },
      {
        createTaskStorage: () => ({ initialize: vi.fn() }) as never,
        createBackgroundExecutor,
        createTaskManager: () => ({ recoverOnStartup: vi.fn(), findLatestUserChat: vi.fn(), on: vi.fn(), off: vi.fn() }) as never,
        createCommandHandler: () =>
          ({
            setProviderRouter: vi.fn(),
            setProjectPath: vi.fn(),
            setCampaignManager: vi.fn(),
            setRealTreeGuardian: vi.fn(),
            commandGate: vi.fn(),
          }) as never,
        createMessageRouter: () => ({ setCampaignManager: vi.fn() }) as never,
        createProgressReporter: vi.fn(),
      },
    );
    cleanups.push(async () => {
      result.realTreeGuardian?.stop();
      await result.campaignManager?.dispose();
    });

    await publishThrough(createBackgroundExecutor.mock.calls[0]![0].workspaceLeaseManager);

    expect(ragPipeline.indexFile).toHaveBeenCalledWith(join(project, REL), SOURCE);
  }, 60_000);

  it("the agents stage: a delegate lease's publication is indexed under the project's path", async () => {
    const { project, ragPipeline, asPipeline } = setup();
    type StageParams = Parameters<typeof initializeMultiAgentDelegationStage>[0];
    const createDelegationManager = vi.fn((_options: { workspaceLeaseManager?: WorkspaceLeaseManager }) => ({ delegate: vi.fn() }));
    await initializeMultiAgentDelegationStage(
      {
        config: {
          agent: { enabled: true, defaultBudgetUsd: 5, maxConcurrent: 3, idleTimeoutMs: 60000, maxMemoryEntries: 1000 },
          delegation: {
            enabled: true, maxDepth: 2, maxConcurrentPerParent: 2,
            tiers: { local: "o:l3", cheap: "d:d-chat", standard: "g:g-pro", premium: "c:sonnet" },
            types: [{ name: "code_review", tier: "cheap", timeoutMs: 60000, maxIterations: 10 }],
            verbosity: "normal",
          },
          memory: { unified: { dimensions: 384 }, dbPath: join(project, "..", "memory") },
          unityProjectPath: project,
          security: { readOnlyMode: false, requireEditConfirmation: true, systemAuth: { requireMfa: false } },
          streamingEnabled: true,
          llmStreamInitialTimeoutMs: 30000,
          llmStreamStallTimeoutMs: 120000,
          language: "en",
          tasks: { concurrencyLimit: 2, messageBurstWindowMs: 5000, messageBurstMaxMessages: 4 },
          deployment: { enabled: false },
          strada: { coreRepoUrl: "https://x.invalid/core.git", modulesRepoUrl: "https://x.invalid/modules.git" },
        } as unknown as Config,
        logger: mockLogger(),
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
        ragPipeline: asPipeline,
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

    await publishThrough(createDelegationManager.mock.calls[0]![0].workspaceLeaseManager);

    expect(ragPipeline.indexFile).toHaveBeenCalledWith(join(project, REL), SOURCE);
  }, 60_000);

  it("the manager both stages build salvages a crashed lease into their index, and an undo from the dashboard reaches it", async () => {
    const { root, project, ragPipeline, asPipeline } = setup();
    // A crashed run's lease, waiting under WORKSPACE_LEASE_ROOT for the next start.
    const orphan = join(root, "leases", `task-1-${randomUUID()}`);
    mkdirSync(join(orphan, dirname(REL)), { recursive: true });
    writeFileSync(join(orphan, REL), SOURCE);
    writeFileSync(join(orphan, ".strada-lease-owner.json"), JSON.stringify({ pid: 2147483000, startedAt: 1, projectRoot: project }));
    writeLeaseSeed(orphan, { seedHead: undefined, leaseSeed: new Map(), sourceSeed: new Map() });

    // What initializeTaskRuntimeStage and initializeMultiAgentDelegationStage call with their ragPipeline.
    const manager = workspaceLeaseManagerOrNone(project, mockLogger(), "Workspace isolation disabled", asPipeline);
    expect(manager, "the stage helper built a lease manager").toBeDefined();
    cleanups.push(() => manager!.dispose());
    // A lease is seeded only after the salvage the constructor started is over.
    await (await manager!.acquireLease({ forceTempCopy: true })).release();
    expect(readFileSync(join(project, REL), "utf8")).toBe(SOURCE);
    expect(ragPipeline.indexFile).toHaveBeenCalledWith(join(project, REL), SOURCE);

    // A publication, then its undo the way the dashboard asks for it: the project and the review id.
    const lease = await manager!.acquireLease({ forceTempCopy: true });
    const added = join("Assets", "Scripts", "Pantry", "SaltCellar.cs");
    writeFileSync(join(lease.path, added), SOURCE.replace(/SpiceRack/g, "SaltCellar"));
    const published = await lease.commit();
    await lease.release();
    expect(published.written).toEqual([added]);
    const undone = await applyUndo(project, published.changeReview!.id);
    expect(undone.status).toBe("undone");
    expect(ragPipeline.removeFile).toHaveBeenCalledWith(join(project, added));
  }, 60_000);

  it("bootstrap hands its code index to both stages", () => {
    const bootstrap = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "bootstrap.ts"), "utf8");
    for (const stage of ["await initializeTaskRuntimeStage({", "await initializeMultiAgentDelegationStage({"]) {
      const call = bootstrap.slice(bootstrap.indexOf(stage));
      expect(bootstrap.indexOf(stage), stage).toBeGreaterThan(-1);
      expect(call.slice(0, call.indexOf("});")), stage).toMatch(/^\s+ragPipeline,$/m);
    }
  });
});
