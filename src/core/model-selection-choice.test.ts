/**
 * Model selection as production wires it: the roster and the chooser from
 * `startModelSelection`, the real manager, router, orchestrator and engine run.
 * Only `fetch` is faked.
 */

import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentCore } from "../agent-core/agent-core.js";
import { reviewShellCommandWithProvider, type ReviewDeps } from "../agent-core/engine/review.js";
import { ObservationEngine } from "../agent-core/observation-engine.js";
import { createObservation } from "../agent-core/observation-types.js";
import { PriorityScorer } from "../agent-core/priority-scorer.js";
import { selectAgentRunner, toWorkerRunResult, type AgentRunRequest, type RunnerHostOrchestrator } from "../agent-core/runner/index.js";
import { ProviderRouter } from "../agent-core/routing/provider-router.js";
import { TaskClassifier } from "../agent-core/routing/task-classifier.js";
import type { TaskType } from "../agent-core/routing/routing-types.js";
import { AgentPhase } from "../agents/agent-state.js";
import { DelegationManager } from "../agents/multi/delegation/delegation-manager.js";
import { Orchestrator } from "../agents/orchestrator.js";
import {
  buildSupervisorExecutionStrategy,
  getPinnedToolTurnAssignment,
  type SupervisorRoutingContext,
} from "../agents/orchestrator-supervisor-routing.js";
import { ProviderHealthRegistry } from "../agents/providers/provider-health.js";
import type { IAIProvider } from "../agents/providers/provider.interface.js";
import { ProviderManager } from "../agents/providers/provider-manager.js";
import { buildProviderChain } from "../agents/providers/provider-registry.js";
import { withSelectionConversation } from "../agents/providers/selection/conversation-hold.js";
import { ModelRoster } from "../agents/providers/selection/model-roster.js";
import { probeSeats } from "../agents/providers/selection/probe-seats.js";
import { fakeKey } from "../tests/helpers/fake-key.js";
import { startModelSelection, type ModelSelectionParams } from "./model-selection-boot.js";

const log = vi.hoisted(() => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }));
vi.mock("../utils/logger.js", () => ({ getLogger: () => log, getLoggerSafe: () => log, getLogRingBuffer: () => [] }));

const SEATS = ["kimi", "qwen"];
const CREDENTIALS = { kimi: { apiKey: fakeKey("sk-", "choice-kimi") }, qwen: { apiKey: fakeKey("sk-", "choice-qwen") } };
const NEWCOMER = "qwen-newcomer";
const KINDS = ["planning", "implementation", "review", "analysis", "coordination", "debugging"];

const cleanup: Array<() => void> = [];
const dirs: string[] = [];
afterAll(() => {
  for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
});

let asked: string[];
let refuseNewcomer: boolean;

function sse(text: string): Response {
  const chunk = (choices: unknown[], extra: Record<string, unknown> = {}) =>
    `data: ${JSON.stringify({ id: "c", object: "chat.completion.chunk", created: 1, model: "m", choices, ...extra })}\n\n`;
  return new Response(
    chunk([{ index: 0, delta: { role: "assistant", content: text }, finish_reason: null }])
    + chunk([{ index: 0, delta: {}, finish_reason: "stop" }])
    + chunk([], { usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })
    + "data: [DONE]\n\n",
    { status: 200, headers: { "content-type": "text/event-stream" } },
  );
}

