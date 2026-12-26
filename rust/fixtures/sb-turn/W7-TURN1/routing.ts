// Supervisor routing, the consensus reviewer, the role prompt, usage accounting, the chosen
// provider of a run and the autonomy bundle, with collaborators that record every call.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-turn/W7-TURN1/routing.ts \
//     rust/fixtures/sb-turn/W7-TURN1/routing.json
//
// `SB_SEED` draws other inputs.
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, clean, int, maybe, pick, seed, some, soup } from "./common.js";
import { logs } from "./logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import * as routing from "../../../../src/agents/orchestrator-supervisor-routing.js";
import * as chosen from "../../../../src/agents/providers/selection/chosen-provider.js";
import { assignRun, installModelSelector, ModelSelector } from "../../../../src/agents/providers/selection/model-selector.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { conformanceAppliesTo, createAutonomyBundle } from "../../../../src/agents/orchestrator-autonomy-tracker.js";

pin({ now: 1_800_000_000_000, seed });
createLogger("debug", join(tmpdir(), "turn1-routing.log"));
const rec = recorder("W7-TURN1-routing");
const J = (v: any) => JSON.stringify(v) ?? "undefined";
const turn = () => new Promise((resolve) => setImmediate(resolve));

const SEATS = ["openai", "claude", "kimi", "Claude ", "anthropic", "deepseek", "zed", ""];
const MODELS = ["m1", "m2", "gpt-x", ""];
const PHASES = ["planning", "executing", "reflecting", "replanning", "complete", "failed"];

/** A provider whose name and calls show which one served. */
function provider(spec: any, push: (l: string) => void): any {
  const p: any = {
    name: spec.name,
    capabilities: { maxTokens: 1, streaming: spec.streaming === true, structuredStreaming: false, toolCalling: true, vision: spec.vision === true, systemPrompt: true },
    chat: async (system: string) => (push(`chat ${spec.id} ${system}`), { text: spec.id, toolCalls: [], stopReason: "end_turn" }),
  };
  if (spec.hasStream) p.chatStream = async (system: string) => (push(`chatStream ${spec.id} ${system}`), { text: spec.id, toolCalls: [], stopReason: "end_turn" });
  if (spec.hasStructured) p.chatStreamStructured = async (system: string) => (push(`chatStreamStructured ${spec.id} ${system}`), { text: spec.id, toolCalls: [], stopReason: "end_turn" });
  if (spec.health !== undefined) p.healthCheck = async () => (push(`healthCheck ${spec.id}`), spec.health);
  if (spec.models !== undefined) p.listModels = async () => (push(`listModels ${spec.id}`), spec.models);
  if (spec.count !== undefined) p.providerCount = spec.count;
  return p;
}
const providerSpec = (id: string, name: string) => clean({ id, name, streaming: chance(0.7), vision: chance(0.3), hasStream: chance(0.7), hasStructured: chance(0.5), health: maybe(0.3, () => chance(0.5)), models: maybe(0.3, () => ["m1"]), count: maybe(0.2, () => 1 + int(3)) });

const pickSpec = () => maybe(0.55, () => ({ seat: pick(["openai", "claude", "kimi"]), model: pick(["m1", "m2"]), why: pick(["better on this work", "newcomer trial"]) }));
/** The selector installed for a case: a chooser that answers from the data. */
function selector(spec: any, push: (l: string) => void): () => void {
  if (!spec.selector) return () => {};
  let turn = 0;
  const answer = () => {
    const p = spec.selector.picks[turn++ % spec.selector.picks.length];
    return p ? { ...p, newcomer: false, accountListedModel: false } : undefined;
  };
  return installModelSelector(new ModelSelector(
    {
      choose: (r: any) => (push(`choose ${r.kind} ${r.role} ${r.baseline.seat} ${r.baseline.model} vision=${r.vision ?? "-"}`), answer()),
      trial: (r: any) => (push(`trial ${r.kind}`), undefined),
      standing: () => ({ label: "good", n: 3, price: "unknown" }),
      stands: () => (push("stands"), true),
    } as any,
    (d: any) => push(`decision ${J([d.provider, d.model ?? null, d.reason, d.task.type, d.identityKey ?? null])}`),
    () => 1_800_000_000_000,
  ));
}

