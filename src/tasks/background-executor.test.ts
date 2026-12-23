import { describe, it, expect, vi, beforeEach } from "vitest";
import { runProvenance } from "../learning/run-provenance.js";
import { SHUTDOWN_ABORT_REASON, systemInterrupted } from "./interruption.js";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { execFileSync, spawnSync } from "node:child_process";
import { join } from "node:path";
import os from "node:os";
import { hostname } from "node:os";
import { BackgroundExecutor } from "./background-executor.js";
import { CAMPAIGN_QUESTION_NOTICE, GATE_QUESTION_NOTICE } from "./pending-question.js";
import { notifyTaskLiveness } from "../agents/liveness-hub.js";
import { currentRunDesignDoc } from "../agents/autonomy/run-design-doc.js";
import type { Task } from "./types.js";
import { TaskStatus } from "./types.js";
import type { GoalTree, GoalNode, GoalNodeId } from "../goals/types.js";
import { generateGoalNodeId } from "../goals/types.js";
import type { AgentRunRequest, AgentRunResult, IOStrategy } from "../agent-core/runner/index.js";
import { WebChannel } from "../channels/web/channel.js";
import { createWorkspaceBus } from "../dashboard/workspace-bus.js";
import { createMonitorBridge } from "../dashboard/monitor-bridge.js";

// Shared spies rather than a fresh vi.fn() per call: a log nobody can read is
// the same as a log nobody writes, and the commit summary below is asserted on.
const logSpies = vi.hoisted(() => ({
  info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn(),
}));
vi.mock("../utils/logger.js", () => ({
  getLoggerSafe: () => logSpies,
  getLogger: () => logSpies,
}));

// Step 5 retarget: the executor now ALWAYS routes worker runs through the AgentRunner seam
// (selectAgentRunner → the V2 spine), and the real factory THROWS when the host orchestrator
// lacks createAgentCorePort/getAgentCoreClock. These tests exercise EXECUTOR logic (queueing,
// watchdog, terminals, budget threading) — not the engine — so we factory-mock the runner
// module with a fake AgentRunner that translates the AgentRunRequest back into the v1-era
// mock-orchestrator script surface (runBackgroundTask(prompt, options) / runWorkerTask(request)),
// preserving every existing per-test script and assertion byte-for-byte.
vi.mock("../agent-core/runner/index.js", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../agent-core/runner/index.js")>();
  type FakeHost = {
    runWorkerTask?: (req: Record<string, unknown>) => Promise<Record<string, unknown>>;
    runBackgroundTask?: (prompt: string, options: Record<string, unknown>) => Promise<string>;
  };
  const baseResult = {
    provider: "mock",
    catalogVersion: "mock:default",
    assignmentVersion: 0,
    touchedFiles: [],
    toolTrace: [],
    verificationResults: [],
    reviewFindings: [],
    artifacts: [],
  };
  return {
    ...actual,
    selectAgentRunner: (host: FakeHost) => ({
      run: async (request: AgentRunRequest, io: IOStrategy): Promise<AgentRunResult> => {
        // The v1 BackgroundTaskOptions/WorkerRunRequest option surface the mocks script against.
        const v1Options: Record<string, unknown> = {
          chatId: request.chatId,
          channelType: request.channelType,
          conversationId: request.conversationId,
          userId: request.userId,
          taskRunId: request.taskRunId,
          attachments: request.attachments,
          userContent: request.userContent,
          assignedProvider: request.assignedProvider,
          assignedModel: request.assignedModel,
          workspaceLease: request.workspaceLease,
          workspaceLeaseRetained: request.workspaceLeaseRetained,
          supervisorMode: request.supervisorMode,
          goalContext: request.goalContext,
          monitorScope: request.monitorScope,
          onUsage: request.onUsage,
          childBudget: request.childBudget,
          signal: io.externalSignal,
          onProgress: (update: unknown) => io.onEvent(update as never),
        };
        if (typeof host.runWorkerTask === "function") {
          // Worker-scripted hosts return a WorkerRunResult; lift it into an AgentRunResult
          // (finalText ↔ visibleResponse) exactly like the deleted v1 pass-through did.
          const workerResult = await host.runWorkerTask({
            ...v1Options,
            mode: request.workerMode,
            prompt: request.prompt,
          });
          return {
            ...baseResult,
            ...workerResult,
            finalText: String(workerResult.visibleResponse ?? ""),
            finalSummary: String(workerResult.finalSummary ?? workerResult.visibleResponse ?? ""),
          } as unknown as AgentRunResult;
        }
        const output = await host.runBackgroundTask!(request.prompt, v1Options);
        return {
          ...baseResult,
          status: "completed",
          finalText: output,
          finalSummary: output,
        } as unknown as AgentRunResult;
      },
    }),
  };
});

function createMockOrchestrator() {
  const evaluateSupervisorAdmission = vi.fn().mockResolvedValue({
    path: "direct_worker",
    reason: "low_complexity",
  });
  return {
    evaluateSupervisorAdmission,
    tryRouteThroughSupervisor: evaluateSupervisorAdmission,
    runBackgroundTask: vi.fn().mockResolvedValue("task done"),
    synthesizeGoalExecutionResult: vi.fn().mockResolvedValue("task done"),
  };
}

function createMockDecomposer() {
  return {
    shouldDecompose: vi.fn().mockReturnValue(false),
    decomposeProactive: vi.fn(),
  };
}

function createMockGoalStorage() {
  return {
    upsertTree: vi.fn(),
    updateNodeStatus: vi.fn(),
    updateTreeStatus: vi.fn(),
  };
}

function createMockDaemonEventBus() {
  return {
    emit: vi.fn(),
  };
}

function createMockWorkspaceBus() {
  return {
    emit: vi.fn(),
  };
}

function createMockMonitorLifecycle() {
  return {
    requestStart: vi.fn(),
    joinEpisode: vi.fn(),
    goalDecomposed: vi.fn(),
    goalRestructured: vi.fn(),
    requestEnd: vi.fn(),
    joinEpisodeEnd: vi.fn(),
  };
}

function buildTestGoalTree(): GoalTree {
  const rootId = generateGoalNodeId();
  const child1Id = generateGoalNodeId();
  const child2Id = generateGoalNodeId();
  const now = Date.now();
  const nodes = new Map<GoalNodeId, GoalNode>();
  nodes.set(rootId, {
    id: rootId, parentId: null, task: "Root task",
    dependsOn: [], depth: 0, status: "pending", createdAt: now, updatedAt: now,
  });
  nodes.set(child1Id, {
    id: child1Id, parentId: rootId, task: "Step 1",
    dependsOn: [], depth: 1, status: "pending", createdAt: now, updatedAt: now,
  });
  nodes.set(child2Id, {
    id: child2Id, parentId: rootId, task: "Step 2",
    dependsOn: [child1Id], depth: 1, status: "pending", createdAt: now, updatedAt: now,
  });
  return {
    rootId, sessionId: "test-session", taskDescription: "Root task",
    planSummary: "Test plan", nodes, createdAt: now,
  };
}

function createTestTask(goalTree?: GoalTree, overrides: Partial<Task> = {}): Task {
  return {
    id: "task_test123" as any,
    chatId: "chat1",
    channelType: "cli",
    title: "Test task",
    status: TaskStatus.pending,
    prompt: "Do something complex",
    progress: [],
    createdAt: Date.now(),
    updatedAt: Date.now(),
    goalTree,
    ...overrides,
  };
}

