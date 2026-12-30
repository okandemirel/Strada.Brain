// Records the order in which the original's AgentCore does things: what a tick asks of its
// collaborators, against a chain of microtasks that runs beside it, with sends, replies and the
// retriever held open, two ticks at once, the real ProviderRouter over an invented manager, the
// real ModelSelector over an invented chooser, and the real InstinctRetriever over a real store.
// `rust/crates/sb-daemon/tests/agent_core_order_replay.rs` runs the same cases. From the
// repository root:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-daemon/W9-DMN3/record-order.ts \
//     rust/fixtures/sb-daemon/W9-DMN3/order.json
//
// SB_SEED draws other inputs.
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { AgentCore } from "../../../../src/agent-core/agent-core.js";
import { AgentNotifier } from "../../../../src/agent-core/agent-notifier.js";
import { ObservationEngine } from "../../../../src/agent-core/observation-engine.js";
import { GitStateObserver } from "../../../../src/agent-core/observers/index.js";
import { PriorityScorer } from "../../../../src/agent-core/priority-scorer.js";
import { ProviderRouter } from "../../../../src/agent-core/routing/provider-router.js";
import { InstinctRetriever } from "../../../../src/agents/instinct-retriever.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { installModelSelector, ModelSelector } from "../../../../src/agents/providers/selection/model-selector.js";
import { PatternMatcher } from "../../../../src/learning/matching/pattern-matcher.js";
import "../../../../src/learning/learning-metrics.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { createLogger } from "../../../../src/utils/logger.js";

type Json = Record<string, any>;

const rand = random(Number(process.env.SB_SEED ?? 20261231));
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => rand() < p;
const many = <T>(max: number, make: (i: number) => T, min = 0): T[] => Array.from({ length: min + int(max - min + 1) }, (_, i) => make(i));

const BASE = Date.UTC(2091, 2, 1, 8, 0, 0);
let clock = BASE;
Date.now = () => clock;

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g;
const sorted = (value: any): any =>
  Array.isArray(value) ? value.map(sorted)
  : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, v]) => [k, sorted(v)]))
  : value;

let order: any[] = [];
const note = (what: any): void => { order.push(what); };
const logger: any = createLogger("debug", "/dev/null");
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta?: Json) => {
    if (/^(Agent|Instinct|Model)/.test(message)) note(sorted({ level, message, ...(meta ?? {}) }));
  };
}
const flush = async () => { for (let i = 0; i < 20; i++) await new Promise((r) => setImmediate(r)); };

/** Forty microtasks beside what is measured. */
async function beside(): Promise<void> {
  for (let i = 0; i < 40; i++) {
    await undefined;
    note(i);
  }
}