// ─── the chosen provider of a run ────────────────────────────────────────────
async function use(p: any, ops: string[], push: (l: string) => void) {
  for (const op of ops) {
    try {
      if (op === "describe") push(`is ${p.name} ${p.capabilities.streaming} ${p.providerCount ?? "-"} stream=${!!p.chatStream} structured=${!!p.chatStreamStructured} health=${!!p.healthCheck} models=${!!p.listModels}`);
      else if (op === "chat") push(`got ${(await p.chat("s", [], [])).text}`);
      else if (op === "chatStream" && p.chatStream) push(`got ${(await p.chatStream("s", [], [], () => {})).text}`);
      else if (op === "structured" && p.chatStreamStructured) push(`got ${(await p.chatStreamStructured("s", [], [], () => {})).text}`);
      else if (op === "health" && p.healthCheck) push(`got ${await p.healthCheck()}`);
      else if (op === "models" && p.listModels) push(`got ${J(await p.listModels())}`);
    } catch (error: any) {
      push(`threw ${error.message}`);
    }
  }
}
const OPS = ["describe", "chat", "chatStream", "structured", "health", "models"];
for (let i = 0; i < 160; i++) {
  const spec = clean({
    fn: pick(["chosen", "chosen", "tier", "tier", "vision", "assigned"]), kind: pick(["implementation", "analysis", "planning"]),
    info: maybe(0.8, () => clean({ providerName: maybe(0.85, () => pick(["openai", "claude", ""])), model: maybe(0.7, () => pick(["m1", "m0"])), selectionMode: maybe(0.3, () => pick(["strada-hard-pin", "strada-preference-bias"])) })),
    listed: [{ name: "openai", defaultModel: "m0" }, clean({ name: "claude", defaultModel: maybe(0.6, () => "m9") })],
    canBuild: chance(0.85), buildNull: chance(0.15), choosesModels: maybe(0.15, () => false),
    own: providerSpec("own", "own-name"), built: providerSpec("built", "built-name"), byName: chance(0.6), named: providerSpec("named", "named-name"),
    selector: chance(0.85) ? { picks: [pickSpec() ?? null, pickSpec() ?? null, pickSpec() ?? null] } : undefined,
    spec: pick(["openai:m2", "claude", ":m2", "", "kimi:", "openai:a:b"]), pinned: chance(0.25),
    vision: maybe(0.8, () => clean({ name: pick(["openai", "claude"]), model: maybe(0.6, () => "m0") })), primarySees: maybe(0.6, () => chance(0.7)),
    run: maybe(0.8, () => pick(["r1", "r2"])), assigned: maybe(0.8, () => ({ run: "r1", pick: { seat: pick(["openai", "claude"]), model: "m2", why: "w" } })), seat: pick(["openai", "Claude", "claude"]), model: maybe(0.8, () => pick(["m2", "m1"])),
    ops: some(1 + int(5), () => pick(OPS)),
  });
  // Every fourth case asks for the run and seat that were assigned.
  if (i % 4 === 0) {
    spec.fn = "assigned";
    spec.canBuild = true;
    spec.assigned = { run: "r1", pick: { seat: pick(["openai", "claude"]), model: "m2", why: "w" } };
    spec.run = chance(0.9) ? "r1" : "r2";
    spec.seat = chance(0.8) ? spec.assigned.pick.seat : "kimi";
    spec.model = chance(0.85) ? "m2" : "m1";
    if (!spec.selector) spec.selector = { picks: [null] };
  }
  await turn();
  await rec.caseAsync(`chosen ${i}`, "chosen", spec, async () => {
    const s: any = JSON.parse(J(spec));
    const trace: string[] = [];
    const push = (line: string) => { for (const l of logs()) trace.push(`log ${l}`); trace.push(line); };
    logs();
    const manager: any = {
      ...(s.choosesModels === undefined ? {} : { choosesModels: s.choosesModels }),
      getProvider: (chat: string) => (push(`getProvider ${J(chat)}`), provider(s.own, push)),
      getActiveInfo: (key: string) => (push(`getActiveInfo ${J(key)}`), s.info),
      listAvailable: () => (push("listAvailable"), s.listed),
      ...(s.canBuild ? { buildPickedProvider: (p: any, baseline: any, order?: string[]) => (push(`build ${p.seat} ${p.model} from ${baseline.seat} ${baseline.model} order=${J(order ?? null)}`), s.buildNull ? null : provider(s.built, push)) } : {}),
      getProviderByName: (name: string, model?: string) => (push(`byName ${name} ${model ?? "-"}`), s.byName ? provider(s.named, push) : null),
      ...(s.vision === undefined ? {} : { getVisionProvider: () => (push("getVision"), { provider: provider(s.own, push), ...s.vision }) }),
      getPrimaryProviderByName: (name: string, model?: string) => (push(`primary ${name} ${model ?? "-"}`), s.primarySees === undefined ? null : provider({ ...s.built, vision: s.primarySees }, push)),
    };
    const remove = selector(s, push);
    try {
      let result: any;
      if (s.fn === "chosen") result = chosen.chosenProvider(manager, s.kind);
      else if (s.fn === "tier") result = chosen.chosenTierProvider(manager, s.spec, s.pinned, s.kind);
      else if (s.fn === "vision") {
        const found = chosen.chosenVisionProvider(manager);
        push(`vision ${found?.name ?? "-"} ${(found as any)?.model ?? "-"}`);
        result = found?.provider;
      } else {
        if (s.assigned) {
          assignRun(s.assigned.run, { pick: { ...s.assigned.pick, newcomer: false, accountListedModel: false }, baseline: { seat: "openai", model: "m0" } });
        }
        const found = chosen.assignedRunProvider(manager, s.run, s.seat, s.model);
        push(`assigned ${found ? J([found.substitution.pick.seat, found.substitution.pick.model, found.substitution.baseline, found.substitution.assigned]) : "-"}`);
        result = found?.provider;
      }
      if (result) await use(result, s.ops, push);
      else push("none");
    } catch (error: any) {
      push(`threw ${error.message}`);
    } finally {
      remove();
    }
    push("end");
    return trace;
  });
}

