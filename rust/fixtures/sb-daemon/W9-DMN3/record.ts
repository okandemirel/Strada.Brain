// Records unit W9-DMN3 on the original: scripted ticks of AgentCore with invented observations (the
// prompt as the provider sends it, the parsed decision in the log, what was submitted and sent),
// and the pure functions on drawn inputs. The provider is the original OpenAIProvider against a
// sink on 127.0.0.1. `rust/crates/sb-daemon/tests/agent_core_replay.rs` runs the same cases.
//
// It listens, so it is not run through `record.mjs`, which refuses that. It cuts the network off
// itself, down to the loopback. From the repository root:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-daemon/W9-DMN3/record.ts \
//     rust/fixtures/sb-daemon/W9-DMN3/cases.json
//
// SB_SEED draws other inputs.
import http from "node:http";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { AgentCore, workspacePolicyFor } from "../../../../src/agent-core/agent-core.js";
import { AgentNotifier } from "../../../../src/agent-core/agent-notifier.js";
import { ObservationEngine } from "../../../../src/agent-core/observation-engine.js";
import { PriorityScorer } from "../../../../src/agent-core/priority-scorer.js";
import { buildReasoningPrompt, parseReasoningResponse } from "../../../../src/agent-core/reasoning-prompt.js";
import {
  BuildStateObserver, FileWatchObserver, GitStateObserver, TestResultObserver, TriggerObserver, UserActivityObserver,
} from "../../../../src/agent-core/observers/index.js";
import { describeGitStatus, shouldReportGitGrowth, summarizeGitStatus } from "../../../../src/agent-core/observers/git-state-observer.js";
import { OpenAIProvider } from "../../../../src/agents/providers/openai.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { createLogger } from "../../../../src/utils/logger.js";

/* eslint-disable @typescript-eslint/no-explicit-any */
type Json = Record<string, any>;

const seed = Number(process.env.SB_SEED ?? 20261230);
const rand = random(seed);
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => rand() < p;
const many = <T>(max: number, make: (i: number) => T, min = 0): T[] => Array.from({ length: min + int(max - min + 1) }, (_, i) => make(i));

// ── The clock ──────────────────────────────────────────────────────────────
const BASE = Date.UTC(2091, 2, 1, 8, 0, 0);
let clock = BASE;
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(clock);
    else super(...(args as [number]));
  }
  static now() { return clock; }
} as DateConstructor;

// ── The sink ───────────────────────────────────────────────────────────────
let trace: Json = {};
let reply: Json = { text: "" };
const server = http.createServer((request, response) => {
  const body: Buffer[] = [];
  request.on("data", (chunk) => body.push(chunk));
  request.on("end", () => {
    const sent = JSON.parse(Buffer.concat(body).toString("utf8"));
    const prompt = String(sent.messages.at(-1).content);
    trace.requests.push(sent.messages);
    if (reply.status) {
      response.writeHead(reply.status, { "content-type": "application/json", connection: "close" });
      return void response.end(JSON.stringify({ error: { message: reply.text } }));
    }
    response.writeHead(200, { "content-type": "application/json", connection: "close" });
    response.end(JSON.stringify({
      id: "c1", object: "chat.completion", model: "gpt-x",
      choices: [{ index: 0, finish_reason: "stop", message: { role: "assistant", content: withIds(reply.text, prompt) } }],
      usage: { prompt_tokens: 100, completion_tokens: 10, total_tokens: 110 },
    }));
  });
});

/** `{id:WORDS}` in a reply becomes the id of the observation line holding WORDS. */
function withIds(text: string, prompt: string): string {
  return text.replace(/\{id:([^}]*)\}/g, (_, words: string) => {
    for (const line of prompt.split("\n")) {
      const found = /^- \[[a-z-]+\] \(id: ([^,]+), priority: /.exec(line);
      if (found && line.includes(words)) return found[1]!;
    }
    return "nobody";
  });
}

const listen = server.listen.bind(server);
const port: number = await new Promise((resolve) => listen(0, "127.0.0.1", () => resolve((server.address() as any).port)));
fence(
  (what: string) => new Error(`no network while recording (${what})`),
  (to: any) => to.host === "127.0.0.1" || to.host === undefined,
);

