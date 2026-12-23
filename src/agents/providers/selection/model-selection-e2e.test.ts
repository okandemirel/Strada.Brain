/**
 * The scripted run of design section 11: one configured account on 127.0.0.1,
 * and the real manager, served catalog, roster, probe, chain, chooser, router,
 * delegation manager, orchestrator and dashboard routes around it. Only the
 * endpoint is fake, and the facts table is seeded.
 *
 * What the product counts shapes the script. Work is only counted as done when
 * the run shows it, so the models write a note before they say so, and a model
 * that only answers that it could not is counted as failing.
 *
 * The configured model gives up on some of that work on purpose, so five good
 * trials are enough for the newcomer to replace it.
 */

import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { PROBE_ARGUMENTS, PROBE_CSHARP, PROBE_SUMMARY } from "../../../tests/helpers/probe-endpoint.js";
import { selectAgentRunner, toWorkerRunResult, type AgentRunRequest, type RunnerHostOrchestrator } from "../../../agent-core/runner/index.js";
import { ProviderRouter } from "../../../agent-core/routing/provider-router.js";
import { DEFAULT_TASK_CONFIG } from "../../../config/config-types.js";
import type { IEventBus, LearningEventMap } from "../../../core/event-bus.js";
import { startModelSelection, type ModelSelectionParams } from "../../../core/model-selection-boot.js";
import { ToolRegistry } from "../../../core/tool-registry.js";
import { DaemonStorage } from "../../../daemon/daemon-storage.js";
import { handleProviderRoutes } from "../../../dashboard/server-provider-routes.js";
import type { RouteContext } from "../../../dashboard/server-types.js";
import { supervisorNodeChoice } from "../../../supervisor/node-model-choice.js";
import { supervisorNodeRunId, withNodeScope } from "../../../supervisor/node-scope.js";
import type { TaggedGoalNode } from "../../../supervisor/supervisor-types.js";
import { CommandHandler } from "../../../tasks/command-handler.js";
import { fakeKey } from "../../../tests/helpers/fake-key.js";
import { AgentBudgetTracker } from "../../multi/agent-budget-tracker.js";
import type { SharedOrchestratorDeps } from "../../multi/agent-manager.js";
import type { AgentId } from "../../multi/agent-types.js";
import { DelegationLog } from "../../multi/delegation/delegation-log.js";
import { DelegationManager } from "../../multi/delegation/delegation-manager.js";
import type { DelegationConfig, ModelTier } from "../../multi/delegation/delegation-types.js";
import { TierRouter } from "../../multi/delegation/tier-router.js";
import { Orchestrator } from "../../orchestrator.js";
import { ProviderHealthRegistry } from "../provider-health.js";
import { ProviderManager } from "../provider-manager.js";
import { ProviderModelCatalog } from "../provider-model-catalog.js";
import { buildProviderChain } from "../provider-registry.js";
import { ModelFactsStore } from "./model-facts.js";
import { probeSeats } from "./probe-seats.js";
import { readRosterView, type RosterCandidate } from "./roster-view.js";
import { seatPrice } from "./seat-price.js";
import { loadServedLists } from "./served-list.js";

const log = vi.hoisted(() => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }));
vi.mock("../../../utils/logger.js", () => ({ getLogger: () => log, getLoggerSafe: () => log, getLogRingBuffer: () => [] }));

const SEAT = "opencode";
const CONFIGURED = "lantern-base";
const NEWCOMER = "lantern-next";
const HOUR = 60 * 60 * 1000;

const IMPLEMENT = "Implement a method that adds up the lamp hours of a greenhouse bed.";
/** The same work on a bed the configured model cannot do it for. */
const HARD = "Implement a method that adds up the lamp hours of a seedling bed.";
const DEBUG = "Fix the crash in the greenhouse lamp counter: it throws a null reference error.";
const DONE = "The lamp counter total is ready.";
const GAVE_UP = "I could not finish this; I am still blocked.";

// ─── The fake account ──────────────────────────────────────────────────────

