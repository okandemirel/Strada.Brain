/**
 * A delegated sub-agent through the real DelegationManager, Orchestrator, turn
 * provider and chain, against a fake endpoint: what is asserted is the model
 * each request names.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ProviderRouter } from "../../../agent-core/routing/provider-router.js";
import { ROUTING_PRESETS } from "../../../agent-core/routing/routing-presets.js";
import type { RoutingDecision } from "../../../agent-core/routing/routing-types.js";
import type { ModelSelectionConfig } from "../../../config/model-selection-settings.js";
import { DEFAULT_TASK_CONFIG } from "../../../config/config-types.js";
import type { IEventBus, LearningEventMap } from "../../../core/event-bus.js";
import { ToolRegistry } from "../../../core/tool-registry.js";
import { DaemonStorage } from "../../../daemon/daemon-storage.js";
import { fakeKey } from "../../../tests/helpers/fake-key.js";
import { AgentBudgetTracker } from "../../multi/agent-budget-tracker.js";
import type { SharedOrchestratorDeps } from "../../multi/agent-manager.js";
import type { AgentId } from "../../multi/agent-types.js";
import { DelegationLog } from "../../multi/delegation/delegation-log.js";
import { DelegationManager } from "../../multi/delegation/delegation-manager.js";
import type { DelegationConfig, ModelTier } from "../../multi/delegation/delegation-types.js";
import { TierRouter } from "../../multi/delegation/tier-router.js";
import { ProviderHealthRegistry } from "../provider-health.js";
import { ProviderPreferenceStore } from "../provider-preferences.js";
import { installModelBenches, rosterBenches } from "./chain-model-failure.js";
import { delegationModelChoice } from "./delegation-model-choice.js";
import { ModelChooser } from "./model-chooser.js";
import { ModelRoster } from "./model-roster.js";
import { installModelSelector, ModelSelector } from "./model-selector.js";
import { installModelVerdicts, ModelVerdicts, recordOf, type ModelRecord } from "./model-verdicts.js";
import { OwnerLimits } from "./owner-limits.js";

vi.mock("../../../utils/logger.js", () => {
  const noop = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => noop, getLoggerSafe: () => noop, getLogRingBuffer: () => [] };
});

const SEAT = "opencode";
const TIERS: Record<ModelTier, string> = {
  local: "ollama:llama3.3",
  cheap: `${SEAT}:own-model`,
  standard: `${SEAT}:own-model`,
  premium: `${SEAT}:own-model`,
};
const CONFIG: DelegationConfig = {
  enabled: true,
  maxDepth: 2,
  maxConcurrentPerParent: 3,
  tiers: TIERS,
  types: [
    { name: "file_summary", tier: "cheap", timeoutMs: 60_000, maxIterations: 3 },
    { name: "code_review", tier: "cheap", timeoutMs: 60_000, maxIterations: 3 },
    { name: "module_outline", tier: "standard", timeoutMs: 60_000, maxIterations: 3 },
  ],
  verbosity: "quiet",
};

let dir: string;
let daemonStorage: DaemonStorage;
let roster: ModelRoster;
let records: ModelRecord[];
let sent: string[];
let refused: Set<string>;
/** Models that answer with a server error. */
let broken: Set<string>;
/** Answers that ask for a tool before the sub-agent can finish, so its run has another turn. */
let toolTurns: number;
/** What a model that answers says. */
let answer: string;
const cleanups: Array<() => void> = [];