// ── Logs ───────────────────────────────────────────────────────────────────
// The log file sorts the keys of every object in a line, so they are recorded sorted.
const sorted = (value: any): any =>
  Array.isArray(value) ? value.map(sorted)
  : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, v]) => [k, sorted(v)]))
  : value;
const logger: any = createLogger("debug", "/dev/null");
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta?: Json) => {
    if (!/^(AgentCore|AgentNotifier|Instinct)/.test(message)) return;
    trace.logs?.push(sorted({ level, message, ...(meta ?? {}) }));
  };
}

const flush = async () => { for (let i = 0; i < 60; i++) await new Promise((r) => setImmediate(r)); };
const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g;
const mask = <T>(value: T): T => JSON.parse(JSON.stringify(value).replace(UUID, "<id>")) as T;

// ── A world ────────────────────────────────────────────────────────────────
async function run(world: Json) {
  clock = world.start;
  ProviderHealthRegistry.resetInstance();
  trace = fresh();

  const queue: Json[] = [];
  let queueThrows = false;
  let build: Json = { pending: [], compilable: false, ok: null };
  let owned = false;
  let git: Json = { stdout: "", exitCode: 0 };
  const listeners = new Set<(fire: Json) => void>();
  const events = { on: (_: string, l: any) => { listeners.add(l); }, off: (_: string, l: any) => { listeners.delete(l); } };
  const registry = { getByName: (name: string) => (world.registry?.[name] ? { metadata: { name, ...world.registry[name] } } : undefined) };
  let files: FileWatchObserver | undefined;
  let tests: TestResultObserver | undefined;

  const engine = new ObservationEngine();
  for (const kind of world.observers as string[]) {
    if (kind === "queue") {
      engine.register({
        name: "queue",
        collect: () => {
          if (queueThrows) throw new Error("observer down");
          return queue.splice(0).map((o) => ({ context: {}, timestamp: clock, actionable: true, ...o })) as any;
        },
      });
    } else if (kind === "build") {
      engine.register(new BuildStateObserver({ getState: () => ({ pendingFiles: new Set(build.pending), hasCompilableChanges: build.compilable, lastBuildOk: build.ok }) }, () => owned));
    } else if (kind === "git") {
      engine.register(new GitStateObserver(world.project ?? "/work/game", world.gitInterval, async (args, timeoutMs) => {
        trace.gitRuns.push({ args, timeoutMs });
        if (git.fails) throw new Error("git is gone");
        return git as any;
      }));
    } else if (kind === "trigger") engine.register(new TriggerObserver(registry, events as any));
    else if (kind === "user") engine.register(new UserActivityObserver(world.idleMs));
    else if (kind === "file") engine.register((files = new FileWatchObserver()));
    else if (kind === "test") engine.register((tests = new TestResultObserver()));
  }

  const tasks = new Map<string, Json>();
  let made = 0;
  let modes: Json = {};
  let foreground = 0;
  const taskManager: any = {
    submit(chatId: string, channelType: string, prompt: string, options: Json) {
      trace.submits.push({ chatId, channelType, prompt, origin: options.origin, workspacePolicy: options.workspacePolicy });
      if (modes.submit === "throw") throw new Error("the queue is closed");
      const task = { id: `task_${++made}`, status: "pending", title: prompt.slice(0, 40) };
      tasks.set(task.id, task);
      return task;
    },
    listTasks(chatId: string) {
      trace.lists.push(chatId);
      if (modes.list === "throw") throw new Error("no list");
      return [...tasks.values()].reverse().slice(0, 10);
    },
    getStatus(id: string) {
      if (modes.status === "throw") throw new Error("no status");
      return tasks.get(id) ?? null;
    },
  };
  if (world.countsForeground !== false) {
    taskManager.countActiveForegroundTasks = (excluded: string[]) => {
      trace.counts.push(excluded);
      if (modes.count === "throw") throw new Error("no count");
      return foreground;
    };
  }
  const channel: any = {
    async sendText(chatId: string, text: string) {
      trace.sends.push({ chatId, text });
      if (modes.send === "throw") throw new Error("socket closed");
    },
  };
  let pct = 0.1;
  const budget = { getUsage: () => { if (modes.budget === "throw") throw new Error("no ledger"); return { usedUsd: 1, limitUsd: 10, pct }; } };
  const insights: Json[] = world.insights ?? [];
  const retriever: any = world.retriever
    ? {
        async getInsightsForTask(description: string) {
          trace.asked.push(description);
          if (modes.insights === "throw") throw new Error("retriever down");
          const found = insights.filter((i) => description.includes(i.when));
          return { insights: found.map((i) => i.say), matchedInstinctIds: found.map((i) => i.id) };
        },
        ...(world.retriever === "outcomes" ? {
          async recordOutcome(id: string, success: boolean) {
            trace.outcomes.push({ id, success });
            if (modes.record === "throw") throw new Error("store full");
          },
        } : {}),
      }
    : undefined;
  const provider = new OpenAIProvider("k", "gpt-x", `http://127.0.0.1:${port}/v1`, "OpenAI");
  const scorer = new PriorityScorer(retriever);
  const core = new AgentCore(engine, scorer, provider, taskManager, channel, budget, retriever, world.config);
  const notifier = new AgentNotifier(channel, "ops", world.notifier ?? {});

  const out: Json[] = [];
  for (const step of world.steps as Json[]) {
    trace = fresh();
    switch (step.op) {
      case "at": clock = step.t; break;
      case "tick": if (step.reply !== undefined) reply = step.reply; await core.tick(); break;
      case "two": { if (step.reply !== undefined) reply = step.reply; const a = core.tick(); const b = core.tick(); await Promise.all([a, b]); break; }
      case "push": queue.push(...step.obs); break;
      case "inject": engine.inject({ context: {}, timestamp: clock, actionable: true, ...step.obs }); break;
      case "queueThrows": queueThrows = step.value; break;
      case "build": build = step.state; owned = step.owned ?? false; break;
      case "git": git = step.result; break;
      case "fire": for (const l of listeners) l({ triggerName: step.name, taskId: step.taskId, timestamp: clock }); break;
      case "file": files!.pushEvent({ type: step.type, path: step.path, timestamp: clock }); break;
      case "tests": tests!.pushResult({ duration: 1, timestamp: clock, ...step.result }); break;
      case "activity": core.onUserActivity(step.chat); break;
      case "fg": foreground = step.value; break;
      case "mode": modes = { ...modes, ...step.set }; break;
      case "pct": pct = step.value; break;
      case "task": { const task = tasks.get(step.id); if (task) task.status = step.status; break; }
      case "providers": {
        const health = ProviderHealthRegistry.getInstance();
        for (let i = 0; i < 10; i++) {
          if (step.down) health.recordFailure("alpha", "quota");
          else health.recordSuccess("alpha");
        }
        break;
      }
      case "notify": await (step.kind === "action" ? notifier.notifyAction(step.text, "why", step.options) : notifier.notifyObservation(step.text, step.options)); break;
      case "stop": core.stop(); break;
    }
    await flush();
    out.push(mask(trace));
  }
  return { steps: out };
}
const fresh = (): Json => ({ logs: [], requests: [], submits: [], sends: [], lists: [], counts: [], asked: [], outcomes: [], gitRuns: [] });