beforeEach(() => {
  ProviderHealthRegistry.resetInstance();
  asked = [];
  refuseNewcomer = false;
  vi.stubGlobal("fetch", async (_url: unknown, init?: RequestInit): Promise<Response> => {
    const body = JSON.parse(String(init?.body ?? "{}")) as { model: string; stream?: boolean };
    asked.push(body.model);
    if (refuseNewcomer && body.model === NEWCOMER) {
      return new Response('{"error":{"message":"usage quota exceeded"}}', { status: 403 });
    }
    if (body.stream === true) return sse("done");
    return new Response(JSON.stringify({
      choices: [{ index: 0, message: { role: "assistant", content: "done" }, finish_reason: "stop" }],
      usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
    }));
  });
});
afterEach(() => {
  for (const stop of cleanup.splice(0).reverse()) stop();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function harness(mode: "auto" | "off", options: { newcomer?: boolean; unmeasured?: boolean } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "model-selection-choice-"));
  dirs.push(dir);
  mkdirSync(join(dir, "project", "Assets"), { recursive: true });
  const manager = new ProviderManager(buildProviderChain(SEATS, CREDENTIALS), CREDENTIALS, undefined, join(dir, "prefs"), SEATS);
  const router = new ProviderRouter(manager, "performance");
  const configured = Object.fromEntries(manager.listAvailable().map((entry) => [entry.name, entry.defaultModel]));

  if (options.newcomer) {
    const roster = new ModelRoster(join(dir, "model-roster.db"));
    roster.sync("qwen", [configured["qwen"]!, NEWCOMER], Date.now());
    roster.record("qwen", NEWCOMER, { state: "passed" }, Date.now());
    for (const kind of options.unmeasured ? [] : KINDS) {
      for (let run = 0; run < 10; run++) {
        roster.recordVerdict({ seat: "qwen", model: NEWCOMER, kind, run: `seed-${run}`, success: true, at: Date.now() }, 0);
      }
    }
    roster.close();
  }

  const selection = startModelSelection({
    config: { modelSelection: { mode, pins: [], exclude: [], probesPerDay: 0 }, modelIntelligence: { dbPath: join(dir, "mi.db") } },
    served: {
      catalog: {
        getProviderModels: (seat: string) => (options.newcomer && seat === "qwen" ? [{ id: configured[seat]! }, { id: NEWCOMER }] : [{ id: configured[seat]! }]),
        onRefresh: () => () => {},
        refresh: async () => ({ modelsUpdated: 0, source: "cache", errors: [] }),
      },
      seats: probeSeats(manager, CREDENTIALS, {}),
    },
    modelIntelligence: { getSeatPrice: () => ({ input: 1, output: 1 }) },
    logger: log,
    router,
  } as unknown as ModelSelectionParams)!;
  cleanup.push(() => manager.shutdown(), () => selection.stop());
  return { dir, manager, router, configured };
}

function orchestratorFor({ dir, manager, router }: ReturnType<typeof harness>) {
  return new Orchestrator({
    providerManager: manager,
    providerRouter: router,
    tools: [],
    channel: { name: "cli", connect: vi.fn(), disconnect: vi.fn(), onMessage: vi.fn(), sendText: vi.fn(), sendMarkdown: vi.fn(), isHealthy: () => true },
    projectPath: join(dir, "project"),
    readOnly: true,
    requireConfirmation: false,
  } as unknown as ConstructorParameters<typeof Orchestrator>[0]);
}

/** Thirty newer verdicts on the newcomer, written beside the running selection as another process would. */
function judge(dir: string, success: boolean, ahead: number): void {
  const roster = new ModelRoster(join(dir, "model-roster.db"));
  for (const kind of KINDS) {
    for (let run = 0; run < 30; run++) {
      roster.recordVerdict({ seat: "qwen", model: NEWCOMER, kind, run: `${success}-${run}`, success, at: Date.now() + ahead }, 0);
    }
  }
  roster.close();
}

/** One message of a chat (or a supervisor node), on the engine route the background executor takes. */
async function message(orchestrator: Orchestrator, chatId: string, mode: "worker" | "supervisor-node" = "worker"): Promise<string[]> {
  asked = [];
  const runner = selectAgentRunner(orchestrator as unknown as RunnerHostOrchestrator, mode);
  const workerMode = mode === "worker" ? "background" : "delegated";
  const result = await runner.run(
    { prompt: "Run the model check and reply.", workerMode, chatId, channelType: "cli" } as AgentRunRequest,
    { mode, onEvent: () => {}, externalSignal: AbortSignal.timeout(20_000), deliverFinal: () => {} },
  );
  expect(toWorkerRunResult(result).status).toBe("completed");
  return asked;
}

