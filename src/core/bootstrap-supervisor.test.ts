import { describe, expect, it, vi } from "vitest";
import { createSupervisorExecuteNodeBridge, initializeWorkspaceRuntime } from "./bootstrap.js";
import { estimateCostWithCache } from "../budget/cost-model.js";
import { describeStoppedPlan } from "../supervisor/stopped-plan-summary.js";
import { summariseNodeOutcomes } from "../tasks/node-outcome-summary.js";
import { getResilienceMessage } from "../agents/resilience-messages.js";

describe("createSupervisorExecuteNodeBridge", () => {
  it("carries the worker's tool evidence into NodeResult.toolResults (red run → red verdict)", async () => {
    // Audited 2026-09-02: every production NodeResult had `toolResults: []`,
    // so deriveTestVerdict read empty evidence and a supervised sprint whose
    // Unity node printed a failing suite produced NO mechanical verdict.
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "sprint complete",
      workerResult: {
        status: "completed",
        toolTrace: [
          { toolName: "unity_playmode_verify", success: true, summary: "PlayMode verification FAILED — 3 of 40 tests failed", timestamp: 0 },
        ],
      },
    });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      workspaceBus: { emit: vi.fn() } as any,
      defaultChannelType: "cli",
    });

    const result = await bridge(
      { id: "node-1", task: "Run the suite", assignedProvider: "claude", assignedModel: "sonnet" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );

    expect(result.toolResults).toHaveLength(1);
    expect(result.toolResults[0]!.content).toContain("3 of 40 tests failed");
    const { deriveTestVerdict } = await import("../tasks/test-verdict.js");
    // The tool's identity travels in the metadata now (Codex 2026-09-11 B#6): the
    // verdict is derived only from tools that can run tests.
    expect(result.toolResults[0]!.metadata).toMatchObject({ toolName: "unity_playmode_verify" });
    expect(deriveTestVerdict(result.toolResults.map((tr) => ({
      content: String(tr.content),
      isError: tr.isError,
      toolName: typeof tr.metadata?.["toolName"] === "string" ? (tr.metadata["toolName"] as string) : undefined,
    }))).testsGreen).toBe(false);
  });

  // ACR-9: the node's run opens with the slice the brain carved for it, not the whole headroom.
  it("hands the node's budget slice to the worker run", async () => {
    const runWorkerEnvelope = vi.fn().mockResolvedValue({ output: "done", workerResult: { status: "completed", toolTrace: [] } });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      defaultChannelType: "cli",
    });
    const nodeBudget = { slice: { outputTokens: 1000, costUsd: 0.25 }, parent: {} } as any;

    await bridge(
      { id: "node-1", task: "Build the board", assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent", nodeBudget } as any,
      new AbortController().signal,
    );

    expect(runWorkerEnvelope.mock.calls[0]![1].childBudget).toBe(nodeBudget);
  });

  it("tells the worker which named tools this run does not have, and what it does (Codex 2026-09-12 R#1)", async () => {
    const runWorkerEnvelope = vi.fn().mockResolvedValue({ output: "done", workerResult: { status: "completed", toolTrace: [] } });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {
        toolOfferedNow: (name: string) =>
          name === "unity_create_scene"
            ? { offered: false, reason: "the Unity bridge is not connected" }
            : { offered: true },
        offeredToolNames: () => ["unity_scene_build", "unity_scene_analyze", "file_write", "unity_verify_change"],
      } as any,
      defaultChannelType: "cli",
    });

    await bridge(
      { id: "node-1", task: "Run unity_create_scene for the kitchen and verify with unity_verify_change.", assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );

    const prompt = String(runWorkerEnvelope.mock.calls[0]![1].prompt);
    expect(prompt).toContain("TOOLS THIS RUN DOES NOT HAVE");
    expect(prompt).toContain("unity_create_scene: the Unity bridge is not connected");
    // The headless equivalents it DOES have, chosen by the worker, not by us.
    expect(prompt).toContain("unity_scene_build");
    expect(prompt).toContain("unity_scene_analyze");
    // A tool it does have is not advertised as missing.
    expect(prompt).not.toContain("unity_verify_change: ");
  });

  it("does not fail a node for a tool this run was never offered (Codex 2026-09-12 R#1)", async () => {
    // Measured live 2026-09-12 11:22: the Unity Editor was not running, so 76
    // bridge-gated tools were hidden from agents — and a node whose plan said
    // "run unity_create_scene" was rejected for not calling it, eight rounds
    // running, until the mission's retry budget was gone. Nobody could have
    // passed that gate.
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "the recipe catalogue is written and compiles",
      workerResult: { status: "completed", toolTrace: [{ toolName: "unity_verify_change", success: true, summary: "compiled", timestamp: 0 }] },
    });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {
        toolOfferedNow: (name: string) =>
          name === "unity_create_scene"
            ? { offered: false, reason: "the Unity bridge is not connected" }
            : { offered: true },
      } as any,
      defaultChannelType: "cli",
    });

    const offered = await bridge(
      { id: "node-1", task: "Write the recipe catalogue, then run unity_create_scene for the kitchen.", assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );

    // Named as a gap, in the report, instead of failing forever…
    expect(offered.status).toBe("ok");
    expect(offered.output).toContain("EVIDENCE UNAVAILABLE — no tool for it in this run");
    expect(offered.output).toContain("unity_create_scene");
    expect(offered.output).toContain("NOT done");

    // …while a tool the run COULD have called is still demanded.
    const withdrawn = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: { toolOfferedNow: () => ({ offered: true }) } as any,
      defaultChannelType: "cli",
    });
    const rejected = await withdrawn(
      { id: "node-2", task: "Write the recipe catalogue, then run unity_create_scene for the kitchen.", assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );
    expect(rejected.status).toBe("failed");
    expect(rejected.output).toContain("REQUIRED EVIDENCE MISSING");
  });

  it("every node prompt carries the scope directive, after the task and before the time budget (measured 2026-09-09: a measure node spent 25 min on unrelated reads and writes)", async () => {
    const runWorkerEnvelope = vi.fn().mockResolvedValue({ output: "done", workerResult: { status: "completed", toolTrace: [] } });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      workspaceBus: { emit: vi.fn() } as any,
      defaultChannelType: "cli",
    });
    await bridge(
      { id: "node-3", task: "Run unity_delivery_measure and output the list", dependsOn: [], timeBudgetNotice: "Time budget: 60 minutes." } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );
    const prompt = String(runWorkerEnvelope.mock.calls[0]?.[1]?.prompt);
    const task = prompt.indexOf("Run unity_delivery_measure and output the list");
    const scope = prompt.indexOf("## Scope of this node");
    const budget = prompt.indexOf("Time budget: 60 minutes.");
    expect(task).toBeGreaterThanOrEqual(0);
    expect(scope).toBeGreaterThan(task);
    expect(budget).toBeGreaterThan(scope);
    expect(prompt).toContain("Do exactly what this node says and nothing else");
  });

  it("a NodeResult tool row keeps the provider's real tool-call id", async () => {
    // Audited 2026-09-02: the bridge fabricated `trace-0`, `trace-1`… because
    // WorkerToolTrace carried no id. A fabricated id names nothing — it cannot
    // be matched against the transcript's tool_use blocks or the monitor — so
    // a red row could not be traced back to the call that produced it. The
    // fallback stays only for a trace that genuinely had no id.
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "sprint complete",
      workerResult: {
        status: "completed",
        toolTrace: [
          { toolName: "unity_playmode_verify", toolCallId: "toolu_01XYZ", success: false, summary: "3 of 40 tests failed", timestamp: 0 },
          { toolName: "file_read", success: true, summary: "read", timestamp: 0 },
        ],
      },
    });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      workspaceBus: { emit: vi.fn() } as any,
      defaultChannelType: "cli",
    });

    const result = await bridge(
      { id: "node-2", task: "Run the suite" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );

    expect(result.toolResults[0]!.toolCallId).toBe("toolu_01XYZ");
    expect(result.toolResults[1]!.toolCallId).toBe("trace-1");
  });

  it("per-node workspaces: the node is handed NO lease so runWorkerEnvelope mints its own worktree", async () => {
    // A node that shares the task lease cannot run beside a sibling (one
    // worktree, no lock). With nodeWorkspaces "per-node" the bridge withholds
    // the task lease and the executor's fallback takes a git worktree off the
    // project root — a lease of its own, committed under the project write lock.
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "done",
      workerResult: { status: "completed", toolTrace: [] },
    });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      defaultChannelType: "cli",
    });
    await bridge(
      { id: "node-1", task: "Build the board", assignedProvider: "p", assignedModel: "m" } as any,
      {
        chatId: "chat-1",
        taskRunId: "taskrun_parent",
        workspaceLease: { id: "lease-parent", path: "/tmp/parent-workspace" },
        nodeWorkspaces: "per-node",
      } as any,
      new AbortController().signal,
    );
    const envelope = runWorkerEnvelope.mock.calls[0]?.[1] as Record<string, unknown>;
    expect(envelope.workspaceLease, "the shared task lease reached the node").toBeUndefined();
    // Never "no lease at all": the envelope must not carry the real-tree policy.
    expect(envelope.workspacePolicy).toBeUndefined();
  });

  it("a completed node without the tool evidence its task named is failed, not approved (2026-09-10)", async () => {
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "Driver registered; play-through passes.",
      workerResult: { status: "completed", toolTrace: [{ toolName: "unity_verify_change", success: true, summary: "ok" }, { toolName: "unity_playthrough", success: false, summary: "PLAY-THROUGH FAILED" }] },
    });
    const bridge = createSupervisorExecuteNodeBridge({ backgroundExecutor: { runWorkerEnvelope } as any, orchestrator: {} as any, defaultChannelType: "cli" });
    const result = await bridge(
      { id: "node-1", task: "Register the driver, then run unity_playthrough and report its verdict VERBATIM.", assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );
    expect(result.status).toBe("failed");
    expect(result.output).toContain("REQUIRED EVIDENCE MISSING: the task says run unity_playthrough; 1 run(s), none ok");
    expect(result.output).toContain("Worker report: Driver registered");

    runWorkerEnvelope.mockResolvedValueOnce({
      output: "done",
      workerResult: { status: "completed", toolTrace: [{ toolName: "unity_playthrough", success: true, summary: "PLAY-THROUGH OK" }] },
    });
    const ok = await bridge(
      { id: "node-2", task: "Then run unity_playthrough and report.", assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );
    expect(ok.status).toBe("ok");
  });

  it("derives child workspace context and remaps blocked workers", async () => {
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "Need user input",
      workerResult: {
        status: "blocked",
        reason: "Need user input",
      },
    });

    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: {
        runWorkerEnvelope,
      } as any,
      orchestrator: {} as any,
      workspaceBus: {
        emit: vi.fn(),
      } as any,
      defaultChannelType: "cli",
    });

    const result = await bridge(
      {
        id: "node-1",
        task: "Inspect screenshot",
        assignedProvider: "claude",
        assignedModel: "sonnet",
      } as any,
      {
        chatId: "chat-1",
        taskRunId: "taskrun_parent",
        userContent: [
          { type: "text", text: "Inspect screenshot" },
          {
            type: "image",
            source: { type: "base64", media_type: "image/png", data: "cG5n" },
          },
        ],
        workspaceLease: {
          id: "lease-parent",
          path: "/tmp/parent-workspace",
        },
      } as any,
      new AbortController().signal,
    );

    expect(runWorkerEnvelope).toHaveBeenCalledWith(
      expect.anything(),
      expect.objectContaining({
        mode: "delegated",
        prompt: expect.stringMatching(/^Inspect screenshot\n\n## Scope of this node/),
        chatId: "chat-1",
        channelType: "cli",
        taskRunId: "taskrun_parent:node-1",
        assignedProvider: "claude",
        assignedModel: "sonnet",
        userContent: expect.any(Array),
        workspaceLease: expect.objectContaining({
          id: "lease-parent",
          path: "/tmp/parent-workspace",
        }),
        signal: expect.any(AbortSignal),
        supervisorMode: "off",
      }),
    );
    expect(result).toMatchObject({
      nodeId: "node-1",
      status: "failed",
      output: "Need user input",
      blockedReason: "Need user input",
    });
  });

  it("stamps the parent goal's monitorScope onto the worker envelope (the run's whole-goal rollup scope)", async () => {
    // Producer-side proof that monitorScope is wired (no longer a write-only sink): the supervisor
    // bridge stamps the ORIGINATING request's resolveConversationScope onto the worker envelope —
    // the SAME scope the supervisor uses for its own dag_init/task_update. The downstream consumer
    // lives in Orchestrator.runBackgroundTask (joinEpisode/joinEpisodeEnd), gated exactly like
    // executeTask/processMessage on `monitorScope !== own conversationScope`.
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "done",
      workerResult: { status: "completed", finalSummary: "done", touchedFiles: [] },
    });

    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      workspaceBus: { emit: vi.fn() } as any,
      defaultChannelType: "cli",
    });

    // Parent request carries a distinct conversationId so the parent scope is that conversationId
    // (resolveConversationScope prefers conversationId over chatId) — proving the stamp is the
    // ORIGINATING request's scope, never a coarser/shared value or the worker's bare chatId.
    await bridge(
      { id: "node-9", task: "Sub-goal A" } as any,
      {
        chatId: "parent-chat",
        conversationId: "parent-conversation",
        taskRunId: "taskrun_parent",
      } as any,
      new AbortController().signal,
    );

    const envelope = runWorkerEnvelope.mock.calls[0]?.[1];
    // The parent scope (the conversationId) is stamped — NOT undefined (dormant) and NOT the
    // worker's bare chatId.
    expect(envelope.monitorScope).toBe("parent-conversation");
    // The bridge forwards the parent's identity verbatim, so the worker runs UNDER the parent's
    // own scope. The consumer therefore sees `monitorScope === own conversationScope` and
    // correctly SUPPRESSES a simple-card join — the supervisor already represents this sub-goal
    // as a DAG node, so the whole goal stays ONE monitor conversation without a stray card.
    expect(envelope.chatId).toBe("parent-chat");
    expect(envelope.conversationId).toBe("parent-conversation");
  });

  // audited 2026-09-02: every return path hardcoded cost: 0 while usage went only
  // to context.onUsage, so the supervisor's verification budget (a pct of node
  // cost) was always 0 -> POSITIVE_INFINITY, the cap the config names never
  // applied, and supervisor:complete told the dashboard the run cost $0.0000.
  it("stamps the node's real cost from the usage it forwarded", async () => {
    const usageA = { provider: "claude", inputTokens: 1000, outputTokens: 500 };
    const usageB = { provider: "claude", inputTokens: 200, outputTokens: 100, cacheReadInputTokens: 100 };
    const runWorkerEnvelope = vi.fn().mockImplementation(async (_orch: unknown, params: any) => {
      params.onUsage?.(usageA);
      params.onUsage?.(usageB);
      return {
        output: "done",
        workerResult: { status: "completed", finalSummary: "done", touchedFiles: [] },
      };
    });
    const parentOnUsage = vi.fn();

    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      workspaceBus: { emit: vi.fn() } as any,
      defaultChannelType: "cli",
    });

    const result = await bridge(
      { id: "node-3", task: "Sub-goal C", assignedProvider: "claude" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent", onUsage: parentOnUsage } as any,
      new AbortController().signal,
    );

    const expected = estimateCostWithCache(usageA, "claude") + estimateCostWithCache(usageB, "claude");
    expect(expected).toBeGreaterThan(0);
    expect(result.status).toBe("ok");
    expect(result.cost).toBeCloseTo(expected, 10);
    // The parent's ledger still sees every usage event.
    expect(parentOnUsage).toHaveBeenCalledTimes(2);
    expect(parentOnUsage).toHaveBeenNthCalledWith(1, usageA);
  });

  it("stamps the cost on a failed node too", async () => {
    const usage = { provider: "deepseek", inputTokens: 5000, outputTokens: 1000 };
    const runWorkerEnvelope = vi.fn().mockImplementation(async (_orch: unknown, params: any) => {
      params.onUsage?.(usage);
      return { output: "boom", workerResult: { status: "failed", reason: "boom" } };
    });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      defaultChannelType: "cli",
    });

    const result = await bridge(
      { id: "node-4", task: "Sub-goal D" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );

    expect(result.status).toBe("failed");
    expect(result.cost).toBeCloseTo(estimateCostWithCache(usage, "deepseek"), 10);
  });

  it("does not demand a tool that only a completed dependency's report names", async () => {
    const runWorkerEnvelope = vi.fn().mockResolvedValue({ output: "done", workerResult: { status: "completed", toolTrace: [] } });
    const bridge = createSupervisorExecuteNodeBridge({ backgroundExecutor: { runWorkerEnvelope } as any, orchestrator: {} as any, defaultChannelType: "cli" });
    const goalTree = {
      rootId: "root",
      nodes: new Map([["s1", { id: "s1", task: "Lay out the pond", status: "completed", result: "Scene assembled; run unity_create_scene gave a clean verdict." }]]),
    };
    const result = await bridge(
      { id: "s2", task: "Describe the pond layout.", dependsOn: ["s1"], assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent", goalTree } as any,
      new AbortController().signal,
    );
    expect(runWorkerEnvelope.mock.calls[0]![1].prompt).toContain("run unity_create_scene");
    expect(result.status).toBe("ok");
  });
  it("hands a wave-2 node what wave 1 produced, on the fresh-decomposition path (audited 2026-09-02)", async () => {
    // The bridge's dep-carry block was gated on `context.goalTree`, which the
    // brain never set on the fresh path (it decomposed into a LOCAL tree), and
    // no node result was ever written back into any tree — so "implement the
    // enemy state machine" received its one-line task and nothing of the design
    // the previous wave returned as prose.
    const { SupervisorBrain } = await import("../supervisor/supervisor-brain.js");
    const { CapabilityMatcher } = await import("../supervisor/capability-matcher.js");
    const { ProviderAssigner } = await import("../supervisor/provider-assigner.js");

    const now = Date.now();
    const nodes = new Map<string, any>([
      ["root", { id: "root", parentId: null, task: "Build the enemy", dependsOn: [], depth: 0, status: "pending", createdAt: now, updatedAt: now }],
      ["s1", { id: "s1", parentId: "root", task: "design the enemy state machine", dependsOn: [], depth: 1, status: "pending", createdAt: now, updatedAt: now }],
      ["s2", { id: "s2", parentId: "root", task: "implement the enemy state machine", dependsOn: ["s1"], depth: 1, status: "pending", createdAt: now, updatedAt: now }],
    ]);
    const decomposer = {
      shouldDecompose: vi.fn().mockReturnValue(true),
      decomposeProactive: vi.fn().mockResolvedValue({
        rootId: "root", sessionId: "s", taskDescription: "Build the enemy", nodes, createdAt: now,
      }),
    };

    const runWorkerEnvelope = vi.fn().mockImplementation(async (_orch: unknown, envelope: { prompt: string }) => ({
      output: envelope.prompt.startsWith("design")
        ? "DESIGN: states Idle→Patrol→Chase→Attack; transitions on player distance"
        : "implemented",
      workerResult: { status: "completed", toolTrace: [] },
    }));
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      workspaceBus: { emit: vi.fn() } as any,
      defaultChannelType: "cli",
    });

    const brain = new SupervisorBrain({
      config: {
        enabled: true, complexityThreshold: "complex", maxParallelNodes: 4, nodeTimeoutMs: 5000,
        verificationMode: "disabled", verificationBudgetPct: 15, triageProvider: "groq",
        maxFailureBudget: 3, diversityCap: 0.6,
      },
      decomposer: decomposer as any,
      capabilityMatcher: new CapabilityMatcher(),
      providerAssigner: new ProviderAssigner([
        { name: "claude", model: "sonnet", scores: { reasoning: 0.9, vision: 0.9, "code-gen": 0.9, "tool-use": 0.9, "long-context": 0.9, speed: 0.5, cost: 0.4, quality: 0.9, creative: 0.8 } },
      ]),
    });
    brain.setExecuteNode(bridge);

    const result = await brain.execute("Build the enemy", { chatId: "chat-1" } as any);
    expect(result?.succeeded).toBe(2);

    const prompts = runWorkerEnvelope.mock.calls.map((c) => c[1].prompt as string);
    const wave2 = prompts.find((p) => p.startsWith("implement the enemy state machine"));
    expect(wave2).toBeDefined();
    expect(wave2).toContain("Completed dependencies");
    expect(wave2).toContain("Idle→Patrol→Chase→Attack");
    // The tree-linkage stamp follows the same input: every node names its root.
    const envelopes = runWorkerEnvelope.mock.calls.map((c) => c[1]);
    expect(envelopes.every((e) => e.goalContext?.rootId === "root")).toBe(true);
  });

  it("a run cancelled while its plan is still being made never publishes that plan (audited 2026-09-08)", async () => {
    // decomposeProactive cannot be cancelled; the time box cancelled a sprint
    // at 13:04:18 and its 9-node plan still landed at 13:07:31 — attachGoalRoot,
    // goalStorage and the monitor episode re-rooted onto a task already gone,
    // beside the resubmission's own plan.
    const { SupervisorBrain } = await import("../supervisor/supervisor-brain.js");
    const { CapabilityMatcher } = await import("../supervisor/capability-matcher.js");
    const { ProviderAssigner } = await import("../supervisor/provider-assigner.js");
    const now = Date.now();
    const nodes = new Map<string, any>([
      ["root", { id: "root", parentId: null, task: "Build the enemy", dependsOn: [], depth: 0, status: "pending", createdAt: now, updatedAt: now }],
      ["s1", { id: "s1", parentId: "root", task: "design the enemy state machine", dependsOn: [], depth: 1, status: "pending", createdAt: now, updatedAt: now }],
    ]);
    const controller = new AbortController();
    const decomposer = {
      shouldDecompose: vi.fn().mockReturnValue(true),
      decomposeProactive: vi.fn().mockImplementation(async () => {
        controller.abort(); // the lineage is cancelled while the model is still planning
        return { rootId: "root", sessionId: "s", taskDescription: "Build the enemy", nodes, createdAt: now };
      }),
    };
    const brain = new SupervisorBrain({
      config: {
        enabled: true, complexityThreshold: "complex", maxParallelNodes: 4, nodeTimeoutMs: 5000,
        verificationMode: "disabled", verificationBudgetPct: 15, triageProvider: "groq",
        maxFailureBudget: 3, diversityCap: 0.6,
      },
      decomposer: decomposer as any,
      capabilityMatcher: new CapabilityMatcher(),
      providerAssigner: new ProviderAssigner([
        { name: "claude", model: "sonnet", scores: { reasoning: 0.9, vision: 0.9, "code-gen": 0.9, "tool-use": 0.9, "long-context": 0.9, speed: 0.9 }, costPerMillion: 1 },
      ] as any),
    });
    brain.setExecuteNode(vi.fn());
    const onGoalDecomposed = vi.fn();

    const result = await brain.execute("Build the enemy", { chatId: "chat-1", signal: controller.signal, onGoalDecomposed } as any);

    expect(onGoalDecomposed).not.toHaveBeenCalled();
    expect(result?.succeeded ?? 0).toBe(0);
  });

  it("wires supervisor execution before channel startup completes", () => {
    const setWorkspaceBus = vi.fn();
    const setMonitorLifecycle = vi.fn();
    const setExecuteNode = vi.fn();
    const setEventEmitter = vi.fn();
    const setDashboardWorkspaceBus = vi.fn();
    const setAgentWorkspaceRuntime = vi.fn();

    const workspaceBus = initializeWorkspaceRuntime({
      channel: {},
      orchestrator: {
        setWorkspaceBus,
        setMonitorLifecycle,
      } as any,
      backgroundExecutor: {
        setWorkspaceBus,
        setMonitorLifecycle,
        runWorkerEnvelope: vi.fn(),
      } as any,
      supervisorBrain: {
        setExecuteNode,
        setEventEmitter,
      },
      dashboard: {
        setWorkspaceBus: setDashboardWorkspaceBus,
      },
      agentManager: {
        setWorkspaceRuntime: setAgentWorkspaceRuntime,
      },
      orchestratorForSupervisorBridge: {} as any,
      channelType: "cli",
      stoppableServers: [],
    });

    expect(setWorkspaceBus).toHaveBeenCalledTimes(2);
    expect(setMonitorLifecycle).toHaveBeenCalledTimes(2);
    expect(setExecuteNode).toHaveBeenCalledTimes(1);
    expect(setEventEmitter).toHaveBeenCalledWith(workspaceBus);
    expect(setDashboardWorkspaceBus).toHaveBeenCalledWith(workspaceBus);
    expect(setAgentWorkspaceRuntime).toHaveBeenCalledWith(workspaceBus, expect.anything());
  });

  it("carries the task's workspacePolicy \"none\" to every node (measured 2026-09-08: the guardian's fix task got two goal leases)", async () => {
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "done",
      workerResult: { status: "completed", finalSummary: "done", touchedFiles: [] },
    });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      workspaceBus: { emit: vi.fn() } as any,
      defaultChannelType: "cli",
    });

    await bridge(
      { id: "node-1", task: "Fix TollgateSettings.cs" } as any,
      { chatId: "cli-local", taskRunId: "task_fix", workspacePolicy: "none" } as any,
      new AbortController().signal,
    );
    expect(runWorkerEnvelope.mock.calls[0]?.[1].workspacePolicy).toBe("none");

    await bridge(
      { id: "node-2", task: "Sub-goal" } as any,
      { chatId: "cli-local", taskRunId: "task_other" } as any,
      new AbortController().signal,
    );
    expect(runWorkerEnvelope.mock.calls[1]?.[1]).not.toHaveProperty("workspacePolicy");
  });

  it("every worker event re-arms the PARENT task's liveness (measured 2026-09-09 06:57: a generating node's parent was aborted as 'no progress')", async () => {
    const runWorkerEnvelope = vi.fn().mockImplementation(async (_orch: unknown, params: { onProgress: (u: unknown) => void }) => {
      params.onProgress({ kind: "heartbeat", message: "" });
      params.onProgress({ kind: "tool", message: "unity_generate_sprite" });
      params.onProgress({ kind: "heartbeat", message: "" });
      return { output: "done", workerResult: { status: "completed", finalSummary: "done", touchedFiles: [] } };
    });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {} as any,
      workspaceBus: undefined as any, // no narrative sink: liveness must not depend on it
      defaultChannelType: "cli",
    });
    const onLiveness = vi.fn();
    await bridge(
      { id: "node-1", task: "Generate sprites" } as any,
      { chatId: "cli-local", taskRunId: "task_mission", onLiveness } as any,
      new AbortController().signal,
    );
    expect(onLiveness).toHaveBeenCalledTimes(3);
  });
});