// ── The worlds ─────────────────────────────────────────────────────────────
const MIN = 60_000;
const base = (over: Json): Json => ({ start: BASE, observers: ["queue"], config: { minReasoningIntervalMs: 0 }, steps: [], ...over });
const at = (t: number) => ({ op: "at", t });
const say = (decision: Json | string) => ({ text: typeof decision === "string" ? decision : "```json\n" + JSON.stringify(decision) + "\n```" });
const tick = (decision?: Json | string) => (decision === undefined ? { op: "tick" } : { op: "tick", reply: say(decision) });
const obs = (id: string, summary: string, extra: Json = {}) => ({ id, source: "build", priority: 60, summary, ...extra });
const push = (...list: Json[]) => ({ op: "push", obs: list });
const task = (id: string, status: string) => ({ op: "task", id, status });

const worlds: Record<string, Json> = {
  "execute names what it answers; the rest comes back; the outcome is followed": base({
    retriever: "outcomes",
    insights: [{ when: "Broken A", say: "rebuild after fixing A", id: "i1" }, { when: "Broken", say: "read the log", id: "i2" }],
    steps: [
      push(obs("a", "Broken A"), obs("b", "Broken B"), obs("c", "Note", { actionable: false, source: "user", priority: 90 })),
      tick({ action: "execute", goal: "Fix Broken B", batchObservationIds: ["b"], reasoning: "b first" }),
      at(BASE + 61_000), tick({ action: "execute", goal: "Fix it", reasoning: "go" }),
      task("task_1", "failed"), at(BASE + 130_000), tick({ action: "wait", reasoning: "seen" }),
      task("task_2", "completed"), at(BASE + 200_000), tick({ action: "wait", reasoning: "seen" }),
    ],
  }),
  "batch, refusals and goals about the tree": base({
    observers: ["queue"],
    steps: [
      push(obs("a", "Broken A", { source: "git" }), obs("b", "Broken B")),
      tick({ action: "batch", batchObservationIds: ["a", "b"], goal: "Investigate the uncommitted changes", reasoning: "r" }),
      at(BASE + 70_000), push(obs("t", "Trigger fired", { source: "trigger", actionable: false }), obs("d", "Broken D")),
      tick({ action: "execute", goal: "Deploy now", reasoning: "r" }),
      at(BASE + 140_000), push(obs("t2", "Trigger again", { source: "trigger", actionable: false })),
      tick({ action: "batch", batchObservationIds: ["t2"], goal: "Redo", reasoning: "r" }),
      at(BASE + 210_000), push(obs("e", "Broken E")),
      tick({ action: "execute", goal: "Fix", batchObservationIds: ["zz"], reasoning: "r" }),
      at(BASE + 280_000), tick({ action: "execute", reasoning: "no goal" }),
      at(BASE + 350_000), tick({ action: "batch", goal: "x", batchObservationIds: [], reasoning: "no ids" }),
      at(BASE + 420_000), tick({ action: "notify", reasoning: "no message" }),
      at(BASE + 490_000), tick({ action: "defer", reasoning: "no minutes" }),
      at(BASE + 500_000), tick({ action: "wait", reasoning: "w" }),
    ],
  }),
  "unreadable replies are bounded and said once": base({
    steps: [
      { op: "activity", chat: "chat-1" },
      push(obs("a", "Broken A"), obs("u", "note", { actionable: false })),
      tick("no decision here"),
      at(BASE + 61_000), tick('```json\n{"action":"nope"}\n```'),
      at(BASE + 122_000), tick("[1,2]"),
      at(BASE + 190_000), tick("{}"),
      at(BASE + 3_800_000), tick(""),
      at(BASE + 7_500_000), tick('{"action":"wait","reasoning":"fine"} trailing'),
      at(BASE + 7_600_000), push(obs("b", "Broken B")), tick("{ \"action\": }"),
    ],
  }),
  "no chat yet: held, newest ten, delivered when one is known and no foreground task": base({
    steps: [
      ...Array.from({ length: 12 }, (_, i) => [at(BASE + i * MIN * 2), push(obs(`n${i}`, `News ${i}`)), tick(i % 2 ? { action: "notify", message: `m${i}`, reasoning: "r" } : { action: "escalate", question: `q${i}?`, reasoning: "r" })]).flat(),
      { op: "fg", value: 2 }, { op: "activity", chat: "chat-9" }, at(BASE + 30 * MIN), tick(),
      { op: "fg", value: 0 }, { op: "mode", set: { send: "throw" } }, tick(),
      { op: "mode", set: { send: "ok" } }, { op: "activity" }, push(obs("z", "News z")), tick({ action: "notify", message: "z", reasoning: "r" }),
    ],
  }),
  "a foreground task puts a notify and an escalate off, and the batch comes back": base({
    steps: [
      { op: "activity", chat: "c" }, { op: "fg", value: 1 },
      push(obs("a", "A", { priority: 70 }), obs("b", "B")),
      tick({ action: "notify", message: "m", reasoning: "r" }),
      at(BASE + 2 * MIN), tick({ action: "escalate", question: "q", reasoning: "r" }),
      at(BASE + 8 * MIN), { op: "fg", value: 0 }, tick({ action: "escalate", question: "q", reasoning: "r" }),
      { op: "mode", set: { count: "throw" } }, push(obs("d", "D")), tick({ action: "notify", message: "m2", reasoning: "r" }),
      { op: "mode", set: { count: "ok", list: "throw" } }, push(obs("e", "E")), tick({ action: "wait", reasoning: "r" }),
    ],
  }),
  "defer, then adjust: threshold ceiling, boosts, interval, expiry": base({
    steps: [
      push(obs("a", "A", { priority: 75 })),
      tick({ action: "defer", deferMinutes: 7.5, reasoning: "later" }),
      at(BASE + 8 * MIN), tick({ action: "adjust", adjustments: { priorityThreshold: 100, sourceBoost: { source: "build", delta: -45.5 }, reasoningIntervalMs: 1 }, reasoning: "quiet" }),
      at(BASE + 9 * MIN), push(obs("b", "B", { priority: 79 }), obs("c", "C", { priority: 10 }), obs("s", "S", { source: "schedule", priority: 81 })),
      tick({ action: "wait", reasoning: "w" }),
      at(BASE + 9 * MIN + 1000), tick(),
      at(BASE + 20 * MIN), tick({ action: "adjust", adjustments: { sourceBoost: { source: "build", delta: 2.5 } }, reasoning: "up" }),
      push(obs("d", "D", { priority: 40 })), at(BASE + 21 * MIN), tick({ action: "adjust", adjustments: { priorityThreshold: 80 }, reasoning: "again" }),
      at(BASE + 45 * MIN), push(obs("e", "E", { priority: 35 })), tick({ action: "wait", reasoning: "w" }),
      at(BASE + 55 * MIN), push(obs("f", "F", { priority: 35 })), tick({ action: "wait", reasoning: "w" }),
      { op: "activity", chat: "c" }, at(BASE + 56 * MIN), push(obs("g", "G")), tick({ action: "adjust", adjustments: {}, reasoning: "nothing" }),
    ],
  }),
  "rate limit, cooldown, budget floor, tick errors, two ticks at once": base({
    config: { minObservationPriority: 40, budgetFloorPct: 25 },
    steps: [
      push(obs("a", "A")), tick({ action: "wait", reasoning: "w" }),
      at(BASE + 30_000), { op: "providers", down: true }, tick(),
      { op: "providers", down: false }, { op: "pct", value: 0.75 }, tick(),
      { op: "pct", value: 0.749999 }, tick(),
      push(obs("b", "B")), at(BASE + 100_000), { op: "tick", reply: { status: 400, text: "bad request" } },
      { op: "mode", set: { submit: "throw" } }, at(BASE + 170_000), tick({ action: "execute", goal: "g", reasoning: "r" }),
      { op: "mode", set: { submit: "ok", budget: "throw" } }, at(BASE + 240_000), tick(),
      { op: "mode", set: { budget: "ok" } }, { op: "two", reply: say({ action: "execute", goal: "g2", reasoning: "r" }) },
      { op: "mode", set: { status: "throw" } }, at(BASE + 400_000), tick(),
      { op: "mode", set: { status: "ok" } }, task("task_2", "cancelled"), { op: "queueThrows", value: true }, at(BASE + 500_000), tick({ action: "wait", reasoning: "w" }),
      { op: "queueThrows", value: false }, at(BASE + 8 * 24 * 3_600_000), push(obs("q", "Q")), tick({ action: "wait", reasoning: "w" }),
    ],
  }),
  "ties keep observation order; equal summaries are one": base({
    retriever: "no-outcomes",
    insights: [{ when: "x", say: "s1", id: "1" }, { when: "x", say: "s2", id: "2" }, { when: "x", say: "s3", id: "3" }, { when: "y", say: "s4", id: "4" }, { when: "y", say: "s5", id: "5" }, { when: "z", say: "s6", id: "6" }],
    steps: [
      push(obs("1", "one", { source: "schedule" }), obs("2", "two", { source: "schedule" }), obs("3", "one", { source: "schedule" }), obs("4", "x", { source: "git", priority: 45 }), obs("5", "y", { source: "git", priority: 48 }), obs("6", "z", { source: "git", priority: 52 }), obs("7", "n".repeat(99) + "😀", { priority: 46 }), obs("8", "n".repeat(99) + "😁", { priority: 46 })),
      tick({ action: "execute", goal: "do one", batchObservationIds: ["1"], reasoning: "r" }),
      { op: "mode", set: { insights: "throw" } }, at(BASE + 30_000), push(obs("9", "one", { source: "schedule" })), tick(),
      at(BASE + 100_000), push(obs("10", "one", { source: "schedule", priority: 90 }), obs("11", "one!", { source: "schedule" })), tick({ action: "wait", reasoning: "w" }),
      task("task_1", "blocked"), at(BASE + 200_000), tick({ action: "wait", reasoning: "w" }),
    ],
  }),
  "the real observers together": base({
    observers: ["build", "git", "trigger", "user", "file", "test"],
    registry: { nightly: { type: "cron", description: "Run the nightly pass" }, hook: { type: "webhook" }, empty: { type: "deploy", description: "" } },
    idleMs: 10 * MIN, gitInterval: MIN,
    steps: [
      { op: "activity", chat: "c" },
      { op: "build", state: { pending: ["A.cs", "B.cs"], compilable: true, ok: false } },
      { op: "git", result: { exitCode: 0, stdout: " M Assets/a.cs\n?? \"Recordings/frame\\t1.png\"\nR  old.cs -> Assets/new.cs\n D .strada/x\nA  \"q\\\"uote.cs\"\n" } },
      { op: "fire", name: "nightly", taskId: "task_7" }, { op: "fire", name: "hook" }, { op: "fire", name: "empty", taskId: "" }, { op: "fire", name: "gone" },
      { op: "file", type: "change", path: "a.cs" }, { op: "file", type: "unlink", path: "b.cs" }, { op: "file", type: "add", path: "c.cs" },
      { op: "tests", result: { passed: 3, failed: 2, skipped: 1, failedTests: ["t1", "t2"] } },
      tick({ action: "execute", goal: "Fix the build", batchObservationIds: ["{id:Build failed}"], reasoning: "r" }),
      at(BASE + 2 * MIN), tick({ action: "execute", goal: "Review the uncommitted changes", batchObservationIds: ["{id:Uncommitted}"], reasoning: "r" }),
      { op: "build", state: { pending: ["A.cs"], compilable: true, ok: false }, owned: true },
      { op: "git", result: { exitCode: 0, stdout: "" } }, at(BASE + 4 * MIN), tick({ action: "wait", reasoning: "w" }),
      { op: "build", state: { pending: [], compilable: false, ok: false } },
      { op: "git", result: { exitCode: 1, stdout: "fatal" } }, at(BASE + 12 * MIN), tick({ action: "wait", reasoning: "w" }),
      { op: "build", state: { pending: [], compilable: false, ok: true } },
      { op: "git", result: { exitCode: 0, stdout: "", fails: true } }, { op: "activity" }, { op: "tests", result: { passed: 9, failed: 0, skipped: 0 } }, at(BASE + 14 * MIN), tick({ action: "wait", reasoning: "w" }),
      at(BASE + 16 * MIN), tick(),
      { op: "stop" }, { op: "fire", name: "nightly" }, at(BASE + 18 * MIN), tick(),
    ],
  }),
  "a goal, a message and a question cut in the middle of a pair": base({
    steps: [
      { op: "activity", chat: "c" },
      push(obs("a", "A")), tick({ action: "execute", goal: `${"g".repeat(1999)}😀`, reasoning: "r" }),
      push(obs("b", "B")), tick({ action: "batch", goal: `${"b".repeat(1999)}😀`, batchObservationIds: ["b"], reasoning: "r" }),
      push(obs("d", "D")), tick({ action: "notify", message: `${"m".repeat(1999)}😀`, reasoning: "r" }),
      push(obs("e", "E")), tick({ action: "escalate", question: `${"q".repeat(1999)}😀`, reasoning: "r" }),
    ],
  }),
  "the notifier": base({
    steps: [
      { op: "notify", kind: "action", text: "a", options: {} },
      { op: "notify", kind: "action", text: "b", options: { urgency: "high" } },
      { op: "notify", kind: "observation", text: "c", options: { urgency: "high" } },
      { op: "notify", kind: "observation", text: "d", options: { urgency: "low", hardBlocker: true } },
      { op: "notify", kind: "action", text: "e", options: { finalCompletion: true } },
      { op: "notify", kind: "action", text: "f", options: { urgency: "critical" } },
      at(BASE + 29_999), { op: "notify", kind: "action", text: "g", options: { urgency: "high" } },
      at(BASE + 30_000), { op: "mode", set: { send: "throw" } }, { op: "notify", kind: "action", text: "h", options: { urgency: "high" } },
      at(BASE + 90_000), { op: "notify", kind: "observation", text: "i", options: { urgency: "critical" } },
    ],
  }),
  "the notifier, standard": base({
    notifier: { mode: "standard", minNotificationIntervalMs: 10 },
    steps: [{ op: "notify", kind: "action", text: "a", options: { urgency: "low" } }, { op: "notify", kind: "action", text: "b", options: {} }, at(BASE + 10), { op: "notify", kind: "action", text: "c", options: {} }],
  }),
};