let listed: string[] = [CONFIGURED];
/** What the account answers the newcomer with, instead of a completion. */
let refusal: { status: number; message: string } | undefined;
/** The model of every request, in order; probe calls apart from the agent's. */
let probed: string[] = [];
let asked: string[] = [];
/** Of those, the turns that may use tools: the work itself. */
let worked: string[] = [];

type Body = { model: string; stream?: boolean; tools?: unknown[]; messages: Array<{ role: string; content?: unknown }> };

function probeReply(body: Body): Reply {
  if (body.messages.some((m) => m.role === "tool")) return { text: "Recorded." };
  if (body.tools?.length) return { call: { name: "record_greenhouse_reading", arguments: PROBE_ARGUMENTS } };
  const last = JSON.stringify(body.messages.at(-1)?.content ?? "");
  if (last.includes("JSON object")) return { text: PROBE_SUMMARY };
  return { text: last.includes("C# static class") ? PROBE_CSHARP : "ready" };
}

/**
 * A model writes its change, then says so. The newcomer cannot do the debugging
 * task, nor the configured model the seedling bed: those they only answer.
 */
function workReply(body: Body): Reply {
  const prompt = JSON.stringify(body.messages.filter((m) => m.role === "user"));
  const hopeless = body.model === NEWCOMER ? "Fix the crash" : "seedling bed";
  if (prompt.includes(hopeless)) return { text: GAVE_UP };
  // The write of a planning turn is refused; the turn after it is an executing one.
  const written = body.messages.some((m) => m.role === "tool" && JSON.stringify(m.content).includes("written"));
  if (written || !body.tools?.length) return { text: DONE };
  return { call: { name: LAMP_NOTE.name, arguments: { path: "notes/lamp-hours.txt", content: "total: 4" } } };
}

type Reply = { text?: string; call?: { name: string; arguments: unknown } };

function send(res: ServerResponse, status: number, value: unknown): void {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(value));
}

const wireCall = (call: NonNullable<Reply["call"]>) =>
  ({ id: "call-1", type: "function", function: { name: call.name, arguments: JSON.stringify(call.arguments) } });

function stream(res: ServerResponse, model: string, reply: Reply): void {
  const chunk = (choices: unknown[], extra: Record<string, unknown> = {}) =>
    `data: ${JSON.stringify({ id: "c", object: "chat.completion.chunk", created: 1, model, choices, ...extra })}\n\n`;
  res.writeHead(200, { "content-type": "text/event-stream" });
  const calls = reply.call && [{ index: 0, ...wireCall(reply.call) }];
  res.end(chunk([{ index: 0, delta: { role: "assistant", content: reply.text ?? "", tool_calls: calls }, finish_reason: null }])
    + chunk([{ index: 0, delta: {}, finish_reason: calls ? "tool_calls" : "stop" }])
    + chunk([], { usage: { prompt_tokens: 10, completion_tokens: 10, total_tokens: 20 } })
    + "data: [DONE]\n\n");
}

async function bodyOf(req: IncomingMessage): Promise<Body> {
  let raw = "";
  for await (const part of req) raw += String(part);
  return JSON.parse(raw) as Body;
}

async function account(req: IncomingMessage, res: ServerResponse): Promise<void> {
  if (req.method === "GET" && req.url === "/v1/models") return send(res, 200, { data: listed.map((id) => ({ id })) });
  if (req.method !== "POST" || req.url !== "/v1/chat/completions") return send(res, 404, { error: { message: "no such path" } });
  const body = await bodyOf(req);
  const probe = JSON.stringify(body.messages[0]).includes("capability check");
  (probe ? probed : asked).push(body.model);
  if (!probe && body.tools?.length) worked.push(body.model);
  if (!listed.includes(body.model)) return send(res, 404, { error: { message: "model not found" } });
  if (!probe && refusal && body.model === NEWCOMER) {
    return send(res, refusal.status, { error: { message: refusal.message } });
  }
  const reply = probe ? probeReply(body) : workReply(body);
  if (body.stream === true) return stream(res, body.model, reply);
  const toolCalls = reply.call && [wireCall(reply.call)];
  send(res, 200, {
    choices: [{
      index: 0,
      message: { role: "assistant", content: reply.text ?? "", tool_calls: toolCalls },
      finish_reason: toolCalls ? "tool_calls" : "stop",
    }],
    usage: { prompt_tokens: 10, completion_tokens: 10, total_tokens: 20 },
  });
}