describe("BackgroundExecutor - Pre-decomposed Tree Path", () => {
  let mockOrch: ReturnType<typeof createMockOrchestrator>;
  let mockDecomposer: ReturnType<typeof createMockDecomposer>;
  let mockGoalStorage: ReturnType<typeof createMockGoalStorage>;
  let mockDaemonEventBus: ReturnType<typeof createMockDaemonEventBus>;
  let mockWorkspaceBus: ReturnType<typeof createMockWorkspaceBus>;

  beforeEach(() => {
    mockOrch = createMockOrchestrator();
    mockDecomposer = createMockDecomposer();
    mockGoalStorage = createMockGoalStorage();
    mockDaemonEventBus = createMockDaemonEventBus();
    mockWorkspaceBus = createMockWorkspaceBus();
  });

  it("a FULL supervisor failure replans instead of replaying the same tree (Codex 2026-09-12 R#2)", async () => {
    // Measured live 2026-09-12: successive tasks carried the identical prompt
    // and goal root for hours, because a full failure went straight to the
    // keep-alive, which replays the same tree.
    const goalTree = buildTestGoalTree();
    const failure = {
      path: "supervisor",
      reason: "eligible",
      result: {
        success: false, partial: false, output: "No node succeeded: 1 failed, 2 skipped",
        totalNodes: 3, succeeded: 0, failed: 1, skipped: 2, blocked: 0, totalCost: 0, totalDuration: 0,
        nodeResults: [{ nodeId: "n1", status: "failed", output: "REQUIRED EVIDENCE MISSING", toolResults: [], artifacts: [] }],
      },
    };
    mockOrch.evaluateSupervisorAdmission.mockImplementation(async (opts: { onGoalDecomposed?: (t: unknown) => void }) => {
      opts.onGoalDecomposed?.(goalTree); // the supervisor decomposed, then every node failed
      return failure;
    });
    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
    });
    const retried: string[] = [];
    const replanned: string[] = [];
    const mockTaskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: (id: string) => { retried.push(id); return { id: "task_next" }; },
      replanGoalRoot: (id: string) => { replanned.push(id); return { id: "task_next" }; },
    };
    executor.setTaskManager(mockTaskManager as any);
    (executor as unknown as { allProvidersCoolingDownMs: () => number }).allProvidersCoolingDownMs = () => 0;
    (executor as unknown as { completedNodeCount: () => number | undefined }).completedNodeCount = () => 0;

    executor.enqueue(createTestTask(goalTree), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(retried.length + replanned.length).toBeGreaterThan(0); }, { timeout: 5000 });
    // The first full failure is worth one retry…
    expect(retried).toHaveLength(1);

    executor.enqueue(createTestTask(goalTree), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(retried.length + replanned.length).toBeGreaterThan(1); }, { timeout: 5000 });
    // …and a second round that completed nothing changes the PLAN, not the
    // number of attempts.
    expect(replanned).toHaveLength(1);
  });

  it("routes pre-decomposed goalTree through supervisor when available", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree);
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: true,
        partial: false,
        output: "supervisor task done",
        totalNodes: 2,
        succeeded: 2,
        failed: 0,
        skipped: 0,
        totalCost: 0,
        totalDuration: 0,
        nodeResults: [],
      },
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    const onProgress = vi.fn();
    const ac = new AbortController();
    executor.enqueue(task, ac.signal, onProgress);

    // Wait for execution to complete
    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalled();
    }, { timeout: 5000 });

    expect(mockTaskManager.fail).not.toHaveBeenCalled();
    expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "supervisor task done");
    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        goalTree,
      }),
    );
    expect(mockDecomposer.decomposeProactive).not.toHaveBeenCalled();
  });

  it("integrates milestone branches only AFTER the lease has been written back", async () => {
    // Measured 2026-09-07: the merge attempt ran one second before the lease
    // commit and rewrote project files, so the commit took the agent's own
    // edits for user changes and quarantined them.
    const order: string[] = [];
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree);
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: { success: true, partial: false, output: "done", totalNodes: 1, succeeded: 1, failed: 0, skipped: 0, totalCost: 0, totalDuration: 0, nodeResults: [] },
    });
    const workspaceLease = {
      id: "lease-task",
      path: "/tmp/task-lease",
      release: vi.fn(async () => { order.push("release"); }),
      commit: vi.fn(async () => { order.push("commit"); return { written: ["Assets/Scenes/Observatory.unity"], conflicts: [], removed: [], deleted: [], failed: [], conflictsQuarantinedUnder: null, quarantined: 0 }; }),
    };
    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      workspaceLeaseManager: { acquireLease: vi.fn().mockResolvedValue(workspaceLease) } as any,
      aiProvider: undefined,
      channel: undefined,
    });
    (executor as unknown as { integrateMilestoneBranches: () => void }).integrateMilestoneBranches = () => { order.push("integrate"); };
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);
    executor.enqueue(task, new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(order).toContain("integrate"), { timeout: 5000 });
    expect(order).toEqual(["commit", "release", "integrate"]);
  });

  it("promises per-node workspaces to the supervisor only when it owns a lease manager", async () => {
    // The bridge withholds the task lease from a node on the strength of this
    // flag, so it must come from the one place that can actually mint a
    // replacement — never from the task or the caller.
    const goalTree = buildTestGoalTree();
    const admitted: Array<Record<string, unknown>> = [];
    mockOrch.evaluateSupervisorAdmission.mockImplementation(async (params: Record<string, unknown>) => {
      admitted.push(params);
      return {
        path: "supervisor",
        reason: "eligible",
        result: { success: true, partial: false, output: "done", totalNodes: 1, succeeded: 1, failed: 0, skipped: 0, totalCost: 0, totalDuration: 0, nodeResults: [] },
      };
    });
    const lease = {
      id: "lease-task",
      path: "/tmp/task-lease",
      release: vi.fn(async () => undefined),
      commit: vi.fn(async () => ({ written: [], conflicts: [], removed: [], deleted: [], failed: [], conflictsQuarantinedUnder: null, quarantined: 0 })),
    };
    const withManager = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      workspaceLeaseManager: { acquireLease: vi.fn().mockResolvedValue(lease) } as any,
      aiProvider: undefined,
      channel: undefined,
    });
    withManager.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);
    withManager.enqueue(createTestTask(goalTree), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(admitted.length).toBe(1), { timeout: 5000 });
    expect(admitted[0]!.nodeWorkspaces).toBe("per-node");
    expect(admitted[0]!.workspaceLease).toBe(lease);

    const realTree = createTestTask(goalTree, { workspacePolicy: "none" } as any);
    withManager.enqueue(realTree, new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(admitted.length).toBe(2), { timeout: 5000 });
    expect(admitted[1]!.nodeWorkspaces, "a real-tree repair must not be promised worktrees").toBeUndefined();

    const withoutManager = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });
    withoutManager.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);
    withoutManager.enqueue(createTestTask(goalTree), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(admitted.length).toBe(3), { timeout: 5000 });
    expect(admitted[2]!.nodeWorkspaces, "no lease manager: nothing could replace the withheld lease").toBeUndefined();
  });

  it("routes top-level complex tasks through supervisor even without a prebuilt goal tree", async () => {
    const task = createTestTask(undefined, {
      prompt: "Audit the architecture, split the work across providers, and reconcile the findings",
    });
    mockDecomposer.shouldDecompose.mockReturnValue(false);
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: true,
        partial: false,
        output: "supervisor handled complex task",
        totalNodes: 3,
        succeeded: 3,
        failed: 0,
        skipped: 0,
        totalCost: 0,
        totalDuration: 0,
        nodeResults: [],
      },
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "supervisor handled complex task");
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        goalTree: undefined,
        // forceEligibility removed — supervisor always applies its own complexity gate
        taskRunId: task.id,
      }),
    );
    expect(mockOrch.runBackgroundTask).not.toHaveBeenCalled();
    expect(mockDecomposer.decomposeProactive).not.toHaveBeenCalled();
  });

  it("keeps image-backed queued goal tasks on the shared supervisor path when admission succeeds", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree, {
      attachments: [{
        type: "image",
        name: "layout.png",
        mimeType: "image/png",
        data: Buffer.from("png-data"),
        size: 8,
      }],
    });
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: true,
        partial: false,
        output: "supervisor handled image-backed goal",
        totalNodes: 2,
        succeeded: 2,
        failed: 0,
        skipped: 0,
        totalCost: 0,
        totalDuration: 0,
        nodeResults: [],
      },
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "supervisor handled image-backed goal");
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        goalTree,
        attachments: task.attachments,
        // forceEligibility removed — supervisor always applies its own complexity gate
        taskRunId: task.id,
      }),
    );
    expect(mockOrch.runBackgroundTask).not.toHaveBeenCalled();
    expect(mockTaskManager.fail).not.toHaveBeenCalled();
    expect(mockTaskManager.block).not.toHaveBeenCalled();
  });

  it("falls back to a direct worker for rich-input goal trees when supervisor declines them", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree, {
      attachments: [{
        type: "image",
        name: "layout.png",
        mimeType: "image/png",
        data: Buffer.from("png-data"),
        size: 8,
      }],
    });
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "direct_worker",
      reason: "busy",
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "task done");
    }, { timeout: 5000 });

    expect(mockOrch.runBackgroundTask).toHaveBeenCalledWith(
      task.prompt,
      expect.objectContaining({
        attachments: task.attachments,
        supervisorMode: "off",
      }),
    );
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledTimes(1);
    expect(mockTaskManager.fail).not.toHaveBeenCalled();
    expect(mockTaskManager.block).not.toHaveBeenCalled();
  });

  it("blocks queued goal tasks when supervisor returns a partial result", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree);
    mockOrch.evaluateSupervisorAdmission.mockImplementation(async (params: { onGoalDecomposed?: (goalTree: GoalTree) => void }) => {
      params.onGoalDecomposed?.(goalTree);
      return {
        path: "supervisor",
        reason: "eligible",
        result: {
          success: false,
          partial: true,
          output: "Completed:\nstep 1\n\nSkipped:\n[step-2] skipped",
          totalNodes: 2,
          succeeded: 1,
          failed: 0,
          skipped: 1,
          totalCost: 0,
          totalDuration: 0,
          nodeResults: [],
        },
      };
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
      retryGoalRoot: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    // The block says the goal is being retried, and is written before the
    // retry is submitted (a task still running cannot be retried).
    await vi.waitFor(() => {
      expect(mockTaskManager.block).toHaveBeenCalledWith(
        task.id,
        "Completed:\nstep 1\n\nSkipped:\n[step-2] skipped\n\nRetrying automatically now (automatic retry 1); finished steps are kept.",
      );
    }, { timeout: 5000 });
    expect(mockTaskManager.block).toHaveBeenCalledTimes(1);
    expect(mockTaskManager.retryGoalRoot).toHaveBeenCalledWith(goalTree.rootId);
    expect(mockTaskManager.block.mock.invocationCallOrder[0]!)
      .toBeLessThan(mockTaskManager.retryGoalRoot.mock.invocationCallOrder[0]!);

    expect(mockTaskManager.complete).not.toHaveBeenCalled();
    expect(mockTaskManager.fail).not.toHaveBeenCalled();
    expect(mockDaemonEventBus.emit).toHaveBeenCalledWith(
      "goal:failed",
      expect.objectContaining({
        rootId: goalTree.rootId,
        error: "Goal execution blocked",
      }),
    );
  });

  it("keeps queued supervisor monitor lifecycle on the conversation scope", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree, {
      chatId: "chat-monitor",
      conversationId: "thread-7",
    });
    const monitorLifecycle = createMockMonitorLifecycle();
    mockOrch.evaluateSupervisorAdmission.mockImplementation(async (params: { onGoalDecomposed?: (goalTree: GoalTree) => void }) => {
      params.onGoalDecomposed?.(goalTree);
      return {
        path: "supervisor",
        reason: "eligible",
        result: {
          success: true,
          partial: false,
          output: "supervisor task done",
          totalNodes: 2,
          succeeded: 2,
          failed: 0,
          skipped: 0,
          totalCost: 0,
          totalDuration: 0,
          nodeResults: [],
        },
      };
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });
    executor.setMonitorLifecycle(monitorLifecycle as any);

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "supervisor task done");
    }, { timeout: 5000 });

    // A top-level task (no monitorScope) is its own whole-goal root: it owns
    // requestStart/requestEnd and never joins. goalDecomposed now carries the
    // (undefined) monitorScope override as its 3rd arg.
    expect(monitorLifecycle.requestStart).toHaveBeenCalledWith("thread-7", task.prompt);
    expect(monitorLifecycle.joinEpisode).not.toHaveBeenCalled();
    expect(monitorLifecycle.goalDecomposed).toHaveBeenCalledWith("thread-7", goalTree, undefined);
    expect(monitorLifecycle.requestEnd).toHaveBeenCalledWith("thread-7", false);
    expect(monitorLifecycle.joinEpisodeEnd).not.toHaveBeenCalled();
  });

  it("a sub-goal task with a parent monitorScope JOINs the parent episode (no new conversation)", async () => {
    const goalTree = buildTestGoalTree();
    // The sub-goal task runs under its OWN conversation scope but stamps the parent
    // goal's monitorScope so its monitor events roll up to the parent episode.
    const task = createTestTask(goalTree, {
      chatId: "worker-chat",
      conversationId: "worker-thread",
      monitorScope: "parent-goal-scope",
    });
    const monitorLifecycle = createMockMonitorLifecycle();
    mockOrch.evaluateSupervisorAdmission.mockImplementation(async (params: { onGoalDecomposed?: (goalTree: GoalTree) => void }) => {
      params.onGoalDecomposed?.(goalTree);
      return {
        path: "supervisor",
        reason: "eligible",
        result: {
          success: true,
          partial: false,
          output: "sub-goal done",
          totalNodes: 2,
          succeeded: 2,
          failed: 0,
          skipped: 0,
          totalCost: 0,
          totalDuration: 0,
          nodeResults: [],
        },
      };
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });
    executor.setMonitorLifecycle(monitorLifecycle as any);

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "sub-goal done");
    }, { timeout: 5000 });

    // The sub-goal run JOINs the parent episode and settles via joinEpisodeEnd —
    // it NEVER calls requestStart/requestEnd (which would mint/close a sibling
    // episode = a new conversation in the dropdown). The conversation scope passed
    // is the task's own ("worker-thread"); the parent monitorScope rolls it up.
    expect(monitorLifecycle.joinEpisode).toHaveBeenCalledWith("worker-thread", task.prompt, "parent-goal-scope");
    expect(monitorLifecycle.requestStart).not.toHaveBeenCalled();
    expect(monitorLifecycle.goalDecomposed).toHaveBeenCalledWith("worker-thread", goalTree, "parent-goal-scope");
    expect(monitorLifecycle.joinEpisodeEnd).toHaveBeenCalledWith("worker-thread", false, "parent-goal-scope");
    expect(monitorLifecycle.requestEnd).not.toHaveBeenCalled();
  });

  it("emits goal lifecycle events for queued supervisor executions", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree);
    mockOrch.evaluateSupervisorAdmission.mockImplementation(async (params: { onGoalDecomposed?: (goalTree: GoalTree) => void }) => {
      params.onGoalDecomposed?.(goalTree);
      return {
        path: "supervisor",
        reason: "eligible",
        result: {
          success: true,
          partial: false,
          output: "supervisor task done",
          totalNodes: 2,
          succeeded: 2,
          failed: 0,
          skipped: 0,
          totalCost: 0,
          totalDuration: 0,
          nodeResults: [],
        },
      };
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "supervisor task done");
    }, { timeout: 5000 });

    expect(mockDaemonEventBus.emit).toHaveBeenCalledWith(
      "goal:started",
      expect.objectContaining({
        rootId: goalTree.rootId,
        taskDescription: goalTree.taskDescription,
        // dashboard#3: whose goal it is travels with the description, so the
        // portal's "Goal started: …" suggestion reaches only that scope.
        conversationId: "chat1",
      }),
    );
    expect(mockDaemonEventBus.emit).toHaveBeenCalledWith(
      "goal:complete",
      expect.objectContaining({
        rootId: goalTree.rootId,
        taskDescription: goalTree.taskDescription,
        successCount: 2,
      }),
    );
  });

  it("supervisorMode \"off\" runs as one agent: no admission call, no task lease, even for a long prompt (2026-09-09)", async () => {
    const task = createTestTask(undefined, { supervisorMode: "off" } as never);
    mockDecomposer.shouldDecompose.mockReturnValue(true);
    mockOrch.evaluateSupervisorAdmission.mockClear();
    const acquireLease = vi.fn().mockResolvedValue({
      path: "/tmp/lease",
      release: vi.fn().mockResolvedValue(undefined),
      commit: vi.fn().mockResolvedValue({ written: [], conflicts: [] }),
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      workspaceLeaseManager: { acquireLease } as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());
    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalled();
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).not.toHaveBeenCalled();
    // No task-level (shared-planning) lease; the worker envelope's own lease is
    // still fine — it is what keeps a single agent's edits off the real tree.
    expect(acquireLease).not.toHaveBeenCalledWith(expect.objectContaining({ label: `task-${task.id}` }));
    expect(acquireLease.mock.calls.every((c) => String((c[0] as { label: string }).label).endsWith(`-worker-${task.id}`))).toBe(true);
  });

  it("routes to direct_worker when task has no goalTree even if shouldDecompose returns true", async () => {
    // Without a pre-built goalTree, tasks should go through the direct worker path
    // (PAOR loop) instead of being decomposed into goal nodes — this prevents
    // simple messages from being split into dozens of sub-tasks.
    const task = createTestTask(); // no goalTree

    mockDecomposer.shouldDecompose.mockReturnValue(true);

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    const onProgress = vi.fn();
    const ac = new AbortController();
    executor.enqueue(task, ac.signal, onProgress);

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalled();
    }, { timeout: 5000 });

    expect(mockTaskManager.fail).not.toHaveBeenCalled();
    // Supervisor admission is still evaluated
    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalled();
    // But decomposer.decomposeProactive should NOT have been called —
    // only pre-built goalTree triggers inline goal execution
    expect(mockDecomposer.decomposeProactive).not.toHaveBeenCalled();
    // Instead, the direct worker path (runBackgroundTask) should run
    expect(mockOrch.runBackgroundTask).toHaveBeenCalled();
  });

  it("defers runnable daemon queue entries while foreground work is active", () => {
    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = {
      hasActiveForegroundTasks: vi.fn().mockReturnValue(true),
    };
    executor.setTaskManager(taskManager as any);

    (executor as any).queue.push(
      {
        task: createTestTask(undefined, { id: "task_daemon" as Task["id"], origin: "daemon", chatId: "daemon", channelType: "daemon" }),
        signal: new AbortController().signal,
        onProgress: vi.fn(),
      },
      {
        task: createTestTask(undefined, { id: "task_user" as Task["id"], origin: "user", chatId: "chat-user", channelType: "cli" }),
        signal: new AbortController().signal,
        onProgress: vi.fn(),
      },
    );

    expect((executor as any).findNextRunnableIndex()).toBe(1);

    (executor as any).queue.splice(1, 1);
    expect((executor as any).findNextRunnableIndex()).toBe(-1);
  });

  it("re-enters shared planning for rich-input tasks that were goal-planned without a persisted tree", async () => {
    const task = createTestTask(undefined, {
      prompt: "Inspect this screenshot and explain the layout bug",
      forceSharedPlanning: true,
      attachments: [{
        type: "image",
        name: "layout.png",
        mimeType: "image/png",
        data: Buffer.from("png-data"),
        size: 8,
      }],
    });

    mockDecomposer.shouldDecompose.mockReturnValue(false);
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: true,
        partial: false,
        output: "supervisor handled grounded rich task",
        totalNodes: 1,
        succeeded: 1,
        failed: 0,
        skipped: 0,
        totalCost: 0,
        totalDuration: 0,
        nodeResults: [],
      },
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "supervisor handled grounded rich task");
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        goalTree: undefined,
        // forceEligibility removed — supervisor always applies its own complexity gate
        attachments: task.attachments,
        taskRunId: task.id,
      }),
    );
    expect(mockOrch.runBackgroundTask).not.toHaveBeenCalled();
    expect(mockDecomposer.decomposeProactive).not.toHaveBeenCalled();
  });

  it("preserves queued multimodal userContent when rich input has no attachment mirror", async () => {
    const task = createTestTask(undefined, {
      prompt: "Inspect this screenshot and explain the layout bug",
      forceSharedPlanning: true,
      userContent: [
        { type: "text", text: "Inspect this screenshot and explain the layout bug" },
        {
          type: "image",
          source: {
            type: "base64",
            media_type: "image/png",
            data: Buffer.from("png-data").toString("base64"),
          },
        },
      ],
    });

    mockDecomposer.shouldDecompose.mockReturnValue(false);
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "direct_worker",
      reason: "multimodal_passthrough",
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "task done");
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        userContent: task.userContent,
        attachments: undefined,
        // forceEligibility removed — supervisor always applies its own complexity gate
      }),
    );
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledWith(
      task.prompt,
      expect.objectContaining({
        userContent: task.userContent,
        supervisorMode: "off",
      }),
    );
    expect(mockDecomposer.decomposeProactive).not.toHaveBeenCalled();
  });

  it("falls back to direct worker when supervisor declines a pre-decomposed goalTree", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree);

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "task done");
    }, { timeout: 5000 });

    expect(mockTaskManager.fail).not.toHaveBeenCalled();
    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        goalTree,
      }),
    );
    expect(mockDecomposer.decomposeProactive).not.toHaveBeenCalled();
    // With direct_goal_execution removed, the task goes through direct_worker
    expect(mockOrch.runBackgroundTask).toHaveBeenCalled();
  });

  it("keeps image-backed goal tasks on the direct worker path when supervisor declines them", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree, {
      attachments: [{
        type: "image",
        name: "layout.png",
        mimeType: "image/png",
        data: Buffer.from("png"),
        size: 3,
      }],
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "task done");
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        goalTree,
        attachments: task.attachments,
        // forceEligibility removed — supervisor always applies its own complexity gate
        taskRunId: task.id,
      }),
    );
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledWith(
      task.prompt,
      expect.objectContaining({
        attachments: task.attachments,
        supervisorMode: "off",
      }),
    );
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledTimes(1);
  });

  it("routes queued pre-decomposed tasks through supervisor before inline goal execution", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree);
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: true,
        partial: false,
        output: "supervisor handled queued task",
        totalNodes: 2,
        succeeded: 2,
        failed: 0,
        skipped: 0,
        totalCost: 0,
        totalDuration: 0,
        nodeResults: [],
      },
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "supervisor handled queued task");
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        goalTree,
        // forceEligibility removed — supervisor always applies its own complexity gate
      }),
    );
    expect(mockOrch.runBackgroundTask).not.toHaveBeenCalled();
    expect(mockTaskManager.fail).not.toHaveBeenCalled();
    expect(mockTaskManager.block).not.toHaveBeenCalled();
  });

  it("acquires a task-scoped workspace before queued supervisor routing and releases it after completion", async () => {
    const goalTree = buildTestGoalTree();
    const release = vi.fn().mockResolvedValue(undefined);
    const workspaceLease = {
      id: "lease-task",
      path: "/tmp/task-lease",
      release,
      // The lease contract now includes commit(); a stub without it would
      // crash the executor's finally block instead of exercising the path.
      commit: vi.fn().mockResolvedValue({ written: [], conflicts: [] }),
    };
    const acquireLease = vi.fn().mockResolvedValue(workspaceLease);
    const task = createTestTask(goalTree, {
      attachments: [{
        type: "image",
        name: "layout.png",
        mimeType: "image/png",
        data: Buffer.from("png"),
        size: 3,
      }],
    });
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "direct_worker",
      reason: "fallback",
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      workspaceLeaseManager: {
        acquireLease,
      } as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "task done");
    }, { timeout: 5000 });

    expect(acquireLease).toHaveBeenCalledWith({
      label: `task-${task.id}`,
      workerId: String(task.id),
    });
    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        workspaceLease,
      }),
    );
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledWith(
      task.prompt,
      expect.objectContaining({
        workspaceLease,
      }),
    );
    expect(release).toHaveBeenCalledTimes(1);
  });

  it("routes queued decomposable tasks through supervisor before calling the decomposer", async () => {
    const task = createTestTask();
    mockDecomposer.shouldDecompose.mockReturnValue(true);
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: true,
        partial: false,
        output: "supervisor handled decomposable task",
        totalNodes: 2,
        succeeded: 2,
        failed: 0,
        skipped: 0,
        totalCost: 0,
        totalDuration: 0,
        nodeResults: [],
      },
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "supervisor handled decomposable task");
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        // forceEligibility removed — supervisor always applies its own complexity gate
      }),
    );
    expect(mockDecomposer.decomposeProactive).not.toHaveBeenCalled();
    expect(mockOrch.runBackgroundTask).not.toHaveBeenCalled();
  });

  it("keeps vision-backed queued tasks on the direct worker path instead of executing the prebuilt tree", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree, {
      attachments: [{
        type: "image",
        name: "design.png",
        mimeType: "image/png",
        data: Buffer.from("png-data"),
        size: 8,
      }],
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "task done");
    }, { timeout: 5000 });

    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: task.prompt,
        goalTree,
        attachments: task.attachments,
        // forceEligibility removed — supervisor always applies its own complexity gate
        taskRunId: task.id,
      }),
    );
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledWith(
      task.prompt,
      expect.objectContaining({
        attachments: task.attachments,
        supervisorMode: "off",
      }),
    );
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledTimes(1);
  });

  it("does not overwrite cancelled tasks back to executing when already aborted", async () => {
    const task = createTestTask();
    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    const onProgress = vi.fn();
    const ac = new AbortController();
    ac.abort();
    executor.enqueue(task, ac.signal, onProgress);

    await new Promise((resolve) => setTimeout(resolve, 50));

    expect(mockTaskManager.updateStatus).not.toHaveBeenCalled();
    expect(mockTaskManager.complete).not.toHaveBeenCalled();
    expect(mockTaskManager.fail).not.toHaveBeenCalled();
    expect(onProgress).not.toHaveBeenCalled();
  });

  it("never runs two tasks from the same conversation in parallel", async () => {
    let releaseFirstTask: (() => void) | undefined;
    const runBackgroundTask = vi.fn()
      .mockImplementationOnce(async () => {
        await new Promise<void>((resolve) => {
          releaseFirstTask = resolve;
        });
        return "first done";
      })
      .mockResolvedValueOnce("second done")
      .mockResolvedValueOnce("third done");

    const executor = new BackgroundExecutor({
      orchestrator: { runBackgroundTask } as any,
      concurrencyLimit: 2,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(
      createTestTask(undefined, { id: "task_same_1" as any, chatId: "shared", channelType: "web" }),
      new AbortController().signal,
      vi.fn(),
    );
    executor.enqueue(
      createTestTask(undefined, { id: "task_same_2" as any, chatId: "shared", channelType: "web" }),
      new AbortController().signal,
      vi.fn(),
    );
    executor.enqueue(
      createTestTask(undefined, { id: "task_other" as any, chatId: "other", channelType: "web" }),
      new AbortController().signal,
      vi.fn(),
    );

    await vi.waitFor(() => {
      expect(runBackgroundTask).toHaveBeenCalledTimes(2);
    }, { timeout: 5000 });

    expect(runBackgroundTask.mock.calls[0]?.[1]?.chatId).toBe("shared");
    expect(runBackgroundTask.mock.calls[0]?.[1]?.taskRunId).toBe("task_same_1");
    expect(runBackgroundTask.mock.calls[1]?.[1]?.chatId).toBe("other");
    expect(runBackgroundTask.mock.calls[1]?.[1]?.taskRunId).toBe("task_other");

    releaseFirstTask?.();

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledTimes(3);
    }, { timeout: 5000 });

    expect(runBackgroundTask.mock.calls[2]?.[1]?.chatId).toBe("shared");
    expect(runBackgroundTask.mock.calls[2]?.[1]?.taskRunId).toBe("task_same_2");
    expect(mockTaskManager.fail).not.toHaveBeenCalled();
  });

  it("treats matching chat IDs from different channels as separate conversations", async () => {
    const runBackgroundTask = vi.fn().mockResolvedValue("done");
    const executor = new BackgroundExecutor({
      orchestrator: { runBackgroundTask } as any,
      concurrencyLimit: 2,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(
      createTestTask(undefined, { id: "task_cli" as any, chatId: "shared", channelType: "cli" }),
      new AbortController().signal,
      vi.fn(),
    );
    executor.enqueue(
      createTestTask(undefined, { id: "task_web" as any, chatId: "shared", channelType: "web" }),
      new AbortController().signal,
      vi.fn(),
    );

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledTimes(2);
    }, { timeout: 5000 });

    expect(runBackgroundTask.mock.calls).toHaveLength(2);
    expect(runBackgroundTask.mock.calls[0]?.[1]?.channelType).not.toBe(runBackgroundTask.mock.calls[1]?.[1]?.channelType);
  });

  it("reuses the shared worker envelope for delegated runs and releases acquired leases", async () => {
    const release = vi.fn().mockResolvedValue(undefined);
    const workspaceLease = {
      id: "lease-1",
      workspaceId: "ws-1",
      release,
      // The lease contract now includes commit(); a stub without it would
      // crash the executor's finally block instead of exercising the path.
      commit: vi.fn().mockResolvedValue({ written: [], conflicts: [] }),
    };
    const acquireLease = vi.fn().mockResolvedValue(workspaceLease);
    const usageRecorder = vi.fn();
    const attachments = [{
      type: "image",
      name: "layout.png",
      mimeType: "image/png",
      data: Buffer.from("png"),
      size: 3,
    }];
    const runWorkerTask = vi.fn().mockResolvedValue({
      status: "completed",
      finalSummary: "delegated ok",
      visibleResponse: "delegated ok",
      provider: "mock",
      catalogVersion: "mock:default",
      assignmentVersion: 0,
      touchedFiles: [],
      toolTrace: [],
      verificationResults: [],
      reviewFindings: [],
      artifacts: [],
    });
    const workerOrchestrator = { runWorkerTask } as any;
    const executor = new BackgroundExecutor({
      orchestrator: workerOrchestrator,
      workspaceLeaseManager: {
        acquireLease,
      } as any,
    });

    const result = await executor.runWorkerEnvelope(workerOrchestrator, {
      mode: "delegated",
      prompt: "Inspect delegated node",
      signal: new AbortController().signal,
      onProgress: vi.fn(),
      chatId: "chat1",
      taskRunId: "task_test123:node1",
      channelType: "web",
      conversationId: "thread-1",
      userId: "user-1",
      attachments,
      onUsage: usageRecorder,
      workspaceSourceRoot: "/tmp/parent-workspace",
      supervisorMode: "off",
    });

    expect(acquireLease).toHaveBeenCalledWith({
      label: "delegated-worker-task_test123:node1",
      workerId: "task_test123:node1",
      sourceRoot: "/tmp/parent-workspace",
      forceTempCopy: true,
    });
    expect(runWorkerTask).toHaveBeenCalledWith(
      expect.objectContaining({
        mode: "delegated",
        prompt: "Inspect delegated node",
        chatId: "chat1",
        taskRunId: "task_test123:node1",
        channelType: "web",
        conversationId: "thread-1",
        userId: "user-1",
        attachments,
        onUsage: usageRecorder,
        workspaceLease,
        supervisorMode: "off",
      }),
    );
    expect(result.output).toBe("delegated ok");
    expect(result.workerResult?.visibleResponse).toBe("delegated ok");
    expect(release).toHaveBeenCalledTimes(1);
  });

  it("says how many deletions a commit declined to apply", async () => {
    logSpies.info.mockClear();
    logSpies.warn.mockClear();
    const workspaceLease = {
      id: "lease-2",
      workspaceId: "ws-2",
      release: vi.fn().mockResolvedValue(undefined),
      // The measured shape: files added, nothing conflicting, and deletions the
      // commit declined. "files: 1, conflicts: 0" alone reads as a clean success.
      commit: vi.fn().mockResolvedValue({
        written: ["Assets/Modules/Greenhouse/Scripts/Watering/ISprinklerClock.cs"],
        conflicts: [],
        removed: ["Assets/Modules/Greenhouse/Scripts/Legacy/ISprinklerClock.cs"],
      }),
    };
    const runWorkerTask = vi.fn().mockResolvedValue({
      status: "completed",
      finalSummary: "ok",
      visibleResponse: "ok",
      provider: "mock",
      catalogVersion: "mock:default",
      assignmentVersion: 0,
      touchedFiles: [],
      toolTrace: [],
      verificationResults: [],
      reviewFindings: [],
      artifacts: [],
    });
    const workerOrchestrator = { runWorkerTask } as any;
    const executor = new BackgroundExecutor({
      orchestrator: workerOrchestrator,
      workspaceLeaseManager: { acquireLease: vi.fn().mockResolvedValue(workspaceLease) } as any,
    });

    await executor.runWorkerEnvelope(workerOrchestrator, {
      mode: "delegated",
      prompt: "Do the thing",
      signal: new AbortController().signal,
      onProgress: vi.fn(),
      chatId: "chat1",
      taskRunId: "task_del:node1",
      channelType: "web",
      conversationId: "thread-1",
      userId: "user-1",
      workspaceSourceRoot: "/tmp/parent-workspace",
      supervisorMode: "off",
    });

    expect(logSpies.info).toHaveBeenCalledWith(
      "Workspace lease committed",
      expect.objectContaining({ files: 1, conflicts: 0, deletionsDeclined: 1 }),
    );
    expect(logSpies.warn).toHaveBeenCalledWith(
      expect.stringContaining("deletions were not applied"),
      expect.objectContaining({
        count: 1,
        removed: ["Assets/Modules/Greenhouse/Scripts/Legacy/ISprinklerClock.cs"],
      }),
    );
  });

  it("a run whose files never reached the project is NOT a success, and its lease is kept (Codex 2026-09-11 N#1)", async () => {
    const release = vi.fn().mockResolvedValue(undefined);
    const worker = {
      status: "completed", finalSummary: "Done", visibleResponse: "Done", provider: "mock",
      catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
      verificationResults: [], reviewFindings: [], artifacts: [],
    };
    const runWorkerTask = vi.fn().mockResolvedValue(worker);
    const workerOrchestrator = { runWorkerTask } as any;
    const envelope = async (commit: unknown) => {
      const executor = new BackgroundExecutor({
        orchestrator: workerOrchestrator,
        workspaceLeaseManager: {
          acquireLease: vi.fn().mockResolvedValue({
            path: "/tmp/strada-workspaces/task-x", id: "lease-x", workspaceId: "ws-x", release, commit,
          }),
        } as any,
      });
      return executor.runWorkerEnvelope(workerOrchestrator, {
        mode: "delegated", prompt: "Do the thing", signal: new AbortController().signal,
        onProgress: vi.fn(), chatId: "chat1", taskRunId: `task_pub:${Math.random()}`, channelType: "web",
        workspaceSourceRoot: "/tmp/parent-workspace", supervisorMode: "off",
      });
    };

    // The commit THREW: the bytes exist only in the lease, and releasing it
    // deleted them while the task still reported completed.
    const threw = await envelope(vi.fn().mockRejectedValue(new Error("EIO")));
    expect(threw.workerResult?.status).toBe("failed");
    expect(threw.output).toContain("PUBLICATION FAILED");
    expect(release).not.toHaveBeenCalled();

    // Files the commit could not write are the same loss, reported cleanly.
    const partial = await envelope(vi.fn().mockResolvedValue({
      written: ["Assets/A.cs"], conflicts: [], removed: [], failed: ["Assets/B.cs"],
    }));
    expect(partial.workerResult?.status).toBe("failed");
    expect(partial.output).toContain("Assets/B.cs");
    expect(release).not.toHaveBeenCalled();

    // A PARTIAL publication is the same loss: the file the task was about
    // conflicted and was kept aside while an incidental one published, and
    // the task settled completed (Codex 2026-09-12 AE#4).
    const conflicted = await envelope(vi.fn().mockResolvedValue({
      written: ["Assets/Other.cs"], conflicts: ["Assets/Rules.cs"], removed: [], failed: [], quarantined: 1,
    }));
    expect(conflicted.workerResult?.status).toBe("failed");
    expect(conflicted.output).toContain("Assets/Rules.cs");
    expect(release).not.toHaveBeenCalled();

    // A clean publication still succeeds and still releases.
    const clean = await envelope(vi.fn().mockResolvedValue({
      written: ["Assets/A.cs"], conflicts: [], removed: [], failed: [],
    }));
    expect(clean.workerResult?.status).toBe("completed");
    expect(clean.output).not.toContain("PUBLICATION FAILED");
    expect(release).toHaveBeenCalledTimes(1);

    // …and a declined DELETION is disclosed without failing the run.
    const declined = await envelope(vi.fn().mockResolvedValue({
      written: ["Assets/A.cs"], conflicts: [], removed: ["Assets/Old.cs"], failed: [],
    }));
    expect(declined.workerResult?.status).toBe("completed");
    expect(declined.output).toContain("PUBLICATION NOTE");
    expect(declined.output).toContain("Assets/Old.cs");
  });

});

