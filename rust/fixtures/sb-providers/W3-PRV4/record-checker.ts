// Records what record.ts leaves out of unit W3-PRV4: verdicts, outages, unresponsive models, the
// provider of a worker turn, a run's own choice, the roster view's records, more of the chooser
// and of `/routing info`, whole second opinions, the process behind one, and managers whose chains
// are used. `rust/crates/sb-providers/tests/w3_prv4_checker_replay.rs` runs the cases on the port.
//
//   node rust/crates/sb-replay/node/record.mjs \
//     rust/fixtures/sb-providers/W3-PRV4/record-checker.ts \
//     rust/fixtures/sb-providers/W3-PRV4/checker.json
//
// The only programs started are `bash` and files this script writes.
import { chmodSync, existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { ProviderManager } from "../../../../src/agents/providers/provider-manager.js";
import { ProviderPreferenceStore } from "../../../../src/agents/providers/provider-preferences.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import * as outage from "../../../../src/agents/providers/provider-outage.js";
import { ModelRoster, DAY_MS } from "../../../../src/agents/providers/selection/model-roster.js";
import { OwnerLimits } from "../../../../src/agents/providers/selection/owner-limits.js";
import { ModelChooser } from "../../../../src/agents/providers/selection/model-chooser.js";
import * as verdict from "../../../../src/agents/providers/selection/model-verdicts.js";
import { UnresponsiveModels } from "../../../../src/agents/providers/selection/model-unresponsive.js";
import { taskAwareProvider } from "../../../../src/agents/providers/selection/task-aware-provider.js";
import { chooseForRun } from "../../../../src/agents/providers/selection/run-choice.js";
import { ModelSelector, assignmentOf, installModelSelector, noteMemberFailed } from "../../../../src/agents/providers/selection/model-selector.js";
import { withSelectionConversation } from "../../../../src/agents/providers/selection/conversation-hold.js";
import { installRosterView, readRosterView, withRecords } from "../../../../src/agents/providers/selection/roster-view.js";
import { routingInfoText } from "../../../../src/agents/providers/selection/routing-info.js";
import { makeCodexSpawn, runCodexSecondOpinion } from "../../../../src/agents/review/codex-second-opinion.js";

/* eslint-disable @typescript-eslint/no-explicit-any */

const work = mkdtempSync(join(tmpdir(), "w3prv4-checker-"));
createLogger("debug", join(work, "record.log"));
const out = recorder("W3-PRV4");
const rand = random(Number(process.env.SB_SEED ?? 9091));
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => rand() < p;
const many = <T>(max: number, make: (i: number) => T, min = 0): T[] => Array.from({ length: min + int(max - min + 1) }, (_, i) => make(i));

const START = 4_000_000_000_000;
let now = START;
const realNow = Date.now;
Date.now = () => now;

const plain = <T>(value: T): any => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
const tried = <T>(call: () => T): any => {
  try { return { ok: plain(call()) }; } catch (error: any) { return { err: error.message }; }
};
const lines: any[] = [];
for (const level of ["debug", "info", "warn", "error"] as const) {
  (getLogger() as any)[level] = (message: string, meta?: unknown) => {
    if (!/^Provider (ready|call)|^Skipping provider/.test(message)) lines.push({ level, message, meta: meta === undefined ? null : plain(meta) });
  };
}
const capture = (): (() => any[]) => {
  const from = lines.length;
  return () => lines.slice(from);
};

const KINDS = ["planning", "implementation", "review", "analysis", "coordination", "debugging"] as const;
const TASKS = ["planning", "code-generation", "code-review", "simple-question", "conversational", "analysis", "refactoring", "destructive-operation", "debugging"] as const;
const SEATS = ["claude", "anthropic", "openai", "deepseek", "groq", "ollama", "opencode", "nobody", "chain(openai\u2192groq)"];
const taskOf = () => ({ type: pick(TASKS), complexity: "simple", criticality: "low" });

// ── What the runs showed of each model ─────────────────────────────────────
function verdicts(): void {
  for (let i = 0; i < 40; i += 1) {
    now = START;
    const seats = ["claude", "openai", "opencode"].slice(0, 1 + int(3));
    const roster = new ModelRoster(":memory:");
    const uninstall = verdict.installModelVerdicts(new verdict.ModelVerdicts(roster, (seat) => seats.includes(seat), Date.now));
    const runs = ["r1", "r2", "r3", ""];
    // Half the stories stay with one kind and seat, so that labels are reached.
    const narrow = chance(0.5);
    const evidence = () => ({ admits: chance(0.3), undone: chance(0.2), changed: pick(["yes", "no", "unknown"] as const), claims: chance(0.5) });
    const work = () => ({
      provider: narrow ? "openai" : pick(SEATS), model: narrow ? "m1" : pick([undefined, "", "m1", "opencode/m1", "M1"]), modelUnconfirmed: chance(0.1) ? pick([true, false]) : undefined,
      role: pick(["planner", "executor", "executor", "reviewer", "synthesizer"]),
      phase: pick(["planning", "executing", "executing", "reflecting", "synthesis", "completion-review", "shell-review"]),
      source: pick(["supervisor-strategy", "tool-turn-affinity", "tool-turn-affinity", "synthesis", "completion-review"]),
      reason: "why", task: narrow ? { ...taskOf(), type: "code-generation" } : taskOf(), timestamp: 1,
      taskRunId: narrow ? `n${int(40)}` : pick([undefined, ...runs]),
    });
    const done = capture();
    const steps: any[] = [];
    for (let j = 0; j < 60; j += 1) {
      now += pick([0, 1, 1000, DAY_MS / 2, ...(narrow ? [] : [9 * DAY_MS])]);
      const op = pick(["trace", "trace", "outcome", "outcome", "outcome", "result", "verify", "kind", "worker", "records"]);
      const run = narrow ? `n${int(40)}` : pick(runs);
      const step: any = { op, run, now };
      if (op === "trace") verdict.noteModelTrace((step.trace = work()) as any);
      else if (op === "outcome") {
        step.outcome = { ...work(), status: pick(["approved", "approved", "continued", "replanned", "blocked", "failed"]), awaitsOwner: chance(0.1) ? true : undefined, telemetry: pick([undefined, {}, { outputTokens: 0 }, { outputTokens: 5 }]) };
        verdict.noteModelOutcome(step.outcome);
      } else if (op === "result") verdict.noteRunResult(run, (step.evidence = evidence()));
      else if (op === "verify") verdict.noteNodeVerification(run, (step.success = chance(0.6)));
      else if (op === "kind") verdict.noteRunKind(run, (step.kind = pick(KINDS)));
      else if (op === "worker") { const w = verdict.workerOfRun(run); step.result = w ? [w.seat, w.model] : null; }
      else step.result = null;
      steps.push(step);
    }
    // The last note finds the database closed.
    const active = new verdict.ModelVerdicts(roster, () => true, Date.now);
    const records = active.records().map((r) => ({ ...r, kinds: Object.entries(r.kinds) }));
    const rows = roster.verdicts(0);
    roster.close();
    verdict.noteRunResult("r1", { admits: false, undone: false, changed: "no", claims: false });
    uninstall();
    verdict.noteRunKind("r1", "review");
    out.case(`verdicts ${i}`, "verdicts", { seats, steps: plain(steps) }, () => ({ results: steps.map((s) => s.result ?? null), records: plain(records), rows: plain(rows), after: verdict.workerOfRun("r1") ?? null, logs: done() }));
  }
  // What is remembered of a run is dropped after a thousand others.
  for (const count of [999, 1000, 1001]) {
    now = START;
    const roster = new ModelRoster(":memory:");
    const v = new verdict.ModelVerdicts(roster, () => true, Date.now);
    const trace = (taskRunId: string): any => ({ provider: "openai", model: "m", role: "executor", phase: "executing", source: "tool-turn-affinity", reason: "", task: { type: "planning", complexity: "simple", criticality: "low" }, timestamp: 1, taskRunId });
    v.noteRunKind("first", "review");
    v.noteRunResult("first", { admits: true, undone: false, changed: "no", claims: false });
    v.noteTrace(trace("first"));
    for (let i = 0; i < count; i += 1) { v.noteRunKind(`r${i}`, "planning"); v.noteTrace(trace(`r${i}`)); v.noteRunResult(`r${i}`, { admits: false, undone: false, changed: "yes", claims: false }); }
    v.noteOutcome({ ...trace("first"), status: "approved" });
    out.case(`remembered runs ${count}`, "remembered", { count }, () => ({ worker: v.workerOf("first") ? true : false, rows: plain(roster.verdicts(0)) }));
    roster.close();
  }
}

// ── The whole chain down ───────────────────────────────────────────────────
function outages(): void {
  for (let i = 0; i < 60; i += 1) {
    ProviderHealthRegistry.resetInstance();
    ProviderHealthRegistry.clearFailureLog();
    outage.setLiveChainMemberNames([]);
    const names = ["claude", "openai", "groq", "opencode", "kimi", "chain(openai\u2192groq)"];
    // Never back to where an earlier case was: the port's failure log is the thread's.
    now = START + i * 1000 * DAY_MS;
    const steps: any[] = [];
    for (let j = 0; j < 14; j += 1) {
      const by = pick([0, 1000, 29_999, 30_000, 61_000, 3_600_000, 9 * 3_600_000]);
      now += by;
      const op = pick(["fail", "fail", "down", "down", "quota", "stop", "overload", "ok", "probe", "live", "none"]);
      const step: any = { op, by, name: pick(names), ms: pick([1000, 60_000, 5_400_000, 30 * 3_600_000]), live: many(4, () => pick([...names, "anthropic", "OpenAI ", " ", ""])) };
      const health = ProviderHealthRegistry.getInstance();
      if (op === "fail") health.recordFailure(step.name, "down \u{1F600}");
      else if (op === "down") for (const name of names.slice(0, 5)) { if (chance(0.8)) { (step.downs ??= []).push(name); health.recordQuotaExhaustedShort(name, "429"); } }
      else if (op === "quota") health.recordQuotaExhausted(step.name, "quota");
      else if (op === "stop") health.recordQuotaHardStop(step.name, step.ms, "quota");
      else if (op === "overload") health.recordOverloaded(step.name, "529");
      else if (op === "ok") health.recordSuccess(step.name);
      else if (op === "probe") health.recordSuccess(step.name, "probe");
      else if (op === "live") outage.setLiveChainMemberNames(step.live);
      const at = pick([undefined, undefined, now - 5000, now + 7_200_000, NaN]);
      step.at = at === undefined ? null : String(at);
      step.since = pick([0, 5000, 3_600_000]);
      step.result = {
        cooling: outage.allProvidersCoolingDownMs(),
        failures: outage.providerFailuresSince(now - step.since),
        newest: String(at === undefined ? outage.msSinceNewestProviderFailure() : outage.msSinceNewestProviderFailure(at)),
        described: at === undefined ? outage.describeProviderOutage() : outage.describeProviderOutage(at),
        member: outage.isCurrentChainMemberName(step.name),
      };
      steps.push(step);
    }
    out.case(`outage ${i}`, "outage", { start: START + i * 1000 * DAY_MS, steps: plain(steps) }, () => steps.map((s) => s.result));
  }
  outage.setLiveChainMemberNames([]);
  ProviderHealthRegistry.resetInstance();
}

// ── A model that answers nothing ───────────────────────────────────────────
function unresponsive(): void {
  now = START;
  for (let i = 0; i < 40; i += 1) {
    const store = new ProviderPreferenceStore(":memory:");
    const before = [tried(() => store.get("a")), tried(() => store.set("a", "x")), tried(() => store.delete("a")), tried(() => store.getMostRecent()), tried(() => store.claimOnce("m"))];
    store.initialize();
    const models = new UnresponsiveModels(store, "global");
    const done = capture();
    const steps: any[] = [];
    for (let j = 0; j < 16; j += 1) {
      const step: any = { op: pick(["set", "silent", "silent", "silent", "silent", "answers", "get"]), provider: pick(["openai", "OpenAI ", "claude", "anthropic", "mine"]), model: pick(["", "m", "openai/m", "m", "anthropic/m"]), mode: pick([undefined, undefined, "strada-hard-pin"]) };
      if (chance(0.5)) step.provider = "openai";
      if (step.op === "set") step.result = tried(() => store.set("global", step.provider, step.model, step.mode));
      else if (step.op === "silent") step.result = tried(() => models.unresponsive(step.provider, step.model));
      else if (step.op === "answers") step.result = tried(() => models.responsive(step.provider, step.model));
      else step.result = tried(() => store.get("global")?.providerName ?? null);
      steps.push(step);
    }
    store.close();
    const closed = [tried(() => models.unresponsive("z", "z")), tried(() => models.unresponsive("z", "z")), tried(() => store.get("a"))];
    out.case(`unresponsive ${i}`, "unresponsive", { steps: plain(steps) }, () => ({ before, results: steps.map((s) => s.result), closed, logs: done() }));
  }
}

// ── The provider of a worker turn, and a run's own choice ──────────────────
const pickOf = () => ({ seat: pick(["openai", "groq"]), model: pick(["m1", "m2"]), newcomer: chance(0.5), accountListedModel: chance(0.5), why: "better" });
const baseOf = () => ({ seat: pick(["openai", "claude"]), model: pick(["m1", "base"]) });
async function turns(): Promise<void> {
  now = START;
  for (let i = 0; i < 160; i += 1) {
    const calls: any[] = [];
    const answers = { byName: pick(["p", "p", "null", "throw", "none"]), primary: pick(["p", "null", "none"]), ordered: pick(["p", "null", "throw", "none"]), picked: pick(["p", "null", "none"]) };
    const ranked = pick([[], ["openai"], ["groq", "openai"], ["openai", "groq", "claude"], ["groq", "groq", "claude"], "throw", "throw"]);
    const seat = (name: string, how: string) => how === "none" ? {} : { [name]: (...args: any[]) => { calls.push([name, ...plain(args)].map((a) => a ?? null)); if (how === "throw") throw new Error(`${name} failed`); return how === "null" ? null : { name }; } };
    const seats: any = { ...seat("getProviderByName", answers.byName), ...seat("getPrimaryProviderByName", answers.primary), ...seat("buildResilientProviderWithOrder", answers.ordered), ...seat("buildPickedProvider", answers.picked) };
    const router = chance(0.85) ? { resolveRanked: (_t: any, phase: any, options: any) => { calls.push(["ranked", phase ?? null, options?.identityKey ?? null]); if (ranked === "throw") throw new Error("no rank"); return ranked as string[]; } } : undefined;
    const task = chance(0.85) ? taskOf() : undefined;
    const phase = pick([undefined, "executing"]);
    const substitution = chance(0.6) ? { pick: pickOf(), baseline: baseOf(), ...(chance(0.4) ? { assigned: true } : {}) } : undefined;
    const primary = substitution && chance(0.85) ? substitution.pick.seat : "openai";
    const options = chance(0.92) ? { modelId: substitution && chance(0.85) ? substitution.pick.model : pick([undefined, "m1", ""]), identityKey: pick([undefined, "", "u1"]), pinned: pick([undefined, false, true]), substitution } : undefined;
    const failed = substitution && chance(0.35) ? [substitution.pick.seat, substitution.pick.model] : null;
    const input = { answers, ranked, router: router !== undefined, task: task ?? null, phase: phase ?? null, primary, options: options ?? null, failed };
    const selector = new ModelSelector({} as any, () => {}, Date.now);
    const uninstall = installModelSelector(selector);
    const result = await withSelectionConversation({ chatId: `chat-${i}` }, async () => {
      if (failed) noteMemberFailed(failed[0]!, failed[1]!);
      return tried(() => taskAwareProvider(seats, router as any, primary, task as any, phase, options as any)?.name ?? null);
    });
    uninstall();
    out.case(`turn ${i}`, "turn", plain(input), () => ({ result, calls }));
  }
  for (let i = 0; i < 80; i += 1) {
    const calls: any[] = [];
    const chosen = chance(0.8) ? pickOf() : undefined;
    const breaks = chance(0.1);
    const chooser: any = {
      choose: (r: any) => { calls.push(["choose", r.kind, r.role, r.baseline.seat, r.baseline.model, r.tier ?? null, r.vision ?? null]); if (breaks) throw new Error("no choice"); return chosen; },
      trial: (r: any) => { calls.push(["trial", r.kind]); return undefined; },
      standing: () => ({ label: "unproven", n: 0, price: "unknown" }), stands: () => true,
    };
    const installed = chance(0.9);
    const how = pick(["p", "p", "p", "null", "none", "throw"]);
    const active = pick([undefined, { providerName: "openai", model: "m", selectionMode: "strada-hard-pin" }, { providerName: "openai", model: "m", selectionMode: "strada-preference-bias" }]);
    const manager: any = {
      ...(chance(0.3) ? { choosesModels: false } : {}),
      getActiveInfo: (key: string) => { calls.push(["active", key]); return active; },
      listAvailable: () => { calls.push(["available"]); return [{ name: "openai", defaultModel: "own" }]; },
      ...(how === "none" ? {} : { buildPickedProvider: (p: any, b: any, order: any) => { calls.push(["build", p.seat, p.model, b.seat, b.model, order ?? null]); if (how === "throw") throw new Error("no build"); return how === "p" ? { name: "p" } : null; } }),
    };
    const request: any = { kind: pick(KINDS), role: pick([undefined, "worker", "unmeasured"]), seat: pick(["openai", "claude"]), model: pick([undefined, "base"]), identityKey: pick([undefined, "u1"]), tier: pick([undefined, "cheap"]), vision: pick([undefined, true]), trial: pick([undefined, true]) };
    const decisions: any[] = [];
    const uninstall = installed ? installModelSelector(new ModelSelector(chooser, (d) => decisions.push(plain(d)), Date.now)) : () => {};
    const roster = new ModelRoster(":memory:");
    const v = new verdict.ModelVerdicts(roster, () => true, Date.now);
    const off = verdict.installModelVerdicts(v);
    const done = capture();
    const results = Array.from({ length: 6 }, () => tried(() => chooseForRun(manager, "run-1", request)));
    v.noteOutcome({ provider: "openai", model: "m", role: "executor", phase: "executing", source: "tool-turn-affinity", reason: "", task: { type: "conversational", complexity: "simple", criticality: "low" }, timestamp: 1, taskRunId: "run-1", status: "approved" } as any);
    const assigned = plain(assignmentOf("run-1"));
    off();
    uninstall();
    out.case(`run ${i}`, "run", plain({ chosen: chosen ?? null, breaks, installed, how, active: active ?? null, choosesModels: manager.choosesModels ?? null, request }), () => ({ results, assigned, kind: roster.verdicts(0)[0]!.kind, calls, decisions, logs: done() }));
    roster.close();
  }
}

// ── More of the chooser: models that left, what is local, what the owner named ─
const MODELS = ["gpt-5.2", "gpt-5.2-mini", "claude-sonnet-5", "deepseek-chat", "big-pickle-free", "kimi-k2", "cheap-1", "dear-1"];
function chooser(): void {
  now = START;
  for (let i = 0; i < 150; i += 1) {
    const seats = [{ seat: "openai", configuredModel: "gpt-5.2" }, { seat: "ollama", configuredModel: "llama3.3" }, { seat: "claude", configuredModel: "claude-sonnet-5" }].slice(0, 1 + int(3));
    const served = seats.map(({ seat }) => [seat, [...new Set(many(4, () => pick([...MODELS, "llama3.3"])))].map((id) => ({ id }))] as const);
    const prices = [...MODELS, "llama3.3"].map((m) => [m, chance(0.15) ? null : { input: pick([0, 0.5, 2, 20]), output: pick([0, 1, 8, 80]) }] as const);
    const table = new Map(prices);
    const price = (_s: string, m: string) => table.get(m) ?? undefined;
    const settings = { mode: "auto", exclude: many(1, () => pick(["*mini", "ollama:*"])), pins: chance(0.15) ? [{ seat: "openai", model: pick(MODELS) }] : [], priceCeiling: pick([undefined, undefined, 100]), probesPerDay: 3 };
    const specs = many(3, () => pick(["openai:dear-1", "claude:kimi-k2", "ollama:cheap-1", "junk"]));
    const store = new ModelRoster(":memory:");
    // Every model once stood in the seat's list; those not served now are gone.
    const rows = seats.flatMap(({ seat }) => [...MODELS, "llama3.3"].filter(() => chance(0.6)).map((model) => ({ seat, model, state: pick(["passed", "passed", "passed", "rejected", "found"]) })));
    for (const row of rows) {
      store.startAttempt(row.seat, row.model, START);
      if (row.state !== "found") store.record(row.seat, row.model, row.state === "passed" ? { state: "passed" } : { state: "rejected", failedCheck: "tool", reason: "r" }, START);
    }
    const synced = served.filter(() => chance(0.8)).map(([seat, list]) => [seat, list.map((m) => m.id)] as const);
    for (const [seat, list] of synced) store.sync(seat, [...list], START + 1);
    const benched = rows.filter(() => chance(0.08)).map((r) => [r.seat, r.model]);
    for (const [seat, model] of benched) store.bench(seat!, model!, DAY_MS, "why", START);
    const record = () => ({ n: pick([0, 4, 9, 10, 20, 29, 30]), successes: 1, score: pick([0.1, 0.45, 0.5, 0.55, 0.8, 0.95]), label: pick(["unproven", "weak", "mixed", "mixed", "good", "strong", "strong"]) });
    const records = seats.flatMap(({ seat }) => [...MODELS, "llama3.3"].filter(() => chance(0.5)).map((model) => ({ seat, model, kinds: { ...(chance(0.8) ? { implementation: record() } : {}), ...(chance(0.4) ? { planning: record() } : {}) }, pooled: record() })));
    const weights = { capabilityWeight: pick([0.7, 1, 0]), costWeight: pick([0.3, 0, 1]) };
    const model = new ModelChooser({
      limits: new OwnerLimits({ settings: settings as any, seats: { list: () => seats }, configuredSpecs: specs, price }),
      seats: { list: () => seats }, served: (seat) => served.find(([s]) => s === seat)?.[1] ?? [],
      roster: store, records: () => records as any, price, facts: () => undefined, available: () => true, weights: () => weights as any, now: () => START + 2,
    });
    const asks = many(12, () => ({ op: pick(["choose", "choose", "trial", "trial", "trial", "stands", "standing", "nothing"]), kind: pick(["implementation", "implementation", "planning"]), role: pick(["worker", "worker", "unmeasured"]), baseline: { seat: pick(seats).seat, model: pick([...MODELS, "llama3.3"]) }, tier: pick([undefined, undefined, "cheap", "premium", "local", "standard"]) }), 4);
    // The same trial again and again: a model that files no verdict gives up its place.
    if (i % 10 === 0) for (let j = 0; j < 70; j += 1) asks.push({ op: "trial", kind: "implementation", role: "worker", baseline: { seat: "openai", model: "gpt-5.2" }, tier: undefined });
    const done = capture();
    const answers = asks.map((a) => {
      const request: any = { kind: a.kind, role: a.role, baseline: a.baseline, failed: new Set(), tier: a.tier };
      if (a.op === "choose") return plain(model.choose(request)) ?? null;
      if (a.op === "trial") return plain(model.trial(request)) ?? null;
      if (a.op === "stands") return model.stands(model.choose(request), a.baseline);
      if (a.op === "nothing") return model.stands(undefined, a.baseline);
      return plain(model.standing(request, a.baseline));
    });
    store.close();
    out.case(`choice ${i}`, "choice", { settings, seats, specs, served, prices, rows, synced, benched, records, weights, asks: plain(asks) }, () => ({ answers, logs: done() }));
    const view: any = { mode: "auto", priceCeiling: 1, ceilingFrom: "MODEL_PRICE_CEILING", probesPerDay: 1, probesLastDay: 0, pins: [], seats: [], candidates: seats.flatMap(({ seat }) => MODELS.slice(0, 4).map((m) => ({ seat, model: chance(0.3) ? `${seat}/${m}` : m, state: "passed", price: 1 }))) };
    const doubled = [...records, ...records.slice(0, 1).map((r) => ({ ...r, pooled: { ...r.pooled, n: 77 } }))];
    if (i < 20) out.case(`records ${i}`, "records", { candidates: view.candidates, records: doubled }, () => withRecords(view, doubled as any).candidates.map((c) => plain([c.seat, c.model, c.kinds ? Object.entries(c.kinds) : null, c.pooled ?? null])));
  }
}

/** The installed reader: its view, then its database closed, then taken away. */
function reader(): void {
  now = START;
  const roster = new ModelRoster(":memory:");
  const v = new verdict.ModelVerdicts(roster, () => true, Date.now);
  const view: any = { mode: "auto", priceCeiling: 1, ceilingFrom: "MODEL_PRICE_CEILING", probesPerDay: 1, probesLastDay: 0, pins: [], seats: [], candidates: [] };
  const read = () => tried(() => { const seen = readRosterView(); return seen ? seen.records!.length : null; });
  const results = [read()];
  const old = installRosterView(() => view);
  const uninstall = installRosterView(() => withRecords(view, v.records()));
  old();
  results.push(read());
  roster.close();
  results.push(read());
  uninstall();
  results.push(read());
  out.case("the installed reader", "reader", {}, () => results);
}

function artifacts(): void {
  for (let i = 0; i < 20; i += 1) {
    const list = many(3, () => ({ kind: pick(["skill", "workflow", "knowledge_patch"]), state: pick(["shadow", "active", "retired", "rejected"]), description: "d \u{1F600}", projectWorldFingerprint: pick([undefined, "", "w"]), lastStateReason: pick([undefined, "", "because"]), stats: { shadowSampleCount: int(3), activeUseCount: int(3), cleanCount: int(3), retryCount: int(3), failureCount: int(3), blockerCount: int(3) } }));
    out.case(`artifacts ${i}`, "artifacts", { list: plain(list) }, () => routingInfoText({ identityKey: "u1", decisions: [], executionTraces: [], phaseOutcomes: [], phaseScores: [], artifacts: list as any } as any) ?? null);
  }
}

// ── The second opinion ─────────────────────────────────────────────────────
async function reviews(): Promise<void> {
  now = START;
  const said = ["", " \n", "VERDICT: DELIVERABLE", "\ufeffVERDICT: NOT DELIVERABLE\nx", "no\tverdict \u{1F600} at   all", "tokens used\n12", "x".repeat(118) + "\u{1F600}\u{1F600}", "VERDICT: DELIVERABLE\ntokens used\n1,234\n\n"];
  for (let i = 0; i < 90; i += 1) {
    const env = { STRADA_CODEX_MODEL: pick([undefined, "", "env-model"]), STRADA_CODEX_EFFORT: pick([undefined, "", "low"]) };
    for (const [key, value] of Object.entries(env)) { if (value === undefined) delete process.env[key]; else process.env[key] = value; }
    const options = { projectRoot: "/p", prompt: pick(["q", "--help", "VERDICT: please", "VERDICT: please", "verdict:"]), timeoutMs: pick([undefined, 0, 5]), model: pick([undefined, "", "own"]), effort: pick([undefined, "", "max"]) };
    const run = { code: pick([0, 0, 0, 0, 1, null]), stdout: pick(said), stderr: pick(["", "", "bad \u{1F600}", `${"e".repeat(301)}\u{1F600} `]), timedOut: chance(0.1), ms: pick([0, 499, 1500, 61_500]), message: pick([null, ...said]), refuses: chance(0.08) };
    let args: string[] = [];
    let given: any;
    let scratch = "";
    const opinion = await runCodexSecondOpinion(options as any, async (a, o) => {
      scratch = a[a.indexOf("-o") + 1]!;
      args = a.map((x) => (x === scratch ? "<scratch>" : x));
      given = o;
      if (run.message !== null) writeFileSync(scratch, run.message);
      now += run.ms;
      if (run.refuses) throw new Error("spawn EPERM");
      return run;
    });
    out.case(`review ${i}`, "review", plain({ env, options, run }), () => ({ opinion: plain(opinion), args, given, left: existsSync(dirname(scratch)) }));
  }
  delete process.env.STRADA_CODEX_MODEL;
  delete process.env.STRADA_CODEX_EFFORT;
}

/** A process of its own, on the real clock. */
async function processes(): Promise<void> {
  Date.now = realNow;
  const dir = join(work, "run");
  mkdirSync(dir);
  const file = (name: string, text: string, mode: number) => { writeFileSync(join(dir, name), text); chmodSync(join(dir, name), mode); };
  file("plain", "text", 0o644);
  const cases: any[] = [
    { name: "both outputs", command: "bash", args: ["-c", "echo out; echo err >&2"] },
    { name: "a status", command: "bash", args: ["-c", "echo late; exit 7"] },
    { name: "a signal", command: "bash", args: ["-c", "echo some; kill -TERM $$"] },
    { name: "no input", command: "bash", args: ["-c", "cat; echo end"] },
    { name: "the directory", command: "bash", args: ["-c", "basename \"$PWD\""] },
    { name: "a character in two parts", command: "bash", args: ["-c", "printf '\\xe2'; sleep 0.3; printf '\\x82\\xac.'; sleep 0.3; printf '\\xff'"] },
    { name: "not there", command: "no-such-program-of-ours", args: [] },
    { name: "not a program", command: "<dir>/plain", args: [] },
    { name: "no such directory", command: "bash", args: ["-c", "echo hi"], cwd: "<dir>/none" },
    { name: "a file as directory", command: "bash", args: ["-c", "echo hi"], cwd: "<dir>/plain" },
    { name: "a zero in an argument", command: "bash", args: ["-c", "echo", "a\u0000b"] },
    { name: "a zero in two arguments", command: "bash", args: ["a\u0000", "a\u0000b"] },
    { name: "a zero in the directory", command: "bash", args: ["-c", "echo"], cwd: "/x\u0000y" },
    { name: "a zero in the command", command: "ba\u0000sh", args: ["-c", "a\u0000b"] },
    { name: "a zero after a half pair", command: "bash", args: ["\ud800\u0000"] },
    { name: "too long", command: "bash", args: ["-c", "echo first; echo e >&2; sleep 9"], timeoutMs: 2000 },
    { name: "a child of the child too long", command: "bash", args: ["-c", "(trap '' TERM; sleep 9) & echo first; exit 0"], timeoutMs: 2000 },
  ];
  const into = (text: string) => text.replaceAll("<dir>", dir);
  const outOf = (text: string) => text.replaceAll(dir, "<dir>");
  for (const { name, command, args, cwd = "<dir>", timeoutMs = 8000 } of cases) {
    const result = await makeCodexSpawn(into(command))(args, { cwd: into(cwd), timeoutMs })
      .then((run) => ({ run: { ...run, stdout: outOf(run.stdout), stderr: outOf(run.stderr) } }), (error) => ({ refused: outOf(error.message) }));
    out.case(`process: ${name}`, "process", { command, args, cwd, timeoutMs }, () => result);
  }
  // Windows and the npm shim: Node counts the script among the arguments.
  const bin = join(work, "bin");
  mkdirSync(join(bin, "node_modules", "@openai", "codex", "bin"), { recursive: true });
  writeFileSync(join(bin, "node_modules", "@openai", "codex", "bin", "codex.js"), "process.exit(9)");
  writeFileSync(join(bin, "where"), `#!/bin/sh\n[ "$1" = codex.cmd ] && echo "${bin}/codex.cmd" && exit 0\nexit 1\n`);
  chmodSync(join(bin, "where"), 0o755);
  const platform = Object.getOwnPropertyDescriptor(process, "platform")!;
  const path = process.env.PATH;
  process.env.PATH = `${bin}:${path}`;
  Object.defineProperty(process, "platform", { ...platform, value: "win32" });
  const refused = await makeCodexSpawn()(["exec", "a\u0000b"], { cwd: dir, timeoutMs: 5000 }).then(() => null, (error) => error.message);
  Object.defineProperty(process, "platform", platform);
  process.env.PATH = path;
  out.case("process: a zero in an argument after the shim's script", "shim", { args: ["exec", "a\u0000b"] }, () => refused);
  Date.now = () => now;
}

// ── Managers whose chains are used, on a clock of their own ────────────────
type Timer = { at: number; order: number; run: () => void };
const timers = new Map<object, Timer>();
let order = 0;
const realImmediate = setImmediate;
function ownClock(): void {
  (globalThis as any).setTimeout = (run: (...a: any[]) => void, ms = 0, ...args: any[]) => {
    const handle = { unref: () => handle, ref: () => handle, hasRef: () => true, [Symbol.toPrimitive]: () => 0 };
    timers.set(handle, { at: now + Math.max(1, Number(ms) || 1), order: order++, run: () => run(...args) });
    return handle;
  };
  (globalThis as any).clearTimeout = (handle: object) => { timers.delete(handle); };
  (AbortSignal as any).timeout = (ms: number) => {
    const controller = new AbortController();
    setTimeout(() => controller.abort(new DOMException("The operation was aborted due to timeout", "TimeoutError")), ms);
    return controller.signal;
  };
}
/** Lets the promise run, moving the clock to the next timer whenever nothing else is left. */
async function settle<T>(promise: Promise<T>): Promise<T> {
  let done = false;
  const seen = promise.finally(() => { done = true; });
  seen.catch(() => {});
  while (!done) {
    for (let i = 0; i < 20 && !done; i += 1) await new Promise<void>((r) => realImmediate(r));
    if (done) break;
    const [handle, next] = [...timers].sort(([, a], [, b]) => a.at - b.at || a.order - b.order)[0]!;
    timers.delete(handle);
    now = Math.max(now, next.at);
    next.run();
  }
  return seen;
}
const KEY = ["sk", "replay000000000000000000"].join("-");
async function managers(): Promise<void> {
  ownClock();
  const names = ["deepseek", "groq", "mistral", "kimi", "qwen", "ollama"];
  let sent: any[] = [];
  let replies: Record<string, string> = {};
  globalThis.fetch = (async (url: any, init: any) => {
    const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    const { host, pathname } = new URL(String(url));
    sent.push([host + pathname, body?.model ?? null]);
    const how = replies[body?.model ?? host] ?? "ok";
    if (how === "silent") return new Promise((_, reject) => init?.signal?.addEventListener("abort", () => reject(init.signal.reason), { once: true }));
    if (how === "401" || how === "400") return new Response(JSON.stringify({ error: { message: `no ${how}` } }), { status: Number(how) });
    if (pathname.endsWith("/api/tags")) return new Response(JSON.stringify({ models: [{ name: "l-2" }, { name: "l-1" }] }), { status: 200 });
    if (pathname.endsWith("/api/chat")) return new Response(JSON.stringify({ message: { role: "assistant", content: `local ${body.model}` }, done: true, prompt_eval_count: 1, eval_count: 1 }), { status: 200 });
    if (!body) return new Response(JSON.stringify({ data: [{ id: "z-1" }, { id: "a-1" }] }), { status: 200 });
    return new Response(JSON.stringify({ choices: [{ index: 0, message: { role: "assistant", content: `from ${body.model}` }, finish_reason: "stop" }], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } }), { status: 200 });
  }) as any;
  for (let i = 0; i < 40; i += 1) {
    ProviderHealthRegistry.resetInstance();
    timers.clear();
    now = START + i * 1000 * DAY_MS;
    const start = now;
    const keyed = names.filter((n) => n !== "ollama" && chance(0.65));
    const ollama = chance(0.5);
    const ollamaUrl = pick([undefined, "http://local.invalid:1234"]);
    const baseUrls = pick([undefined, { [pick(names)]: "https://own.invalid/v9" }, { groq: "https://own.invalid/v9", mistral: "" }]);
    const overrides = Object.fromEntries(names.map((n) => [n, `${n}-own`]));
    const chain = many(3, () => pick(names));
    const strict = chance(0.3);
    const timeoutMs = pick([1000, 1000, 45_000]);
    const dir = join(work, `used-${i}`);
    const built = new ProviderManager({ name: "chain(default)", capabilities: {}, chat: async () => { throw new Error("no provider"); } } as any, Object.fromEntries(keyed.map((n) => [n, { apiKey: KEY }])), overrides, dir, chain, ollamaUrl, baseUrls as any, timeoutMs, strict);
    built.setOllamaVerified(ollama);
    const steps: any[] = [];
    let held: any = null;
    const done = capture();
    for (let j = 0; j < 14; j += 1) {
      const last = j >= 12 && i % 4 === 0;
      const op = last ? "again" : pick(["set", "set", "chat", "chat", "chat", "byName", "ordered", "picked", "again", "again", "models", "wait", "refresh"]);
      const step: any = { op, chat: pick(["c1", "c2"]), name: pick(names), model: pick([undefined, "m1", "m2"]), order: many(3, () => pick(names)), wait: pick([1000, 61_000, 9 * 3_600_000]), replies: last ? Object.fromEntries([...names.map((n) => [`${n}-own`, "silent"]), ["m1", "silent"], ["m2", "silent"], ["base", "silent"]]) : Object.fromEntries([...names.map((n) => `${n}-own`), "m1", "m2", "base"].filter(() => chance(0.25)).map((m) => [m, pick(["silent", "silent", "silent", "400", "401"])])) };
      if (last && j === 12) { step.close = true; built.shutdown(); }
      sent = [];
      replies = step.replies;
      const from = now;
      const ask = async (make: () => any): Promise<any> => {
        try {
          held = make() ?? held;
          if (!held) return { none: true };
          return { ok: (await settle(held.chat("s", [{ role: "user", content: "hi" }], []) as Promise<any>)).text };
        } catch (error: any) { return { err: error.message }; }
      };
      if (op === "set") step.result = tried(() => built.setPreference(step.chat, step.name, step.model));
      else if (op === "chat") step.result = await ask(() => built.getProvider(step.chat));
      else if (op === "byName") step.result = await ask(() => built.getProviderByName(step.name, step.model));
      else if (op === "ordered") step.result = await ask(() => built.buildResilientProviderWithOrder(step.order, step.model));
      else if (op === "picked") step.result = await ask(() => built.buildPickedProvider({ seat: step.name, model: step.model ?? "m1", newcomer: true, accountListedModel: false, why: "w" }, { seat: step.order[0] ?? "groq", model: "base" }, step.order.length > 1 ? step.order : undefined));
      else if (op === "again") step.result = await ask(() => held);
      else if (op === "models") step.result = (await settle(built.listAvailableWithModels())).map((p) => [p.name, p.defaultModel, p.models]);
      else if (op === "refresh") step.result = plain(await settle(built.refreshModelCatalog()));
      else { now += step.wait; step.result = null; }
      step.result = { result: step.result, sent, took: now - from, global: tried(() => (built as any).preferences.get("__strada_global_default__")?.model ?? null) };
      steps.push(step);
    }
    built.shutdown();
    out.case(`used ${i}`, "used", plain({ start, keyed, ollama, ollamaUrl: ollamaUrl ?? null, baseUrls: baseUrls ?? null, overrides, chain, strict, timeoutMs, steps }), () => ({ results: steps.map((s) => plain(s.result)), logs: done() }));
  }
}

verdicts();
outages();
unresponsive();
await turns();
chooser();
reader();
artifacts();
await reviews();
await processes();
await managers();
out.write();