// ─── The product around it ─────────────────────────────────────────────────

const LAMP_NOTE = {
  name: "file_write",
  description: "Write a note into the project.",
  inputSchema: { type: "object" as const, properties: { path: { type: "string" }, content: { type: "string" } } },
  execute: async () => ({ content: "written" }),
};

let dir: string;
let accountServer: Server;
let dashboardServer: Server;
let dashboard: string;
let manager: ProviderManager;
let router: ProviderRouter;
let catalog: ProviderModelCatalog;
let delegation: DelegationManager;
let orchestrator: Orchestrator;
let daemonStorage: DaemonStorage;
let factsDb: Database.Database;
let selection: NonNullable<ReturnType<typeof startModelSelection>>;

const listen = (server: Server): Promise<number> =>
  new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve((server.address() as AddressInfo).port)));

beforeAll(async () => {
  // Before boot, which keeps a reference to Date.now.
  vi.useFakeTimers({ toFake: ["Date"], shouldAdvanceTime: true });
  ProviderHealthRegistry.resetInstance();
  const realFetch = globalThis.fetch;
  vi.stubGlobal("fetch", (url: string | URL | Request, init?: RequestInit) => {
    const { hostname } = new URL(url instanceof Request ? url.url : url);
    if (hostname !== "127.0.0.1") throw new Error(`the scripted run reached for ${hostname}`);
    return realFetch(url, init);
  });

  dir = mkdtempSync(join(tmpdir(), "model-selection-e2e-"));
  mkdirSync(join(dir, "project", "Assets"), { recursive: true });
  accountServer = createServer((req, res) => void account(req, res));
  const baseUrls = { [SEAT]: `http://127.0.0.1:${await listen(accountServer)}/v1` };
  const credentials = { [SEAT]: { apiKey: fakeKey("sk-", "e2e-account") } };
  const models = { [SEAT]: CONFIGURED };

  manager = new ProviderManager(
    buildProviderChain([SEAT], credentials, { models, baseUrls }),
    credentials, models, join(dir, "prefs"), [SEAT], undefined, baseUrls,
  );
  router = new ProviderRouter(manager, "balanced");

  factsDb = new Database(join(dir, "facts.db"));
  const facts = new ModelFactsStore();
  facts.attach(factsDb);
  facts.replace("models.dev", [
    { feedProvider: SEAT, model: CONFIGURED, inputPricePerMillion: 3, outputPricePerMillion: 15 },
    { feedProvider: SEAT, model: NEWCOMER, inputPricePerMillion: 1, outputPricePerMillion: 5 },
  ]);

  catalog = await ProviderModelCatalog.create({
    load: (isDue) => loadServedLists([SEAT], (seat) => manager.getPrimaryProviderByName(seat), isDue),
    now: Date.now,
    ttlMs: 6 * HOUR,
  });
  manager.setModelCatalog(catalog);
  await catalog.refresh();

  selection = startModelSelection({
    config: {
      modelSelection: { mode: "auto", pins: [], exclude: [], probesPerDay: 3 },
      modelIntelligence: { dbPath: join(dir, "model-intelligence.db") },
    },
    served: { catalog, seats: probeSeats(manager, credentials, baseUrls) },
    budget: { canSpend: () => true },
    modelIntelligence: { getSeatPrice: (seat: string, model: string) => seatPrice(seat, model, facts, new Map()) },
    logger: log,
    router,
  } as unknown as ModelSelectionParams)!;

  daemonStorage = new DaemonStorage(join(dir, "daemon.db"));
  daemonStorage.initialize();
  daemonStorage.migrateBudgetSource();
  const budgetTracker = new AgentBudgetTracker(daemonStorage);
  budgetTracker.initialize();
  const tiers: Record<ModelTier, string> = {
    local: "ollama:llama3.3",
    cheap: `${SEAT}:${CONFIGURED}`,
    standard: `${SEAT}:${CONFIGURED}`,
    premium: `${SEAT}:${CONFIGURED}`,
  };
  delegation = new DelegationManager({
    config: {
      enabled: true,
      maxDepth: 2,
      maxConcurrentPerParent: 3,
      tiers,
      types: [{ name: "lamp_work", tier: "cheap", timeoutMs: 60_000, maxIterations: 3 }],
      verbosity: "quiet",
    } satisfies DelegationConfig,
    tierRouter: new TierRouter(tiers),
    providerRouter: router,
    delegationLog: new DelegationLog(daemonStorage.getDatabase()),
    eventBus: { emit: vi.fn(), on: vi.fn(), off: vi.fn() } as unknown as IEventBus<LearningEventMap>,
    budgetTracker,
    channel: { name: "cli", sendText: vi.fn(), sendMarkdown: vi.fn() } as never,
    projectPath: join(dir, "project"),
    readOnly: false,
    streamingEnabled: false,
    stradaDeps: { coreInstalled: false, warnings: [] } as never,
    parentTools: [LAMP_NOTE],
    toolMetadataByName: new ToolRegistry().getMetadataMap(),
    sharedOrchestratorDeps: { taskConfig: DEFAULT_TASK_CONFIG } as unknown as SharedOrchestratorDeps,
    apiKeys: {},
    providerCredentials: credentials,
    providerModels: models,
    providerBaseUrls: baseUrls,
    preferencesDbPath: dir,
  });
  orchestrator = new Orchestrator({
    providerManager: manager,
    providerRouter: router,
    tools: [LAMP_NOTE],
    channel: { name: "cli", connect: vi.fn(), disconnect: vi.fn(), onMessage: vi.fn(), sendText: vi.fn(), sendMarkdown: vi.fn(), isHealthy: () => true },
    projectPath: join(dir, "project"),
    readOnly: false,
    requireConfirmation: false,
  } as unknown as ConstructorParameters<typeof Orchestrator>[0]);

  const context = { providerManager: manager, providerRouter: router } as unknown as RouteContext;
  dashboardServer = createServer((req, res) => {
    if (!handleProviderRoutes(req.url ?? "", req.method ?? "GET", req, res, context)) send(res, 404, {});
  });
  dashboard = `http://127.0.0.1:${await listen(dashboardServer)}`;
}, 60_000);

