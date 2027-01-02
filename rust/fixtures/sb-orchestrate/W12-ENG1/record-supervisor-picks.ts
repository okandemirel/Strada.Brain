// Records, over drawn inputs, three parts of the original's supervisor: `assignNodes` with the
// real model selector making the picks, the slices a run's `Budget` hands its nodes, and the
// deadline helpers. Run through record.mjs.
import { AsyncResource } from "node:async_hooks";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const realImmediate = setImmediate;
const T0 = 1_790_000_000_000;
let now = T0;
let order = 0;
const timers = new Map<number, { at: number; seq: number; run: () => void }>();
let timerId = 0;
globalThis.setTimeout = ((run: (...a: unknown[]) => void, ms = 0, ...args: unknown[]) => {
  const id = ++timerId;
  // As a timer of Node's, the callback keeps the async context it was armed in.
  timers.set(id, { at: now + (ms >= 1 ? Math.floor(ms) : 1), seq: ++order, run: AsyncResource.bind(() => run(...args)) });
  return { id, unref() { return this; }, ref() { return this; } };
}) as never;
globalThis.clearTimeout = ((handle?: { id: number }) => { if (handle) timers.delete(handle.id); }) as never;
Date.now = () => now;
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

async function drive(work: Promise<unknown>): Promise<void> {
  let done = false;
  work.then(() => { done = true; });
  for (;;) {
    for (let i = 0; i < 5; i++) await new Promise((resolve) => realImmediate(resolve));
    let next: [number, { at: number; seq: number; run: () => void }] | undefined;
    for (const entry of timers) {
      if (!next || entry[1].at < next[1].at || (entry[1].at === next[1].at && entry[1].seq < next[1].seq)) next = entry;
    }
    if (!next) break;
    timers.delete(next[0]);
    now = next[1].at;
    next[1].run();
  }
  if (!done) throw new Error("the script waits for nothing");
}

const { createLogger } = await import("../../../../src/utils/logger.js");
createLogger("error", join(tmpdir(), "w12-picks-record.log"));
const { ProviderAssigner } = await import("../../../../src/supervisor/provider-assigner.js");
const { supervisorNodeChoice } = await import("../../../../src/supervisor/node-model-choice.js");
const { CapabilityMatcher } = await import("../../../../src/supervisor/capability-matcher.js");
const { ROUTING_PRESETS } = await import("../../../../src/agent-core/routing/routing-presets.js");
const { ModelChooser } = await import("../../../../src/agents/providers/selection/model-chooser.js");
const { ModelRoster } = await import("../../../../src/agents/providers/selection/model-roster.js");
const { installModelSelector, ModelSelector } = await import("../../../../src/agents/providers/selection/model-selector.js");
const { OwnerLimits } = await import("../../../../src/agents/providers/selection/owner-limits.js");
const { createBudget, createChildBudgetPool } = await import("../../../../src/agent-core/control/budget.js");
const { startDeadline, whileAskingAPerson } = await import("../../../../src/common/asking-a-person.js");
const { stopAfterDeadline } = await import("../../../../src/supervisor/supervisor-brain.js");

const draw = random(12_2027);
const int = (n: number) => Math.floor(draw() * n);
const pick = <T>(items: readonly T[]) => items[int(items.length)]!;
const some = <T>(items: readonly T[], chance: number) => items.filter(() => draw() < chance);

const TAGS = ["reasoning", "vision", "code-gen", "tool-use", "long-context", "speed", "cost", "quality", "creative"] as const;
const SEATS = ["opencode", "deepseek", "kimi", "groq", "claude"];
const MODELS = ["own-model", "new-model", "other-model", "big-model"];
const TASKS = [
  "Implement a method that adds up the lamp hours.", "Create the lamp counter service.",
  "Refactor the lamp counter.", "Debug the lamp counter crash.", "Review the lamp counter.",
  "Implement the security check of the lamp counter.", "Fix the production crash of the lamp counter.",
  "Look at the screenshot of the lamp panel.", "Review carefully the lamp totals.", "Write a story about a lamp.",
];