describe("the node bridge carries how the worker's run ended", () => {
  // In a measured campaign a node whose run stopped on "loop detected" came back as
  // a plain `status: "ok"`: the ok return carried no reason, so the only trace
  // of the stop was the localized sentence in its output.
  const bridgeOver = (runWorkerEnvelope: ReturnType<typeof vi.fn>) =>
    createSupervisorExecuteNodeBridge({ backgroundExecutor: { runWorkerEnvelope } as any, orchestrator: {} as any, defaultChannelType: "cli" });
  const run = (bridge: ReturnType<typeof bridgeOver>, task = "Build the board") =>
    bridge(
      { id: "node-1", task, assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );

  it("a run that completed on a loop stop is ok, and says it was stuck", async () => {
    const bridge = bridgeOver(vi.fn().mockResolvedValue({
      output: "I got stuck on this task after multiple approaches.",
      workerResult: { status: "completed", reason: "verdict-stop:loop-detected", toolTrace: [], model: "glm-5" },
    }));
    const result = await run(bridge);
    expect(result.status).toBe("ok");
    expect(result.terminalKey).toBe("task_stuck");
  });

  it("a clean finish says done", async () => {
    const bridge = bridgeOver(vi.fn().mockResolvedValue({ output: "done", workerResult: { status: "completed", reason: "end_turn", toolTrace: [] } }));
    expect((await run(bridge)).terminalKey).toBe("done");
  });

  it("a run that reported no worker result names no terminal rather than a clean one", async () => {
    const bridge = bridgeOver(vi.fn().mockResolvedValue({ output: "some text" }));
    const result = await run(bridge);
    expect(result.status).toBe("ok");
    expect(result.terminalKey).toBeUndefined();
  });

  it("blocked and failed runs carry their cause", async () => {
    const blocked = bridgeOver(vi.fn().mockResolvedValue({ output: "", workerResult: { status: "blocked", reason: "blocked:ask_user", toolTrace: [] } }));
    const blockedResult = await run(blocked);
    expect(blockedResult.status).toBe("failed");
    expect(blockedResult.terminalKey).toBe("provider_ask_user");

    const failed = bridgeOver(vi.fn().mockResolvedValue({ output: "", workerResult: { status: "failed", reason: "hard-timeout:task", toolTrace: [] } }));
    const failedResult = await run(failed);
    expect(failedResult.status).toBe("failed");
    expect(failedResult.terminalKey).toBe("cut_short");
  });

  it("a step that asked keeps the question's code and says what was asked", async () => {
    const asked = bridgeOver(vi.fn().mockResolvedValue({ output: "Seeds or seasons?", workerResult: { status: "blocked", reason: "blocked:question", toolTrace: [] } }));
    const result = await run(asked);
    for (const said of [result.blockedReason, result.output]) expect(said).toBe("blocked:question — Seeds or seasons?");
  });

  it("a run rejected for missing evidence keeps the key its run ended on", async () => {
    const bridge = bridgeOver(vi.fn().mockResolvedValue({
      output: "Driver registered.",
      workerResult: { status: "completed", reason: "end_turn", toolTrace: [] },
    }));
    const result = await run(bridge, "Register the driver, then run unity_playthrough and report its verdict.");
    expect(result.status).toBe("failed");
    expect(result.terminalKey).toBe("done");
  });

  it("a throw around the run is an error the worker never made, and says so", async () => {
    // Nothing the worker did reaches this catch — the spine returns a
    // terminal; a throw is the lease, the MCP or a provider SDK.
    const bridge = bridgeOver(vi.fn().mockRejectedValue(new Error("worktree add failed: index.lock exists")));
    const result = await run(bridge);
    expect(result.status).toBe("failed");
    expect(result.terminalKey).toBe("error");
    expect(result.infrastructureFault).toBe(true);
  });

  it("a run that ended on its own says nothing about infrastructure", async () => {
    const bridge = bridgeOver(vi.fn().mockResolvedValue({ output: "", workerResult: { status: "failed", reason: "terminal-failure", toolTrace: [] } }));
    const result = await run(bridge);
    expect(result.terminalKey).toBe("task_stuck");
    expect(result.infrastructureFault).toBeUndefined();
  });
});

// What a finished dependency was asked to do, and what it reported, reach the
// node's prompt as context. They are not instructions to this node: a
// dependency saying "via unity_scene_build" used to demand that tool of every
// node downstream of it, and reject the ones that rightly never called it.
describe("supervisor evidence gate reads the node's own task", () => {
  const dependency = {
    id: "node-a",
    task: "Run unity_scene_build to assemble the lighthouse scene",
    status: "completed",
    result: "Created it via unity_scene_build. Checked with unity_create_scene too.",
  };
  const runNode = async (task: string) => {
    const runWorkerEnvelope = vi.fn().mockResolvedValue({
      output: "The button is wired.",
      workerResult: { status: "completed", reason: "end_turn", toolTrace: [] },
    });
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: { runWorkerEnvelope } as any,
      orchestrator: {
        toolOfferedNow: (name: string) =>
          name === "unity_create_scene" ? { offered: false, reason: "bridge not connected" } : { offered: true },
        offeredToolNames: () => ["unity_scene_build"],
      } as any,
      defaultChannelType: "cli",
    });
    const result = await bridge(
      { id: "node-b", task, dependsOn: ["node-a"] } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent", goalTree: { rootId: "root", nodes: new Map([["node-a", dependency]]) } } as any,
      new AbortController().signal,
    );
    return { result, prompt: String(runWorkerEnvelope.mock.calls[0]![1].prompt) };
  };

  it("demands nothing of a node for a tool only its dependency names", async () => {
    const { result, prompt } = await runNode("Wire the start button");

    expect(prompt).toContain("Created it via unity_scene_build.");
    expect(result.status).toBe("ok");
    expect(prompt).not.toContain("TOOLS THIS RUN DOES NOT HAVE");
  });

  it("still demands the tool the node's own task says to run", async () => {
    const { result } = await runNode("Run unity_playthrough and report its verdict");

    expect(result.status).toBe("failed");
    expect(result.output).toContain("unity_playthrough");
  });
});