describe("BackgroundExecutor - Blocked worker results", () => {
  it("a transient block is CONTINUED, not parked for ever (Codex 2026-09-11 M#1)", async () => {
    // "blocked:provider_unavailable" is a real runner outcome and not a
    // question for anyone. This branch persisted `blocked` and scheduled no
    // continuation at all: no watchdog and no reaper looks at a blocked row,
    // so only a restart or a person could move it.
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked", reason: "blocked:provider_unavailable",
          finalSummary: "", visibleResponse: "", provider: "mock", catalogVersion: "mock:default",
          assignmentVersion: 0, touchedFiles: [], toolTrace: [], verificationResults: [],
          reviewFindings: [], artifacts: [],
        }),
      } as any,
    });
    const kept: string[] = [];
    (executor as unknown as { scheduleMissionKeepAlive: (t: unknown, r: string) => boolean })
      .scheduleMissionKeepAlive = (_t, r) => { kept.push(r); return true; };
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(kept).toEqual(["blocked:provider_unavailable"]); });

    expect(mockTaskManager.block).not.toHaveBeenCalled();
    expect(mockTaskManager.fail).not.toHaveBeenCalled();
  });

  it("a worker learns its deletions were DECLINED, so it stops repeating them (measured live 2026-09-12)", async () => {
    // The same .meta deletions were declined sprint after sprint: the
    // commit logged it and the worker was never told.
    const worker = {
      status: "completed", finalSummary: "Done", visibleResponse: "Done", provider: "mock",
      catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
      verificationResults: [], reviewFindings: [], artifacts: [],
    };
    const workerOrchestrator = { runWorkerTask: vi.fn().mockResolvedValue(worker) } as any;
    const executor = new BackgroundExecutor({
      orchestrator: workerOrchestrator,
      workspaceLeaseManager: {
        acquireLease: vi.fn().mockResolvedValue({
          path: "/tmp/strada-workspaces/task-d", id: "lease-d", workspaceId: "ws-d",
          release: vi.fn().mockResolvedValue(undefined),
          commit: vi.fn().mockResolvedValue({
            written: ["Assets/A.cs"],
            conflicts: [],
            failed: [],
            removed: ["Assets/Art/Generated/lantern_frame.png.meta", "Assets/Scenes/Greenhouse.unity"],
          }),
        }),
      } as any,
    });

    const result = await executor.runWorkerEnvelope(workerOrchestrator, {
      mode: "delegated", prompt: "Do the thing", signal: new AbortController().signal,
      onProgress: vi.fn(), chatId: "chat1", taskRunId: "task_decl", channelType: "web",
      workspaceSourceRoot: "/tmp/parent-workspace", supervisorMode: "off",
    });

    expect(result.output).toContain("PUBLICATION NOTE");
    expect(result.output).toContain("lantern_frame.png.meta");
    expect(result.output).toContain("instead of deleting them again");
    // A declined deletion is by design — the run still succeeded.
    expect(result.workerResult?.status).toBe("completed");
  });

  it("a TASK whose workspace did not publish is failed, and its lease kept (Codex 2026-09-11 O#1, O#2)", async () => {
    const release = vi.fn().mockResolvedValue(undefined);
    const run = async (commit: unknown): Promise<{ complete: ReturnType<typeof vi.fn>; fail: ReturnType<typeof vi.fn> }> => {
      const mockOrch = {
        runBackgroundTask: vi.fn().mockResolvedValue({ output: "task done" }),
        evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ mode: "direct_worker", reason: "simple" }),
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "completed", finalSummary: "task done", visibleResponse: "task done", provider: "mock",
          catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
          verificationResults: [], reviewFindings: [], artifacts: [],
        }),
      };
      const executor = new BackgroundExecutor({
        orchestrator: mockOrch as any,
        workspaceLeaseManager: {
          acquireLease: vi.fn().mockResolvedValue({
            path: "/tmp/strada-workspaces/task-y", id: "lease-y", workspaceId: "ws-y", release, commit,
          }),
        } as any,
      });
      const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
      executor.setTaskManager(mockTaskManager as any);
      // forceSharedPlanning makes the TASK own the lease (the envelope then
      // leaves the commit to the outer path), which is the case O#1 is about.
      executor.enqueue(
        createTestTask(undefined, { forceSharedPlanning: true } as never),
        new AbortController().signal,
        vi.fn(),
      );
      await vi.waitFor(() => {
        expect(mockTaskManager.complete.mock.calls.length + mockTaskManager.fail.mock.calls.length).toBeGreaterThan(0);
      }, { timeout: 5000 });
      return mockTaskManager;
    };

    // The commit threw: the work exists only in the lease.
    const threw = await run(vi.fn().mockRejectedValue(new Error("EIO")));
    expect(threw.fail).toHaveBeenCalled();
    expect(String(threw.fail.mock.calls[0]?.[1]).toLowerCase()).toContain("publication failed");
    expect(release).not.toHaveBeenCalled();

    // Everything conflicted and nothing was written: the project has none of it.
    const conflicted = await run(vi.fn().mockResolvedValue({
      written: [], conflicts: ["Assets/Player.cs"], removed: [], failed: [],
    }));
    expect(conflicted.fail).toHaveBeenCalled();
    expect(release).not.toHaveBeenCalled();

    // A clean publication completes and releases.
    const clean = await run(vi.fn().mockResolvedValue({
      written: ["Assets/Player.cs"], conflicts: [], removed: [], failed: [],
    }));
    expect(clean.complete).toHaveBeenCalled();
    expect(release).toHaveBeenCalledTimes(1);

    // …and a DECLINED DELETION reaches the person here too: the worker
    // envelope appended the note and this path dropped it, so a task whose
    // deletion never landed completed with nothing said (Codex 2026-09-13
    // AF#14).
    const declined = await run(vi.fn().mockResolvedValue({
      written: ["Assets/Player.cs"], conflicts: [], removed: ["Assets/Old.cs"], failed: [],
    }));
    expect(declined.complete).toHaveBeenCalled();
    expect(String(declined.complete.mock.calls[0]?.[1])).toContain("PUBLICATION NOTE");
    expect(String(declined.complete.mock.calls[0]?.[1])).toContain("Assets/Old.cs");
  });

  it("a TASK is announced completed only AFTER its work is published (Codex 2026-09-12 P#6)", async () => {
    // complete() fired inside the run while publication happened in the
    // finally: a consumer acting on task:completed saw a green task whose
    // bytes had not landed, and a publication failure arrived as a SECOND
    // terminal afterwards.
    const order: string[] = [];
    const run = async (commit: () => Promise<unknown>): Promise<{ complete: ReturnType<typeof vi.fn>; fail: ReturnType<typeof vi.fn> }> => {
      const mockOrch = {
        runBackgroundTask: vi.fn().mockResolvedValue({ output: "task done" }),
        evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ mode: "direct_worker", reason: "simple" }),
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "completed", finalSummary: "task done", visibleResponse: "task done", provider: "mock",
          catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
          verificationResults: [], reviewFindings: [], artifacts: [],
        }),
      };
      const executor = new BackgroundExecutor({
        orchestrator: mockOrch as any,
        workspaceLeaseManager: {
          acquireLease: vi.fn().mockResolvedValue({
            path: "/tmp/strada-workspaces/task-p6", id: "lease-p6", workspaceId: "ws-p6",
            release: vi.fn().mockResolvedValue(undefined), commit,
          }),
        } as any,
      });
      const mockTaskManager = {
        updateStatus: vi.fn(),
        complete: vi.fn(() => { order.push("complete"); }),
        fail: vi.fn(() => { order.push("fail"); }),
        block: vi.fn(),
      };
      executor.setTaskManager(mockTaskManager as any);
      executor.enqueue(
        createTestTask(undefined, { forceSharedPlanning: true } as never),
        new AbortController().signal,
        vi.fn(),
      );
      await vi.waitFor(() => {
        expect(mockTaskManager.complete.mock.calls.length + mockTaskManager.fail.mock.calls.length).toBeGreaterThan(0);
      }, { timeout: 5000 });
      return mockTaskManager;
    };

    const published = await run(async () => {
      await new Promise((r) => setTimeout(r, 20)); // publication takes time
      order.push("commit");
      return { written: ["Assets/Player.cs"], conflicts: [], removed: [], failed: [] };
    });
    expect(published.complete).toHaveBeenCalled();
    expect(order).toEqual(["commit", "complete"]);

    // …and a publication that failed leaves exactly ONE terminal: the failure.
    order.length = 0;
    const lost = await run(async () => { order.push("commit"); throw new Error("EIO"); });
    expect(lost.complete).not.toHaveBeenCalled();
    expect(order).toEqual(["commit", "fail"]);
  });

  it("a conflict that could not be preserved is a publication loss, not a success (Codex 2026-09-12 Q#8)", async () => {
    // written:[A] conflicts:[B] completed and RELEASED the lease — and B's
    // only copy was inside it, because the quarantine copy had failed.
    const release = vi.fn().mockResolvedValue(undefined);
    const executor = new BackgroundExecutor({
      orchestrator: {
        runBackgroundTask: vi.fn().mockResolvedValue({ output: "task done" }),
        evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ mode: "direct_worker", reason: "simple" }),
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "completed", finalSummary: "task done", visibleResponse: "task done", provider: "mock",
          catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
          verificationResults: [], reviewFindings: [], artifacts: [],
        }),
      } as any,
      workspaceLeaseManager: {
        acquireLease: vi.fn().mockResolvedValue({
          path: "/tmp/strada-workspaces/task-q8", id: "lease-q8", workspaceId: "ws-q8", release,
          commit: vi.fn().mockResolvedValue({
            written: ["Assets/A.cs"], conflicts: ["Assets/B.cs"], removed: [], failed: [], quarantined: 0,
          }),
        }),
      } as any,
    });
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);
    executor.enqueue(createTestTask(undefined, { forceSharedPlanning: true } as never), new AbortController().signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.complete.mock.calls.length + mockTaskManager.fail.mock.calls.length).toBeGreaterThan(0);
    }, { timeout: 5000 });

    expect(mockTaskManager.complete).not.toHaveBeenCalled();
    expect(String(mockTaskManager.fail.mock.calls[0]?.[1])).toContain("ONLY in the workspace");
    expect(release).not.toHaveBeenCalled(); // the lease is kept for salvage
  });

  it("a lease kept for salvage drops its engine cache and keeps its work (2026-11-18)", async () => {
    // Kept leases each held a full Unity Library/ that nothing reads.
    const leaseRoot = mkdtempSync(join(os.tmpdir(), "kept-lease-exec-"));
    const leasePath = join(leaseRoot, "task-kept");
    mkdirSync(join(leasePath, "Library"), { recursive: true });
    writeFileSync(join(leasePath, "Library", "cache.bin"), "cache");
    mkdirSync(join(leasePath, "Assets"), { recursive: true });
    writeFileSync(join(leasePath, "Assets", "B.cs"), "class B {}");
    try {
      const release = vi.fn().mockResolvedValue(undefined);
      const executor = new BackgroundExecutor({
        orchestrator: {
          runBackgroundTask: vi.fn().mockResolvedValue({ output: "task done" }),
          evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ mode: "direct_worker", reason: "simple" }),
          runWorkerTask: vi.fn().mockResolvedValue({
            status: "completed", finalSummary: "task done", visibleResponse: "task done", provider: "mock",
            catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
            verificationResults: [], reviewFindings: [], artifacts: [],
          }),
        } as any,
        workspaceLeaseManager: {
          acquireLease: vi.fn().mockResolvedValue({
            path: leasePath, leaseRoot, id: "lease-kept", workspaceId: "ws-kept", release,
            commit: vi.fn().mockResolvedValue({
              written: ["Assets/A.cs"], conflicts: ["Assets/B.cs"], removed: [], failed: [], quarantined: 0,
            }),
          }),
        } as any,
      });
      const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
      executor.setTaskManager(mockTaskManager as any);
      executor.enqueue(createTestTask(undefined, { forceSharedPlanning: true } as never), new AbortController().signal, vi.fn());

      await vi.waitFor(() => {
        expect(mockTaskManager.complete.mock.calls.length + mockTaskManager.fail.mock.calls.length).toBeGreaterThan(0);
      }, { timeout: 5000 });

      expect(release).not.toHaveBeenCalled();
      expect(existsSync(join(leasePath, "Library"))).toBe(false);
      expect(readFileSync(join(leasePath, "Assets", "B.cs"), "utf8")).toBe("class B {}");
    } finally {
      rmSync(leaseRoot, { recursive: true, force: true });
    }
  });

  it("a worker envelope's kept lease drops its engine cache too (2026-11-18)", async () => {
    // This is the path a supervisor node's lease takes, and the one that held
    // the cache in the measured run.
    const leaseRoot = mkdtempSync(join(os.tmpdir(), "kept-lease-env-"));
    const leasePath = join(leaseRoot, "task-node");
    mkdirSync(join(leasePath, "Library"), { recursive: true });
    writeFileSync(join(leasePath, "Library", "cache.bin"), "cache");
    mkdirSync(join(leasePath, "Assets"), { recursive: true });
    writeFileSync(join(leasePath, "Assets", "B.cs"), "class B {}");
    try {
      const release = vi.fn().mockResolvedValue(undefined);
      const runWorkerTask = vi.fn().mockResolvedValue({
        status: "completed", finalSummary: "ok", visibleResponse: "ok", provider: "mock",
        catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
        verificationResults: [], reviewFindings: [], artifacts: [],
      });
      const workerOrchestrator = { runWorkerTask } as any;
      const executor = new BackgroundExecutor({
        orchestrator: workerOrchestrator,
        workspaceLeaseManager: {
          acquireLease: vi.fn().mockResolvedValue({
            path: leasePath, leaseRoot, id: "lease-node", workspaceId: "ws-node", release,
            commit: vi.fn().mockResolvedValue({
              written: [], conflicts: ["Assets/B.cs"], removed: [], failed: [], quarantined: 0,
            }),
          }),
        } as any,
      });

      await executor.runWorkerEnvelope(workerOrchestrator, {
        mode: "delegated",
        prompt: "node",
        signal: new AbortController().signal,
        onProgress: vi.fn(),
        chatId: "chat1",
        taskRunId: "task_kept:node1",
        channelType: "web",
        workspaceSourceRoot: "/tmp/parent-workspace",
        supervisorMode: "off",
      } as any);

      expect(release).not.toHaveBeenCalled();
      expect(existsSync(join(leasePath, "Library"))).toBe(false);
      expect(readFileSync(join(leasePath, "Assets", "B.cs"), "utf8")).toBe("class B {}");
    } finally {
      rmSync(leaseRoot, { recursive: true, force: true });
    }
  });

  it.each([["releases", true], ["keeps", false]] as const)(
    "a worker envelope %s a lease whose only conflict is a recorder frame, by the recorder's marker",
    async (_verb, marked) => {
      // The recorder's file names are the recorder's: the envelope asks the
      // capture directory for Strada.MCP's marker instead of a name list.
      const leaseRoot = mkdtempSync(join(os.tmpdir(), "recorder-env-"));
      const leasePath = join(leaseRoot, "task-node");
      const frame = "Recordings/playmode/frame_s00_00012.png";
      mkdirSync(join(leasePath, "Recordings", "playmode"), { recursive: true });
      writeFileSync(join(leasePath, frame), "frame");
      if (marked) writeFileSync(join(leasePath, "Recordings", "playmode", ".strada-recording"), "Written by Strada.MCP\n");
      try {
        const release = vi.fn().mockResolvedValue(undefined);
        const runWorkerTask = vi.fn().mockResolvedValue({
          status: "completed", finalSummary: "ok", visibleResponse: "ok", provider: "mock",
          catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
          verificationResults: [], reviewFindings: [], artifacts: [],
        });
        const workerOrchestrator = { runWorkerTask } as any;
        const executor = new BackgroundExecutor({
          orchestrator: workerOrchestrator,
          workspaceLeaseManager: {
            acquireLease: vi.fn().mockResolvedValue({
              path: leasePath, leaseRoot, id: "lease-rec", workspaceId: "ws-rec", release,
              commit: vi.fn().mockResolvedValue({
                written: ["Assets/A.cs"], conflicts: [frame], removed: [], failed: [], quarantined: 1,
              }),
            }),
          } as any,
        });

        await executor.runWorkerEnvelope(workerOrchestrator, {
          mode: "delegated",
          prompt: "node",
          signal: new AbortController().signal,
          onProgress: vi.fn(),
          chatId: "chat1",
          taskRunId: "task_rec:node1",
          channelType: "web",
          workspaceSourceRoot: "/tmp/parent-workspace",
          supervisorMode: "off",
        } as any);

        if (marked) expect(release).toHaveBeenCalled();
        else expect(release).not.toHaveBeenCalled();
      } finally {
        rmSync(leaseRoot, { recursive: true, force: true });
      }
    },
  );

  it("a task lease whose only conflict is a marked recorder frame completes and is released", async () => {
    const leaseRoot = mkdtempSync(join(os.tmpdir(), "recorder-task-"));
    const leasePath = join(leaseRoot, "task-rec");
    const frame = "Recordings/playmode/frame_s00_00012.png"; // a name the old list does not know
    mkdirSync(join(leasePath, "Recordings", "playmode"), { recursive: true });
    writeFileSync(join(leasePath, frame), "frame");
    writeFileSync(join(leasePath, "Recordings", "playmode", ".strada-recording"), "Written by Strada.MCP\n");
    try {
      const release = vi.fn().mockResolvedValue(undefined);
      const executor = new BackgroundExecutor({
        orchestrator: {
          runBackgroundTask: vi.fn().mockResolvedValue({ output: "task done" }),
          evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ mode: "direct_worker", reason: "simple" }),
          runWorkerTask: vi.fn().mockResolvedValue({
            status: "completed", finalSummary: "task done", visibleResponse: "task done", provider: "mock",
            catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
            verificationResults: [], reviewFindings: [], artifacts: [],
          }),
        } as any,
        workspaceLeaseManager: {
          acquireLease: vi.fn().mockResolvedValue({
            path: leasePath, leaseRoot, id: "lease-rt", workspaceId: "ws-rt", release,
            commit: vi.fn().mockResolvedValue({
              written: ["Assets/A.cs"], conflicts: [frame], removed: [], failed: [], quarantined: 1,
            }),
          }),
        } as any,
      });
      const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
      executor.setTaskManager(mockTaskManager as any);
      executor.enqueue(createTestTask(undefined, { forceSharedPlanning: true } as never), new AbortController().signal, vi.fn());

      await vi.waitFor(() => {
        expect(mockTaskManager.complete.mock.calls.length + mockTaskManager.fail.mock.calls.length).toBeGreaterThan(0);
      }, { timeout: 5000 });

      expect(mockTaskManager.fail).not.toHaveBeenCalled();
      expect(mockTaskManager.complete).toHaveBeenCalled();
    } finally {
      rmSync(leaseRoot, { recursive: true, force: true });
    }
  });

  it("a cancel that lands while the workspace publishes is still a cancel (Codex 2026-09-12 Q#8)", async () => {
    const cancel = new AbortController();
    const release = vi.fn().mockResolvedValue(undefined);
    const executor = new BackgroundExecutor({
      orchestrator: {
        runBackgroundTask: vi.fn().mockResolvedValue({ output: "task done" }),
        evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ mode: "direct_worker", reason: "simple" }),
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "completed", finalSummary: "task done", visibleResponse: "task done", provider: "mock",
          catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: [], toolTrace: [],
          verificationResults: [], reviewFindings: [], artifacts: [],
        }),
      } as any,
      workspaceLeaseManager: {
        acquireLease: vi.fn().mockResolvedValue({
          path: "/tmp/strada-workspaces/task-q8b", id: "lease-q8b", workspaceId: "ws-q8b", release,
          // The cancel arrives while the commit is still running.
          commit: vi.fn().mockImplementation(async () => {
            cancel.abort();
            return { written: ["Assets/A.cs"], conflicts: [], removed: [], failed: [], quarantined: 0 };
          }),
        }),
      } as any,
    });
    const settled: string[] = [];
    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(() => { settled.push("complete"); }),
      fail: vi.fn(() => { settled.push("fail"); }),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);
    executor.enqueue(createTestTask(undefined, { forceSharedPlanning: true } as never), cancel.signal, vi.fn());

    // The lease published and was released — the point at which the terminal
    // is emitted — and nothing was written over the cancel.
    await vi.waitFor(() => { expect(release).toHaveBeenCalled(); }, { timeout: 5000 });
    await new Promise((r) => setTimeout(r, 50));

    expect(settled).toEqual([]); // the cancel stands; nothing overwrites it
  });

  it("an ESCALATED keep-alive is not overwritten by the block that triggered it (Codex 2026-09-11 O#14)", async () => {
    // The keep-alive had spent the mission's retries: it wrote "MISSION
    // STOPPED — needs you" and returned false. The caller then wrote the
    // worker's own sentence over it, and a restart re-armed the mission as if
    // nothing had been decided.
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked", reason: "blocked:provider_unavailable",
          finalSummary: "", visibleResponse: "", provider: "mock", catalogVersion: "mock:default",
          assignmentVersion: 0, touchedFiles: [], toolTrace: [], verificationResults: [],
          reviewFindings: [], artifacts: [],
        }),
      } as any,
    });
    (executor as unknown as { scheduleMissionKeepAlive: (t: unknown, r: string) => boolean })
      .scheduleMissionKeepAlive = () => {
        (executor as unknown as { keepAliveEscalated: boolean }).keepAliveEscalated = true;
        return false;
      };
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());
    await vi.waitFor(() => {
      expect((executor as unknown as { keepAliveEscalated: boolean }).keepAliveEscalated).toBe(true);
    });

    expect(mockTaskManager.block).not.toHaveBeenCalled();
    expect(mockTaskManager.complete).not.toHaveBeenCalled();
  });

  it("a block that is WAITING ON A PERSON is parked, not retried (Codex 2026-09-11 M#1)", async () => {
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked", reason: "Paused on a question: which palette should the HUD use?",
          finalSummary: "", visibleResponse: "", provider: "mock", catalogVersion: "mock:default",
          assignmentVersion: 0, touchedFiles: [], toolTrace: [], verificationResults: [],
          reviewFindings: [], artifacts: [],
        }),
      } as any,
    });
    const kept: string[] = [];
    (executor as unknown as { scheduleMissionKeepAlive: (t: unknown, r: string) => boolean })
      .scheduleMissionKeepAlive = (_t, r) => { kept.push(r); return true; };
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(mockTaskManager.block).toHaveBeenCalled(); });

    expect(kept).toEqual([]);
  });

  it.each(["blocked:question", "blocked:ask_user"])(
    "a run that asked waits for the answer with the whole question shown, not retried (%s)",
    async (reason) => {
      // Longer than the 160 characters a "Transient failure" kept of it.
      const question =
        "**Clarification needed:** the design names two progression systems and they cannot both be built\n\n" +
        "Which one unlocks new tree species in the orchard game?\n\n" +
        "1. Seeds earned per harvest *(recommended)*\n2. A fixed order tied to the season number";
      const executor = new BackgroundExecutor({
        orchestrator: {
          runWorkerTask: vi.fn().mockResolvedValue({
            status: "blocked", reason, finalSummary: question, visibleResponse: question,
            provider: "mock", catalogVersion: "mock:default", assignmentVersion: 0,
            touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
          }),
        } as any,
      });
      const mockTaskManager = {
        updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(), appendTaskNotice: vi.fn(),
        retryTask: vi.fn(), listTasks: () => [], getStatus: () => null,
      };
      executor.setTaskManager(mockTaskManager as any);

      executor.enqueue(createTestTask(undefined, { origin: "user" }), new AbortController().signal, vi.fn());
      await vi.waitFor(() => { expect(mockTaskManager.block).toHaveBeenCalled(); });

      expect(mockTaskManager.block.mock.calls).toEqual([["task_test123", question]]);
      expect(mockTaskManager.appendTaskNotice).toHaveBeenCalledWith(
        "task_test123",
        "Paused on a question for you. Reply here with your answer and the work continues.",
      );
    },
  );

  it("a campaign sprint's question asks for no reply, since the campaign resubmits it", async () => {
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked", reason: "blocked:question", finalSummary: "Which one?", visibleResponse: "Which one?",
          provider: "mock", catalogVersion: "mock:default", assignmentVersion: 0,
          touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
        }),
      } as any,
    });
    const mockTaskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(), appendTaskNotice: vi.fn(),
      listTasks: () => [], getStatus: () => null,
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(createTestTask(undefined, { origin: "user", campaignId: "campaign-1" }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(mockTaskManager.appendTaskNotice).toHaveBeenCalled(); });

    expect(mockTaskManager.appendTaskNotice).toHaveBeenCalledWith(
      "task_test123",
      "Paused on a question. This campaign sprint does not wait for a reply; a retried attempt is told to decide for itself.",
    );
  });

  it.each(["blocked:ask_user", "blocked:ask_user after repeated gate failures"])(
    "a campaign sprint asked to resume (%s) is not told to reply",
    async (reason) => {
      const executor = new BackgroundExecutor({
        orchestrator: {
          runWorkerTask: vi.fn().mockResolvedValue({
            status: "failed", reason, finalSummary: "stopped", visibleResponse: "stopped",
            provider: "mock", catalogVersion: "mock:default", assignmentVersion: 0,
            touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
          }),
        } as any,
      });
      const mockTaskManager = {
        updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(), appendTaskNotice: vi.fn(),
        listTasks: () => [], getStatus: () => null,
      };
      executor.setTaskManager(mockTaskManager as any);

      executor.enqueue(createTestTask(undefined, { origin: "user", campaignId: "campaign-1" }), new AbortController().signal, vi.fn());
      await vi.waitFor(() => { expect(mockTaskManager.fail).toHaveBeenCalled(); });

      expect(mockTaskManager.appendTaskNotice.mock.calls).toEqual([["task_test123", CAMPAIGN_QUESTION_NOTICE]]);
    },
  );

  it("a person's own run stopped by a gate is asked for guidance, not for an answer", async () => {
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "failed", reason: "blocked:ask_user after repeated gate failures", finalSummary: "stopped",
          visibleResponse: "stopped", provider: "mock", catalogVersion: "mock:default", assignmentVersion: 0,
          touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
        }),
      } as any,
    });
    const mockTaskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(), appendTaskNotice: vi.fn(),
      listTasks: () => [], getStatus: () => null,
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(createTestTask(undefined, { origin: "user" }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(mockTaskManager.fail).toHaveBeenCalled(); });

    expect(mockTaskManager.appendTaskNotice.mock.calls).toEqual([["task_test123", GATE_QUESTION_NOTICE]]);
  });

  it("a daemon's own question promises no reply that would be read", async () => {
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked", reason: "blocked:question", finalSummary: "Which one?", visibleResponse: "Which one?",
          provider: "mock", catalogVersion: "mock:default", assignmentVersion: 0,
          touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
        }),
      } as any,
    });
    const mockTaskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(), appendTaskNotice: vi.fn(),
      listTasks: () => [], getStatus: () => null,
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(createTestTask(undefined, { origin: "daemon" }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(mockTaskManager.block).toHaveBeenCalledWith("task_test123", "Which one?"); });

    expect(mockTaskManager.appendTaskNotice).not.toHaveBeenCalled();
  });

  it("a retried block keeps the measured condition, not the bare tag (Codex 2026-09-17 #3)", async () => {
    // The runner reports reason "blocked"; the explanation ("NOT DELIVERED —
    // save/load never verified") is the output. The keep-alive was handed the
    // tag and stored "Transient failure — blocked", the condition gone.
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked", reason: "blocked",
          finalSummary: "NOT DELIVERED — save/load was never verified",
          visibleResponse: "NOT DELIVERED — save/load was never verified",
          provider: "mock", catalogVersion: "mock:default",
          assignmentVersion: 0, touchedFiles: [], toolTrace: [], verificationResults: [],
          reviewFindings: [], artifacts: [],
        }),
      } as any,
    });
    const kept: string[] = [];
    (executor as unknown as { scheduleMissionKeepAlive: (t: unknown, r: string) => boolean })
      .scheduleMissionKeepAlive = (_t, r) => { kept.push(r); return true; };
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(kept).toHaveLength(1); });

    expect(kept[0]).toContain("NOT DELIVERED");
    expect(kept[0]).not.toBe("blocked");
  });

  it("marks the root task blocked when a worker returns blocked", async () => {
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked",
          finalSummary: "Need a fresh diagnosis",
          visibleResponse: "Checkpoint",
          provider: "mock",
          catalogVersion: "mock:default",
          assignmentVersion: 0,
          touchedFiles: [],
          toolTrace: [],
          verificationResults: [],
          reviewFindings: [],
          artifacts: [],
          reason: "Need a fresh diagnosis",
        }),
      } as any,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    const ac = new AbortController();
    executor.enqueue(createTestTask(), ac.signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.block).toHaveBeenCalledWith(
        "task_test123",
        "Need a fresh diagnosis",
      );
    });
    expect(mockTaskManager.complete).not.toHaveBeenCalled();
    expect(mockTaskManager.fail).not.toHaveBeenCalled();
  });

  /**
   * Measured live 2026-08-23: the agent stopped to ask which project to
   * build, the control plane wrote the tag `blocked:ask_user`, and
   * `reason ?? (output || ...)` stored that sixteen-character tag as the whole
   * result. The question — the only part anyone could act on — was discarded,
   * and an unattended run sat blocked on a question it would not repeat.
   */
  it("blocks with the question the worker asked, not the tag for asking", async () => {
    const question =
      "UNITY_PROJECT_PATH points at Orchardkeep but the open editor has Tidewell loaded. Which should I build?";
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked",
          finalSummary: question,
          visibleResponse: question,
          provider: "mock",
          catalogVersion: "mock:default",
          assignmentVersion: 0,
          touchedFiles: [],
          toolTrace: [],
          verificationResults: [],
          reviewFindings: [],
          artifacts: [],
          reason: "blocked:ask_user",
        }),
      } as any,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    const ac = new AbortController();
    executor.enqueue(createTestTask(), ac.signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.block).toHaveBeenCalledWith("task_test123", question);
    });
  });

  it("marks decomposed tasks blocked when a child worker returns blocked", async () => {
    const goalTree = buildTestGoalTree();
    const executor = new BackgroundExecutor({
      orchestrator: {
        runWorkerTask: vi.fn().mockResolvedValue({
          status: "blocked",
          finalSummary: "Verifier loop needs external diagnosis",
          visibleResponse: "Verifier loop needs external diagnosis",
          provider: "mock",
          catalogVersion: "mock:default",
          assignmentVersion: 0,
          touchedFiles: ["Assets/Game/GameController.cs"],
          toolTrace: [],
          verificationResults: [],
          reviewFindings: [],
          artifacts: [],
          reason: "Verifier loop needs external diagnosis",
        }),
      } as any,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    const ac = new AbortController();
    executor.enqueue(createTestTask(goalTree), ac.signal, vi.fn());

    await vi.waitFor(() => {
      expect(mockTaskManager.block).toHaveBeenCalledWith(
        "task_test123",
        expect.stringContaining("Verifier loop needs external diagnosis"),
      );
    });
    expect(mockTaskManager.complete).not.toHaveBeenCalled();
  });
});