// ─── assignNodes ──────────────────────────────────────────────────────────────
type Assign = ReturnType<typeof drawAssign>;
function drawAssign(at: number) {
  const names = some(SEATS, 0.65);
  if (names.length === 0) names.push(pick(SEATS));
  const providers = names.map((name) => ({
    name: name === "claude" && draw() < 0.5 ? "anthropic" : name,
    model: pick(MODELS),
    scores: Object.fromEntries(TAGS.map((tag) => [tag, draw() < 0.04 ? 0 : draw() < 0.5 ? (1 + int(4)) / 5 : Math.round(draw() * 1000) / 1000])),
  }));
  const matcher = new CapabilityMatcher();
  const nodes = Array.from({ length: 1 + int(9) }, (_, i) => {
    const task = pick(TASKS);
    const heuristic = matcher.matchHeuristic({ task } as never);
    return {
      id: `n${i}`,
      task,
      dependsOn: i > 0 && draw() < 0.4 ? [`n${int(i)}`] : [],
      capabilityProfile: draw() < 0.4 ? heuristic : {
        primary: some(TAGS, 0.15),
        preference: pick(["speed", "cost", "quality"]),
        confidence: Math.round(draw() * 100) / 100,
        source: "heuristic",
      },
    };
  });
  const listed = Object.fromEntries(SEATS.map((seat) => [seat, ["own-model", ...some(MODELS.slice(1), 0.6)]]));
  return {
    providers,
    dead: some(providers.map((p) => (p.name === "anthropic" ? "claude" : p.name)), 0.1),
    history: Array.from({ length: int(5) }, () => [pick(names), some(TAGS, 0.2), draw() < 0.5] as const),
    nodes,
    cap: pick([undefined, 0.2, 0.5, 0.6, 1]),
    run: draw() < 0.85 ? { chatId: pick(["owner", "guest"]), taskRunId: draw() < 0.9 ? `run-${at}` : undefined } : undefined,
    seats: some(SEATS, 0.8),
    listed,
    probed: Object.fromEntries(SEATS.map((seat) => [seat, listed[seat]!.slice(1).filter(() => draw() < 0.75).map((m) => [m, draw() < 0.85])])),
    prices: Object.fromEntries(MODELS.map((m) => [m, draw() < 0.1 ? null : 1 + int(9)])),
    weights: pick(Object.keys(ROUTING_PRESETS)),
    mode: draw() < 0.9 ? "auto" : "off",
    exclude: draw() < 0.15 ? [pick(["new-model", "deepseek:*", "big-*"])] : [],
    pins: draw() < 0.25 ? [{ seat: pick(SEATS), model: pick(MODELS) }] : [],
  };
}

function assign(input: Assign) {
  const roster = new ModelRoster(":memory:");
  const seats = { list: () => input.seats.map((seat) => ({ seat, configuredModel: "own-model" })), sendsSchema: () => true, create: () => undefined };
  for (const seat of SEATS) {
    roster.sync(seat, input.listed[seat]!, 1);
    for (const [model, passed] of input.probed[seat]!) roster.record(seat, model as string, (passed ? { state: "passed" } : { state: "rejected", failedCheck: "tool", reason: "refused" }) as never, 1);
  }
  const price = (_seat: string, model: string) => {
    const p = input.prices[model];
    return p === null || p === undefined ? undefined : { input: p, output: p };
  };
  const chooser = new ModelChooser({
    limits: new OwnerLimits({ settings: { mode: input.mode as "auto", pins: input.pins, exclude: input.exclude, probesPerDay: 3 }, seats: seats as never, configuredSpecs: [], price }),
    seats: seats as never,
    served: (seat: string) => (input.listed[seat] ?? []).map((id) => ({ id })),
    roster,
    records: () => [],
    price,
    facts: () => undefined,
    available: () => true,
    weights: () => ROUTING_PRESETS[input.weights as keyof typeof ROUTING_PRESETS],
    now: () => 2,
  });
  const uninstall = installModelSelector(new ModelSelector(chooser, () => {}, () => 2));
  try {
    const assigner = new ProviderAssigner(
      input.providers as never,
      (name) => !input.dead.includes(name),
      supervisorNodeChoice({ buildPickedProvider: () => ({}) as never }),
    );
    for (const [name, tags, success] of input.history) assigner.recordOutcome(name, [...tags], success);
    return assigner.assignNodes(input.nodes as never, input.cap, input.run as never)
      .map((n) => [n.id, n.assignedProvider ?? null, n.assignedModel ?? null]);
  } finally {
    uninstall();
    roster.close();
  }
}