// ─── supervisor routing ──────────────────────────────────────────────────────
const TASK_TYPES = ["planning", "code-generation", "code-review", "simple-question", "analysis", "refactoring", "debugging"];
const routed = () => chance(0.12) ? { throws: "router broke" } : clean({ provider: pick(SEATS), reason: pick(["cheapest", "best for reviews"]), model: maybe(0.4, () => pick(MODELS)), assignmentVersion: maybe(0.4, () => int(9)) });
for (let i = 0; i < 220; i++) {
  const spec = clean({
    prompt: soup(5), identityKey: pick(["id-1", ""]), fingerprint: maybe(0.3, () => "fp"), task: { type: pick(TASK_TYPES), complexity: pick(["trivial", "moderate", "complex"]), criticality: pick(["low", "high"]) },
    info: maybe(0.75, () => { const selectionMode = maybe(0.35, () => pick(["strada-hard-pin", "strada-preference-bias"])); return clean({ providerName: selectionMode === "strada-hard-pin" ? pick(SEATS) : maybe(0.85, () => pick(SEATS)), model: maybe(0.6, () => pick(MODELS)), selectionMode }); }),
    fallback: pick(["claude", " Claude ", "OpenAI", "anthropic", "custom Name"]),
    known: some(int(5), () => pick(["openai", "claude", "kimi", "deepseek", "zed"])),
    getProviderThrows: chance(0.1),
    execution: maybe(0.5, () => some(int(3), () => clean({ name: pick(SEATS), defaultModel: maybe(0.6, () => pick(MODELS)) }))),
    available: some(int(4), () => clean({ name: pick(SEATS), defaultModel: maybe(0.7, () => pick(MODELS)) })),
    routable: maybe(0.3, () => some(int(4), () => ({ name: pick(SEATS) }))),
    primary: chance(0.8),
    metadata: maybe(0.4, () => ({ provider: "meta-provider", model: pick(MODELS), assignmentVersion: int(9), catalog: { stale: chance(0.5), degraded: chance(0.5), freshnessScore: 1, alignmentScore: 1, ...(chance(0.5) ? { updatedAt: 1_700_000_000_000 } : {}) } })),
    router: maybe(0.8, () => ({ withCatalog: chance(0.4), answers: [routed(), ...some(3, routed)], records: chance(0.8) })),
    selector: maybe(0.4, () => ({ picks: [pickSpec() ?? null, pickSpec() ?? null, pickSpec() ?? null] })),
    canBuild: chance(0.8),
    down: some(int(3), () => pick(["openai", "claude", "kimi"])),
    phase: pick(PHASES), pinnedRole: maybe(0.6, () => pick(["planner", "executor", "reviewer", "synthesizer"])),
    usage: maybe(0.8, () => clean({ inputTokens: int(100), outputTokens: int(100), cacheCreationInputTokens: maybe(0.3, () => int(9)), cacheReadInputTokens: maybe(0.3, () => int(9)) })),
  });
  // Every third world knows every seat and has a selector, so the roles spread over several.
  if (i % 3 === 0) {
    const seats = ["openai", "claude", "kimi"];
    spec.known = seats;
    spec.canBuild = true;
    delete spec.info;
    spec.down = [];
    spec.router = { withCatalog: chance(0.5), records: true, answers: some(4, () => ({ provider: pick(seats), reason: "r", model: pick(["m1", "m2"]) })) };
    if (spec.router.answers.length === 0) spec.router.answers = [{ provider: "kimi", reason: "r", model: "m1" }];
    spec.selector = { picks: [{ seat: pick(seats), model: pick(["m1", "m2"]), why: "better" }] };
  }
  if (i % 2 === 1 && spec.info?.selectionMode === "strada-hard-pin") delete spec.info.providerName;
  await turn();
  await rec.caseAsync(`routing ${i}`, "routing", spec, async () => {
    const s: any = JSON.parse(J(spec));
    const trace: string[] = [];
    const push = (line: string) => { for (const l of logs()) trace.push(`log ${l}`); trace.push(line); };
    logs();
    ProviderHealthRegistry.resetInstance();
    for (const name of s.down) for (let k = 0; k < 6; k++) ProviderHealthRegistry.getInstance().recordFailure(name, "boom");
    logs();
    const stub = (id: string, name: string) => provider({ id, name }, push);
    const manager: any = {
      getProvider: (key: string) => {
        push(`getProvider ${J(key)}`);
        if (s.getProviderThrows) throw new Error("no provider");
        return stub("current", "current-name");
      },
      getActiveInfo: (key: string) => (push(`getActiveInfo ${J(key)}`), s.info),
      getProviderByName: (name: string, model?: string) => (push(`byName ${name} ${model ?? "-"}`), s.known.includes(name) ? stub(`p:${name}:${model ?? "-"}`, name) : null),
      ...(s.primary ? { getPrimaryProviderByName: (name: string, model?: string) => (push(`primary ${name} ${model ?? "-"}`), s.known.includes(name.trim().toLowerCase()) ? stub(`primary:${name}:${model ?? "-"}`, name) : null) } : {}),
      ...(s.metadata === undefined ? {} : { getRoutingMetadata: (name: string, model: string | undefined, key: string) => (push(`metadata ${name} ${model ?? "-"} ${J(key)}`), s.metadata) }),
      ...(s.execution === undefined ? {} : { listExecutionCandidates: (key: string) => (push(`executionCandidates ${J(key)}`), s.execution) }),
      listAvailable: () => (push("listAvailable"), s.available),
      ...(s.routable === undefined ? {} : { listRoutable: () => (push("listRoutable"), s.routable) }),
      ...(s.canBuild ? { buildPickedProvider: (p: any, baseline: any) => (push(`build ${p.seat} ${p.model} from ${baseline.seat} ${baseline.model}`), stub(`built:${p.seat}:${p.model}`, p.seat)) } : {}),
    };
    let asked = 0;
    const route = (kind: string) => (task: any, phase: any, options: any) => {
      push(`${kind} ${task.type} ${phase ?? "-"} ${J([options.identityKey, options.taskDescription ?? null, options.projectWorldFingerprint ?? null])}`);
      const answer = s.router.answers[asked++ % s.router.answers.length];
      if (answer.throws) throw new Error(answer.throws);
      return answer;
    };
    const ctx: any = {
      providerManager: manager,
      taskClassifier: { classify: (prompt: string) => (push(`classify ${J(prompt)}`), s.task) },
      ...(s.router ? {
        providerRouter: {
          resolve: route("resolve"),
          ...(s.router.withCatalog ? { resolveWithCatalog: route("resolveWithCatalog") } : {}),
          ...(s.router.records ? { recordDecision: (d: any) => push(`record ${J([d.provider, d.model ?? null, d.reason, d.task.type, d.identityKey ?? null])}`) } : {}),
        },
      } : {}),
      metrics: { recordTokenUsage: (a: number, b: number, c: string) => push(`metrics ${a} ${b} ${c}`) },
      rateLimiter: { recordTokenUsage: (i: number, o: number, name: string, model: string | undefined, c: any) => push(`limiter ${J([i, o, c.cacheCreationInputTokens ?? null, c.cacheReadInputTokens ?? null, model ?? null])} ${name}`) },
    };
    const out = (a: any) => a && [a.role, a.providerName, a.modelId ?? null, a.reason, a.traceSource ?? null, a.assignmentVersion ?? null, a.catalogVersion ?? null, a.substitution ? [a.substitution.pick.seat, a.substitution.pick.model, a.substitution.baseline.seat, a.substitution.baseline.model] : null];
    const remove = selector(s, push);
    const result: any = { trace };
    try {
      const fallback = stub("fallback", s.fallback);
      const strategy = routing.buildSupervisorExecutionStrategy(ctx, s.prompt, s.identityKey, fallback, s.fingerprint);
      const roles = [strategy.planner, strategy.executor, strategy.reviewer, strategy.synthesizer];
      result.strategy = roles.map(out);
      result.flags = [strategy.usesMultipleProviders, strategy.providerPinned ?? null, strategy.task.type];
      for (const role of roles) await use(role.provider, ["chat"], push);
      const pinned = s.pinnedRole ? (strategy as any)[s.pinnedRole] : null;
      result.pinned = out(routing.getPinnedToolTurnAssignment(strategy, s.phase, pinned));
      result.prompts = roles.map((role) => routing.buildSupervisorRolePrompt(ctx, strategy, role));
      const review = routing.resolveConsensusReviewAssignment(ctx, strategy.reviewer, strategy.executor, s.identityKey);
      result.review = review === null ? null : out(review);
      if (review) await use(review.provider, ["chat"], push);
      routing.recordProviderUsage(ctx, strategy.executor.providerName, s.usage, (u: any) => push(`usage ${J([u.provider, u.model ?? null, u.inputTokens, u.outputTokens, u.cacheCreationInputTokens ?? null, u.cacheReadInputTokens ?? null])}`), strategy.executor.modelId);
    } catch (error: any) {
      result.thrown = error.message;
    }
    try {
      const alone = routing.resolveSupervisorAssignment(ctx, "reviewer", s.task, "reflecting", s.identityKey, s.fallback, stub("fallback", s.fallback), s.prompt, s.fingerprint);
      result.alone = out(alone);
      await use(alone.provider, ["chat"], push);
    } finally {
      remove();
    }
    push("end");
    return result;
  });
}