// Drawn worlds: many small ticks over drawn observations and decisions.
const SOURCES = ["file-watch", "git", "test", "build", "user", "trigger", "schedule", "task-outcome"];
const WORDS = ["Broken", "uncommitted", "git status", "fix", "Review", "panel", "working tree", "do not change files", "é", "😀", "\n", "\"", "report"];
const words = (max: number) => many(max, () => pick(WORDS), 1).join(" ");
for (let w = 0; w < 30; w++) {
  let n = 0;
  const ids: string[] = [];
  const steps: Json[] = [];
  if (chance(0.7)) steps.push({ op: "activity", chat: "c" });
  let t = BASE;
  for (let s = 0; s < 10; s++) {
    t += pick([0, 1000, 30_000, 61_000, 5 * MIN, 31 * MIN, 70 * MIN]);
    steps.push(at(t));
    if (chance(0.6)) steps.push(push(...many(4, () => { const id = `o${n++}`; ids.push(id); return obs(id, words(3), { source: pick(SOURCES), priority: pick([0, 10, 29, 30, 45, 55, 70, 80, 95, 100]), actionable: chance(0.75) }); }, 1)));
    if (chance(0.15)) steps.push({ op: "fg", value: int(2) });
    if (chance(0.2) && n) steps.push(task(`task_${1 + int(4)}`, pick(["completed", "failed", "blocked", "cancelled", "executing"])));
    const named = chance(0.6) ? many(3, () => pick([...ids, "zz"])) : undefined;
    const goal = chance(0.85) ? words(4) : chance(0.5) ? "" : undefined;
    const decision: Json = {
      action: pick(["execute", "execute", "batch", "wait", "notify", "escalate", "defer", "adjust", " wait ", "bogus"]),
      goal, batchObservationIds: named, message: chance(0.8) ? words(2) : "", question: chance(0.8) ? words(2) : undefined,
      deferMinutes: pick([undefined, 0, 0.4, 1, 5.5, 999, -3, "5"]),
      adjustments: chance(0.5) ? { priorityThreshold: pick([undefined, -5, 0, 49.5, 81, 200]), sourceBoost: chance(0.5) ? { source: pick([...SOURCES, "nope"]), delta: pick([-80, -30, -0.4, 2.5, 80]) } : undefined, reasoningIntervalMs: pick([undefined, 1, 60_000.5, 1e9]) } : undefined,
      reasoning: words(2),
    };
    steps.push(tick(chance(0.9) ? decision : words(3)));
  }
  worlds[`drawn ${w}`] = base({
    retriever: pick([undefined, "outcomes", "no-outcomes"]),
    insights: [{ when: "Broken", say: "s1", id: "i1" }, { when: "fix", say: "s2", id: "i2" }, { when: "git", say: "s3", id: "i3" }],
    countsForeground: chance(0.8),
    config: { minReasoningIntervalMs: pick([0, 0, 1000]), minObservationPriority: pick([0, 30, 55]) },
    steps,
  });
}