// ─── the slices of a run's budget ────────────────────────────────────────────
function drawSlices() {
  const ops: (["open"] | ["close", number] | ["debit", number, number, number])[] = [];
  let opened = 0;
  for (let i = 0; i < 3 + int(14); i++) {
    const roll = draw();
    if (opened === 0 || roll < 0.45) { ops.push(["open"]); opened++; }
    else if (roll < 0.65) ops.push(["close", int(opened)]);
    else ops.push(["debit", int(opened), int(40_000), Math.round(draw() * 100_000) / 1_000_000 * pick([1, 10])]);
  }
  return {
    outputTokens: pick([int(200_000), 1 + int(20), 0]),
    costUsd: pick([Math.round(draw() * 5_000_000) / 1_000_000, 0.1, 0, null]),
    slots: pick([1, 2, 3, 4, 7, 0, 2.5]),
    ops,
  };
}

function slices(input: ReturnType<typeof drawSlices>) {
  const parent = createBudget(input.outputTokens, input.costUsd === null ? Infinity : input.costUsd);
  const pool = createChildBudgetPool(parent, input.slots);
  const open: ReturnType<typeof pool.open>[] = [];
  const money = (n: number) => (Number.isFinite(n) ? n : null);
  return input.ops.map((op) => {
    if (op[0] === "open") {
      const child = pool.open();
      open.push(child);
      return [child.childBudget.slice.outputTokens, money(child.childBudget.slice.costUsd)];
    }
    if (op[0] === "close") open[op[1]]!.close();
    else open[op[1]]!.childBudget.parent.debit({ outputTokens: op[2], inputTokens: 0, costUsd: op[3] } as never);
    const holder = open[op[1]]!.childBudget.parent;
    return [parent.remainingOutputTokens(), money(parent.remainingCostUsd()), holder.remainingOutputTokens(), money(holder.remainingCostUsd())];
  });
}

// ─── the deadline helpers ────────────────────────────────────────────────────
// Deadlines nested one in the next; at drawn times inside them a person is asked for a drawn while,
// or a deadline is cleared.
function drawDeadline() {
  const deadlines = Array.from({ length: 1 + int(3) }, () => 1 + int(5000));
  return {
    deadlines,
    asks: Array.from({ length: int(5) }, () => [int(6000), int(4000), int(deadlines.length)]),
    clears: Array.from({ length: draw() < 0.25 ? 1 : 0 }, () => [int(6000), int(deadlines.length)]),
  };
}

async function deadline(input: ReturnType<typeof drawDeadline>) {
  now = T0;
  timers.clear();
  const trace: [string, number, number][] = [];
  const held: ReturnType<typeof startDeadline>[] = [];
  const asks = (depth: number) => input.asks.forEach(([at, ms, under]) => {
    if (under !== depth) return;
    setTimeout(() => {
      void whileAskingAPerson(async () => {
        trace.push(["asked", now - T0, depth]);
        await sleep(ms!);
        trace.push(["answered", now - T0, depth]);
      });
    }, at);
  });
  const enter = (depth: number): void => {
    if (depth === input.deadlines.length) return;
    const d = startDeadline(input.deadlines[depth]!, () => trace.push(["expired", now - T0, depth]));
    held[depth] = d;
    d.run(() => { asks(depth); enter(depth + 1); });
  };
  await drive(Promise.resolve().then(() => {
    enter(0);
    for (const [at, which] of input.clears) setTimeout(() => held[which!]!.clear(), at);
  }));
  return trace;
}

async function stop(input: boolean[]) {
  let passed = false;
  const started: number[] = [];
  const guarded = stopAfterDeadline(async (n: number) => { started.push(n); return n * 2; }, () => passed);
  const out: unknown[] = [];
  for (const [i, value] of input.entries()) {
    passed = value;
    out.push(await guarded(i).then((r) => ({ ok: r }), (e: Error) => ({ err: e.message })));
  }
  return { out, started };
}

const record = recorder("W12-ENG1 supervisor picks, slices and deadlines");
for (let i = 0; i < 300; i++) {
  const input = drawAssign(i);
  record.case(`assign ${i}`, "assign", input, () => assign(input));
}
for (let i = 0; i < 150; i++) {
  const input = drawSlices();
  record.case(`slices ${i}`, "slices", input, () => slices(input));
}
for (let i = 0; i < 150; i++) {
  const input = drawDeadline();
  await record.caseAsync(`deadline ${i}`, "deadline", input, () => deadline(input));
}
for (let i = 0; i < 8; i++) {
  const input = Array.from({ length: 1 + int(6) }, () => draw() < 0.4);
  await record.caseAsync(`stop ${i}`, "stop", input, () => stop(input));
}
record.write();
process.exit(0);