// ─── the autonomy bundle ─────────────────────────────────────────────────────
const withProject = mkdtempSync(join(tmpdir(), "dotnet-"));
writeFileSync(join(withProject, "a.sln"), "");
const without = mkdtempSync(join(tmpdir(), "plain-"));
mkdirSync(join(without, "Assets"));
for (const policy of [undefined, "none"] as const) {
  for (const configured of [undefined, true, false]) {
    rec.case(`conformance ${policy} ${configured}`, "conformance", clean({ policy, configured }), () => conformanceAppliesTo(policy ? { workspacePolicy: policy } : {}, configured));
  }
}
for (let i = 0; i < 24; i++) {
  const spec = clean({
    prompt: pick(["Add a Strada module for inventory", "Fix the typo", "", "Create a new ECS system using Strada.Core", soup(8)]), budget: pick([1, 5, 40]), project: pick(["dotnet", "plain", "none"]),
    world: maybe(0.6, () => clean({ summary: maybe(0.8, () => soup(4)), fingerprint: maybe(0.8, () => "fp") })),
    loop: chance(0.5), enabled: maybe(0.4, () => chance(0.5)), core: chance(0.5), writes: some(int(5), () => pick(["Assets/A.cs", "Assets/Modules/X/Y.cs", "a.txt"])),
  });
  await turn();
  await rec.caseAsync(`bundle ${i}`, "bundle", spec, async () => {
    const s: any = JSON.parse(J(spec));
    logs();
    const project = s.project === "dotnet" ? withProject : s.project === "plain" ? without : undefined;
    const bundle = createAutonomyBundle({
      prompt: s.prompt, iterationBudget: s.budget, projectPath: project,
      projectWorldSummary: s.world?.summary, projectWorldFingerprint: s.world?.fingerprint, includeControlLoopTracker: s.loop, conformanceEnabled: s.enabled,
      stradaDeps: s.core ? ({ coreInstalled: true, modulesInstalled: false, mcpInstalled: false, warnings: [] } as any) : undefined,
    } as any);
    await turn();
    const line = logs().map((l) => l.split(project ?? "\u0000").join("<project>"));
    for (const path of s.writes) {
      bundle.taskPlanner.trackToolCall("file_write", false, { path }, "ok");
      bundle.selfVerification.track("file_write", { path }, { toolCallId: "c", content: "ok" });
    }
    return {
      logs: line,
      tracker: bundle.controlLoopTracker !== null,
      planner: bundle.taskPlanner.getStateInjection(),
      verification: bundle.selfVerification.needsVerification(),
      journal: bundle.executionJournal.buildPromptSection("planning" as any),
      conformance: bundle.stradaConformance.getPrompt(),
    };
  });
}
rec.write();