const rec = recorder("W9-DMN3");
for (const [name, world] of Object.entries(worlds)) {
  await rec.caseAsync(name, "world", world, () => run(world));
}

// ── The pure functions on drawn inputs ─────────────────────────────────────
const JSONISH = ["{", "}", "[", "]", "\"action\"", ":", ",", "\"execute\"", "\"wait\"", "\"defer\"", "```json", "```", "\n", " ", "\"goal\"", "\"g\"", "1e999", "-0.5", "null", "true", "\"adjustments\"", "\"sourceBoost\"", "😀", "\ud800", "x", "\"batchObservationIds\"", "\"deferMinutes\"", "2.5", "\u00a0", "\ufeff", "\"__proto__\""];
const value = (depth: number): any => {
  const scalar = () => pick([null, true, 0, -0.5, 2.5, -2.5, 0.5, 120.4, 121, 1e9, -51, 50.5, "", "a", " execute ", "\u00a0wait\ufeff", "build", "😀".repeat(1100)]);
  if (depth > 1 || chance(0.6)) return scalar();
  return chance(0.5) ? many(3, () => value(depth + 1)) : Object.fromEntries(many(4, () => [pick(["source", "delta", "priorityThreshold", "reasoningIntervalMs", "x"]), value(depth + 1)]));
};
for (let i = 0; i < 400; i++) {
  let text: string;
  if (chance(0.3)) text = many(14, () => pick(JSONISH)).join("");
  else {
    const object: Json = {};
    if (chance(0.95)) object.action = chance(0.85) ? pick(["execute", "wait", "notify", "escalate", "batch", "defer", "adjust", " adjust\n", "Wait", "stop", ""]) : value(0);
    for (const key of ["goal", "message", "question", "reasoning"]) if (chance(0.4)) object[key] = chance(0.8) ? words(3) : value(0);
    if (chance(0.3)) object.batchObservationIds = chance(0.8) ? many(25, () => (chance(0.9) ? pick(["a", "b", ""]) : value(0))) : value(0);
    if (chance(0.4)) object.deferMinutes = value(0);
    if (chance(0.5)) object.adjustments = chance(0.8) ? { priorityThreshold: value(0), sourceBoost: chance(0.8) ? { source: chance(0.8) ? "git" : value(0), delta: value(0) } : value(0), reasoningIntervalMs: value(0) } : value(0);
    const json = JSON.stringify(chance(0.05) ? value(0) : object, null, chance(0.5) ? 1 : 0);
    text = pick([json, "```json\n" + json + "\n```", "ok ```json " + json + "``` and {\"action\":\"wait\"}", "Sure: " + json + " done", "```\n" + json + "\n```", "```json\n\n```" + json]);
  }
  rec.case(`parse ${i}`, "parse", { text }, () => JSON.parse(JSON.stringify(parseReasoningResponse(text))));
}