describe("a substituted model, from boot to the wire", () => {
  it("is asked for the turn, kept for the chat, and left for good after it fails", async () => {
    // Before boot, which keeps a reference to Date.now.
    vi.useFakeTimers({ toFake: ["Date"], shouldAdvanceTime: true });
    const world = harness("auto", { newcomer: true });
    const orchestrator = orchestratorFor(world);

    expect(await message(orchestrator, "owner")).toContain(NEWCOMER);
    expect(world.router.getRecentDecisions(20).some((decision) => decision.model === NEWCOMER)).toBe(true);

    // Measured weak meanwhile: a new chat no longer gets it, this one keeps it.
    judge(world.dir, false, 60_000);
    expect(await message(orchestrator, "owner")).toContain(NEWCOMER);
    expect(await message(orchestrator, "stranger")).not.toContain(NEWCOMER);
    judge(world.dir, true, 120_000);

    refuseNewcomer = true;
    const failing = await message(orchestrator, "owner");
    expect(failing[0]).toBe(NEWCOMER);
    expect(failing.length).toBeGreaterThan(1);
    expect(ProviderHealthRegistry.getInstance().isAvailable("qwen")).toBe(true);

    refuseNewcomer = false;
    expect(await message(orchestrator, "owner")).not.toContain(NEWCOMER);
    // Benched in the roster, so another chat does not get it either.
    expect(await message(orchestrator, "guest")).not.toContain(NEWCOMER);
    // Once the bench is over another chat does; the one it failed still does not.
    vi.setSystemTime(Date.now() + 2 * 60 * 60 * 1000);
    expect(await message(orchestrator, "owner")).not.toContain(NEWCOMER);
    expect(await message(orchestrator, "later")).toContain(NEWCOMER);
    await orchestrator.dispose?.();
  }, 90_000);

  it("is not substituted inside a supervisor node's own turns: a node is chosen for before its run", async () => {
    const orchestrator = orchestratorFor(harness("auto", { newcomer: true }));

    expect(await message(orchestrator, "owner", "supervisor-node")).not.toContain(NEWCOMER);
    await orchestrator.dispose?.();
  }, 60_000);

  it("is never a trial for a chat message, however many there are", async () => {
    const orchestrator = orchestratorFor(harness("auto", { newcomer: true, unmeasured: true }));

    // A trial takes every fifth low-risk pick of a kind: ten messages would reach it twice.
    for (let chat = 0; chat < 10; chat++) {
      expect(await message(orchestrator, `chat-${chat}`)).not.toContain(NEWCOMER);
    }
    await orchestrator.dispose?.();
  }, 90_000);

  it("is never asked with selection off", async () => {
    const orchestrator = orchestratorFor(harness("off", { newcomer: true }));

    expect(await message(orchestrator, "owner")).not.toContain(NEWCOMER);
    await orchestrator.dispose?.();
  }, 60_000);
});