afterAll(async () => {
  await orchestrator?.dispose?.();
  selection?.stop();
  manager?.shutdown();
  daemonStorage?.close();
  factsDb?.close();
  accountServer?.close();
  dashboardServer?.close();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  rmSync(dir, { recursive: true, force: true });
});

// ─── The two kinds of low-risk work ────────────────────────────────────────

/** One cheap delegation; the models its requests named. */
async function delegate(task: string): Promise<string[]> {
  asked = [];
  // A sub-agent that gives up is reported to its parent as a failure, not an answer.
  await delegation.delegate({
    type: "lamp_work",
    task,
    parentAgentId: "parent-1" as AgentId,
    depth: 0,
    mode: "sync",
    toolContext: { projectPath: join(dir, "project"), workingDirectory: dir, readOnly: false } as never,
  }).catch((error: unknown) => expect(String(error)).toContain("terminal-failure"));
  return asked;
}

let nodes = 0;

/** One supervisor node that is not critical: chosen for by the assigner's hook, run by the engine. */
async function node(task: string): Promise<string[]> {
  nodes += 1;
  const run = { taskRunId: `supervisor-${nodes}`, chatId: "owner" };
  const assigned = supervisorNodeChoice(manager)({
    id: `node-${nodes}`,
    task,
    dependsOn: [],
    assignedProvider: SEAT,
    assignedModel: CONFIGURED,
    capabilityProfile: { primary: [], preference: "speed", confidence: 0.5 },
  } as unknown as TaggedGoalNode, run);
  asked = [];
  const runner = selectAgentRunner(orchestrator as unknown as RunnerHostOrchestrator, "supervisor-node");
  const result = await runner.run(
    {
      prompt: withNodeScope(task),
      workerMode: "delegated",
      chatId: run.chatId,
      channelType: "cli",
      taskRunId: supervisorNodeRunId(run, assigned.id),
      assignedProvider: assigned.assignedProvider,
      assignedModel: assigned.assignedModel,
    } as AgentRunRequest,
    { mode: "supervisor-node", onEvent: () => {}, externalSignal: AbortSignal.timeout(20_000), deliverFinal: () => {} },
  );
  toWorkerRunResult(result);
  return asked;
}