async function run(world: Json) {
  clock = world.start;
  order = [];
  ProviderHealthRegistry.resetInstance();
  const uninstall = world.chooser ? installModelSelector(selector(world.chooser)) : undefined;

  /** What is held open, by name. */
  const held = new Map<string, Array<() => void>>();
  let holding: string[] = [];
  const gate = (name: string): Promise<void> | undefined => {
    if (!holding.includes(name)) return undefined;
    return new Promise((resolve) => held.set(name, [...(held.get(name) ?? []), resolve]));
  };
  let failing: string[] = [];
  const check = (name: string) => { if (failing.includes(name)) throw new Error(`${name} is down`); };

  let queue: Json[] = [];
  const engine = new ObservationEngine();
  engine.register({ name: "queue", collect: () => queue.splice(0).map((o) => ({ context: {}, timestamp: clock, ...o })) as any });
  let stdout = "";
  if (world.git) {
    engine.register(new GitStateObserver("/work/game", 0, async () => {
      note("git");
      const open = gate("git");
      if (open) await open;
      check("git");
      return { exitCode: 0, stdout };
    }));
  }

  let reply = "";
  const provider = (name: string): any => ({
    name,
    capabilities: {},
    async chat(system: string, messages: Json[]) {
      note({ chat: name, prompt: messages[0]!.content.split("### Decision")[0] });
      const now = reply;
      const open = gate("chat");
      if (open) await open;
      check("chat");
      return { text: now, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
    },
  });

  const tasks: Json[] = [];
  let foreground = 0;
  const taskManager: any = {
    submit(_chat: string, _channel: string, prompt: string, options: Json) {
      note({ submit: prompt, policy: options.workspacePolicy ?? null });
      check("submit");
      const task = { id: `task_${tasks.length + 1}`, status: "pending", title: prompt.slice(0, 40) };
      tasks.push(task);
      return task;
    },
    listTasks: () => { note("list"); return [...tasks].reverse().slice(0, 10); },
    getStatus: (id: string) => { note(`status ${id}`); check("status"); return tasks.find((t) => t.id === id) ?? null; },
    countActiveForegroundTasks: () => { note("count"); return foreground; },
  };
  const channel: any = {
    async sendText(chatId: string, text: string) {
      note({ send: chatId, text });
      const open = gate("send");
      if (open) await open;
      check("send");
      note({ sent: text });
    },
  };
  const budget = { getUsage: () => { note("budget"); return { usedUsd: 1, limitUsd: 10, pct: 0.1 }; } };

  let retriever: any;
  if (world.taught) retriever = taught(world.taught);
  else if (world.insights) {
    retriever = {
      async getInsightsForTask(description: string) {
        note({ asked: description });
        const open = gate("insights");
        if (open) await open;
        check("insights");
        const found = (world.insights as Json[]).filter((i) => description.includes(i.when));
        return { insights: found.map((i) => i.say), matchedInstinctIds: found.map((i) => i.id) };
      },
      async recordOutcome(id: string, success: boolean) {
        note({ outcome: id, success });
        const open = gate("record");
        if (open) await open;
        check("record");
      },
    };
  }

  let router: ProviderRouter | undefined;
  let manager: any;
  if (world.manager) {
    const spec = world.manager as Json;
    const made = (mode: string, name: string) => {
      if (mode === "throw") throw new Error("no such seat");
      return mode === "none" ? null : provider(name);
    };
    manager = {
      listAvailable: () => { note("available"); if (spec.lists === "throw") throw new Error("no seats"); return spec.entries; },
      getProviderByName: (name: string, model?: string) => { note({ byName: name, model: model ?? null }); return made(spec.byName, `named ${name}`); },
      ...(spec.build ? {
        buildPickedProvider: (chosen: Json, baseline: Json, seats?: unknown) => {
          note({ build: chosen.seat, model: chosen.model, baseline: `${baseline.seat}:${baseline.model}`, order: seats ?? null });
          return made(spec.build, `picked ${chosen.seat}`);
        },
      } : {}),
    };
    router = new ProviderRouter(manager, spec.preset, { providerHealth: ProviderHealthRegistry.getInstance() });
  }
  const core = new AgentCore(
    engine, new PriorityScorer(retriever), provider("default"), taskManager, channel, budget, retriever,
    { minReasoningIntervalMs: 0 }, world.noRouter ? undefined : router, world.noManager ? undefined : manager,
  );

  const notifier = new AgentNotifier(channel, "ops", { mode: "standard", minNotificationIntervalMs: 0 });

  const out: Json[] = [];
  for (const step of world.steps as Json[]) {
    order = [];
    switch (step.op) {
      case "at": clock = step.t; break;
      case "push": queue.push(...step.obs); break;
      case "reply": reply = step.text; break;
      case "hold": holding = step.names; break;
      case "fail": failing = step.names; break;
      case "fg": foreground = step.value; break;
      case "stdout": stdout = step.text; break;
      case "task": { const task = tasks.find((t) => t.id === step.id); if (task) task.status = step.status; break; }
      case "activity": core.onUserActivity(step.chat); break;
      case "cooling": for (let i = 0; i < 10; i++) ProviderHealthRegistry.getInstance().recordFailure(step.name, "quota"); break;
      case "ticks":
        for (let i = 0; i < step.n; i++) void (async () => { await core.tick(); note(`tick ${i} done`); })();
        note("called");
        void beside();
        break;
      case "notify":
        void (async () => { await notifier.notifyAction(step.text, "why"); note("action done"); })();
        void (async () => { await notifier.notifyObservation(step.text); note("observation done"); })();
        note("called");
        void beside();
        break;
      case "release": {
        const open = held.get(step.name) ?? [];
        held.delete(step.name);
        for (const go of open) go();
        // A tick called while the held one is about to go on, some microtasks later.
        if (step.tick) void (async () => { for (let i = 0; i < (step.after ?? 0); i++) await undefined; await core.tick(); note("late tick done"); })();
        void beside();
        break;
      }
    }
    await flush();
    // The microtasks after the last thing that happened say nothing.
    while (typeof order.at(-1) === "number") order.pop();
    out.push(JSON.parse(JSON.stringify(order).replace(UUID, "<id>")));
  }
  uninstall?.();
  return out;
}

function selector(spec: Json): ModelSelector {
  const chooser: any = {
    choose(request: Json) {
      note({ choose: request.kind, role: request.role, baseline: `${request.baseline.seat}:${request.baseline.model}` });
      if (spec.choose === "throw") throw new Error("no records");
      return spec.choose ? { newcomer: false, accountListedModel: true, why: "it is measured better", ...spec.choose } : undefined;
    },
    trial: () => { throw new Error("no trial is due"); },
    standing: () => ({ label: "unproven", n: 0, price: "unknown" }),
    stands: () => true,
  };
  return new ModelSelector(chooser, (decision) => note({ decision: decision.reason, type: decision.task.type }), () => clock);
}

function taught(rows: Json[]): InstinctRetriever {
  const storage = new LearningStorage(join(mkdtempSync(join(tmpdir(), "order-")), "learning.db"));
  storage.initialize();
  for (const row of rows) {
    storage.createInstinct({
      name: row.id, type: "error_fix", status: "active", confidence: 0.8, contextConditions: [],
      stats: { timesSuggested: 10, timesApplied: 8, timesFailed: 2, successRate: 0.8, averageExecutionMs: 100 },
      createdAt: BASE, updatedAt: BASE, sourceTrajectoryIds: [], tags: [], ...row,
    } as any);
  }
  return new InstinctRetriever(new PatternMatcher(storage), { storage, onOutcome: (id, success) => note({ credited: id, success }) });
}

// ── The worlds ─────────────────────────────────────────────────────────────
const MIN = 60_000;
const base = (over: Json): Json => ({ start: BASE, steps: [], ...over });
const at = (t: number) => ({ op: "at", t: BASE + t });
const says = (decision: Json | string) => ({ op: "reply", text: typeof decision === "string" ? decision : JSON.stringify(decision) });
const obs = (id: string, summary: string, extra: Json = {}) => ({ id, source: "build", priority: 60, summary, actionable: true, ...extra });
const push = (...list: Json[]) => ({ op: "push", obs: list });
const hold = (...names: string[]) => ({ op: "hold", names });
const fail = (...names: string[]) => ({ op: "fail", names });
const ticks = (n = 1) => ({ op: "ticks", n });
const release = (name: string, tick = false) => ({ op: "release", name, tick });
const chat = (id: string) => ({ op: "activity", chat: id });
const INSIGHTS = [{ when: "Broken", say: "read the log", id: "i1" }, { when: "A", say: "rebuild", id: "i2" }];
const SEATS = [{ name: "alpha", label: "Alpha", defaultModel: "alpha-large" }, { name: "beta", label: "Beta", defaultModel: "beta-mini" }];
const GO = { action: "execute", goal: "Fix it", reasoning: "go" };

const worlds: Record<string, Json> = {
  "every await of a tick, with a retriever": base({
    insights: INSIGHTS,
    steps: [
      chat("c"), push(obs("a", "Broken A"), obs("b", "Broken B")), says({ action: "notify", message: "hello", reasoning: "r" }), ticks(),
      push(obs("c", "Broken C")), says({ action: "escalate", question: "why?", reasoning: "r" }), ticks(2),
      push(obs("d", "D")), says(GO), ticks(), fail("insights"), at(61_000), push(obs("e", "E")), ticks(),
    ],
  }),
  "every await of a tick, without one": base({
    steps: [
      ticks(), push(obs("a", "A")), says(GO), ticks(), push(obs("b", "B")), says({ action: "notify", message: "m", reasoning: "r" }), ticks(),
      chat("c"), push(obs("d", "D")), fail("send"), ticks(), fail("chat"), push(obs("e", "E")), ticks(),
    ],
  }),
  "the user moves to another chat while held messages go out": base({
    steps: [
      ...["m1", "m2", "m3"].flatMap((m, i) => [push(obs(`n${i}`, `News ${i}`)), says({ action: "notify", message: m, reasoning: "r" }), ticks()]),
      chat("one"), hold("send"), ticks(), chat("two"), release("send"), ticks(), hold(), release("send", true), ticks(),
    ],
  }),
  "a message decided while held ones are going out is held for later": base({
    steps: [
      push(obs("a", "A")), says({ action: "notify", message: "first", reasoning: "r" }), ticks(),
      { op: "fg", value: 1 }, chat("one"), push(obs("b", "B")), ticks(), { op: "fg", value: 0 },
      hold("chat"), push(obs("d", "D")), says({ action: "escalate", question: "second", reasoning: "r" }), ticks(), chat("two"), push(obs("e", "E")), ticks(),
      hold(), release("chat", true), ticks(),
    ],
  }),
  "activity, a foreground task and an ended task while the model thinks": base({
    insights: INSIGHTS,
    steps: [
      push(obs("a", "Broken A")), says(GO), ticks(), hold("chat"), push(obs("b", "Broken B")), says({ action: "notify", message: "m", reasoning: "r" }), ticks(),
      { op: "fg", value: 3 }, { op: "task", id: "task_1", status: "failed" }, chat("late"), hold(), release("chat"), at(3 * MIN), ticks(),
      { op: "task", id: "task_1", status: "completed" }, at(6 * MIN), ticks(),
    ],
  }),
  "outcomes: the credit and its failure": base({
    insights: INSIGHTS,
    steps: [
      push(obs("a", "Broken A")), says(GO), ticks(), push(obs("b", "Broken A again")), ticks(), push(obs("d", "D")), ticks(),
      { op: "task", id: "task_2", status: "failed" }, { op: "task", id: "task_1", status: "completed" }, { op: "task", id: "task_3", status: "blocked" },
      fail("record"), at(2 * MIN), says({ action: "wait", reasoning: "w" }), ticks(), ticks(),
    ],
  }),
  "a status that fails half way keeps the tasks it did not reach": base({
    steps: [
      push(obs("a", "A")), says(GO), ticks(), push(obs("b", "B")), ticks(), { op: "task", id: "task_1", status: "failed" }, { op: "task", id: "task_2", status: "cancelled" },
      fail("status"), ticks(), fail(), ticks(),
    ],
  }),
  "the unread warning is not waited for": base({
    steps: [
      chat("c"), push(obs("a", "A")), says("nothing"), ticks(), at(2 * MIN), ticks(), hold("send"), at(4 * MIN), ticks(), push(obs("b", "B")), says(GO), ticks(), release("send"),
      at(120 * MIN), says(""), ticks(), at(122 * MIN), ticks(), at(124 * MIN), ticks(),
    ],
  }),
  "the retriever is slow": base({
    insights: INSIGHTS,
    steps: [push(obs("a", "Broken A"), obs("b", "B")), says(GO), hold("insights"), ticks(2), release("insights"), push(obs("c", "C")), hold(), release("insights", true), ticks()],
  }),
  "git refreshes beside the ticks": base({
    git: true,
    steps: [
      { op: "stdout", text: " M a.cs\n" }, says({ action: "wait", reasoning: "w" }), ticks(), hold("git"), at(1), ticks(), at(2), ticks(), release("git", true), hold(), at(3), ticks(),
      { op: "stdout", text: "" }, fail("git"), at(4), ticks(), fail(), at(5), ticks(2), at(6), ticks(), { op: "stdout", text: "?? b.cs\r\n?? c.cs\r\n\n" }, at(7), ticks(), at(8), ticks(),
    ],
  }),
  "a tick just as a git refresh ends": base({
    git: true,
    steps: [
      hold("git"), { op: "stdout", text: " M a.cs\n" },
      ...[0, 1, 2, 3, 4, 5].flatMap((after, i) => [at(10 * i), ticks(), at(10 * i + 1), { op: "release", name: "git", tick: true, after }, { op: "release", name: "git" }]),
      fail("git"),
      ...[0, 1, 2, 3, 4, 5].flatMap((after, i) => [at(100 + 10 * i), ticks(), at(101 + 10 * i), { op: "release", name: "git", tick: true, after }, { op: "release", name: "git" }]),
    ],
  }),
  "the notifier's awaits": base({
    steps: [{ op: "notify", text: "n1" }, fail("send"), { op: "notify", text: "n2" }, fail(), hold("send"), { op: "notify", text: "n3" }, release("send")],
  }),
  "a taught store": base({
    taught: [
      { id: "instinct_1", triggerPattern: "Broken assembly reference in the build", action: "restore the package first" },
      { id: "instinct_2", triggerPattern: "Broken assembly", action: JSON.stringify({ description: "check the asmdef" }), status: "permanent" },
      { id: "instinct_3", triggerPattern: "nothing alike", action: "leave it" },
    ],
    steps: [
      push(obs("a", "Broken assembly reference in the build"), obs("b", "Other words")), says({ ...GO, batchObservationIds: ["a"] }), ticks(),
      { op: "task", id: "task_1", status: "failed" }, at(2 * MIN), says({ action: "wait", reasoning: "w" }), ticks(),
      { op: "task", id: "task_1", status: "completed" }, push(obs("c", "😀 Broken assembly \ud83d")), at(4 * MIN), ticks(),
    ],
  }),
};

const LONG = " so that the whole project of the season compiles again on every machine of the team";
const TOPS = [
  "Broken A", `Review the panel${LONG}`, `Refactor the loader${LONG}`, `Plan the season${LONG}`, `Create a level${LONG}`, `Explain the drop${LONG}`, `CS0246 in Player.cs${LONG}`,
  "", "x".repeat(700), `\ud83d fix${LONG}`,
];
for (const [name, manager, chooser, extra] of [
  ["the router's seat by name", { byName: "ok" }],
  ["no such seat: the default runs", { byName: "none" }],
  ["the manager throws: the default runs", { byName: "throw" }],
  ["the seats cannot be listed: the default runs", { byName: "ok", lists: "throw" }],
  ["a manager that builds no pick", { byName: "ok" }, { choose: { seat: "beta", model: "b2" } }],
  ["a pick", { byName: "ok", build: "ok" }, { choose: { seat: "beta", model: "b2" } }],
  ["a pick nobody can build", { byName: "ok", build: "none" }, { choose: { seat: "beta", model: "b2" } }],
  ["a pick whose building throws", { byName: "ok", build: "throw" }, { choose: { seat: "beta", model: "b2" } }],
  ["today's choice stands", { byName: "ok", build: "ok" }, {}],
  ["the chooser throws", { byName: "ok", build: "ok" }, { choose: "throw" }],
  ["one seat", { byName: "ok", entries: SEATS.slice(1) }],
  ["no seat", { byName: "none", entries: [] }],
  ["a router and no manager", { byName: "ok" }, undefined, { noManager: true }],
  ["a manager and no router", { byName: "ok" }, undefined, { noRouter: true }],
] as Array<[string, Json, Json?, Json?]>) {
  worlds[`routing: ${name}`] = base({
    manager: { entries: SEATS, preset: "balanced", ...manager }, chooser, ...extra,
    steps: [
      ...TOPS.flatMap((summary, i) => [at(i * 2 * MIN), push(obs(`t${i}`, summary), obs(`u${i}`, "Explain", { priority: 10, source: "git" })), says({ action: "wait", reasoning: "w" }), ticks()]),
      { op: "cooling", name: "alpha" }, at(60 * MIN), push(obs("z", "Broken Z")), ticks(),
    ],
  });
}

// Drawn worlds: what is held and what fails changes between ticks.
for (let w = 0; w < Number(process.env.SB_DRAWN ?? 20); w++) {
  let n = 0;
  let t = 0;
  const steps: Json[] = [];
  for (let s = 0; s < 14; s++) {
    if (chance(0.7)) { t += pick([0, 1, 61_000, 6 * MIN, 61 * MIN]); steps.push(at(t)); }
    if (chance(0.7)) steps.push(push(...many(3, () => obs(`o${n++}`, pick(TOPS.slice(0, 7)) + pick(["", " 1", " 2"]), { source: pick(["build", "git", "test", "trigger"]), priority: pick([20, 40, 60, 90]), actionable: chance(0.8) }), 1)));
    if (chance(0.3)) steps.push(chat(pick(["one", "two", ""])));
    if (chance(0.2)) steps.push({ op: "fg", value: int(2) });
    if (chance(0.3)) steps.push(hold(...many(2, () => pick(["send", "chat", "insights", "git", "record"]))));
    if (chance(0.2)) steps.push(fail(...many(2, () => pick(["send", "chat", "insights", "git", "record", "submit", "status"]))));
    if (chance(0.3)) steps.push({ op: "task", id: `task_${1 + int(3)}`, status: pick(["completed", "failed", "executing"]) });
    if (chance(0.3)) steps.push({ op: "stdout", text: many(40, () => `${pick([" M", "??", "R "])} ${pick(["a/b.cs", "\"Recordings/x\\n.png\"", "old -> new/é", "c"])}${pick(["\n", "\r\n"])}`).join("") });
    const ids = many(2, () => `o${int(n + 1)}`);
    steps.push(says(chance(0.85) ? {
      action: pick(["execute", "batch", "notify", "escalate", "defer", "adjust", "wait"]), goal: "Fix the uncommitted " + n, message: `m${s}`, question: `q${s}`,
      batchObservationIds: ids, deferMinutes: pick([0, 1, 5]), adjustments: { sourceBoost: { source: pick(["build", "git"]), delta: pick([-50, 20]) }, priorityThreshold: pick([0, 50, 100]) }, reasoning: "r",
    } : "no"));
    steps.push(ticks(1 + int(2)));
    if (chance(0.6)) steps.push(release(pick(["send", "chat", "insights", "git", "record"]), chance(0.4)));
  }
  worlds[`drawn ${w}`] = base({
    git: chance(0.5), insights: chance(0.6) ? INSIGHTS : undefined, manager: chance(0.5) ? { entries: SEATS, preset: "balanced", byName: "ok" } : undefined, steps,
  });
}

const rec = recorder("W9-DMN3");
for (const [name, world] of Object.entries(worlds)) await rec.caseAsync(name, "order", JSON.parse(JSON.stringify(world)), () => run(world));
rec.write(process.argv[2]);
// The store keeps a timer.
process.exit(0);