describe("the other places that call a model", () => {
  it("a shell review goes to a seat with a long strong record", async () => {
    const world = harness("auto", { newcomer: true });
    const routing = { providerManager: world.manager };

    await reviewShellCommandWithProvider(
      {
        providerManager: world.manager,
        getSupervisorRoutingContext: () => routing,
        resolveTaskRunId: () => "run",
        providerRouter: world.router,
        taskClassifier: new TaskClassifier(),
        streamingEnabled: false,
      } as unknown as ReviewDeps,
      "owner", "ls", "background", { projectPath: join(world.dir, "project") }, { command: "ls" },
    );

    expect(asked).toEqual([NEWCOMER]);
  });

  it("the daemon's own reasoning call does too", async () => {
    const world = harness("auto", { newcomer: true });
    const engine = new ObservationEngine();
    engine.register({ name: "build", collect: () => [createObservation("build", "The build is red", { priority: 90 })] });
    const core = new AgentCore(
      engine,
      new PriorityScorer(),
      world.manager.getProvider("owner"),
      { submit: vi.fn(), listTasks: () => [], getStatus: () => null } as never,
      { sendText: vi.fn() } as never,
      { getUsage: () => ({ usedUsd: 0, limitUsd: 10, pct: 0 }) },
      undefined,
      { minReasoningIntervalMs: 0, minObservationPriority: 30, budgetFloorPct: 10 },
      world.router,
      world.manager,
    );

    await core.tick();

    expect(asked[0]).toBe(NEWCOMER);
  });

  it("the grounded planning call does, with the current model behind it", async () => {
    const world = harness("auto", { newcomer: true });
    const orchestrator = orchestratorFor(world);
    const planner = (orchestrator as unknown as { selectSupervisorPlanningProvider(key: string): IAIProvider })
      .selectSupervisorPlanningProvider("owner");

    refuseNewcomer = true;
    await planner.chat("s", [{ role: "user", content: "plan" }], []);

    expect(asked).toEqual([NEWCOMER, world.configured["kimi"]]);
    await orchestrator.dispose?.();
  });

  it("a tool turn kept on the same provider stays marked as substituted", () => {
    const world = harness("auto", { newcomer: true });
    const strategy = strategyFor(world);

    const next = getPinnedToolTurnAssignment(strategy, AgentPhase.EXECUTING, strategy.executor);

    expect(strategy.executor.substitution?.pick).toMatchObject({ seat: "qwen", model: NEWCOMER, newcomer: true });
    expect(next.substitution).toBe(strategy.executor.substitution);
  });

  it("a substitute that is also the routed reviewer does not review its own work", () => {
    const world = harness("auto");
    const roster = new ModelRoster(join(world.dir, "model-roster.db"));
    for (const [seat, success] of [["kimi", false], ["qwen", true]] as const) {
      for (const kind of KINDS) {
        for (let run = 0; run < 10; run++) {
          roster.recordVerdict({ seat, model: world.configured[seat]!, kind, run: `r${run}`, success, at: Date.now() }, 0);
        }
      }
    }
    roster.close();
    const router = {
      resolve: (task: unknown, phase?: string) => ({ provider: phase === "reflecting" ? "qwen" : "kimi", reason: "routed", task, timestamp: 0 }),
    } as unknown as ProviderRouter;

    const strategy = strategyFor({ ...world, router });

    expect(strategy.executor.providerName).toBe("qwen");
    expect(strategy.reviewer).toMatchObject({ role: "reviewer", providerName: "kimi", modelId: world.configured["kimi"] });
    expect(strategy.usesMultipleProviders).toBe(true);
  });

  it("a delegated sub-agent keeps the models its tier gave it", () => {
    const world = harness("auto", { newcomer: true });
    const build = (DelegationManager.prototype as unknown as {
      buildSubAgentProviderManager(this: unknown, provider: IAIProvider, name: string): ProviderManager;
    }).buildSubAgentProviderManager;
    const sub = build.call(
      { opts: { providerCredentials: CREDENTIALS, preferencesDbPath: join(world.dir, "sub-prefs"), providerChain: SEATS } },
      world.manager.getProvider("owner"),
      "kimi",
    );
    cleanup.push(() => sub.shutdown());

    expect(strategyFor({ ...world, manager: sub }).executor.substitution).toBeUndefined();
    expect(strategyFor(world).executor.substitution).toBeDefined();
  });
});

function strategyFor(world: ReturnType<typeof harness>, type?: TaskType) {
  const classifier = new TaskClassifier();
  return withSelectionConversation({ chatId: "owner", taskRunId: "run" }, () => buildSupervisorExecutionStrategy(
    {
      providerManager: world.manager,
      providerRouter: world.router,
      taskClassifier: { classify: (prompt: string) => ({ ...classifier.classify(prompt), ...(type && { type }) }) },
    } as unknown as SupervisorRoutingContext,
    "check",
    "owner",
    world.manager.getProvider("owner"),
  ));
}

describe("auto with an empty roster", () => {
  function picks(mode: "auto" | "off", type: TaskType) {
    const strategy = strategyFor(harness(mode), type);
    const assignments = [strategy.planner, strategy.executor, strategy.reviewer, strategy.synthesizer];
    for (const stop of cleanup.splice(0).reverse()) stop();
    return {
      seats: assignments.map((a) => `${a.role}=${a.providerName}:${a.modelId} via ${a.provider.name}`),
      multiple: strategy.usesMultipleProviders,
    };
  }

  it.each<TaskType>([
    "planning", "code-generation", "code-review", "simple-question", "conversational",
    "analysis", "refactoring", "destructive-operation", "debugging",
  ])("picks what off picks for %s, in every phase", (type) => {
    expect(picks("auto", type)).toEqual(picks("off", type));
  });
});
