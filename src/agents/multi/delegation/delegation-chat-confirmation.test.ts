/**
 * A delegated sub-agent writes for the same chat request (ADR-017): its writes
 * are judged, and asked about over the parent's channel, one question at a
 * time. Driven with the real DelegationManager and orchestrators; only the
 * providers, the channel and the deleting tool are stand-ins.
 */

import { describe, it, expect, vi, afterEach } from "vitest";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";

vi.mock("../../providers/provider-registry.js", () => ({
  PROVIDER_PRESETS: { deepseek: { baseUrl: "https://example.invalid", defaultModel: "m", label: "D" } },
  createProvider: vi.fn(() => subAgentProvider),
}));
vi.mock("../../providers/provider-manager.js", () => ({
  ProviderManager: vi.fn().mockImplementation(function (this: Record<string, unknown>) {
    this.getProvider = () => subAgentProvider;
    this.getActiveInfo = () => ({ providerName: "mock", model: "m", isDefault: true });
    this.shutdown = vi.fn();
  }),
}));

import { DelegationManager } from "./delegation-manager.js";
import { DelegationTool } from "./delegation-tool.js";
import { SwarmTool } from "./swarm-tool.js";
import { DelegationLog } from "./delegation-log.js";
import { TierRouter } from "./tier-router.js";
import { Orchestrator } from "../../orchestrator.js";
import { TaskStorage } from "../../../tasks/task-storage.js";
import { noteWaitingPerson } from "../../orchestrator-write-gate.js";
import { TaskStatus } from "../../../tasks/types.js";
import { createLogger } from "../../../utils/logger.js";

createLogger("error", "test.log");

const usage = { inputTokens: 1, outputTokens: 1, totalTokens: 2 };
const say = (text: string) => ({ text, toolCalls: [], stopReason: "end_turn" as const, usage });
let deletes = 0;
/** Plans, then deletes a note, then reports: the shape of a delegate's run. */
const subAgentProvider = {
  name: "mock",
  capabilities: {
    maxTokens: 4096, streaming: false, structuredStreaming: false,
    toolCalling: true, vision: false, systemPrompt: true,
  },
  chat: vi.fn(async (_system: string, messages: Array<{ role: string }>) => {
    const turns = messages.filter((m) => m.role === "assistant").length;
    if (turns === 0) return say("Plan: delete the note.");
    if (turns > 1) return say("Done.");
    deletes += 1;
    return {
      text: "",
      toolCalls: [{ id: `d${deletes}`, name: "file_delete", input: { path: "note.txt" } }],
      stopReason: "tool_use" as const,
      usage,
    };
  }),
};

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