const candidate = (model: string): RosterCandidate | undefined => readRosterView()!.candidates.find((c) => c.model === model);
const onNewcomer = (models: readonly string[]): boolean => models.includes(NEWCOMER);

/**
 * Delegations and nodes in turn until the newcomer has `verdicts` verdicts on
 * `kind`; which runs reached it. Every fourth delegation gets `hard` instead.
 */
async function trials(task: string, kind: "implementation" | "debugging", verdicts: number, hard = task): Promise<boolean[]> {
  const reached: boolean[] = [];
  while ((candidate(NEWCOMER)?.kinds?.[kind]?.n ?? 0) < verdicts) {
    const run = reached.length;
    expect(run, `no ${verdicts} ${kind} trials in ${run} runs`).toBeLessThan(verdicts * 10 + 5);
    reached.push(onNewcomer(await (run % 2 === 0 ? delegate(run % 8 === 2 ? hard : task) : node(task))));
  }
  return reached;
}

async function getJson<T>(path: string): Promise<T> {
  return (await fetch(`${dashboard}${path}`)).json() as Promise<T>;
}

/** The list the account answers with changes, and the catalog reads it again. */
async function relist(models: string[], state: RosterCandidate["state"]): Promise<void> {
  listed = models;
  await catalog.refresh();
  await vi.waitFor(() => expect(candidate(NEWCOMER)?.state).toBe(state), { timeout: 10_000 });
}