beforeEach(() => {
  ProviderHealthRegistry.resetInstance();
  dir = mkdtempSync(join(tmpdir(), "delegation-choice-"));
  mkdirSync(join(dir, "project"), { recursive: true });
  daemonStorage = new DaemonStorage(join(dir, "daemon.db"));
  daemonStorage.initialize();
  daemonStorage.migrateBudgetSource();
  roster = new ModelRoster(":memory:");
  records = [];
  sent = [];
  refused = new Set();
  broken = new Set();
  toolTurns = 0;
  answer = "The summary is ready.";
  vi.stubGlobal("fetch", vi.fn(async (_url: unknown, init?: { body?: unknown }) => {
    const { model } = JSON.parse(String(init?.body)) as { model: string };
    sent.push(model);
    if (refused.has(model)) {
      return new Response(JSON.stringify({ error: { message: "usage quota exceeded" } }), { status: 403 });
    }
    if (broken.has(model)) {
      return new Response(JSON.stringify({ error: { message: "upstream fell over" } }), { status: 500, headers: { "retry-after": "0" } });
    }
    const call = toolTurns > 0 ? [{ id: `call-${toolTurns--}`, type: "function", function: { name: "lantern_lookup", arguments: "{}" } }] : undefined;
    return new Response(JSON.stringify({
      choices: [{ index: 0, message: { role: "assistant", content: call ? "" : answer, tool_calls: call }, finish_reason: call ? "tool_calls" : "stop" }],
      usage: { prompt_tokens: 10, completion_tokens: 10, total_tokens: 20 },
    }), { status: 200, headers: { "content-type": "application/json" } });
  }));
  cleanups.push(installModelBenches(rosterBenches(roster, Date.now, () => {})));
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  roster.close();
  daemonStorage.close();
  rmSync(dir, { recursive: true, force: true });
});

/** One configured model and one newcomer that passed the probe, both on one seat. */
function installSelection(record: (decision: RoutingDecision) => void = () => {}): void {
  const seats = { list: () => [{ seat: SEAT, configuredModel: "own-model" }] };
  const settings: ModelSelectionConfig = { mode: "auto", pins: [], exclude: [], probesPerDay: 3 };
  const price = () => ({ input: 1, output: 1 });
  const listed = [{ id: "own-model" }, { id: "new-model" }];
  roster.sync(SEAT, listed.map((entry) => entry.id), Date.now());
  roster.record(SEAT, "new-model", { state: "passed" }, Date.now());
  const chooser = new ModelChooser({
    limits: new OwnerLimits({ settings, seats, configuredSpecs: [], price }),
    seats,
    served: () => listed,
    roster,
    records: () => records,
    price,
    facts: () => undefined,
    available: () => true,
    weights: () => ROUTING_PRESETS.balanced,
    now: Date.now,
  });
  cleanups.push(installModelSelector(new ModelSelector(chooser, record, Date.now)));
}

function proven(): void {
  const verdicts = recordOf(Array.from({ length: 12 }, () => ({ success: true })));
  records = [{ seat: SEAT, model: "new-model", kinds: { coordination: verdicts, analysis: verdicts }, pooled: verdicts }];
}

const LOOKUP = {
  name: "lantern_lookup",
  description: "Read one lantern's stored total.",
  inputSchema: { type: "object" as const, properties: {} },
  execute: async () => ({ content: "total: 4" }),
};

function manager(tierRouter = new TierRouter(TIERS), providerRouter?: ProviderRouter, parentTools: unknown[] = []): DelegationManager {
  const budgetTracker = new AgentBudgetTracker(daemonStorage);
  budgetTracker.initialize();
  const toolRegistry = new ToolRegistry();
  const built = new DelegationManager({
    config: CONFIG,
    tierRouter,
    providerRouter,
    delegationLog: new DelegationLog(daemonStorage.getDatabase()),
    eventBus: { emit: vi.fn(), on: vi.fn(), off: vi.fn() } as unknown as IEventBus<LearningEventMap>,
    budgetTracker,
    channel: { name: "invented", sendText: vi.fn(), sendMarkdown: vi.fn() } as never,
    projectPath: join(dir, "project"),
    readOnly: false,
    streamingEnabled: false,
    stradaDeps: { coreInstalled: false, warnings: [] } as never,
    parentTools: parentTools as never,
    toolMetadataByName: toolRegistry.getMetadataMap(),
    sharedOrchestratorDeps: { taskConfig: DEFAULT_TASK_CONFIG } as unknown as SharedOrchestratorDeps,
    apiKeys: {},
    providerCredentials: { [SEAT]: { apiKey: fakeKey("sk-", "invented") } },
    providerModels: { [SEAT]: "own-model" },
    providerBaseUrls: { [SEAT]: "http://127.0.0.1:1/v1" },
    preferencesDbPath: dir,
  });
  return built;
}