const PATHS = ["Assets/a.cs", "Recordings/f.png", ".strada/state", "a b.cs", "\"q\\\"x.cs\"", "\"Recordings/f\\t.png\"", "\"", "x -> y", "old -> .strada/z", "docs/é.md", "😀/x", " lead", "Packages/p", "ProjectSettings/q"];
for (let i = 0; i < 150; i++) {
  const lines = many(chance(0.1) ? 60 : 8, () => (chance(0.05) ? pick(["", "  ", "x", "\u00a0"]) : pick([" M", "M ", "??", "A ", " D", "R ", "AD", "UU", "C "]) + " " + pick(PATHS)));
  const since = pick([0, 1, -2, 40]);
  rec.case(`git ${i}`, "git", { lines, since }, () => {
    const breakdown = summarizeGitStatus(lines);
    return { breakdown, text: describeGitStatus(breakdown, since) };
  });
}
for (let i = 0; i < 80; i++) {
  const own = pick([0, 1, 24, 25, 26, 100, 275, 276, 300, -1]);
  const last = pick([0, -1, 1, 75, 249, 250, 251, 260]);
  rec.case(`growth ${i}`, "growth", { own, last }, () => shouldReportGitGrowth(own, last));
}

const GOALS = ["uncommitted", "Untracked", "unstaged", "staged changes", "working-tree", "working tree", "working copy", "git status", "GIT DIFF", "dirty tree", "stash", "stashed", "stashes", "panel", "view", "api", "features", "add", "Fix", "commit", "committed", "merge", "do not change", "don't touch", "without writing", "read-only", "readonly", "no edits", "Review", "analyse", "look into", "  check", "\n investigate", "report on", "the", "ſtash", "K", "é", "_", "."];
for (let i = 0; i < 400; i++) {
  const goal = many(6, () => pick(GOALS), 1).join(pick([" ", " ", "", "\n"]));
  const source = chance(0.9) ? "git" : "build";
  rec.case(`policy ${i}`, "policy", { goal, source }, () => workspacePolicyFor([{ source }], goal).workspacePolicy ?? "lease");
}

const observation = () => ({ id: `id${int(99)}`, source: pick(SOURCES), priority: pick([0, 7, 30.5, 100, 1e21, 0.1 + 0.2]), summary: words(4), actionable: chance(0.7), context: {}, timestamp: 0 });
for (let i = 0; i < 40; i++) {
  const input = {
    observations: many(13, observation), budgetRemainingPct: pick([0, 33, 100]), activeTaskCount: int(3), activeForegroundTaskCount: int(3),
    learnedInsights: many(7, () => words(3)), recentHistory: many(8, observation),
  };
  rec.case(`prompt ${i}`, "prompt", input, () => buildReasoningPrompt(input as any));
}

rec.write(process.argv[2]);
server.close();