function setup(answer: () => Promise<string>, timeoutMs = 60_000) {
  const dir = mkdtempSync(join(tmpdir(), "strada-delegate-confirm-"));
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "note.txt"), "a note nothing keeps a copy of\n");
  cleanups.push(() => rmSync(dir, { recursive: true, force: true }));
  const storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  const log = new Database(":memory:");
  cleanups.push(() => storage.close(), () => log.close());

  const fileDelete = {
    name: "file_delete",
    description: "delete a file",
    inputSchema: { type: "object" as const, properties: {} },
    metadata: { readOnly: false },
    execute: vi.fn().mockResolvedValue({ content: "deleted" }),
  };
  const requestConfirmation = vi.fn(answer);
  const channel = {
    name: "telegram", connect: vi.fn(), disconnect: vi.fn(), isHealthy: () => true, onMessage: vi.fn(),
    sendText: vi.fn(), sendMarkdown: vi.fn(), requestConfirmation,
  };
  const tiers = { local: "deepseek:m", cheap: "deepseek:m", standard: "deepseek:m", premium: "deepseek:m" };
  const types = [{ name: "code_review", tier: "cheap" as const, timeoutMs, maxIterations: 6 }];
  const manager = new DelegationManager({
    config: { enabled: true, maxDepth: 2, maxConcurrentPerParent: 3, tiers, types, verbosity: "quiet" },
    tierRouter: new TierRouter(tiers),
    delegationLog: new DelegationLog(log),
    eventBus: { emit: vi.fn(), on: vi.fn(), off: vi.fn(), shutdown: vi.fn() } as never,
    budgetTracker: {
      recordCost: vi.fn(), reserve: () => "r", release: vi.fn(), settle: vi.fn(),
      getAgentReservedUsd: () => 0, isAgentExceeded: () => false,
      getAgentCommitment: () => ({ usedUsd: 0, reservedUsd: 0, committedUsd: 0, limitUsd: 10 }),
      getAgentUsage: () => ({ usedUsd: 0, limitUsd: 10, pct: 0 }),
      getGlobalUsage: () => ({ usedUsd: 0, limitUsd: 100, pct: 0 }),
    } as never,
    channel: channel as never,
    projectPath: dir,
    readOnly: false,
    stradaDeps: { coreInstalled: false, corePath: null, modulesInstalled: false, modulesPath: null, warnings: [] },
    parentTools: [fileDelete as never],
    apiKeys: { deepseek: "test-key" },
  } as never);
  const delegate = new DelegationTool(types[0]!, manager, "agent-1" as never, 0);
  const swarm = new SwarmTool(types, manager, "agent-1" as never, 0);
  const parent = new Orchestrator({
    providerManager: {
      getProvider: () => subAgentProvider,
      getActiveInfo: () => ({ providerName: "mock", model: "m", isDefault: true }),
      shutdown: vi.fn(),
    } as never,
    tools: [fileDelete, delegate, swarm] as never,
    channel: channel as never,
    projectPath: dir,
    readOnly: false,
    requireConfirmation: true,
    streamingEnabled: false,
  });

  const taskId = "task_delegating";
  storage.save({
    id: taskId, chatId: "chat-1", channelType: "telegram", userId: "sender-1", title: "t", prompt: "p",
    status: TaskStatus.executing, progress: [], createdAt: Date.now(), updatedAt: Date.now(),
  } as never);
  noteWaitingPerson({ id: taskId }, { userId: "sender-1" });

  const run = (name: string, input: Record<string, unknown>) =>
    parent.withTaskExecutionContext({ chatId: "chat-1", taskRunId: taskId }, () =>
      (parent as unknown as {
        executeToolCalls(chat: string, calls: object[], options: object): Promise<Array<{ content: string }>>;
      }).executeToolCalls("chat-1", [{ id: "tc", name, input }], { mode: "background", userId: "sender-1" }),
    );
  // A message answered on the spot (a live agent's, a /retry or /continue
  // rerun): handleMessage itself, with the run replaced by two delegations made
  // in "background" mode, as loop recovery makes them in an interactive run.
  const answerDelegatingTwice = async () => {
    const run = parent as unknown as {
      depsSetupComplete: boolean;
      stradaDeps: object;
      handleDepsSetup(): Promise<void>;
      executeToolCalls(chat: string, calls: object[], options: object): Promise<unknown>;
    };
    run.depsSetupComplete = false;
    run.stradaDeps = { coreInstalled: false };
    run.handleDepsSetup = async () => {
      for (const task of ["tidy the notes", "tidy the notes again"]) {
        await run.executeToolCalls("chat-1", [{ id: "tc", name: "delegate_code_review", input: { task } }], {
          mode: "background",
        });
      }
    };
    await parent.handleMessage({
      channelType: "telegram", chatId: "chat-1", userId: "sender-1", text: "tidy", timestamp: new Date(),
    } as never);
  };
  return { run, answerDelegatingTwice, requestConfirmation, fileDelete };
}

describe("a delegated sub-agent's writes", () => {
  it("are asked about over the parent's chat, from its sender", async () => {
    const { run, requestConfirmation, fileDelete } = setup(async () => "Yes");
    const [result] = await run("delegate_code_review", { task: "tidy the notes" });

    expect(requestConfirmation, result!.content).toHaveBeenCalledTimes(1);
    expect(requestConfirmation.mock.calls[0]).toMatchObject([{ chatId: "chat-1", userId: "sender-1" }]);
    expect(fileDelete.execute).toHaveBeenCalledTimes(1);
  });

  it("go one question at a time across a swarm, and a no ends the asking", async () => {
    let open = 0;
    let most = 0;
    const { run, requestConfirmation, fileDelete } = setup(async () => {
      most = Math.max(most, ++open);
      await new Promise((resolve) => setTimeout(resolve, 50));
      open -= 1;
      return "No";
    });
    await run("swarm_tasks", { tasks: [{ task: "a", type: "code_review" }, { task: "b", type: "code_review" }] });

    expect(most).toBe(1);
    expect(requestConfirmation).toHaveBeenCalledTimes(1);
    expect(fileDelete.execute).not.toHaveBeenCalled();
  });

  it("are asked about when a run answering a message delegates, and its no holds", async () => {
    const { answerDelegatingTwice, requestConfirmation, fileDelete } = setup(async () => "No");
    await answerDelegatingTwice();

    expect(requestConfirmation).toHaveBeenCalledTimes(1);
    expect(requestConfirmation.mock.calls[0]).toMatchObject([{ chatId: "chat-1", userId: "sender-1" }]);
    expect(fileDelete.execute).not.toHaveBeenCalled();
  });

  // The channel's own limit bounds a question, not what is left of the sub-agent's time.
  it("wait for the sender past the sub-agent's time budget, and run on a late yes", async () => {
    const { run, requestConfirmation, fileDelete } = setup(async () => {
      await new Promise((resolve) => setTimeout(resolve, 6_000));
      return "Yes";
    }, 5_000);

    const [result] = await run("delegate_code_review", { task: "tidy the notes" });

    expect(requestConfirmation).toHaveBeenCalledTimes(1);
    expect(fileDelete.execute, result!.content).toHaveBeenCalledTimes(1);
    expect(result!.content).not.toContain("Sub-agent failed");
  }, 30_000);
});