describe("the scripted run", () => {
  it("finds a model, probes it, tries it, uses it for one kind of work, leaves it when it fails and drops it when it goes", async () => {
    // One configured model.
    expect(readRosterView()).toMatchObject({ mode: "auto", priceCeiling: 12, ceilingFrom: "configured models" });
    expect(candidate(CONFIGURED)).toMatchObject({ state: "configured", price: 12 });
    expect(candidate(NEWCOMER)).toBeUndefined();

    // A second one appears on the account: found, then probed.
    await relist([CONFIGURED, NEWCOMER], "passed");
    expect(probed).toEqual(Array(5).fill(NEWCOMER));
    expect(candidate(NEWCOMER)).toMatchObject({ price: 4 });

    // Low-risk work: every fifth run of a kind is its trial.
    const implementation = await trials(IMPLEMENT, "implementation", 5, HARD);
    expect(implementation.slice(0, 10)).toEqual([false, false, false, false, true, false, false, false, false, true]);
    const debugging = await trials(DEBUG, "debugging", 5);
    expect(debugging.slice(0, 5)).toEqual([false, false, false, false, true]);
    expect(candidate(NEWCOMER)?.kinds).toMatchObject({
      implementation: { n: 5, label: "strong" },
      debugging: { n: 5, label: "weak" },
    });

    // Chosen for the one kind and not the other, every time.
    for (let i = 0; i < 4; i++) {
      expect(await delegate(IMPLEMENT)).toContain(NEWCOMER);
      expect(await node(IMPLEMENT)).toContain(NEWCOMER);
      expect(await delegate(DEBUG)).not.toContain(NEWCOMER);
      expect(await node(DEBUG)).not.toContain(NEWCOMER);
    }

    // The account's quota is spent: the same call finishes on the configured model of the same seat.
    refusal = { status: 403, message: "usage quota exceeded" };
    let models = await delegate(IMPLEMENT);
    expect(models.slice(0, 2)).toEqual([NEWCOMER, CONFIGURED]);
    expect(candidate(NEWCOMER)?.benchedUntil).toBeDefined();
    expect(ProviderHealthRegistry.getInstance().isAvailable(SEAT)).toBe(true);
    expect(await delegate(IMPLEMENT)).not.toContain(NEWCOMER);

    // The bench ends; now the account rejects a tool schema.
    vi.setSystemTime(Date.now() + HOUR);
    refusal = { status: 400, message: "Invalid tool schema: tools.0.function.parameters" };
    models = await node(IMPLEMENT);
    expect(models.slice(0, 2)).toEqual([NEWCOMER, CONFIGURED]);
    expect(candidate(NEWCOMER)?.benchedUntil).toBeDefined();
    expect(ProviderHealthRegistry.getInstance().isAvailable(SEAT)).toBe(true);
    refusal = undefined;

    // What the operator sees.
    const scores = await getJson<{ roster: { priceCeiling: number; candidates: RosterCandidate[] } }>("/api/models/scores");
    expect(scores.roster.priceCeiling).toBe(12);
    expect(scores.roster.candidates.find((c) => c.model === NEWCOMER)).toMatchObject({
      seat: SEAT, state: "passed", price: 4,
      kinds: { implementation: { label: "strong" }, debugging: { n: 5, label: "weak" } },
    });
    const activity = await getJson<{ routing: Array<{ provider: string; model?: string; reason: string }> }>("/api/agent-activity?chatId=owner");
    expect(activity.routing.filter((d) => d.model === NEWCOMER).map((d) => d.reason))
      .toContainEqual(expect.stringContaining(`instead of ${SEAT}:${CONFIGURED}`));
    expect(activity.routing.every((d) => typeof d.model === "string")).toBe(true);
    const lines = log.info.mock.calls.filter(([message]) => message === "Model pick").map(([, line]) => line as Record<string, unknown>);
    for (const line of lines) {
      for (const field of ["kind", "seat", "model", "baseline", "substituted", "label", "n", "price", "held", "why"]) {
        expect(line[field], `${field} of ${JSON.stringify(line)}`).not.toBeUndefined();
      }
    }
    expect(lines).toContainEqual(expect.objectContaining({ model: CONFIGURED, substituted: false, price: 12 }));
    expect(lines).toContainEqual(expect.objectContaining({ model: NEWCOMER, substituted: true, price: 4, label: "strong" }));
    const sendMarkdown = vi.fn();
    const commands = new CommandHandler({} as never, { sendText: vi.fn(), sendMarkdown } as never, manager);
    commands.setProviderRouter(router);
    await commands.handle("owner", "routing", ["info"]);
    expect(sendMarkdown.mock.calls[0]![1]).toContain("Models: configured 1, found 0, passed 1, rejected 0, unmeasured 0, gone 0, benched 1");

    // The bench lasts a day. Then it is used again, until the account stops listing it.
    vi.setSystemTime(Date.now() + 23 * HOUR);
    expect(await delegate(IMPLEMENT)).not.toContain(NEWCOMER);
    vi.setSystemTime(Date.now() + 2 * HOUR);
    expect(await delegate(IMPLEMENT)).toContain(NEWCOMER);

    // The account stops serving the configured model: no turn of the work asks it again. (The
    // sub-agent's own reviewer calls still name it; they fail and the run goes on.)
    listed = [NEWCOMER];
    await catalog.refresh();
    worked = [];
    await delegate(IMPLEMENT);
    expect(new Set(worked)).toEqual(new Set([NEWCOMER]));

    await relist([CONFIGURED], "gone");
    expect(await delegate(IMPLEMENT)).not.toContain(NEWCOMER);
    expect(await node(IMPLEMENT)).not.toContain(NEWCOMER);
  }, 240_000);
});