// The runner stamps every stopped run with a control tag. The node took the tag
// in place of the worker's own words, so a question was never shown and a
// failure report was never read.
describe("a stopped step says what its worker said", () => {
  const stopped = async (status: "blocked" | "failed", reason: string, output: string) => {
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: {
        runWorkerEnvelope: vi.fn().mockResolvedValue({ output, workerResult: { status, reason, toolTrace: [] } }),
      } as any,
      orchestrator: {} as any,
      defaultChannelType: "cli",
    });
    return bridge(
      { id: "node-1", task: "Build the lighthouse scene", assignedProvider: "p", assignedModel: "m" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );
  };
  const question = "A lighthouse scene already exists. Should I overwrite it or add a second one?";

  it("shows the question of a run tagged plain 'blocked'", async () => {
    const result = await stopped("blocked", "blocked", question);
    expect(result.blockedReason).toBe(question);
    expect(describeStoppedPlan([result])).toContain(question);
    expect(describeStoppedPlan([result])).not.toContain("without making progress");
  });

  it("keeps a tag the supervisor matches on ahead of the words", async () => {
    const result = await stopped("blocked", "blocked:ask_user", question);
    const [outcome] = summariseNodeOutcomes([result]);
    expect(outcome).toContain("blocked:ask_user");
    expect(outcome).toContain(question);

    const outage = await stopped("blocked", "blocked:provider_unavailable", "Every provider is cooling down.");
    expect(describeStoppedPlan([outage])).toContain("blocked:provider_unavailable");
    expect(describeStoppedPlan([outage])).toContain("Every provider is cooling down.");
  });

  it("carries the failure report of a failed run, not 'terminal-failure'", async () => {
    const report = "I could not build it: the tile prefab is missing.";
    const result = await stopped("failed", "terminal-failure", report);
    expect(result.output).toBe(report);
    expect(result.blockedReason).toBeUndefined();
  });
});

// A run that stops with nothing of its own to say is given the system's stock
// notice. That notice is not the worker's words: the step still says why it
// stopped.
describe("a stopped step whose run had no words of its own", () => {
  it("says how it ended, not the stock notice", async () => {
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: {
        runWorkerEnvelope: vi.fn().mockResolvedValue({
          output: getResilienceMessage("task_stuck", "en"),
          workerResult: { status: "blocked", reason: "blocked", toolTrace: [] },
        }),
      } as any,
      orchestrator: {} as any,
      defaultChannelType: "cli",
    });

    const result = await bridge(
      { id: "node-1", task: "Build the lighthouse scene" } as any,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as any,
      new AbortController().signal,
    );

    expect(describeStoppedPlan([result])).toContain("it kept trying without making progress");
  });
});