async function delegate(sub: DelegationManager, type = "file_summary"): Promise<string[]> {
  const from = sent.length;
  const result = await sub.delegate({
    type,
    task: "Explain how the lantern counter keeps its total.",
    parentAgentId: "parent-1" as AgentId,
    depth: 0,
    mode: "sync",
    toolContext: { projectPath: join(dir, "project"), workingDirectory: dir, readOnly: false } as never,
  });
  expect(result.content).toContain(answer);
  return sent.slice(from);
}

it("a delegation closes the preferences database it opened, whether its run succeeds or fails", async () => {
  const opened = vi.spyOn(ProviderPreferenceStore.prototype, "initialize");
  const closed = vi.spyOn(ProviderPreferenceStore.prototype, "close");
  cleanups.push(() => vi.restoreAllMocks());
  installSelection();

  await delegate(manager());
  expect(closed.mock.contexts).toEqual(opened.mock.contexts);

  broken.add("own-model").add("new-model");
  await delegate(manager()).catch(() => {});
  expect(opened.mock.calls.length).toBeGreaterThan(1);
  expect(new Set(closed.mock.contexts)).toEqual(new Set(opened.mock.contexts));
}, 60_000);

describe("a delegated sub-agent's model", () => {
  it("is the tier's while nothing is measured better", async () => {
    installSelection();
    expect(new Set(await delegate(manager()))).toEqual(new Set(["own-model"]));
  });

  it("is a proven newcomer's, on the wire of the sub-agent's own turns", async () => {
    installSelection();
    proven();
    expect(new Set(await delegate(manager()))).toEqual(new Set(["new-model"]));
  });

  it("falls back to the tier's model in the same call when the pick is refused, the seat unharmed", async () => {
    installSelection();
    proven();
    refused.add("new-model");

    const models = await delegate(manager());

    expect(models.slice(0, 2)).toEqual(["new-model", "own-model"]);
    expect(roster.benchedUntil(SEAT, "new-model", Date.now())).toBeDefined();
    expect(ProviderHealthRegistry.getInstance().isAvailable(SEAT)).toBe(true);
  });

  it("does not go back to a model that just failed its run", async () => {
    installSelection();
    proven();
    broken.add("new-model");
    toolTurns = 1;

    const models = await delegate(manager(undefined, undefined, [LOOKUP]));

    const answered = models.indexOf("own-model");
    expect(answered).toBeGreaterThan(0);
    expect(new Set(models.slice(answered))).toEqual(new Set(["own-model"]));
    expect(models.length - answered).toBeGreaterThan(1);
  });

  it("is a trial newcomer's on every fifth cheap delegation", async () => {
    installSelection();
    const sub = manager();
    const runs: string[] = [];
    for (let i = 0; i < 5; i++) runs.push([...new Set(await delegate(sub))].join(","));

    expect(runs).toEqual(["own-model", "own-model", "own-model", "own-model", "new-model"]);
  });

  it("is never a trial's for a review", async () => {
    installSelection();
    const sub = manager();
    const runs: string[] = [];
    for (let i = 0; i < 5; i++) runs.push([...new Set(await delegate(sub, "code_review"))].join(","));

    expect(new Set(runs)).toEqual(new Set(["own-model"]));
  });

  it("stays the tier's when DELEGATION_TIER_CHEAP sets it", async () => {
    installSelection();
    proven();
    vi.stubEnv("DELEGATION_TIER_CHEAP", `${SEAT}:own-model`);
    expect(new Set(await delegate(manager()))).toEqual(new Set(["own-model"]));
  });

  it("stays the tier's when the dashboard overrides the type's tier", async () => {
    installSelection();
    proven();
    const router = new TierRouter(TIERS);
    router.setOverride("file_summary", "standard");
    expect(new Set(await delegate(manager(router)))).toEqual(new Set(["own-model"]));
  });

  it("is never a trial's above the cheap tier", async () => {
    installSelection();
    const sub = manager();
    const runs: string[] = [];
    for (let i = 0; i < 5; i++) runs.push([...new Set(await delegate(sub, "module_outline"))].join(","));

    expect(new Set(runs)).toEqual(new Set(["own-model"]));
  });

  it("is logged, and fallen back to, as what it runs when the tier spec names a model it never sends", async () => {
    installSelection();
    proven();
    refused.add("new-model");
    const spec = `${SEAT}:retired-model`;
    const log = new DelegationLog(daemonStorage.getDatabase());

    const models = await delegate(manager(new TierRouter({ ...TIERS, cheap: spec })));

    expect(models.slice(0, 2)).toEqual(["new-model", "own-model"]);
    expect(models).not.toContain("retired-model");
    expect(log.getHistory().map((entry) => entry.model)).toEqual(["new-model"]);
    await delegate(manager(new TierRouter({ ...TIERS, cheap: spec })));
    expect(log.getHistory().map((entry) => entry.model)).toContain("own-model");
  });

  it("is never a trial's on a retry at a higher tier", () => {
    installSelection();
    const picks = (escalatedFrom?: ModelTier) => Array.from({ length: 5 }, (_, i) => delegationModelChoice(
      { buildPickedProvider: () => ({}) as never, getActiveInfo: () => ({ providerName: SEAT, model: "own-model" }) },
      undefined,
      {
        run: `run-${escalatedFrom ?? "first"}-${i}`, tier: "cheap", type: "file_summary", escalatedFrom,
        task: "Explain how the lantern counter keeps its total.", chatId: "chat", spec: { name: SEAT, model: "own-model" },
      },
    ).chosen?.model);

    expect(picks("local").filter(Boolean)).toEqual([]);
    expect(picks().filter(Boolean)).toEqual(["new-model"]);
  });

  it("shows its substitution in every chat's routing view", async () => {
    const decisions: RoutingDecision[] = [];
    installSelection((decision) => decisions.push(decision));
    proven();
    await delegate(manager());
    expect(decisions.map((decision) => [decision.model, decision.shared])).toEqual([["new-model", true]]);
  });

  it("files its verdict under the model that did the work", async () => {
    installSelection();
    proven();
    cleanups.push(installModelVerdicts(new ModelVerdicts(roster, () => true, Date.now)));
    // Production hands every sub-agent the router, which is what records outcomes.
    const seat = { name: SEAT, label: SEAT, defaultModel: "own-model" };
    const router = new ProviderRouter({
      listAvailable: () => [seat],
      listExecutionCandidates: () => [seat],
      isAvailable: () => true,
      getActiveInfo: () => ({ providerName: SEAT, model: "own-model" }),
    } as never, "balanced");
    const sub = manager(new TierRouter(TIERS), router);
    const filed = () => roster.verdicts(0).map((row) => `${row.seat}:${row.model}:${row.kind}:${row.success}`);

    await delegate(sub);
    expect(filed()).toEqual([`${SEAT}:new-model:analysis:true`]);

    refused.add("new-model");
    await delegate(sub);
    expect(filed()).toEqual([`${SEAT}:own-model:analysis:true`, `${SEAT}:new-model:analysis:true`]);
  });

  it("files a failure when the sub-agent's own answer says the work was not done", async () => {
    installSelection();
    proven();
    answer = "I was unable to complete the task. No files were created.";
    cleanups.push(installModelVerdicts(new ModelVerdicts(roster, () => true, Date.now)));
    const seat = { name: SEAT, label: SEAT, defaultModel: "own-model" };
    const router = new ProviderRouter({
      listAvailable: () => [seat],
      listExecutionCandidates: () => [seat],
      isAvailable: () => true,
      getActiveInfo: () => ({ providerName: SEAT, model: "own-model" }),
    } as never, "balanced");

    await delegate(manager(new TierRouter(TIERS), router));

    expect(roster.verdicts(0).map((row) => `${row.model}:${row.success}`)).toEqual(["new-model:false"]);
  });

  it("gives a review the reviewing rules: a short strong record takes other work and no review", async () => {
    installSelection();
    const verdicts = recordOf(Array.from({ length: 6 }, () => ({ success: true })));
    records = [{ seat: SEAT, model: "new-model", kinds: { analysis: verdicts, review: verdicts }, pooled: verdicts }];
    const sub = manager();

    expect(new Set(await delegate(sub, "file_summary"))).toEqual(new Set(["new-model"]));
    expect(new Set(await delegate(sub, "code_review"))).toEqual(new Set(["own-model"]));
  });
});