describe("BackgroundExecutor - agent budget attribution (audit 03.5 / D23)", () => {
  it("an agent's task spends the agent's allowance, not ordinary chat spend", async () => {
    // The background route recorded agent work as source "chat" with no
    // agent id, so a capped agent's usage stayed at zero and its cap never
    // filled.
    const mockOrch = createMockOrchestrator();
    mockOrch.runBackgroundTask.mockImplementation(async (_prompt: string, opts?: { onUsage?: (usage: { provider: string; inputTokens: number; outputTokens: number }) => void }) => {
      opts?.onUsage?.({ provider: "claude", inputTokens: 100_000, outputTokens: 50_000 });
      return "task done";
    });
    const executor = new BackgroundExecutor({ orchestrator: mockOrch as any, aiProvider: undefined, channel: undefined });
    const unified = {
      recordCost: vi.fn(), reserveIfAffordable: vi.fn(() => "attribution-reservation"),
      getTaskReservationUsd: () => 0.25, release: vi.fn(),
    };
    executor.setUnifiedBudgetManager(unified as any);
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(createTestTask(undefined, { agentId: "agent_7" }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(mockTaskManager.complete).toHaveBeenCalled(); }, { timeout: 5000 });

    expect(unified.recordCost).toHaveBeenCalledWith(
      expect.any(Number),
      "agent",
      expect.objectContaining({ agentId: "agent_7", tokensIn: 100_000, tokensOut: 50_000 }),
    );
    // Guard: a task with no agent is still chat spend.
    unified.recordCost.mockClear();
    executor.enqueue(createTestTask(undefined, {}), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(unified.recordCost).toHaveBeenCalled(); }, { timeout: 5000 });
    expect(unified.recordCost.mock.calls[0]![1]).toBe("chat");
  });
});

describe("BackgroundExecutor - daemon budget tracking", () => {
  it("records cost for daemon-origin tasks from background usage callbacks", async () => {
    const mockOrch = createMockOrchestrator();
    mockOrch.runBackgroundTask.mockImplementation(async (_prompt: string, opts?: { onUsage?: (usage: { provider: string; inputTokens: number; outputTokens: number }) => void }) => {
      opts?.onUsage?.({
        provider: "claude",
        inputTokens: 100_000,
        outputTokens: 50_000,
      });
      return "task done";
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const budgetTracker = {
      recordCost: vi.fn(),
    };
    executor.setDaemonBudgetTracker(budgetTracker as any);

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(
      createTestTask(undefined, { origin: "daemon", triggerName: "nightly-review" }),
      new AbortController().signal,
      vi.fn(),
    );

    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalled();
    }, { timeout: 5000 });

    expect(mockTaskManager.fail).not.toHaveBeenCalled();

    expect(budgetTracker.recordCost).toHaveBeenCalledWith(
      expect.any(Number),
      expect.objectContaining({
        model: "claude",
        tokensIn: 100_000,
        tokensOut: 50_000,
        triggerName: "nightly-review",
      }),
    );
  });
});

// =============================================================================
// GOAL:FAILED EVENT EMISSION (INT-02)
// =============================================================================

describe("BackgroundExecutor - goal:failed event emission (INT-02)", () => {
  let mockOrch: ReturnType<typeof createMockOrchestrator>;
  let mockDecomposer: ReturnType<typeof createMockDecomposer>;
  let mockGoalStorage: ReturnType<typeof createMockGoalStorage>;
  let mockDaemonEventBus: ReturnType<typeof createMockDaemonEventBus>;

  beforeEach(() => {
    mockOrch = createMockOrchestrator();
    mockDecomposer = createMockDecomposer();
    mockGoalStorage = createMockGoalStorage();
    mockDaemonEventBus = createMockDaemonEventBus();
  });

  it("emits goal:failed event when direct worker fails and task has goalTree", async () => {
    const goalTree = buildTestGoalTree();
    const task = createTestTask(goalTree);

    // Make the orchestrator fail
    mockOrch.runBackgroundTask.mockRejectedValue(new Error("Node failed"));

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const mockTaskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
    };
    executor.setTaskManager(mockTaskManager as any);

    const onProgress = vi.fn();
    const ac = new AbortController();
    executor.enqueue(task, ac.signal, onProgress);

    await vi.waitFor(() => {
      expect(mockTaskManager.fail).toHaveBeenCalledWith(
        task.id,
        "Node failed",
      );
    }, { timeout: 5000 });

    expect(mockTaskManager.complete).not.toHaveBeenCalled();

    // Should have emitted goal:failed via the catch path (task.goalTree exists)
    expect(mockDaemonEventBus.emit).toHaveBeenCalledWith(
      "goal:failed",
      expect.objectContaining({
        rootId: goalTree.rootId,
        error: "Node failed",
        failureCount: expect.any(Number),
        timestamp: expect.any(Number),
      }),
    );

    // goal:complete should NOT have been emitted
    const completeEmitCalls = mockDaemonEventBus.emit.mock.calls.filter(
      (call: unknown[]) => call[0] === "goal:complete",
    );
    expect(completeEmitCalls).toHaveLength(0);
  });
});

// Regression: gpt-5.x reasoning models can spend several minutes "thinking" on a
// single step with no visible output. The task watchdog must NOT be a hard
// wall-clock cap (the old fixed 5-min TASK_TIMEOUT_MS aborted them mid-reasoning
// and collapsed the provider chain). It must be an INACTIVITY timeout that any
// progress update resets, so an actively-working task never trips it while a
// genuinely hung task still cannot block the conversation forever.
describe("BackgroundExecutor - task inactivity timeout", () => {
  it("aborts a task that reports no progress within the inactivity window", async () => {
    const mockOrch = createMockOrchestrator();
    let sawAbort = false;
    mockOrch.runBackgroundTask = vi.fn(async (_prompt: string, opts: { signal: AbortSignal }) => {
      await new Promise<void>((_resolve, reject) => {
        opts.signal.addEventListener("abort", () => { sawAbort = true; reject(new Error("aborted")); }, { once: true });
      });
      return "done";
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      taskInactivityTimeoutMs: 120,
    });
    executor.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);

    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());

    await vi.waitFor(() => { expect(sawAbort).toBe(true); }, { timeout: 3000 });
  });

  // BUG#7 (chat/UX): when the INACTIVITY watchdog aborts a hung task, the terminal
  // branches must still emit a terminal status. Previously they early-returned on
  // `signal.aborted` with no complete/fail/block -> no task event -> no chat message
  // -> the task was stuck "executing" forever and the answer was silently lost.
  it("emits a terminal (block) when the inactivity watchdog aborts a hung task (BUG#7)", async () => {
    const mockOrch = createMockOrchestrator();
    mockOrch.runBackgroundTask = vi.fn(async (_prompt: string, opts: { signal: AbortSignal }) => {
      await new Promise<void>((_resolve, reject) => {
        opts.signal.addEventListener("abort", () => reject(new Error("This operation was aborted")), { once: true });
      });
      return "done";
    });

    const block = vi.fn();
    const fail = vi.fn();
    const complete = vi.fn();
    const executor = new BackgroundExecutor({ orchestrator: mockOrch as any, taskInactivityTimeoutMs: 120 });
    executor.setTaskManager({ updateStatus: vi.fn(), complete, fail, block } as any);

    // No external abort: the ONLY thing that can stop this task is the watchdog.
    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());

    await vi.waitFor(() => { expect(block).toHaveBeenCalledTimes(1); }, { timeout: 3000 });
    // The user sees a clear "no progress" terminal, not a raw abort error or silence.
    expect(String(block.mock.calls[0]?.[1] ?? "")).toMatch(/progress/i);
    expect(complete).not.toHaveBeenCalled();
  });

  // The counterpart to BUG#7: a GENUINE user /cancel must STAY SILENT — we must not
  // overwrite the cancelled task with a spurious "no progress" terminal.
  it("does NOT emit a terminal when the user cancels (external abort stays silent)", async () => {
    const mockOrch = createMockOrchestrator();
    const externalController = new AbortController();
    mockOrch.runBackgroundTask = vi.fn(async (_prompt: string, opts: { signal: AbortSignal }) => {
      await new Promise<void>((_resolve, reject) => {
        opts.signal.addEventListener("abort", () => reject(new Error("This operation was aborted")), { once: true });
      });
      return "done";
    });

    const block = vi.fn();
    const fail = vi.fn();
    const complete = vi.fn();
    // Large inactivity window so ONLY the external cancel can stop the task.
    const executor = new BackgroundExecutor({ orchestrator: mockOrch as any, taskInactivityTimeoutMs: 100000 });
    executor.setTaskManager({ updateStatus: vi.fn(), complete, fail, block } as any);

    executor.enqueue(createTestTask(), externalController.signal, vi.fn());
    await new Promise((r) => setTimeout(r, 30));
    externalController.abort();

    await new Promise((r) => setTimeout(r, 60));
    expect(block).not.toHaveBeenCalled();
    expect(fail).not.toHaveBeenCalled();
    expect(complete).not.toHaveBeenCalled();
  });

  it("does not abort a long-running task that keeps reporting progress (inactivity resets)", async () => {
    const mockOrch = createMockOrchestrator();
    let aborted = false;
    let progressTicks = 0;
    mockOrch.runBackgroundTask = vi.fn(async (
      _prompt: string,
      opts: { signal: AbortSignal; onProgress: (u: unknown) => void },
    ) => {
      opts.signal.addEventListener("abort", () => { aborted = true; }, { once: true });
      // Run for ~360ms (3x the 120ms window) but report progress every 60ms so
      // the inactivity timer is reset before it can ever fire.
      for (let i = 0; i < 6 && !opts.signal.aborted; i++) {
        await new Promise((r) => setTimeout(r, 60));
        opts.onProgress("working");
        progressTicks++;
      }
      return "done";
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      taskInactivityTimeoutMs: 120,
    });
    executor.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);

    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());

    await vi.waitFor(() => { expect(progressTicks).toBeGreaterThanOrEqual(6); }, { timeout: 3000 });
    expect(aborted).toBe(false);
  });

  it("enforces the inactivity window >= 2x the stream-initial timeout (ordering invariant)", async () => {
    const mockOrch = createMockOrchestrator();
    let aborted = false;
    mockOrch.runBackgroundTask = vi.fn(async (
      _prompt: string,
      opts: { signal: AbortSignal },
    ) => {
      opts.signal.addEventListener("abort", () => { aborted = true; }, { once: true });
      // Stay silent for 300ms — well past the requested 100ms inactivity window, but
      // far under the enforced floor (2 x 100000ms). Must NOT abort: a long single
      // LLM call kept alive by keepalive must outlive the task timer.
      await new Promise((r) => setTimeout(r, 300));
      return "done";
    });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      taskInactivityTimeoutMs: 100,    // would abort at 100ms on its own...
      streamInitialTimeoutMs: 100000,  // ...but the 2x floor (200000ms) overrides it
    });
    executor.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);

    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());

    await new Promise((r) => setTimeout(r, 380));
    expect(aborted).toBe(false);
  });

  it("re-arms the inactivity window on heartbeat updates without forwarding them to the UI (audit #8)", async () => {
    const mockOrch = createMockOrchestrator();
    let aborted = false;
    let ticks = 0;
    mockOrch.runBackgroundTask = vi.fn(async (
      _prompt: string,
      opts: { signal: AbortSignal; onProgress: (u: unknown) => void },
    ) => {
      opts.signal.addEventListener("abort", () => { aborted = true; }, { once: true });
      // Emit ONLY heartbeats for ~360ms (3x the 120ms window). They must keep the
      // task alive (re-arm) yet never reach the user-facing onProgress.
      for (let i = 0; i < 6 && !opts.signal.aborted; i++) {
        await new Promise((r) => setTimeout(r, 60));
        opts.onProgress({ kind: "heartbeat", message: "" });
        ticks++;
      }
      return "done";
    });

    const executor = new BackgroundExecutor({ orchestrator: mockOrch as any, taskInactivityTimeoutMs: 120 });
    const userProgress = vi.fn();
    executor.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);
    executor.enqueue(createTestTask(), new AbortController().signal, userProgress);

    await vi.waitFor(() => { expect(ticks).toBeGreaterThanOrEqual(6); }, { timeout: 3000 });
    expect(aborted).toBe(false); // heartbeats kept it alive past the 120ms window
    const heartbeatCalls = userProgress.mock.calls.filter(
      (c: unknown[]) => typeof c[0] === "object" && c[0] !== null && (c[0] as { kind?: string }).kind === "heartbeat",
    );
    expect(heartbeatCalls).toHaveLength(0); // heartbeats are not user-facing
  });
});


describe("BackgroundExecutor - reaper and shutdown settle in-flight work", () => {
  function hangingOnAbort(events: string[]) {
    return vi.fn(async (
      _prompt: string,
      opts: { signal: AbortSignal },
    ) => new Promise<string>((_, reject) => {
      opts.signal.addEventListener(
        "abort",
        () => {
          events.push("settled");
          reject(new Error("aborted"));
        },
        { once: true },
      );
    }));
  }

  it("reaping a wedged task frees its concurrency slot and conversation lock", async () => {
    const events: string[] = [];
    const runBackgroundTask = hangingOnAbort(events);
    const executor = new BackgroundExecutor({
      orchestrator: { runBackgroundTask } as any,
      concurrencyLimit: 1,
    });
    const taskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
      listStuckExecuting: vi.fn(),
      listTasks: vi.fn(() => []),
    };
    executor.setTaskManager(taskManager as any);

    executor.enqueue(createTestTask(undefined, { id: "task_wedge" as any }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(runBackgroundTask).toHaveBeenCalledTimes(1), { timeout: 3000 });

    // The reaper sees a wedged row. Before the abort lever existed, fail()
    // alone flipped the DB row while `running` stayed elevated forever.
    (taskManager.listStuckExecuting as ReturnType<typeof vi.fn>).mockReturnValue([
      createTestTask(undefined, { id: "task_wedge" as any, status: TaskStatus.executing }),
    ]);
    (executor as unknown as { reapStuckTasks(): void }).reapStuckTasks();

    // With the slot freed, a follow-up task for the SAME chat must start.
    executor.enqueue(
      createTestTask(undefined, { id: "task_after" as any }),
      new AbortController().signal,
      vi.fn(),
    );
    await vi.waitFor(() => expect(runBackgroundTask).toHaveBeenCalledTimes(2), { timeout: 3000 });
    expect(taskManager.fail).toHaveBeenCalledWith("task_wedge", expect.stringContaining("Reaped"));
  });

  it("the reaper leaves a stale row from a PREVIOUS process alone — recovery owns it (measured 2026-09-08 21:11)", () => {
    const executor = new BackgroundExecutor({ orchestrator: {} as any, concurrencyLimit: 1 });
    const taskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
      listStuckExecuting: vi.fn(),
      listTasks: vi.fn(() => []),
      appendTaskNotice: vi.fn(),
    };
    executor.setTaskManager(taskManager as any);
    // A row this executor never ran: left "executing" by the process that died.
    (taskManager.listStuckExecuting as ReturnType<typeof vi.fn>).mockReturnValue([
      createTestTask(undefined, { id: "task_from_before_boot" as any, status: TaskStatus.executing, updatedAt: Date.now() - 2 * 60 * 60_000 }),
    ]);
    (executor as unknown as { reapStuckTasks(): void }).reapStuckTasks();
    expect(taskManager.fail).not.toHaveBeenCalled();
    expect(taskManager.block).not.toHaveBeenCalled();
  });

  it("the reaper's keep-alive marker survives the aborted run's own settle (no second, weaker terminal)", async () => {
    // Audited 2026-09-02: reapStuckTasks aborts, fail()s and — via the mission
    // keep-alive — block()s "Auto-retry 1/10 in ~30s" in ONE synchronous tick.
    // The abort rejects the awaited run on a later microtask, and executeTask's
    // catch then ran settleWatchdogAbortIfHung, whose block() REPLACED the row's
    // result with "The task was stopped before it finished (Reaped: …)". The
    // marker the restart re-arm looks for was gone, so a restart inside the
    // backoff stranded the mission — the failure 2b70f0d7 was written to prevent.
    const events: string[] = [];
    const runBackgroundTask = hangingOnAbort(events);
    const executor = new BackgroundExecutor({
      orchestrator: { runBackgroundTask } as any,
      concurrencyLimit: 1,
    });
    const task = createTestTask(undefined, { id: "task_reaped" as any, origin: "user" });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(), retryTask: vi.fn(),
      listStuckExecuting: vi.fn(),
      listTasks: vi.fn(() => []),
      getStatus: vi.fn(() => null),
    };
    executor.setTaskManager(taskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(runBackgroundTask).toHaveBeenCalledTimes(1), { timeout: 3000 });

    (taskManager.listStuckExecuting as ReturnType<typeof vi.fn>).mockReturnValue([
      { ...task, status: TaskStatus.executing },
    ]);
    (executor as unknown as { reapStuckTasks(): void }).reapStuckTasks();

    // Let the aborted run's rejection reach executeTask's catch and settle.
    await vi.waitFor(() => expect(events).toContain("settled"), { timeout: 3000 });
    await new Promise((r) => setTimeout(r, 50));

    expect(taskManager.fail).toHaveBeenCalledWith("task_reaped", expect.stringContaining("Reaped"));
    const blocks = taskManager.block.mock.calls
      .filter((c: unknown[]) => c[0] === "task_reaped")
      .map((c: unknown[]) => String(c[1]));
    // Exactly ONE terminal on the row, and it is the keep-alive's marker.
    expect(blocks).toHaveLength(1);
    expect(blocks[0]).toMatch(/Auto-retry 1\/10 in ~\d+s/);
    expect(blocks[0]).not.toContain("stopped before it finished");
  });

  it("stamps the SYSTEM interruption marker on a shutdown settle, and on nothing else", async () => {
    // The campaign exempts a sprint from its attempt budget and its time box
    // when the system stopped it, and it used to decide that by looking for
    // the word "shutdown" in the output — which a game defect can carry
    // (Codex 2026-09-12 AD#14). The marker says it structurally, and only a
    // shutdown abort may carry it.
    const blockedOn = async (abort: (c: AbortController) => void): Promise<string> => {
      const events: string[] = [];
      const runBackgroundTask = hangingOnAbort(events);
      const executor = new BackgroundExecutor({ orchestrator: { runBackgroundTask } as any, concurrencyLimit: 1 });
      const block = vi.fn();
      executor.setTaskManager({
        updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block,
        appendTaskNotice: vi.fn(), retryTask: vi.fn(), listTasks: vi.fn(() => []), getStatus: vi.fn(() => null),
      } as any);
      const external = new AbortController();
      executor.enqueue(createTestTask(undefined, { origin: "user" }), external.signal, vi.fn());
      await vi.waitFor(() => expect(runBackgroundTask).toHaveBeenCalledTimes(1), { timeout: 3000 });
      abort((executor as unknown as { inflight: Map<string, AbortController> }).inflight.values().next().value!);
      await vi.waitFor(() => expect(block).toHaveBeenCalled(), { timeout: 3000 });
      return String(block.mock.calls[0]![1]);
    };

    const onShutdown = await blockedOn((c) => c.abort(new Error(SHUTDOWN_ABORT_REASON)));
    expect(systemInterrupted(onShutdown)).toBe(true);
    // Any other abort — a watchdog, a crash, a tool that gave up — is the
    // task's own failure and carries no exemption.
    const onOther = await blockedOn((c) => c.abort(new Error("the editor never answered")));
    expect(systemInterrupted(onOther)).toBe(false);
    expect(onOther).toContain("the editor never answered");
  });

  it("shutdown aborts in-flight executions and settles them BEFORE disposing leases", async () => {
    const events: string[] = [];
    const runBackgroundTask = hangingOnAbort(events);
    let disposed = false;
    // Full lease lifecycle: every top-level task acquires one via
    // runWorkerEnvelope, commits it in executeTask's finally, and only
    // executor.shutdown() may dispose the manager afterwards.
    const leaseManager = {
      acquireLease: vi.fn(async () => ({
        id: "lease-1",
        kind: "temp-copy" as const,
        sourceRoot: "/tmp",
        leaseRoot: "/tmp",
        path: "/tmp/lease-1",
        createdAt: Date.now(),
        commit: async () => {
          events.push("committed");
          return { written: [], conflicts: [], removed: [], failed: [], conflictsQuarantinedUnder: null };
        },
        release: async () => {},
      })),
      dispose: vi.fn(async () => {
        disposed = true;
        events.push("disposed");
      }),
    };
    const executor = new BackgroundExecutor({
      orchestrator: { runBackgroundTask } as any,
      workspaceLeaseManager: leaseManager as any,
    });
    executor.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);

    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(runBackgroundTask).toHaveBeenCalledTimes(1), { timeout: 3000 });

    await executor.shutdown();

    // The workspace commit must land before the manager tears directories
    // down — the reverse order shredded in-flight work on every restart.
    expect(events.indexOf("settled")).toBeGreaterThanOrEqual(0);
    expect(events.indexOf("committed")).toBeGreaterThan(events.indexOf("settled"));
    expect(events.indexOf("disposed")).toBeGreaterThan(events.indexOf("committed"));
    expect(disposed).toBe(true);
  });
});

describe("BackgroundExecutor - auto-resume bounds (measured loop of 2026-08-26)", () => {
  /**
   * Builds an executor whose supervisor admission always returns the same
   * partial settlement, plus a task manager mock exposing the resume surface.
   */
  function buildResumableExecutor(result: {
    nodeResults: Array<Record<string, unknown>>;
  }) {
    const orch = createMockOrchestrator();
    orch.evaluateSupervisorAdmission.mockImplementation(async (params: { onGoalDecomposed?: (goalTree: GoalTree) => void; goalTree?: GoalTree }) => {
      params.onGoalDecomposed?.(params.goalTree ?? buildTestGoalTree());
      return {
        path: "supervisor",
        reason: "eligible",
        result: {
          success: false,
          partial: true,
          output: "partial",
          totalNodes: 2,
          succeeded: 0,
          failed: 1,
          skipped: 0,
          totalCost: 0,
          totalDuration: 0,
          nodeResults: result.nodeResults,
        },
      };
    });

    const taskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn().mockReturnValue(null),
      replanGoalRoot: vi.fn().mockReturnValue(null),
      getStatus: vi.fn().mockReturnValue(null),
    };

    const executor = new BackgroundExecutor({
      orchestrator: orch as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    executor.setTaskManager(taskManager as any);
    return { executor, taskManager };
  }

  it.each(["blocked:ask_user", "blocked:question — Seeds or seasons?"])("does NOT auto-resume a goal whose block is a question for a person (%s)", async (blockedReason) => {
    const { executor, taskManager } = buildResumableExecutor({
      nodeResults: [
        { nodeId: "n1", status: "failed", provider: "opencode", blockedReason },
      ],
    });

    executor.enqueue(createTestTask(buildTestGoalTree()), new AbortController().signal, vi.fn());

    await vi.waitFor(() => expect(taskManager.block).toHaveBeenCalled(), { timeout: 5000 });
    // The settle pipeline finishes before any resume decision; give the
    // (buggy) loop a beat to fire if it were going to.
    await new Promise((r) => setTimeout(r, 50));

    expect(taskManager.retryGoalRoot).not.toHaveBeenCalled();
    expect(taskManager.replanGoalRoot).not.toHaveBeenCalled();
    expect(taskManager.appendTaskNotice).toHaveBeenCalledWith(
      "task_test123",
      expect.stringContaining("Paused on a question"),
    );
  });

  it("settles a task whose workspace vanished under it, then keep-alive resubmits", async () => {
    // Measured 2026-08-27: a task kept flailing against a lease dir that had
    // been deleted. Failed tool calls kept resetting the inactivity reaper, so
    // nothing ever settled it.
    const wsDir = mkdtempSync(join(os.tmpdir(), "lost-ws-"));
    const hangingAdmission = vi.fn().mockImplementation(
      () => new Promise(() => {}), // the run never settles on its own
    );
    const decomposer = createMockDecomposer();
    decomposer.shouldDecompose.mockReturnValue(true);

    vi.useFakeTimers();
    try {
      const executor = new BackgroundExecutor({
        orchestrator: {
          evaluateSupervisorAdmission: hangingAdmission,
          tryRouteThroughSupervisor: hangingAdmission,
          runBackgroundTask: vi.fn().mockResolvedValue("done"),
          synthesizeGoalExecutionResult: vi.fn().mockResolvedValue("done"),
        } as any,
        decomposer: decomposer as any,
        goalStorage: createMockGoalStorage() as any,
        daemonEventBus: createMockDaemonEventBus() as any,
        workspaceLeaseManager: {
          acquireLease: vi.fn().mockResolvedValue({
            id: "lease-lost",
            path: wsDir,
            commit: vi.fn().mockResolvedValue({ written: [], conflicts: [] }),
            release: vi.fn().mockResolvedValue(undefined),
          }),
        } as any,
        aiProvider: undefined,
        channel: undefined,
      });

      const task = createTestTask(buildTestGoalTree(), { origin: "user" });
      const taskManager = {
        updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
        appendTaskNotice: vi.fn(),
        retryGoalRoot: vi.fn(), replanGoalRoot: vi.fn(), retryTask: vi.fn(),
        getStatus: vi.fn().mockImplementation((id: string) => (id === task.id ? task : null)),
      };
      executor.setTaskManager(taskManager as any);

      executor.enqueue(task, new AbortController().signal, vi.fn());
      // Let the queue run: lease acquired, task in flight.
      await vi.advanceTimersByTimeAsync(0);

      // The workspace vanishes under the running task.
      rmSync(wsDir, { recursive: true, force: true });

      // The next reaper tick (5 min) must settle it with the honest cause.
      await vi.advanceTimersByTimeAsync(5 * 60_000 + 1_000);
      expect(taskManager.fail).toHaveBeenCalledWith(
        task.id,
        expect.stringContaining("workspace directory is gone"),
      );
      const missionRetries = (executor as unknown as { missionRetries: Map<string, number> }).missionRetries;
      expect(missionRetries.size).toBe(1);
      // No shutdown(): the run under test hangs by design (never-settling
      // admission), and shutdown would wait on it. The reaper's timers are
      // unref'd, so abandoning the executor is safe here.
    } finally {
      vi.useRealTimers();
    }
  });

  it("waits out an all-provider cooldown instead of burning a doomed retry", async () => {
    // Seed the shared health registry the way production showed it overnight:
    // the live provider cooling AND a stale "chain(...)" alias entry marked
    // healthy — the alias must NOT read as an escape hatch.
    const { ProviderHealthRegistry } = await import("../agents/providers/provider-health.js");
    const registry = ProviderHealthRegistry.getInstance();
    registry.clearProviderState("claude");
    registry.recordOverloaded("claude", "503 cluster overload");
    const entry = registry.getEntry("claude");
    expect(entry && entry.cooldownUntil > Date.now()).toBe(true);
    const remainingMs = entry!.cooldownUntil - Date.now();
    registry.recordSuccess("chain(claude→backup)"); // alias entry reads healthy

    const orch = createMockOrchestrator();
    orch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: false, partial: true, output: "providers down",
        totalNodes: 0, succeeded: 0, failed: 0, skipped: 0,
        totalCost: 0, totalDuration: 0, nodeResults: [],
      },
    });

    const executor = new BackgroundExecutor({
      orchestrator: orch as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn(), replanGoalRoot: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
    };
    executor.setTaskManager(taskManager as any);

    vi.useFakeTimers();
    try {
      const start = Date.now();
      executor.enqueue(
        createTestTask(buildTestGoalTree(), { origin: "user" }),
        new AbortController().signal,
        vi.fn(),
      );
      // Settle the task (microtasks), then confirm the plain 30s backoff does
      // NOT fire the retry — the cooldown floor holds it.
      await vi.advanceTimersByTimeAsync(0);
      await vi.waitFor(() => expect(taskManager.block).toHaveBeenCalled());
      await vi.advanceTimersByTimeAsync(31_000);
      expect(taskManager.retryTask).not.toHaveBeenCalled();

      // Past the cooldown (+1s margin), the retry finally goes out.
      await vi.advanceTimersByTimeAsync(remainingMs);
      expect(taskManager.retryTask).toHaveBeenCalledTimes(1);
      void start;
    } finally {
      vi.useRealTimers();
      registry.clearProviderState("claude");
      registry.clearProviderState("chain(claude→backup)");
    }
  });

  it("a stale registry entry for a de-configured provider does not read as available capacity", async () => {
    // Measured live 2026-08-29 12:27: chain = openai,opencode, both cooling
    // 7.7h — but the registry still held "kimi" (cooldownUntil 0) from an old
    // configuration, so the outage measured as "someone is free" and the
    // keep-alive fired plain exponential retries into the quota wall.
    const { ProviderHealthRegistry } = await import("../agents/providers/provider-health.js");
    const { setLiveChainMemberNames } = await import("./background-executor.js");
    const registry = ProviderHealthRegistry.getInstance();
    registry.clearProviderState("claude");
    registry.clearProviderState("kimi");
    registry.recordOverloaded("claude", "503 cluster overload");
    registry.recordSuccess("kimi"); // stale healthy entry, NOT in the chain
    setLiveChainMemberNames(["claude"]);

    const orch = createMockOrchestrator();
    orch.evaluateSupervisorAdmission.mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: false, partial: true, output: "providers down",
        totalNodes: 0, succeeded: 0, failed: 0, skipped: 0,
        totalCost: 0, totalDuration: 0, nodeResults: [],
      },
    });
    const executor = new BackgroundExecutor({
      orchestrator: orch as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn(), replanGoalRoot: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
    };
    executor.setTaskManager(taskManager as any);

    vi.useFakeTimers();
    try {
      executor.enqueue(
        createTestTask(buildTestGoalTree(), { origin: "user" }),
        new AbortController().signal,
        vi.fn(),
      );
      await vi.advanceTimersByTimeAsync(0);
      await vi.waitFor(() => expect(taskManager.block).toHaveBeenCalled());
      // The stale "kimi" entry must not shrink the wait to the plain 30s backoff.
      await vi.advanceTimersByTimeAsync(31_000);
      expect(taskManager.retryTask).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
      setLiveChainMemberNames([]);
      registry.clearProviderState("claude");
      registry.clearProviderState("kimi");
    }
  });

  it("re-arm keeps ONE keep-alive per mission prompt across duplicate lineages", async () => {
    // Measured 2026-08-29 20:11:33: every campaign revive had minted a fresh
    // lineage for the same sprint; re-arming all of them with one cooldown
    // floor fired duplicate missions in the same tick.
    const executor = new BackgroundExecutor({
      orchestrator: createMockOrchestrator() as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const mk = (id: string, updatedAt: number) =>
      createTestTask(undefined, {
        id: id as any,
        status: TaskStatus.blocked,
        origin: "user",
        prompt: "Wire the greenhouse sprinkler timetable",
        updatedAt,
        result: "Transient failure — All providers are in cooldown. Auto-retry 1/10 in ~600s.",
      });
    const newer = mk("task_newer", 2000);
    const older = mk("task_older", 1000);
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn(), replanGoalRoot: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn((id: string) => (id === "task_newer" ? newer : id === "task_older" ? older : null)),
      listRecoverableTasks: vi.fn().mockReturnValue([older, newer]),
      listTasks: vi.fn().mockReturnValue([]),
    };

    vi.useFakeTimers();
    try {
      executor.setTaskManager(taskManager as any);
      await vi.advanceTimersByTimeAsync(91_000);
      // Exactly ONE mission re-armed (the newer lineage), so exactly one block.
      expect(taskManager.block).toHaveBeenCalledTimes(1);
      expect(taskManager.block).toHaveBeenCalledWith("task_newer", expect.stringContaining("Auto-retry"));
    } finally {
      vi.useRealTimers();
    }
  });

  it("re-arms keep-alives orphaned by a restart (blocked Auto-retry tasks, 90s after boot)", async () => {
    // Measured 2026-08-29: a mission blocked at 01:01 with "Auto-retry 2/10"
    // was never resumed after the 01:05 restart — its timer died with the
    // process and the new one had no memory of the promise.
    const executor = new BackgroundExecutor({
      orchestrator: createMockOrchestrator() as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const parked = createTestTask(undefined, {
      id: "task_parked" as any,
      status: TaskStatus.blocked,
      origin: "user",
      result: "Transient failure — All providers are in cooldown. Auto-retry 2/10 in ~465s.",
    });
    const askUser = createTestTask(undefined, {
      id: "task_question" as any,
      status: TaskStatus.blocked,
      origin: "user",
      result: "Paused on a question for you.",
    });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn(), replanGoalRoot: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
      listRecoverableTasks: vi.fn().mockReturnValue([parked, askUser]),
      listTasks: vi.fn().mockReturnValue([]),
    };

    vi.useFakeTimers();
    try {
      executor.setTaskManager(taskManager as any);
      // Before the 90s boot-settle delay: nothing touched.
      await vi.advanceTimersByTimeAsync(89_000);
      expect(taskManager.block).not.toHaveBeenCalled();

      await vi.advanceTimersByTimeAsync(2_000);
      // The parked Auto-retry mission is re-armed…
      expect(taskManager.block).toHaveBeenCalledWith(
        "task_parked",
        expect.stringContaining("Auto-retry"),
      );
      // …the ask_user one is left for the person (no retry promise on it).
      expect(taskManager.block).not.toHaveBeenCalledWith(
        "task_question",
        expect.anything(),
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("re-arm skips a blocked task whose goal tree has since completed (measured 2026-09-10: resubmitted on every boot, 'already completed' each time)", async () => {
    const goalStorage = { ...createMockGoalStorage(), getTreeStatus: vi.fn((rootId: string) => (rootId === "goal_done" ? "completed" : "failed")) };
    const executor = new BackgroundExecutor({
      orchestrator: createMockOrchestrator() as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: goalStorage as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const finished = createTestTask(undefined, {
      id: "task_finished" as any, status: TaskStatus.blocked, origin: "user", chatId: "chat-a" as any,
      goalRootId: "goal_done", prompt: "mission A",
      result: "Transient failure — keep-alive re-armed after restart. Auto-retry 3/10 in ~120s.",
    });
    const stillOpen = createTestTask(undefined, {
      id: "task_open" as any, status: TaskStatus.blocked, origin: "user", chatId: "chat-b" as any,
      goalRootId: "goal_failed", prompt: "mission B",
      result: "Transient failure — All providers are in cooldown. Auto-retry 2/10 in ~465s.",
    });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn(), replanGoalRoot: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
      listRecoverableTasks: vi.fn().mockReturnValue([finished, stillOpen]),
      listTasks: vi.fn().mockReturnValue([]),
    };
    vi.useFakeTimers();
    try {
      executor.setTaskManager(taskManager as any);
      await vi.advanceTimersByTimeAsync(91_000);
      expect(taskManager.block).not.toHaveBeenCalledWith("task_finished", expect.anything());
      expect(taskManager.block).toHaveBeenCalledWith("task_open", expect.stringContaining("Auto-retry"));
    } finally {
      vi.useRealTimers();
    }
  });

  it("re-arm resumes a mission at its persisted attempt count instead of a fresh ten-retry budget", async () => {
    // Audited 2026-09-02: missionRetries is an in-memory Map that dies with the
    // process. The boot re-arm matched "Auto-retry 8/10" only as a boolean, so
    // scheduleMissionKeepAlive read attempt 0 — a fresh budget of ten and the
    // backoff back at its 30s floor, on every restart, forever; and a row a
    // person had already been escalated on ("MISSION STOPPED") was silently
    // resumed at 1/10 with the escalation notice overwritten.
    const executor = new BackgroundExecutor({
      orchestrator: createMockOrchestrator() as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const parked = createTestTask(undefined, {
      id: "task_parked8" as any, chatId: "chat-a", prompt: "mission A", status: TaskStatus.blocked, origin: "user",
      result: "Transient failure — worker crashed. Auto-retry 8/10 in ~600s.",
    });
    const capped = createTestTask(undefined, {
      id: "task_capped" as any, chatId: "chat-b", prompt: "mission B", status: TaskStatus.blocked, origin: "user",
      result: "Transient failure — worker crashed. Auto-retry 10/10 in ~600s.",
    });
    const stopped = createTestTask(undefined, {
      id: "task_stopped" as any, chatId: "chat-c", prompt: "mission C", status: TaskStatus.blocked, origin: "user",
      result: "Transient failure — worker crashed. Auto-retry 10/10 in ~600s.\n\nMISSION STOPPED — needs you. Persistently failing after 10 automatic retries.",
    });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn(), replanGoalRoot: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
      listRecoverableTasks: vi.fn().mockReturnValue([parked, capped, stopped]),
      listTasks: vi.fn().mockReturnValue([]),
    };

    vi.useFakeTimers();
    try {
      executor.setTaskManager(taskManager as any);
      // 90s boot settle + the 45s re-arm stagger for every candidate.
      await vi.advanceTimersByTimeAsync(91_000 + 3 * 45_000);

      // 8 retries already spent → the backoff stays at its 600s cap and the
      // count is NOT back at a fresh budget. It does not ADVANCE either: the
      // restart is not one of the ten failures (measured live 2026-09-11 —
      // three boots walked one mission 8 → 9 → 10 and stopped it, its only
      // real failure having been at attempt 1).
      const parkedBlock = taskManager.block.mock.calls.find((c: unknown[]) => c[0] === "task_parked8");
      expect(parkedBlock?.[1]).toMatch(/Auto-retry 9\/10 in ~\d+s/);
      expect(parkedBlock?.[1]).toContain("failure retries still at 8/10");
      expect(Number(/~(\d+)s/.exec(String(parkedBlock?.[1]))?.[1])).toBeGreaterThanOrEqual(600);
      const missionRetries = (executor as unknown as { missionRetries: Map<string, number> }).missionRetries;
      expect(missionRetries.get("mission:task_parked8")).toBe(8);

      // 10 already spent, and the process died before any of them escalated:
      // a restart may not be the verdict, so it is re-armed at the cap's
      // backoff and the NEXT real failure is what reports.
      expect(taskManager.block).toHaveBeenCalledWith(
        "task_capped",
        expect.stringContaining("failure retries still at 10/10"),
      );
      expect(taskManager.appendTaskNotice).not.toHaveBeenCalledWith(
        "task_capped",
        expect.stringContaining("MISSION STOPPED"),
      );

      // An escalation a person owns is left exactly as it is.
      expect(taskManager.block).not.toHaveBeenCalledWith("task_stopped", expect.anything());
      expect(taskManager.appendTaskNotice).not.toHaveBeenCalledWith("task_stopped", expect.anything());
    } finally {
      vi.useRealTimers();
    }
  });

  it("goal auto-resume defers to keep-alive during a full provider outage instead of spending its budget", async () => {
    // Measured live 2026-08-29 00:59: three fresh tasks in 47 seconds, each
    // dying on "All providers are in cooldown", resume+replan budget spent
    // before the cooldown was a minute old.
    const { ProviderHealthRegistry } = await import("../agents/providers/provider-health.js");
    const registry = ProviderHealthRegistry.getInstance();
    registry.clearProviderState("claude");
    registry.recordOverloaded("claude", "503 cluster overload");
    expect(registry.getEntry("claude")!.cooldownUntil).toBeGreaterThan(Date.now());

    const executor = new BackgroundExecutor({
      orchestrator: createMockOrchestrator() as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn(), replanGoalRoot: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
    };
    executor.setTaskManager(taskManager as any);

    try {
      const task = createTestTask(buildTestGoalTree(), { origin: "user" });
      (executor as unknown as {
        autoResumeBlockedGoal(t: unknown, tree: { rootId: string }, s: number, o: readonly string[]): void;
      }).autoResumeBlockedGoal(task, { rootId: "goal_outage_test" }, 0, ["[node1] failed: provider call failed"]);

      // Neither tree-level lever fires; the mission keep-alive takes it with
      // the outage as the stated reason (cooldown-aware backoff downstream).
      expect(taskManager.retryGoalRoot).not.toHaveBeenCalled();
      expect(taskManager.replanGoalRoot).not.toHaveBeenCalled();
      expect(taskManager.block).toHaveBeenCalledWith(
        task.id,
        expect.stringContaining("All providers are in cooldown"),
      );
    } finally {
      registry.clearProviderState("claude");
    }
  });

  it("mission keep-alive catches a partial settle that never formed a goal tree", async () => {
    // Measured 2026-08-26: an all-provider cooldown failed the decomposition
    // call itself; the task settled partial with zero nodes and NO tree — the
    // goal-level resume had nothing to grip and the task parked forever.
    const orch = createMockOrchestrator();
    orch.evaluateSupervisorAdmission.mockImplementation(async (params: { onGoalDecomposed?: (goalTree: GoalTree) => void }) => {
      // Deliberately never decompose: the planning LLM call is what failed.
      void params;
      return {
        path: "supervisor",
        reason: "eligible",
        result: {
          success: false,
          partial: true,
          output: "An error occurred during task execution. Please try again.",
          totalNodes: 0,
          succeeded: 0,
          failed: 0,
          skipped: 0,
          totalCost: 0,
          totalDuration: 0,
          nodeResults: [],
        },
      };
    });

    const executor = new BackgroundExecutor({
      orchestrator: orch as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      aiProvider: undefined,
      channel: undefined,
    });

    const taskManager = {
      updateStatus: vi.fn(),
      complete: vi.fn(),
      fail: vi.fn(),
      block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn().mockReturnValue(null),
      replanGoalRoot: vi.fn().mockReturnValue(null),
      retryTask: vi.fn().mockReturnValue(null),
      getStatus: vi.fn().mockReturnValue(null),
    };
    executor.setTaskManager(taskManager as any);

    executor.enqueue(
      createTestTask(buildTestGoalTree(), { origin: "user" }),
      new AbortController().signal,
      vi.fn(),
    );

    await vi.waitFor(() => expect(taskManager.block).toHaveBeenCalled(), { timeout: 5000 });
    // The goal-level resume must stay silent (no tree), and the mission
    // keep-alive must have taken over instead (a retry timer was armed).
    expect(taskManager.retryGoalRoot).not.toHaveBeenCalled();
    expect(taskManager.replanGoalRoot).not.toHaveBeenCalled();
    const missionRetries = (executor as unknown as { missionRetries: Map<string, number> }).missionRetries;
    expect(missionRetries.size).toBe(1);
    await executor.shutdown();
  });

  it("keeps the retry budget across replan-minted goal roots in the same lineage", async () => {
    const { executor, taskManager } = buildResumableExecutor({
      nodeResults: [
        { nodeId: "n1", status: "failed", provider: "mock", output: "compile exploded" },
      ],
    });

    // The lineage: every settle's task links back to the same root task A,
    // the way retryGoalRoot/replanGoalRoot chain parentId in production.
    // (A is returned COMPLETED: an active-looking ancestor would make the
    // executor's enqueue path treat the new submission as a duplicate.)
    const rootTaskId = "task_rootA" as any;
    taskManager.getStatus.mockImplementation((id: string) =>
      id === rootTaskId
        ? createTestTask(undefined, { id: rootTaskId, status: TaskStatus.completed })
        : null,
    );

    // Settle 1 (root A): first block → resume (retryGoalRoot ×1).
    executor.enqueue(createTestTask(buildTestGoalTree(), { id: rootTaskId }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(taskManager.retryGoalRoot).toHaveBeenCalledTimes(1), { timeout: 5000 });

    // Settle 2 (fresh root B, same lineage): no progress → replan (×1).
    executor.enqueue(createTestTask(buildTestGoalTree(), { id: "task_b" as any, parentId: rootTaskId }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(taskManager.replanGoalRoot).toHaveBeenCalledTimes(1), { timeout: 5000 });

    // Settle 3 (fresh root C): still nothing → replan (×2, the cap).
    executor.enqueue(createTestTask(buildTestGoalTree(), { id: "task_c" as any, parentId: rootTaskId }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(taskManager.replanGoalRoot).toHaveBeenCalledTimes(2), { timeout: 5000 });

    // Settle 4 (fresh root D): budget spent across the LINEAGE — stop.
    executor.enqueue(createTestTask(buildTestGoalTree(), { id: "task_d" as any, parentId: rootTaskId }), new AbortController().signal, vi.fn());
    await vi.waitFor(
      () =>
        expect(taskManager.appendTaskNotice).toHaveBeenCalledWith(
          "task_d",
          expect.stringContaining("Goal stopped"),
        ),
      { timeout: 5000 },
    );
    await new Promise((r) => setTimeout(r, 50));
    expect(taskManager.retryGoalRoot).toHaveBeenCalledTimes(1);
    expect(taskManager.replanGoalRoot).toHaveBeenCalledTimes(2);
  });
});

describe("BackgroundExecutor - mission keep-alive on the direct-worker route", () => {
  // Audited 2026-09-02: only the supervisor branch routed a user mission's
  // failure through scheduleMissionKeepAlive. A mission admitted direct_worker
  // (busy supervisor, low complexity, supervisor_error…) that hit a provider
  // blink landed on a bare fail() — status "failed", which neither reaper nor
  // the restart re-arm can see — so the mission was terminally dead on a
  // transient, against the contract that only budget/cap may stop it.
  function makeTaskManager() {
    return {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
      listTasks: vi.fn().mockReturnValue([]),
    };
  }

  it("a worker that settles 'failed' on a provider blink feeds back into the keep-alive instead of a terminal fail", async () => {
    const orchestrator = {
      evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ path: "direct_worker", reason: "busy" }),
      runWorkerTask: vi.fn().mockResolvedValue({
        status: "failed",
        reason: "All providers are in cooldown",
        visibleResponse: "",
        provider: "mock",
        touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
      }),
    };
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = makeTaskManager();
    executor.setTaskManager(taskManager as any);

    executor.enqueue(createTestTask(undefined, { id: "task_direct_failed" as any, origin: "user" }), new AbortController().signal, vi.fn());

    await vi.waitFor(() => expect(taskManager.block).toHaveBeenCalled(), { timeout: 5000 });
    expect(taskManager.block).toHaveBeenCalledWith(
      "task_direct_failed",
      expect.stringMatching(/All providers are in cooldown.*Auto-retry 1\/10 in ~\d+s/),
    );
    expect(taskManager.fail).not.toHaveBeenCalled();
    const missionRetries = (executor as unknown as { missionRetries: Map<string, number> }).missionRetries;
    expect(missionRetries.size).toBe(1);
    await executor.shutdown();
  });

  it("a run that THROWS on a provider blink feeds back into the keep-alive instead of a terminal fail", async () => {
    const orchestrator = {
      evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ path: "direct_worker", reason: "low_complexity" }),
      runBackgroundTask: vi.fn().mockRejectedValue(
        new Error("All providers failed or unavailable. All providers are in cooldown."),
      ),
    };
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = makeTaskManager();
    executor.setTaskManager(taskManager as any);

    executor.enqueue(createTestTask(undefined, { id: "task_direct_threw" as any, origin: "user" }), new AbortController().signal, vi.fn());

    await vi.waitFor(() => expect(taskManager.block).toHaveBeenCalled(), { timeout: 5000 });
    expect(taskManager.block).toHaveBeenCalledWith(
      "task_direct_threw",
      expect.stringMatching(/All providers are in cooldown.*Auto-retry 1\/10 in ~\d+s/),
    );
    expect(taskManager.fail).not.toHaveBeenCalled();
    await executor.shutdown();
  });

  it("a daemon-origin worker failure still fails terminally (the keep-alive is a user-mission contract)", async () => {
    const orchestrator = {
      evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ path: "direct_worker", reason: "busy" }),
      runWorkerTask: vi.fn().mockResolvedValue({
        status: "failed", reason: "compile exploded", visibleResponse: "", provider: "mock",
        touchedFiles: [], toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
      }),
    };
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = makeTaskManager();
    executor.setTaskManager(taskManager as any);

    executor.enqueue(createTestTask(undefined, { id: "task_daemon_failed" as any, origin: "daemon" }), new AbortController().signal, vi.fn());

    await vi.waitFor(() => expect(taskManager.fail).toHaveBeenCalled(), { timeout: 5000 });
    expect(taskManager.fail).toHaveBeenCalledWith("task_daemon_failed", expect.stringContaining("compile exploded"));
    expect(taskManager.block).not.toHaveBeenCalled();
    await executor.shutdown();
  });
});

interface IntegrationSeam {
  integrateMilestoneBranches(t: Task, baseline: ReadonlySet<string> | undefined): Promise<void>;
  snapshotIntegrationBaseline(): Promise<ReadonlySet<string> | undefined>;
}

describe("BackgroundExecutor - integrateMilestoneBranches", () => {
  it("does not merge without the project write lock (Codex 2026-09-12 S#4)", async () => {
    // Integration ran with no lock at all, after the lease publication had
    // released its own — so a merge could interleave with the next
    // publisher's copy-back.
    const root = mkdtempSync(join(os.tmpdir(), "milestone-int-lock-"));
    const git = (...args: string[]): string =>
      execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();
    git("init", "-q", "-b", "main");
    git("config", "user.email", "t@example.com");
    git("config", "user.name", "t");
    writeFileSync(join(root, "a.txt"), "main\n");
    git("add", "-A");
    git("commit", "-qm", "first");
    git("branch", "milestone/tide-chart");
    // A live holder nothing may break: this very process, freshly heartbeated.
    const lockDir = join(root, ".strada", "locks", "project-write.lock");
    mkdirSync(lockDir, { recursive: true });
    writeFileSync(
      join(lockDir, "owner"),
      JSON.stringify({ pid: process.pid, host: hostname(), token: "someone-else", at: new Date().toISOString() }),
    );

    const executor = new BackgroundExecutor({
      orchestrator: createMockOrchestrator() as any,
      projectPath: root,
    });
    logSpies.error.mockClear();
    try {
      // An empty baseline: the branch appeared during the run (TSK-3).
      await (executor as unknown as IntegrationSeam).integrateMilestoneBranches(createTestTask(), new Set());

      expect(logSpies.error).toHaveBeenCalledWith(
        "Milestone branch integration skipped — the project write lock could not be taken",
        expect.anything(),
      );
      // Nothing was merged: the branch is still not an ancestor of main.
      expect(spawnSync("git", ["-C", root, "merge-base", "--is-ancestor", "milestone/tide-chart", "main"]).status).toBe(0);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  // A person resolving a merge (or a rebase) by hand in the checkout: the delivery's
  // merge failed, and its clean-up `merge --abort` threw their resolutions away.
  it.each([
    ["merge", "MERGE_HEAD"],
    ["rebase", "REBASE_HEAD"],
  ])("leaves the person's unfinished %s exactly as it was", async (operation, marker) => {
    // Under a git hook GIT_DIR and friends would aim the fixture, and the executor, at the real repository.
    for (const name of Object.keys(process.env).filter((key) => key.startsWith("GIT_"))) vi.stubEnv(name, undefined);
    const root = mkdtempSync(join(os.tmpdir(), "milestone-user-op-"));
    const git = (...args: string[]): string =>
      execFileSync("git", ["-C", root, ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
    git("init", "-q", "-b", "main");
    git("config", "user.email", "t@example.com");
    git("config", "user.name", "t");
    git("config", "core.autocrlf", "false");
    writeFileSync(join(root, "notes.txt"), "base\n");
    git("add", "notes.txt");
    git("commit", "-q", "-m", "base");
    git("checkout", "-q", "-b", "their-work");
    writeFileSync(join(root, "notes.txt"), "theirs\n");
    git("commit", "-q", "-am", "their work");
    git("checkout", "-q", "main");
    git("checkout", "-q", "-b", "milestone/price-list");
    writeFileSync(join(root, "prices.txt"), "delivered\n");
    git("add", "prices.txt");
    git("commit", "-q", "-m", "price list");
    git("checkout", "-q", "main");
    writeFileSync(join(root, "notes.txt"), "main\n");
    git("commit", "-q", "-am", "main work");
    // The person starts the operation, hits the conflict and writes their resolution.
    expect(() => git(operation, "their-work")).toThrow();
    writeFileSync(join(root, "notes.txt"), "resolved by hand\n");
    git("add", "notes.txt");
    const head = git("rev-parse", "HEAD");

    const executor = new BackgroundExecutor({
      orchestrator: createMockOrchestrator() as any,
      projectPath: root,
    });
    try {
      await (executor as unknown as IntegrationSeam).integrateMilestoneBranches(createTestTask(), new Set());

      expect(existsSync(join(root, ".git", marker))).toBe(true);
      expect(readFileSync(join(root, "notes.txt"), "utf8")).toBe("resolved by hand\n");
      expect(git("rev-parse", "HEAD")).toBe(head);
      expect(existsSync(join(root, "prices.txt"))).toBe(false);
    } finally {
      vi.unstubAllEnvs();
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("merges every un-merged milestone branch and leaves a conflicting one for the person, loudly", async () => {
    // Audited 2026-09-02: `git merge-base --is-ancestor` answers with its exit
    // code (1 = not an ancestor = needs merging) and execFileSync throws on it,
    // one line BEFORE the per-branch try — so the only branch that did not
    // throw was an already-merged one, `git merge` was unreachable, and the
    // whole loop died at the first real candidate into a DEBUG log. The user
    // then had to ask why the system "didn't merge it itself".
    const root = mkdtempSync(join(os.tmpdir(), "milestone-int-"));
    const git = (...args: string[]): string =>
      execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();
    git("init", "-q", "-b", "main");
    git("config", "user.email", "t@example.com");
    git("config", "user.name", "t");
    // The bytes of shared.txt are asserted below, and the aborted merge checks
    // it out again: a global core.autocrlf=true (Windows runners) writes CRLF.
    git("config", "core.autocrlf", "false");
    writeFileSync(join(root, "shared.txt"), "base\n");
    git("add", ".");
    git("commit", "-q", "-m", "base");
    // A branch whose work collides with main's (sorts FIRST under for-each-ref).
    git("checkout", "-q", "-b", "milestone/conflict");
    writeFileSync(join(root, "shared.txt"), "from conflict\n");
    git("commit", "-q", "-am", "conflict work");
    git("checkout", "-q", "main");
    // A cleanly deliverable branch (sorts after the conflicting one).
    git("checkout", "-q", "-b", "milestone/dock-lights");
    writeFileSync(join(root, "dock-lights.txt"), "delivered\n");
    git("add", ".");
    git("commit", "-q", "-m", "dock lights");
    git("checkout", "-q", "main");
    writeFileSync(join(root, "shared.txt"), "from main\n");
    git("commit", "-q", "-am", "main work");

    const executor = new BackgroundExecutor({
      orchestrator: createMockOrchestrator() as any,
      projectPath: root,
    });
    logSpies.warn.mockClear();
    logSpies.info.mockClear();
    logSpies.debug.mockClear();
    try {
      // Merging is a bulk write and takes the project write lock now
      // (Codex 2026-09-12 S#4), so it is awaited. Both branches appeared
      // during the run: the baseline taken before it was empty (TSK-3).
      await (executor as unknown as IntegrationSeam).integrateMilestoneBranches(createTestTask(), new Set());

      const isAncestor = (branch: string): boolean =>
        spawnSync("git", ["-C", root, "merge-base", "--is-ancestor", branch, "main"]).status === 0;

      // The deliverable branch is integrated — even though a conflicting
      // sibling was processed before it.
      expect(isAncestor("milestone/dock-lights")).toBe(true);
      expect(existsSync(join(root, "dock-lights.txt"))).toBe(true);
      expect(logSpies.info).toHaveBeenCalledWith(
        "Integrated delivered milestone branch",
        expect.objectContaining({ branch: "milestone/dock-lights" }),
      );

      // The conflicting branch is NOT silently resolved in main's favour
      // (`-X ours` did exactly that while logging "Integrated"): main keeps
      // its own content, no merge is left half-done, and the person is told.
      expect(isAncestor("milestone/conflict")).toBe(false);
      expect(readFileSync(join(root, "shared.txt"), "utf8")).toBe("from main\n");
      expect(existsSync(join(root, ".git", "MERGE_HEAD"))).toBe(false);
      expect(logSpies.warn).toHaveBeenCalledWith(
        "Milestone branch needs manual integration (conflict)",
        expect.objectContaining({ branch: "milestone/conflict" }),
      );
      // Nothing about this run was swallowed into the debug-level "skipped" log.
      expect(logSpies.debug).not.toHaveBeenCalledWith("Milestone integration skipped", expect.anything());
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  // TSK-3: integration merged EVERY local feature/* and milestone/* branch into
  // whatever the person had checked out, their own work in progress included.
  function repoWithUnrelatedFeatureBranch(prefix: string) {
    const root = mkdtempSync(join(os.tmpdir(), prefix));
    const git = (...args: string[]): string =>
      execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();
    git("init", "-q", "-b", "main");
    git("config", "user.email", "t@example.com");
    git("config", "user.name", "t");
    writeFileSync(join(root, "a.txt"), "main\n");
    git("add", "-A");
    git("commit", "-qm", "first");
    // The person's own work in progress, cleanly mergeable and NOT ours.
    git("checkout", "-q", "-b", "feature/foo");
    writeFileSync(join(root, "foo.txt"), "wip\n");
    git("add", "-A");
    git("commit", "-qm", "person's wip");
    git("checkout", "-q", "main");
    const newBranch = (name: string): void => {
      git("checkout", "-q", "-b", name);
      writeFileSync(join(root, `${name.replace("/", "-")}.txt`), "delivered\n");
      git("add", "-A");
      git("commit", "-qm", name);
      git("checkout", "-q", "main");
    };
    const isAncestor = (branch: string): boolean =>
      spawnSync("git", ["-C", root, "merge-base", "--is-ancestor", branch, "main"]).status === 0;
    return { root, newBranch, isAncestor };
  }

  it("a pre-existing unrelated feature/foo stays unmerged; only the run's own branch is integrated", async () => {
    const { root, newBranch, isAncestor } = repoWithUnrelatedFeatureBranch("milestone-int-own-");
    const executor = new BackgroundExecutor({ orchestrator: createMockOrchestrator() as any, projectPath: root });
    const seam = executor as unknown as IntegrationSeam;
    try {
      const baseline = await seam.snapshotIntegrationBaseline();
      expect(baseline).toEqual(new Set(["feature/foo"]));
      newBranch("milestone/tide-chart"); // what the run created
      await seam.integrateMilestoneBranches(createTestTask(), baseline);
      expect(isAncestor("milestone/tide-chart")).toBe(true);
      expect(isAncestor("feature/foo")).toBe(false);
      expect(existsSync(join(root, "foo.txt"))).toBe(false);

      // A later delivery does not pick it up either.
      await seam.integrateMilestoneBranches(createTestTask(), new Set(["feature/foo", "milestone/tide-chart"]));
      expect(isAncestor("feature/foo")).toBe(false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("with nothing recorded, integration is skipped entirely (no lock, no merge)", async () => {
    const { root, newBranch, isAncestor } = repoWithUnrelatedFeatureBranch("milestone-int-none-");
    const executor = new BackgroundExecutor({ orchestrator: createMockOrchestrator() as any, projectPath: root });
    try {
      newBranch("milestone/rope-store");
      await (executor as unknown as IntegrationSeam).integrateMilestoneBranches(createTestTask(), undefined);
      expect(isAncestor("milestone/rope-store")).toBe(false);
      expect(isAncestor("feature/foo")).toBe(false);
      expect(existsSync(join(root, ".strada", "locks"))).toBe(false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("a successful supervisor run integrates the branch it created and leaves the person's alone", async () => {
    const { root, newBranch, isAncestor } = repoWithUnrelatedFeatureBranch("milestone-int-run-");
    const orchestrator = createMockOrchestrator();
    orchestrator.evaluateSupervisorAdmission.mockImplementation(async () => {
      newBranch("milestone/agent-run"); // an agent's branch, minted during the run
      return {
        path: "supervisor",
        reason: "eligible",
        result: {
          success: true, partial: false, output: "delivered", totalNodes: 1, succeeded: 1,
          failed: 0, skipped: 0, blocked: 0, totalCost: 0, totalDuration: 0, nodeResults: [],
        },
      };
    });
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      projectPath: root,
    });
    const taskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(taskManager as any);
    try {
      executor.enqueue(createTestTask(buildTestGoalTree()), new AbortController().signal, vi.fn());
      await vi.waitFor(() => expect(taskManager.complete).toHaveBeenCalled(), { timeout: 10_000 });
      expect(isAncestor("milestone/agent-run")).toBe(true);
      expect(isAncestor("feature/foo")).toBe(false);
    } finally {
      await executor.shutdown();
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("integration never blocks the event loop with synchronous git", () => {
    const source = readFileSync("src/tasks/background-executor.ts", "utf8");
    expect(source).not.toMatch(/\bexecFileSync\(|\bspawnSync\(/);
  });
});

describe("BackgroundExecutor - settle records 'no test run observed'", () => {
  // Audited 2026-09-02: when NEITHER path found a test line the settle wrote
  // NOTHING — verification_json stayed NULL. The campaign report then could not
  // tell "the suite was never run" from "the verdict never reached storage":
  // both are an absent row. A task that WROTE files and observed no test run
  // now says so in data.
  function makeVerdictTaskManager() {
    return {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      setVerification: vi.fn(), appendTaskNotice: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
      listTasks: vi.fn().mockReturnValue([]),
    };
  }

  it("supervisor path: files written, no test line → a row saying no test run was observed", async () => {
    const orchestrator = {
      evaluateSupervisorAdmission: vi.fn().mockResolvedValue({
        path: "supervisor",
        reason: "eligible",
        result: {
          success: true, partial: false, output: "sprint done",
          totalNodes: 1, succeeded: 1, failed: 0, blocked: 0, skipped: 0,
          totalCost: 0, totalDuration: 0,
          nodeResults: [{
            nodeId: "n1", status: "ok", output: "wrote the orchard ledger",
            artifacts: [{ path: "Assets/Orchard/OrchardLedger.cs", action: "modify" }],
            toolResults: [
              { toolCallId: "toolu_1", content: "wrote Assets/Orchard/OrchardLedger.cs", isError: false },
              { toolCallId: "toolu_2", content: "compile green, 0 errors", isError: false },
            ],
          }],
        },
      }),
      synthesizeGoalExecutionResult: vi.fn().mockResolvedValue("sprint done"),
    };
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = makeVerdictTaskManager();
    executor.setTaskManager(taskManager as any);

    executor.enqueue(
      createTestTask(buildTestGoalTree(), { id: "task_sup_notest" as any }),
      new AbortController().signal,
      vi.fn(),
    );

    await vi.waitFor(() => expect(taskManager.complete).toHaveBeenCalled(), { timeout: 5000 });
    expect(taskManager.setVerification).toHaveBeenCalledTimes(1);
    const [id, verdict] = taskManager.setVerification.mock.calls[0]!;
    expect(id).toBe("task_sup_notest");
    expect(verdict.testsGreen).toBeUndefined();
    expect(verdict.detail).toContain("no test run observed");
    await executor.shutdown();
  });

  it("direct-worker path: files written, no test line → the same row", async () => {
    const orchestrator = {
      evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ path: "direct_worker", reason: "low_complexity" }),
      runWorkerTask: vi.fn().mockResolvedValue({
        status: "completed",
        visibleResponse: "all done, tests are green",
        finalSummary: "all done, tests are green",
        provider: "mock",
        touchedFiles: ["Assets/Player.cs"],
        toolTrace: [{ toolName: "file_write", success: true, summary: "wrote Assets/Player.cs", timestamp: 0 }],
        verificationResults: [], reviewFindings: [], artifacts: [],
      }),
    };
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = makeVerdictTaskManager();
    executor.setTaskManager(taskManager as any);

    executor.enqueue(
      createTestTask(undefined, { id: "task_worker_notest" as any }),
      new AbortController().signal,
      vi.fn(),
    );

    await vi.waitFor(() => expect(taskManager.complete).toHaveBeenCalled(), { timeout: 5000 });
    expect(taskManager.setVerification).toHaveBeenCalledTimes(1);
    const [id, verdict] = taskManager.setVerification.mock.calls[0]!;
    expect(id).toBe("task_worker_notest");
    expect(verdict.testsGreen).toBeUndefined();
    expect(verdict.detail).toContain("no test run observed");
    await executor.shutdown();
  });

  it("a run that wrote NO files makes no claim about tests — the row carries only how the run ended", async () => {
    const orchestrator = {
      evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ path: "direct_worker", reason: "low_complexity" }),
      runWorkerTask: vi.fn().mockResolvedValue({
        status: "completed",
        visibleResponse: "here is the answer",
        finalSummary: "here is the answer",
        provider: "mock",
        touchedFiles: [],
        toolTrace: [{ toolName: "file_read", success: true, summary: "read README.md", timestamp: 0 }],
        verificationResults: [], reviewFindings: [], artifacts: [],
      }),
    };
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = makeVerdictTaskManager();
    executor.setTaskManager(taskManager as any);

    executor.enqueue(
      createTestTask(undefined, { id: "task_worker_nofiles" as any }),
      new AbortController().signal,
      vi.fn(),
    );

    await vi.waitFor(() => expect(taskManager.complete).toHaveBeenCalled(), { timeout: 5000 });
    expect(taskManager.setVerification).toHaveBeenCalledTimes(1);
    const [, verdict] = taskManager.setVerification.mock.calls[0]!;
    expect(verdict.testsGreen).toBeUndefined();
    expect(verdict.detail).toBe("no test run observed");
    expect(verdict.runIntegrity).toMatchObject({ terminalKeys: ["done"], worst: "done", source: "spine" });
    await executor.shutdown();
  });

  it("a real test line still wins — the 'no run' row never overwrites a verdict", async () => {
    const orchestrator = {
      evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ path: "direct_worker", reason: "low_complexity" }),
      runWorkerTask: vi.fn().mockResolvedValue({
        status: "completed",
        visibleResponse: "shipped",
        finalSummary: "shipped",
        provider: "mock",
        touchedFiles: ["Assets/Player.cs"],
        toolTrace: [{
          toolName: "unity_playmode_verify",
          success: true,
          summary: "PlayMode verification FAILED — 3 of 40 tests failed",
          timestamp: 0,
        }],
        verificationResults: [], reviewFindings: [], artifacts: [],
      }),
    };
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = makeVerdictTaskManager();
    executor.setTaskManager(taskManager as any);

    executor.enqueue(
      createTestTask(undefined, { id: "task_worker_red" as any }),
      new AbortController().signal,
      vi.fn(),
    );

    await vi.waitFor(() => expect(taskManager.setVerification).toHaveBeenCalled(), { timeout: 5000 });
    const [, verdict] = taskManager.setVerification.mock.calls[0]!;
    expect(verdict.testsGreen).toBe(false);
    expect(verdict.detail).toContain("3 of 40 tests failed");
    await executor.shutdown();
  });
});

describe("BackgroundExecutor - settle carries how the run ended", () => {
  // In a measured campaign most milestone tips ended on the system's own
  // "task_stuck" notice and every one of them went green. The only record of how a run
  // ended was that sentence; the task row carried nothing a gate could read.
  function makeVerdictTaskManager() {
    return {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      setVerification: vi.fn(), appendTaskNotice: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null),
      listTasks: vi.fn().mockReturnValue([]),
    };
  }
  const node = (id: string, overrides: Record<string, unknown>) => ({
    nodeId: id, status: "ok", output: "", artifacts: [], toolResults: [],
    provider: "p", model: "unknown", cost: 0, duration: 0, ...overrides,
  });
  const supervisorRun = (nodeResults: unknown[], extra: Record<string, unknown> = {}) => ({
    evaluateSupervisorAdmission: vi.fn().mockResolvedValue({
      path: "supervisor",
      reason: "eligible",
      result: {
        success: true, partial: false, output: "sprint done",
        totalNodes: nodeResults.length, succeeded: nodeResults.length, failed: 0, blocked: 0, skipped: 0,
        totalCost: 0, totalDuration: 0, nodeResults, ...extra,
      },
    }),
    synthesizeGoalExecutionResult: vi.fn().mockResolvedValue("sprint done"),
  });
  async function settle(orchestrator: unknown, goalTree: unknown, id: string) {
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: createMockDecomposer() as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const taskManager = makeVerdictTaskManager();
    executor.setTaskManager(taskManager as any);
    executor.enqueue(createTestTask(goalTree as any, { id: id as any }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(taskManager.setVerification).toHaveBeenCalled(), { timeout: 5000 });
    await executor.shutdown();
    return taskManager.setVerification.mock.calls[0]![1];
  }

  it("supervisor path: one stuck node makes the run's worst key task_stuck, with the models that worked", async () => {
    const verdict = await settle(supervisorRun([
      node("n1", { terminalKey: "done", model: "kimi-k2", artifacts: [{ path: "Assets/Orchard/OrchardLedger.cs", action: "modify" }] }),
      node("n2", { terminalKey: "task_stuck", model: "glm-5" }),
    ]), buildTestGoalTree(), "task_sup_stuck");
    expect(verdict.runIntegrity).toEqual({
      terminalKeys: ["done", "task_stuck"],
      worst: "task_stuck",
      source: "spine",
      workerModels: ["kimi-k2", "glm-5"],
      nodes: 2,
    });
  });

  it("supervisor path: a node that never ran adds no key, a cancelled one is interrupted, a keyless failure is an error", async () => {
    const verdict = await settle(supervisorRun([
      node("n1", { terminalKey: "done", model: "kimi-k2" }),
      node("n2", { status: "skipped", output: "Skipped: dependency failed", model: "never-ran" }),
      node("n3", { status: "cancelled", model: "glm-5" }),
      node("n4", { status: "failed", model: "" }),
      // An ok node with no key adds none, but the model that did its work still counts.
      node("n5", { model: "qwen-3" }),
    ]), buildTestGoalTree(), "task_sup_mixed");
    expect(verdict.runIntegrity.terminalKeys).toEqual(["done", "interrupted", "error"]);
    expect(verdict.runIntegrity.worst).toBe("error");
    expect(verdict.runIntegrity.workerModels).toEqual(["kimi-k2", "glm-5", "qwen-3"]);
    expect(verdict.runIntegrity.nodes).toBe(5);
    expect(verdict.runIntegrity.infrastructureErrors).toBeUndefined();
  });

  it("supervisor path: an error thrown around a node is counted as infrastructure's", async () => {
    const verdict = await settle(supervisorRun([
      node("n1", { terminalKey: "done", model: "kimi-k2" }),
      node("n2", { status: "failed", terminalKey: "error", infrastructureFault: true }),
    ]), buildTestGoalTree(), "task_sup_infra");
    expect(verdict.runIntegrity.worst).toBe("error");
    expect(verdict.runIntegrity.infrastructureErrors).toBe(1);
  });

  it("supervisor path: the verifier's unreviewed count rides along when the result reports it", async () => {
    const verdict = await settle(supervisorRun(
      [node("n1", { terminalKey: "done", model: "kimi-k2" })],
      { verification: { candidates: 1, verified: 0, approved: 0, flagged: 0, rejected: 0, notVerified: 1 } },
    ), buildTestGoalTree(), "task_sup_unverified");
    expect(verdict.runIntegrity.unverifiedNodes).toBe(1);
  });

  it("supervisor path: a run with no node that ran carries no integrity rather than a clean finish", async () => {
    const verdict = await settle(supervisorRun([
      node("n1", { terminalKey: "done", model: "kimi-k2", artifacts: [{ path: "Assets/Orchard/OrchardLedger.cs", action: "modify" }] }),
    ]), buildTestGoalTree(), "task_sup_control");
    expect(verdict.runIntegrity).toBeDefined();
    const none = await settle(supervisorRun([
      node("n1", { status: "skipped", artifacts: [{ path: "Assets/Orchard/OrchardLedger.cs", action: "modify" }] }),
    ]), buildTestGoalTree(), "task_sup_none");
    expect(none.runIntegrity).toBeUndefined();
  });

  it("direct path: a worker that stopped on a loop carries task_stuck and its model", async () => {
    const verdict = await settle({
      evaluateSupervisorAdmission: vi.fn().mockResolvedValue({ path: "direct_worker", reason: "low_complexity" }),
      runWorkerTask: vi.fn().mockResolvedValue({
        status: "completed",
        reason: "verdict-stop:loop-detected",
        model: "glm-5",
        visibleResponse: "I got stuck on this task after multiple approaches.",
        finalSummary: "stuck",
        provider: "mock",
        touchedFiles: ["Assets/Player.cs"],
        toolTrace: [],
        verificationResults: [], reviewFindings: [], artifacts: [],
      }),
    }, undefined, "task_worker_stuck");
    expect(verdict.testsGreen).toBeUndefined();
    expect(verdict.runIntegrity).toEqual({
      terminalKeys: ["task_stuck"],
      worst: "task_stuck",
      source: "spine",
      workerModels: ["glm-5"],
    });
  });
});

describe("workspacePolicy \"none\" means no lease at any level", () => {
  // Measured 2026-09-08 14:07: the real-tree guardian submits its fix with
  // workspacePolicy "none" (edits must land on the real tree; deletions are
  // often the point). The top-level gate honoured it — and the worker envelope's
  // fallback then acquired a lease of its own for the direct worker and for
  // every supervisor node, so two goal leases appeared under strada-workspaces
  // while the prompt told the agent "you are NOT in a workspace lease".
  it("the envelope's fallback lease is skipped for a policy-none run", async () => {
    const acquireLease = vi.fn();
    const runWorkerTask = vi.fn().mockResolvedValue({
      status: "completed",
      finalSummary: "ok",
      visibleResponse: "ok",
      provider: "mock",
      catalogVersion: "mock:default",
      assignmentVersion: 0,
      touchedFiles: [],
      toolTrace: [],
      verificationResults: [],
      reviewFindings: [],
      artifacts: [],
    });
    const workerOrchestrator = { runWorkerTask } as any;
    const executor = new BackgroundExecutor({
      orchestrator: workerOrchestrator,
      workspaceLeaseManager: { acquireLease } as any,
    });

    await executor.runWorkerEnvelope(workerOrchestrator, {
      mode: "delegated",
      prompt: "Fix the real tree",
      signal: new AbortController().signal,
      onProgress: vi.fn(),
      chatId: "cli-local",
      taskRunId: "task_fix:node1",
      channelType: "cli",
      workspacePolicy: "none",
      supervisorMode: "off",
    });

    expect(acquireLease).not.toHaveBeenCalled();
    expect(runWorkerTask).toHaveBeenCalledWith(expect.objectContaining({ workspaceLease: undefined }));
  });

  // ACR-9: a supervisor node's run opens with its slice of the supervisor's budget.
  it("the envelope hands a supervisor node's budget slice to its run", async () => {
    const runWorkerTask = vi.fn().mockResolvedValue({
      status: "completed",
      finalSummary: "ok",
      visibleResponse: "ok",
      provider: "mock",
      catalogVersion: "mock:default",
      assignmentVersion: 0,
      touchedFiles: [],
      toolTrace: [],
      verificationResults: [],
      reviewFindings: [],
      artifacts: [],
    });
    const workerOrchestrator = { runWorkerTask } as any;
    const executor = new BackgroundExecutor({ orchestrator: workerOrchestrator });
    const childBudget = { slice: { outputTokens: 1000, costUsd: 0.25 }, parent: {} } as any;

    await executor.runWorkerEnvelope(workerOrchestrator, {
      mode: "delegated",
      prompt: "Sub-goal",
      signal: new AbortController().signal,
      onProgress: vi.fn(),
      chatId: "cli-local",
      taskRunId: "task_x:node1",
      channelType: "cli",
      workspacePolicy: "none",
      supervisorMode: "off",
      childBudget,
    });

    expect(runWorkerTask).toHaveBeenCalledWith(expect.objectContaining({ childBudget }));
  });

  it("the envelope still leases a run without the policy", async () => {
    const release = vi.fn().mockResolvedValue(undefined);
    const acquireLease = vi.fn().mockResolvedValue({
      id: "lease-1",
      workspaceId: "ws-1",
      release,
      commit: vi.fn().mockResolvedValue({ written: [], conflicts: [] }),
    });
    const runWorkerTask = vi.fn().mockResolvedValue({
      status: "completed",
      finalSummary: "ok",
      visibleResponse: "ok",
      provider: "mock",
      catalogVersion: "mock:default",
      assignmentVersion: 0,
      touchedFiles: [],
      toolTrace: [],
      verificationResults: [],
      reviewFindings: [],
      artifacts: [],
    });
    const workerOrchestrator = { runWorkerTask } as any;
    const executor = new BackgroundExecutor({
      orchestrator: workerOrchestrator,
      workspaceLeaseManager: { acquireLease } as any,
    });
    await executor.runWorkerEnvelope(workerOrchestrator, {
      mode: "delegated",
      prompt: "Sub-goal",
      signal: new AbortController().signal,
      onProgress: vi.fn(),
      chatId: "cli-local",
      taskRunId: "task_x:node1",
      channelType: "cli",
      supervisorMode: "off",
    });
    expect(acquireLease).toHaveBeenCalledTimes(1);
  });

  it("a direct worker for a policy-none task never acquires a lease and the admission carries the policy", async () => {
    const acquireLease = vi.fn();
    const mockOrch = createMockOrchestrator();
    const mockDecomposer = createMockDecomposer();
    const mockGoalStorage = createMockGoalStorage();
    const mockDaemonEventBus = createMockDaemonEventBus();
    const task = createTestTask(undefined, { workspacePolicy: "none", prompt: "The REAL project tree does not compile. Fix it directly on this tree; it is long enough to decompose." });
    mockDecomposer.shouldDecompose.mockReturnValue(true);
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({ path: "direct_worker", reason: "fallback" });

    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: mockDecomposer as any,
      goalStorage: mockGoalStorage as any,
      daemonEventBus: mockDaemonEventBus as any,
      workspaceLeaseManager: { acquireLease } as any,
      aiProvider: undefined,
      channel: undefined,
    });
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);

    executor.enqueue(task, new AbortController().signal, vi.fn());
    await vi.waitFor(() => {
      expect(mockTaskManager.complete).toHaveBeenCalledWith(task.id, "task done");
    }, { timeout: 5000 });

    expect(acquireLease).not.toHaveBeenCalled();
    expect(mockOrch.evaluateSupervisorAdmission).toHaveBeenCalledWith(
      expect.objectContaining({ workspacePolicy: "none" }),
    );
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledWith(
      task.prompt,
      expect.objectContaining({ workspaceLease: undefined }),
    );
  });
});

// =============================================================================
// RUN BUDGET RESERVATIONS (plan 2.12 / audit 03.1 / D20)
// =============================================================================

describe("BackgroundExecutor - run budget reservations (plan 2.12 / audit 03.1 / D20)", () => {
  function createReservingManager() {
    let seq = 0;
    const reserve = vi.fn(() => `res_${++seq}`);
    return {
      reserve,
      reserveIfAffordable: reserve,
      release: vi.fn(),
      recordCost: vi.fn(),
      chargeReservation: vi.fn(),
      getTaskReservationUsd: vi.fn(() => 0.25),
      isGlobalExceeded: vi.fn(() => false),
    };
  }

  function harness(orchestrator: Record<string, unknown>, keepAlive: boolean) {
    const executor = new BackgroundExecutor({ orchestrator: orchestrator as any, concurrencyLimit: 1 });
    const unified = createReservingManager();
    executor.setUnifiedBudgetManager(unified as any);
    (executor as unknown as { scheduleMissionKeepAlive: () => boolean }).scheduleMissionKeepAlive = () => keepAlive;
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      listStuckExecuting: vi.fn(() => []), listTasks: vi.fn(() => []), getStatus: vi.fn(() => null),
    };
    executor.setTaskManager(taskManager as any);
    return { executor, unified, taskManager };
  }

  it("(c) a run reserves at start, charges every booked cost, and releases on completion", async () => {
    const mockOrch = createMockOrchestrator();
    const seen: { reservedBeforeUsage: number } = { reservedBeforeUsage: -1 };
    let unifiedRef: ReturnType<typeof createReservingManager> | undefined;
    mockOrch.runBackgroundTask.mockImplementation(async (_prompt: string, opts?: { onUsage?: (u: { provider: string; inputTokens: number; outputTokens: number }) => void }) => {
      seen.reservedBeforeUsage = unifiedRef!.reserve.mock.calls.length;
      opts?.onUsage?.({ provider: "claude", inputTokens: 100_000, outputTokens: 50_000 });
      return "task done";
    });
    const { executor, unified, taskManager } = harness(mockOrch, false);
    unifiedRef = unified;

    executor.enqueue(createTestTask(undefined, { id: "task_res_ok" as any, origin: "daemon" }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(taskManager.complete).toHaveBeenCalled(); }, { timeout: 5000 });

    // Reserved BEFORE the work ran, with the configured default and the run's source.
    expect(seen.reservedBeforeUsage).toBe(1);
    expect(unified.reserve).toHaveBeenCalledWith(0.25, "daemon", undefined);
    // The booked cost carries the reservation id so the wallet does not count it twice.
    expect(unified.recordCost).toHaveBeenCalledWith(
      expect.any(Number), "daemon", expect.objectContaining({ reservationId: "res_1" }),
    );
    await vi.waitFor(() => { expect(unified.release).toHaveBeenCalledWith("res_1"); });
    expect(unified.release).toHaveBeenCalledTimes(1);
  });

  it("(c) a task's own estimate wins over the configured default, and an agent task reserves on the agent", async () => {
    const mockOrch = createMockOrchestrator();
    const { executor, unified, taskManager } = harness(mockOrch, false);
    executor.enqueue(
      createTestTask(undefined, { id: "task_res_est" as any, agentId: "agent_9", estimatedCostUsd: 1.5 } as any),
      new AbortController().signal, vi.fn(),
    );
    await vi.waitFor(() => { expect(taskManager.complete).toHaveBeenCalled(); }, { timeout: 5000 });
    expect(unified.reserve).toHaveBeenCalledWith(1.5, "agent", "agent_9");
    await vi.waitFor(() => { expect(unified.release).toHaveBeenCalledWith("res_1"); });
  });

  it("(c) released when the run FAILS (thrown) — the keep-alive gate ignores the run's own reservation", async () => {
    const mockOrch = createMockOrchestrator();
    mockOrch.runBackgroundTask.mockRejectedValue(new Error("provider exploded"));
    const executor = new BackgroundExecutor({ orchestrator: mockOrch as any, concurrencyLimit: 1 });
    const unified = createReservingManager();
    executor.setUnifiedBudgetManager(unified as any);
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(), retryTask: vi.fn(),
      listStuckExecuting: vi.fn(() => []), listTasks: vi.fn(() => []), getStatus: vi.fn(() => null),
    };
    executor.setTaskManager(taskManager as any);

    executor.enqueue(createTestTask(undefined, { id: "task_res_fail" as any, origin: "user" }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(unified.release).toHaveBeenCalledWith("res_1"); }, { timeout: 5000 });
    // The real keep-alive ran and asked the wallet on the run's own behalf.
    expect(unified.isGlobalExceeded).toHaveBeenCalledWith({ ignoreReservationId: "res_1" });
    expect(unified.release).toHaveBeenCalledTimes(1);
  });

  it("(c) released when the worker comes back BLOCKED", async () => {
    const orchestrator = {
      runWorkerTask: vi.fn().mockResolvedValue({
        status: "blocked", reason: "blocked:provider_unavailable",
        finalSummary: "", visibleResponse: "", provider: "mock", catalogVersion: "mock:default",
        assignmentVersion: 0, touchedFiles: [], toolTrace: [], verificationResults: [],
        reviewFindings: [], artifacts: [],
      }),
    };
    const { executor, unified } = harness(orchestrator, true);
    executor.enqueue(createTestTask(undefined, { id: "task_res_blocked" as any }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => { expect(unified.release).toHaveBeenCalledWith("res_1"); }, { timeout: 5000 });
    expect(unified.reserve).toHaveBeenCalledTimes(1);
    expect(unified.release).toHaveBeenCalledTimes(1);
  });

  it("(c) a CANCELLED run releases immediately, before the runner unwinds", async () => {
    let settle: (() => void) | undefined;
    const runBackgroundTask = vi.fn(async (_prompt: string, opts: { signal: AbortSignal }) =>
      new Promise<string>((_, reject) => {
        // Unwind only when the test says so — the release must not wait for it.
        opts.signal.addEventListener("abort", () => { settle = () => reject(new Error("aborted")); }, { once: true });
      }));
    const { executor, unified } = harness({ runBackgroundTask }, false);
    const external = new AbortController();
    executor.enqueue(createTestTask(undefined, { id: "task_res_cancel" as any }), external.signal, vi.fn());
    await vi.waitFor(() => expect(runBackgroundTask).toHaveBeenCalledTimes(1), { timeout: 3000 });
    expect(unified.reserve).toHaveBeenCalledTimes(1);
    expect(unified.release).not.toHaveBeenCalled();

    external.abort();
    expect(unified.release).toHaveBeenCalledWith("res_1");

    // The late unwind reaches the finally, which finds nothing left to release.
    settle?.();
    await new Promise((r) => setTimeout(r, 50));
    expect(unified.release).toHaveBeenCalledTimes(1);
  });

  it("#4 legacy unchecked reservation cannot authorize dispatch", async () => {
    vi.useFakeTimers();
    const mockOrch = createMockOrchestrator();
    const { executor, unified, taskManager } = harness(mockOrch, false);
    Object.defineProperty(unified, "reserveIfAffordable", { value: undefined });
    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());
    await vi.advanceTimersByTimeAsync(0);
    expect(taskManager.block).toHaveBeenCalled();
    expect(mockOrch.runBackgroundTask).not.toHaveBeenCalled();
    vi.useRealTimers();
  });

  it("#4 successful reservation dispatches and completes the task", async () => {
    vi.useFakeTimers();
    const mockOrch = createMockOrchestrator();
    const { executor, taskManager } = harness(mockOrch, false);
    executor.enqueue(createTestTask(), new AbortController().signal, vi.fn());
    await vi.advanceTimersByTimeAsync(0);
    expect(mockOrch.runBackgroundTask).toHaveBeenCalledTimes(1);
    expect(taskManager.complete).toHaveBeenCalled();
    vi.useRealTimers();
  });

  it("#4 reservation persistence errors park the task without dispatch", async () => {
    vi.useFakeTimers();
    const mockOrch = createMockOrchestrator();
    const { executor, unified, taskManager } = harness(mockOrch, false);
    unified.reserve.mockImplementation(() => { throw new Error("storage locked"); });
    executor.enqueue(createTestTask(undefined, { id: "task_res_unreserved" as any }), new AbortController().signal, vi.fn());
    await vi.advanceTimersByTimeAsync(0);
    expect(taskManager.block).toHaveBeenCalled();
    expect(mockOrch.runBackgroundTask).not.toHaveBeenCalled();
    expect(taskManager.complete).not.toHaveBeenCalled();
    vi.useRealTimers();
    expect(unified.release).not.toHaveBeenCalled();
  });
});

// tasks-supervisor#1: admission (reserveIfAffordable → canSpend) counts the
// run's estimate and the agent's sub-limit; the keep-alive's isGlobalExceeded()
// counts neither. A capped agent one reservation short of its allowance had
// every start refused while the keep-alive saw an open wallet, so each refusal
// was an ordinary failure: "Auto-retry n/10", then after ~65 minutes "MISSION
// STOPPED — Persistently failing after 10 automatic retries" for a mission that
// never ran. And the refusal returned before the try, so the run's liveness
// listener and monitor episode were never closed.
describe("BackgroundExecutor - a start the wallet refused is a budget wait (tasks-supervisor#1)", () => {
  it("parks on the budget window without spending a failure retry, and closes what the run opened", async () => {
    vi.useFakeTimers();
    try {
      const chatId = "chat-budget-refused";
      let affordable = false;
      const unified = {
        reserveIfAffordable: vi.fn(() => (affordable ? "res_ok" : undefined)),
        canSpend: vi.fn(() => affordable),
        release: vi.fn(),
        recordCost: vi.fn(),
        getTaskReservationUsd: vi.fn(() => 0.25),
        // Under the global limit: the wall is the agent's own allowance.
        isGlobalExceeded: vi.fn(() => false),
      };
      const executor = new BackgroundExecutor({ orchestrator: createMockOrchestrator() as any, concurrencyLimit: 1 });
      executor.setUnifiedBudgetManager(unified as any);
      const monitorLifecycle = { requestStart: vi.fn(), requestEnd: vi.fn(), joinEpisode: vi.fn(), joinEpisodeEnd: vi.fn() };
      executor.setMonitorLifecycle(monitorLifecycle as any);
      const taskManager = {
        updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
        appendTaskNotice: vi.fn(), retryTask: vi.fn(() => null), touch: vi.fn(),
        listStuckExecuting: vi.fn(() => []), listTasks: vi.fn(() => []), getStatus: vi.fn(() => null),
      };
      executor.setTaskManager(taskManager as any);

      const task = createTestTask(undefined, {
        id: "task_refused" as any, chatId, origin: "user", agentId: "agent_capped",
      } as any);
      executor.enqueue(task, new AbortController().signal, vi.fn());
      await vi.advanceTimersByTimeAsync(0);

      expect(unified.reserveIfAffordable).toHaveBeenCalledWith(0.25, "agent", "agent_capped");
      const blocks = taskManager.block.mock.calls.map((c) => String(c[1]));
      // Not charged to the failure budget…
      expect(blocks.filter((b) => /Auto-retry \d+\/\d+/.test(b))).toEqual([]);
      // …but parked as the wait it is, in the text the boot re-arm reads.
      expect(blocks.at(-1)).toContain("Mission parked on the budget window");
      expect(blocks.at(-1)).toContain("(the budget window re-opens on its own)");
      // The run never started, and what it opened is closed.
      expect(monitorLifecycle.requestEnd).toHaveBeenCalledWith(chatId, true);
      notifyTaskLiveness(chatId);
      expect(taskManager.touch).not.toHaveBeenCalled();

      // A failure retry fires at 30 s; a budget wait does not.
      await vi.advanceTimersByTimeAsync(5 * 60_000);
      expect(taskManager.retryTask).not.toHaveBeenCalled();
      // The hourly re-check asks admission's question, not the global total
      // alone: the agent is still capped, so the mission stays parked.
      await vi.advanceTimersByTimeAsync(60 * 60_000);
      expect(taskManager.retryTask).not.toHaveBeenCalled();
      expect(
        taskManager.appendTaskNotice.mock.calls.filter((c) => /Persistently failing/.test(String(c[1]))),
      ).toEqual([]);

      // The allowance drains: the mission goes back in.
      affordable = true;
      await vi.advanceTimersByTimeAsync(60 * 60_000);
      expect(taskManager.retryTask).toHaveBeenCalledWith("task_refused");
    } finally {
      vi.useRealTimers();
    }
  });
});

// ── Round 10 #4: a narrative carries the conversation it belongs to ──
//
// progress:narrative names only a nodeId, and its text is the request reworded
// (buildGoalNarrativeFeedback(tree, task.prompt)). The monitor bridge could
// therefore deliver it to the right portal profile only while it still
// remembered which board that node was on — and a large DAG made it forget, at
// which point the frame went to EVERY profile. The scope travels with the frame.
describe("BackgroundExecutor goal narrative attribution (round 10 #4)", () => {
  /** emitGoalNarrative on a bare instance: the method under test needs only the bus. */
  function emit(task: Task, tree: GoalTree) {
    const bus = { emit: vi.fn() };
    const executor = Object.create(BackgroundExecutor.prototype) as BackgroundExecutor;
    (executor as unknown as { workspaceBus: unknown }).workspaceBus = bus;
    (executor as unknown as { emitGoalNarrative: (t: Task, g: GoalTree, n?: string) => void }).emitGoalNarrative(
      task,
      tree,
      "node-7",
    );
    expect(bus.emit).toHaveBeenCalledTimes(1);
    expect(bus.emit.mock.calls[0]?.[0]).toBe("progress:narrative");
    return bus.emit.mock.calls[0]?.[1] as Record<string, unknown>;
  }

  it("stamps the conversation scope the board was emitted under", () => {
    const tree = buildTestGoalTree();
    const payload = emit(
      createTestTask(tree, { chatId: "chat-1", conversationId: "profile-A" }),
      tree,
    );
    expect(payload["conversationId"]).toBe("profile-A");
    expect(payload["nodeId"]).toBe("node-7");
    expect(typeof payload["narrative"]).toBe("string");
  });

  it("uses the chatId when the task names no conversation, and the monitorScope when it joins a parent episode", () => {
    const tree = buildTestGoalTree();
    expect(emit(createTestTask(tree, { chatId: "chat-1" }), tree)["conversationId"]).toBe("chat-1");
    expect(
      emit(createTestTask(tree, { chatId: "chat-1", conversationId: "profile-A", monitorScope: "parent-scope" }), tree)[
        "conversationId"
      ],
    ).toBe("parent-scope");
  });
});

// The goal board the executor draws on the canvas quotes the request: the
// summary note is goalTree.taskDescription plus its narrative, each node card
// is a node's task, and a failure adds the error. Those canvas:agent_draw
// frames named no scope, so the monitor bridge stamped no origin and every
// portal identity got another's board, the way the supervisor's own canvas
// frames did before a49f58bc.
describe("BackgroundExecutor goal board canvas stays with its portal identity", () => {
  const A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const B = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

  /** A portal socket whose session_init proves `profileId`; returns what it was sent. */
  function connectProfile(channel: WebChannel, profileId: string): Array<Record<string, unknown>> {
    const sent: Array<Record<string, unknown>> = [];
    const handlers = new Map<string, (payload?: Buffer) => void>();
    const socket = {
      readyState: 1,
      send: (payload: string) => { sent.push(JSON.parse(payload) as Record<string, unknown>); },
      close: () => { socket.readyState = 3; handlers.get("close")?.(); },
      terminate: () => { socket.readyState = 3; handlers.get("close")?.(); },
      ping: () => {},
      on: (event: string, handler: (payload?: Buffer) => void) => { handlers.set(event, handler); },
    };
    (channel as unknown as { handleWsConnection: (ws: unknown) => void }).handleWsConnection(socket);
    const identity = (channel as unknown as {
      identityStore: { issue: (id?: string) => { profileId: string; profileToken: string } };
    }).identityStore.issue(profileId);
    handlers.get("message")?.(Buffer.from(JSON.stringify({
      type: "session_init", profileId: identity.profileId, profileToken: identity.profileToken,
    })));
    return sent;
  }

  function secretGoalTree(): GoalTree {
    const tree = buildTestGoalTree();
    tree.taskDescription = "Rotate the secret payment key";
    const [, first, second] = [...tree.nodes.values()];
    first!.task = "Revoke the secret key in StoreManager";
    second!.task = "Ship the secret patch";
    return tree;
  }

  async function runWithPortal(
    mockOrch: ReturnType<typeof createMockOrchestrator>,
    task: Task,
    settled: (taskManager: { complete: ReturnType<typeof vi.fn>; fail: ReturnType<typeof vi.fn> }) => void,
  ) {
    const channel = new WebChannel();
    const bus = createWorkspaceBus();
    const bridge = createMonitorBridge(bus, (message) => channel.broadcastRaw(message));
    bridge.start();
    const alice = connectProfile(channel, A);
    const bob = connectProfile(channel, B);
    try {
      const executor = new BackgroundExecutor({
        orchestrator: mockOrch as any,
        decomposer: createMockDecomposer() as any,
        goalStorage: createMockGoalStorage() as any,
        workspaceBus: bus,
      });
      const taskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
      executor.setTaskManager(taskManager as any);
      executor.enqueue(task, new AbortController().signal, vi.fn());
      await vi.waitFor(() => settled(taskManager), { timeout: 5000 });
      await executor.shutdown();
      return {
        aliceCanvas: JSON.stringify(alice.filter((m) => m.type === "canvas:agent_draw")),
        bobCanvas: bob.filter((m) => m.type === "canvas:agent_draw"),
        bobSees: JSON.stringify(bob),
      };
    } finally {
      bridge.stop();
      await channel.disconnect();
    }
  }

  it("draws the board and its completion for the owner only", async () => {
    const mockOrch = createMockOrchestrator();
    const goalTree = secretGoalTree();
    mockOrch.evaluateSupervisorAdmission.mockImplementation(async (params: { onGoalDecomposed?: (t: GoalTree) => void }) => {
      params.onGoalDecomposed?.(goalTree);
      return {
        path: "supervisor",
        reason: "eligible",
        result: {
          success: true, partial: false, output: "done", totalNodes: 2, succeeded: 2, failed: 0, skipped: 0,
          totalCost: 0, totalDuration: 0, nodeResults: [],
        },
      };
    });

    const seen = await runWithPortal(
      mockOrch,
      createTestTask(goalTree, { chatId: "chat-alice", conversationId: A }),
      (tm) => expect(tm.complete).toHaveBeenCalled(),
    );

    expect(seen.aliceCanvas).toContain("Rotate the secret payment key");
    expect(seen.aliceCanvas).toContain("Ship the secret patch");
    expect(seen.aliceCanvas).toContain("Status: completed");
    expect(seen.bobCanvas).toHaveLength(0);
    expect(seen.bobSees).not.toContain("secret");
  });

  it("draws a failed board for the owner only", async () => {
    const mockOrch = createMockOrchestrator();
    mockOrch.runBackgroundTask.mockRejectedValue(new Error("the secret vault refused the key"));
    const goalTree = secretGoalTree();

    const seen = await runWithPortal(
      mockOrch,
      createTestTask(goalTree, { chatId: "chat-alice", conversationId: A }),
      (tm) => expect(tm.fail).toHaveBeenCalled(),
    );

    expect(seen.aliceCanvas).toContain("Blocked: the secret vault refused the key");
    expect(seen.bobCanvas).toHaveLength(0);
    expect(seen.bobSees).not.toContain("secret");
  });
});

// TSK-4 / TSK-5: once the run has returned, what follows (task lease commit,
// release, milestone integration, the one terminal) is SETTLEMENT. Neither the
// inactivity watchdog nor the lost-workspace reaper may turn a delivered run
// into a withheld or failed one there.
describe("BackgroundExecutor - the settle phase is not part of the run", () => {
  function settleExecutor(lease: Record<string, unknown>, extra: Record<string, unknown> = {}) {
    const mockOrch = createMockOrchestrator();
    mockOrch.evaluateSupervisorAdmission.mockResolvedValue({ path: "direct_worker", reason: "fallback" });
    const executor = new BackgroundExecutor({
      orchestrator: mockOrch as any,
      decomposer: createMockDecomposer() as any,
      goalStorage: createMockGoalStorage() as any,
      daemonEventBus: createMockDaemonEventBus() as any,
      workspaceLeaseManager: { acquireLease: vi.fn().mockResolvedValue(lease) } as any,
      ...extra,
    });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      getStatus: vi.fn().mockReturnValue(null), listTasks: vi.fn().mockReturnValue([]),
    };
    executor.setTaskManager(taskManager as any);
    return { executor, taskManager };
  }

  it("records the completion when publication outlasts the inactivity window (TSK-5)", async () => {
    const commit = vi.fn(async () => {
      await new Promise((resolve) => setTimeout(resolve, 400));
      return { written: ["Assets/A.cs"], conflicts: [] };
    });
    const { executor, taskManager } = settleExecutor(
      { id: "lease-slow", path: "/tmp/lease-slow", commit, release: vi.fn().mockResolvedValue(undefined) },
      { taskInactivityTimeoutMs: 120 },
    );
    const task = createTestTask(buildTestGoalTree());
    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => { expect(taskManager.complete).toHaveBeenCalledWith(task.id, "task done"); }, { timeout: 3000 });
    expect(commit).toHaveBeenCalledTimes(1);
    expect(taskManager.block).not.toHaveBeenCalled();
    expect(taskManager.fail).not.toHaveBeenCalled();
  });

  it("the lost-workspace reaper does not reap a run whose lease it just released (TSK-4)", async () => {
    const leaseDir = mkdtempSync(join(os.tmpdir(), "settle-lease-"));
    let reap: () => void = () => undefined;
    const release = vi.fn(async () => {
      rmSync(leaseDir, { recursive: true, force: true });
      // A reaper tick that lands after the directory is gone and before the
      // terminal is recorded (e.g. while integration waits on the write lock).
      reap();
    });
    const { executor, taskManager } = settleExecutor({
      id: "lease-reaped", path: leaseDir, release,
      commit: vi.fn().mockResolvedValue({ written: ["Assets/A.cs"], conflicts: [] }),
    });
    reap = () => (executor as unknown as { reapLostWorkspaces(): void }).reapLostWorkspaces();
    const task = createTestTask(buildTestGoalTree());
    executor.enqueue(task, new AbortController().signal, vi.fn());

    await vi.waitFor(() => { expect(taskManager.complete).toHaveBeenCalledWith(task.id, "task done"); }, { timeout: 3000 });
    expect(release).toHaveBeenCalledTimes(1);
    expect(taskManager.fail).not.toHaveBeenCalled();
  });
});

// tasks-supervisor#4: per-node workspaces are the production default whenever
// a lease manager exists, and each node's lease is watched under its run id
// `${task.id}:${node.id}`. The reaper looked that key up in `inflight` (keyed
// by task id), aborted nothing, called fail() on an id no row carries, and
// forgot the path — the node flailed on against the vanished worktree until
// its node budget ran out, while the log said it had been reaped.
describe("BackgroundExecutor - the lost-workspace reaper stops a supervisor node (tasks-supervisor#4)", () => {
  it("aborts the node whose own worktree vanished, settles it failed, and fails no task by the node's run id", async () => {
    const leaseDir = mkdtempSync(join(os.tmpdir(), "node-lease-lost-"));
    let nodeSignal: AbortSignal | undefined;
    const runWorkerTask = vi.fn((req: { signal: AbortSignal }) => new Promise((resolve) => {
      nodeSignal = req.signal;
      // A node working against a deleted directory never ends on its own. On
      // the abort it answers as the V2 runner does: whatever the signal's
      // reason, the run reads it as a benign user-cancel and keeps
      // "completed" (stoppedStatus, supervisor-node mode).
      req.signal.addEventListener("abort", () => resolve({
        status: "completed", reason: "user-cancel",
        finalSummary: "Task completed.", visibleResponse: "Task completed.", provider: "mock",
        catalogVersion: "mock:default", assignmentVersion: 0, touchedFiles: ["Assets/LevelSelect.cs"],
        toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [],
      }), { once: true });
    }));
    const workerOrchestrator = { runWorkerTask } as any;
    const executor = new BackgroundExecutor({
      orchestrator: workerOrchestrator,
      workspaceLeaseManager: {
        acquireLease: vi.fn().mockResolvedValue({
          id: "lease-node", path: leaseDir,
          commit: vi.fn().mockResolvedValue({ written: [], conflicts: [] }),
          release: vi.fn().mockResolvedValue(undefined),
        }),
      } as any,
    });
    const taskManager = {
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      appendTaskNotice: vi.fn(), retryTask: vi.fn(),
      getStatus: vi.fn(() => null), listTasks: vi.fn(() => []), listStuckExecuting: vi.fn(() => []),
    };
    executor.setTaskManager(taskManager as any);
    const supervisorSignal = new AbortController().signal;

    try {
      const run = executor.runWorkerEnvelope(workerOrchestrator, {
        mode: "delegated", prompt: "Build the level select screen", signal: supervisorSignal,
        onProgress: vi.fn(), chatId: "chat-node", taskRunId: "task_x:node_y", channelType: "cli",
        supervisorMode: "off",
      });
      await vi.waitFor(() => expect(runWorkerTask).toHaveBeenCalledTimes(1), { timeout: 3000 });

      rmSync(leaseDir, { recursive: true, force: true });
      (executor as unknown as { reapLostWorkspaces(): void }).reapLostWorkspaces();

      const settled = await Promise.race([
        run.then(() => "settled"),
        new Promise((resolve) => setTimeout(() => resolve("still running"), 1_000)),
      ]);
      expect(settled).toBe("settled");
      expect(nodeSignal?.aborted).toBe(true);
      expect(String((nodeSignal?.reason as Error)?.message)).toContain("workspace directory is gone");
      // The worker's own "completed" is not the node's outcome: it was
      // stopped half-way and its worktree is gone (the empty commit there is
      // not a publication).
      const { workerResult, output } = await run;
      expect(workerResult?.status).toBe("failed");
      expect(workerResult?.reason).toContain("workspace directory is gone");
      expect(output).toContain("workspace directory is gone");
      // The node is stopped, not its supervisor run, and no terminal is
      // written for an id that matches no task row.
      expect(supervisorSignal.aborted).toBe(false);
      expect(taskManager.fail).not.toHaveBeenCalled();
    } finally {
      rmSync(leaseDir, { recursive: true, force: true });
    }
  });

  it("leaves a node its supervisor cancelled to the supervisor, even when the reaper also fires", async () => {
    const leaseDir = mkdtempSync(join(os.tmpdir(), "node-lease-cancelled-"));
    const runWorkerTask = vi.fn((req: { signal: AbortSignal }) => new Promise((resolve) => {
      req.signal.addEventListener("abort", () => resolve({
        status: "completed", reason: "user-cancel",
        finalSummary: "", visibleResponse: "", provider: "mock", catalogVersion: "mock:default",
        assignmentVersion: 0, touchedFiles: [], toolTrace: [], verificationResults: [],
        reviewFindings: [], artifacts: [],
      }), { once: true });
    }));
    const workerOrchestrator = { runWorkerTask } as any;
    const executor = new BackgroundExecutor({
      orchestrator: workerOrchestrator,
      workspaceLeaseManager: {
        acquireLease: vi.fn().mockResolvedValue({
          id: "lease-node", path: leaseDir,
          commit: vi.fn().mockResolvedValue({ written: [], conflicts: [] }),
          release: vi.fn().mockResolvedValue(undefined),
        }),
      } as any,
    });
    executor.setTaskManager({
      updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn(),
      getStatus: vi.fn(() => null), listTasks: vi.fn(() => []), listStuckExecuting: vi.fn(() => []),
    } as any);
    const supervisor = new AbortController();

    try {
      const run = executor.runWorkerEnvelope(workerOrchestrator, {
        mode: "delegated", prompt: "Build the level select screen", signal: supervisor.signal,
        onProgress: vi.fn(), chatId: "chat-node", taskRunId: "task_x:node_z", channelType: "cli",
        supervisorMode: "off",
      });
      await vi.waitFor(() => expect(runWorkerTask).toHaveBeenCalledTimes(1), { timeout: 3000 });

      supervisor.abort(new Error("first success satisfied"));
      rmSync(leaseDir, { recursive: true, force: true });
      (executor as unknown as { reapLostWorkspaces(): void }).reapLostWorkspaces();

      const { workerResult, output } = await run;
      expect(workerResult?.status).toBe("completed");
      expect(workerResult?.reason).toBe("user-cancel");
      expect(output).not.toContain("RUN STOPPED");
    } finally {
      rmSync(leaseDir, { recursive: true, force: true });
    }
  });
});

// TSK-22: the reaper interval was a local nobody could clear, and keep-alive /
// re-arm timers were never tracked, so they outlived shutdown() and fired into
// a closed TaskStorage.
describe("BackgroundExecutor - shutdown clears its timers", () => {
  it("leaves no timer behind after shutdown()", async () => {
    vi.useFakeTimers();
    try {
      const executor = new BackgroundExecutor({ orchestrator: createMockOrchestrator() as any });
      executor.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);
      expect(vi.getTimerCount()).toBeGreaterThan(0);

      await executor.shutdown();

      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });
});

// A campaign worker's conformance guard found its design document by itself,
// the largest markdown under docs/: another game's GDD in a project holding
// one (review campaign-text-only P2). The executor now runs a campaign task
// inside its campaign's GDD; the guard of every run the task starts (the
// direct worker, each supervisor node, a delegate) reads it from there.
describe("BackgroundExecutor - a campaign task's runs are held to its GDD", () => {
  it("runs the campaign task inside its GDD, and a task submitted from inside it inside none", async () => {
    const seen = new Map<string, unknown>();
    let executor!: BackgroundExecutor;
    const orchestrator = {
      evaluateSupervisorAdmission: vi.fn(async (opts: { taskRunId?: string }) => {
        seen.set(`admission ${opts.taskRunId}`, currentRunDesignDoc());
        return { path: "direct_worker", reason: "low_complexity" };
      }),
      runBackgroundTask: vi.fn(async (_prompt: string, opts: { taskRunId?: string }) => {
        seen.set(`run ${opts.taskRunId}`, currentRunDesignDoc());
        if (opts.taskRunId === "task_campaign") {
          // Started from inside the campaign task's own run, as a retry is.
          executor.enqueue(
            createTestTask(undefined, { id: "task_plain" as any, chatId: "chat2" }),
            new AbortController().signal,
            vi.fn(),
          );
        }
        return "done";
      }),
    };
    executor = new BackgroundExecutor({ orchestrator: orchestrator as any, concurrencyLimit: 2 });
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);
    executor.setCampaignDesignDocs((campaignId) => (campaignId === "cmp_1" ? { text: "# This game's GDD" } : {}));

    executor.enqueue(
      createTestTask(undefined, { id: "task_campaign" as any, campaignId: "cmp_1" }),
      new AbortController().signal,
      vi.fn(),
    );
    await vi.waitFor(() => expect(mockTaskManager.complete).toHaveBeenCalledTimes(2), { timeout: 5000 });

    expect(Object.fromEntries(seen)).toEqual({
      "admission task_campaign": { text: "# This game's GDD" },
      "run task_campaign": { text: "# This game's GDD" },
      "admission task_plain": undefined,
      "run task_plain": undefined,
    });
  });

  it("a campaign it cannot look up leaves the run to find its document", async () => {
    const docs: unknown[] = [];
    const orchestrator = {
      runBackgroundTask: vi.fn(async () => {
        docs.push(currentRunDesignDoc());
        return "done";
      }),
    };
    const executor = new BackgroundExecutor({ orchestrator: orchestrator as any });
    const mockTaskManager = { updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() };
    executor.setTaskManager(mockTaskManager as any);
    executor.setCampaignDesignDocs(() => {
      throw new Error("campaigns.db is closed");
    });

    executor.enqueue(createTestTask(undefined, { campaignId: "cmp_1" }), new AbortController().signal, vi.fn());
    await vi.waitFor(() => expect(mockTaskManager.complete).toHaveBeenCalledTimes(1), { timeout: 5000 });
    expect(docs).toEqual([undefined]);
  });
});

describe("BackgroundExecutor - whose conversation a run is", () => {
  it.each<[string, Partial<Task>, boolean | undefined]>([
    ["a chat message's", {}, undefined],
    ["a campaign's", { campaignId: "campaign_1" }, true],
    ["an agent's", { agentId: "agent_1" }, true],
    ["the daemon's", { origin: "daemon" }, true],
  ])("marks %s run", async (_whose, fields, unattended) => {
    const orchestrator = createMockOrchestrator();
    let seen: ReturnType<typeof runProvenance> = null;
    orchestrator.runBackgroundTask.mockImplementation(async () => {
      seen = runProvenance();
      return "task done";
    });
    const executor = new BackgroundExecutor({
      orchestrator: orchestrator as any,
      decomposer: undefined,
      aiProvider: undefined,
      channel: undefined,
    });
    executor.setTaskManager({ updateStatus: vi.fn(), complete: vi.fn(), fail: vi.fn(), block: vi.fn() } as any);

    executor.enqueue(createTestTask(undefined, fields), new AbortController().signal, vi.fn());

    await vi.waitFor(() => expect(seen).not.toBeNull(), { timeout: 5000 });
    expect(seen).toMatchObject({ runId: "task_test123" });
    expect((seen as { unattended?: boolean } | null)?.unattended).toBe(unattended);
  });
});
