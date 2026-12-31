// Records what the decomposer does with a scripted provider: each call with its prompts and
// options, each log line and billed usage in order, and the tree or error it ends in.
// Node ids are written as their place in the tree. SB_SEED draws other scripts.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { QuotaExhaustedError } from "../../../../src/common/fetch-with-retry.js";
import { GoalDecomposer, extractReasoning } from "../../../../src/goals/goal-decomposer.js";
import { getLoggerSafe } from "../../../../src/utils/logger.js";

const seed = Number(process.env.SB_SEED ?? 11);
const rand = random(seed);
const NOW = 1_790_000_000_000;
pin({ now: NOW });
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (n: number) => int(n) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));

const TASKS = [
  "Build the inventory module with slots, stacking and a view bound to each slot prefab for the player",
  "Review the codebase and report where allocations happen in the update loop of every system",
  "İşçi modülünü ekle ve testlerini yaz, sahneyi de kur ve oynanabilir hale getir lütfen 😀",
  "Audit the save system <task> and summarise it",
  "short task",
  "Add a \"main menu\" scene\nwith a start button, a settings popup and a play-mode run that passes",
];
const WORK = ["Implement the slot service", "Create the slot prefab and bind the view", "Assemble the main scene", "Write the playthrough driver", "Generate the sprites for the props"];
const LOOK = ["Search the vault for existing modules", "Read the project inventory", "Analyze the scene hierarchy", "List all the prefabs"];
const MEASURE = ["Run unity_delivery_measure and output the list", "Verify the compile and report", "Measure the placeholder sprites", "Commit the changes"];

function plan(): string {
  const count = int(5);
  const ids = Array.from({ length: count }, (_, i) => `s${i + 1}`);
  const style = pick(["work", "work", "work", "mixed", "look", "measure", "cycle", "dangling"]);
  const nodes = ids.map((id, i) => {
    const task = style === "look" ? pick(LOOK) : style === "measure" && i % 2 === 0 ? pick(MEASURE) : style === "mixed" && i === 0 ? pick([...LOOK, ...MEASURE]) : `${pick(WORK)} ${i}`;
    let dependsOn = i > 0 && chance(2) ? [ids[int(i)]!] : [];
    if (style === "cycle") dependsOn = [ids[(i + 1) % count]!];
    if (style === "dangling" && i === 0) dependsOn = ["nope"];
    return { id: chance(8) ? "s1" : id, task: chance(8) && i > 0 ? `${pick(WORK)} 0` : task, dependsOn, needsFurtherDecomposition: chance(2) };
  });
  return JSON.stringify({ nodes });
}

function replyText(): string {
  const body = plan();
  switch (pick(["plain", "plain", "plain", "plain", "plain", "fenced", "reasoned", "prose", "open", "closedOnly", "long", "garbage", "empty", "brace"])) {
    case "plain": return body;
    case "fenced": return "```json\n" + body + "\n```";
    case "reasoned": return `<reasoning>think about it</reasoning>\n${body}`;
    case "prose": return `Here is the plan:\n${body}\nDone.`;
    case "open": return "<reasoning>\n  I would split this into two parts and then";
    case "closedOnly": return "<Reasoning> first the services, then the views </reasoning>  ";
    case "long": return `<reasoning>${"é😀 part of a long thought. ".repeat(150 + int(50))}</reasoning>`;
    case "garbage": return pick(["I cannot do that.", "{\"nodes\": 3}", "{\"nodes\": []}", "[1,2,3]", "{broken"]);
    case "empty": return "";
    default: return "no plan here, only text ".repeat(20);
  }
}

const ERRORS = [
  "All providers failed", "All providers failed or unavailable. All providers are in cooldown.", "HTTP 503 Service Unavailable", "terminated", "socket hang up", "fetch failed: network", "request timeout", "ECONNRESET while reading",
  "Provider sent no response within 90000ms", "unresponsive endpoint", "rate-limited, slow down", "status 429", "usage quota exhausted", "invalid api request: bad parameter", "Mid-Stream failure " + "x".repeat(300),
];

const usage = () => chance(3) ? null : { inputTokens: pick([0, 10, 1200]), outputTokens: pick([0, 5, 800]), totalTokens: int(2000) };

function step() {
  if (chance(4)) {
    return { error: { message: pick(ERRORS), quota: chance(8), usage: chance(3) ? { inputTokens: int(500), outputTokens: int(100), totalTokens: 1 } : null }, cool: chance(10), abort: chance(15) };
  }
  return { text: replyText(), stop: pick(["end_turn", "max_tokens"]), usage: usage(), servedBy: chance(4) ? { provider: "member-b", model: chance(2) ? "m-2" : null } : null, chunks: chance(4) ? ["ch", "unk", "ed"] : null, abort: chance(20) };
}

function scripted() {
  const reactive = chance(5);
  const context = chance(3) ? null : {
    providerCount: pick([0, 1, 2, 5]), maxTotalNodes: pick([null, null, 1, 2, 3, 4, 5, 6, 6, 7, 8]),
    strengths: chance(3) ? pick(["fast and terse", ""]) : null, framework: chance(3) ? pick(["## Strada.Core\nDI, ECS", ""]) : null,
    inventory: chance(3) ? pick(["Already present: PlayerModule", ""]) : null, live: chance(4) ? pick([0, 1, 3]) : null,
  };
  const input: any = {
    kind: reactive ? "reactive" : "proactive", session: pick(["s1", "s2"]), task: pick(TASKS), context,
    maxDepth: pick([3, 3, 3, 1, 2]), backoff: pick([[0, 2, 2, 2], [0, 2, 2, 2], [0, 2], [0], []]),
    streaming: pick([null, null, false, true]), capable: !chance(3), maxTokens: pick([16384, 32000, 6000, 100000]),
    signal: chance(12) ? "aborted" : chance(2) ? "live" : "none", cooling: chance(20), provider: !chance(30), sink: !chance(5),
    script: Array.from({ length: 12 }, step),
  };
  if (reactive) {
    input.tree = {
      rootId: "root", sessionId: "s1", task: input.task, createdAt: -50, planSummary: chance(3) ? "a plan" : null,
      nodes: [{ id: "root", parentId: null, task: input.task, dependsOn: [], depth: 0, status: "pending", createdAt: -50, updatedAt: -50 }, ...many(3, (i) => ({ id: `k${i}`, parentId: "root", task: `${pick(WORK)} ${i}`, dependsOn: [], depth: pick([1, 1, 2, 3, 4]), status: pick(["completed", "failed", "pending"]), createdAt: -20, updatedAt: -10 }))],
    };
    input.failing = pick(["k0", "k0", "k1", "root", "missing"]);
    input.reflection = pick(["compile error: CS0103", "", "<failure> timed out"]);
  }
  return input;
}

const events: any[] = [];
const logger = getLoggerSafe() as any;
for (const level of ["debug", "info", "warn", "error"]) logger[level] = (message: string, meta?: unknown) => { events.push({ log: [level, message, meta === undefined ? null : JSON.parse(JSON.stringify(meta))] }); };

// A system prompt is long and mostly the same: it is written as the places of its lines in one
// table, recorded as the last case.
const lines: string[] = [];
const places = new Map<string, number>();
const interned = (text: string) => text.split("\n").map((line) => {
  let at = places.get(line);
  if (at === undefined) { at = lines.push(line) - 1; places.set(line, at); }
  return at;
}).join(",");

const archive = mkdtempSync(join(tmpdir(), "sb-goals-archive-"));
const record = recorder("W6-GOAL decomposer");

async function run(input: any) {
  events.length = 0;
  ProviderHealthRegistry.resetInstance();
  process.env["STRADA_DECOMPOSITION_FAILURE_DIR"] = mkdtempSync(join(archive, "case-"));
  const controller = new AbortController();
  if (input.signal === "aborted") controller.abort();
  const signal = input.signal === "none" ? undefined : controller.signal;
  if (input.cooling) ProviderHealthRegistry.getInstance().recordQuotaExhausted("p1", "quota");
  let at = 0;
  const serve = async (kind: string, system: string, messages: any[], tools: unknown[], options: any, onChunk?: (c: string) => void) => {
    events.push({ call: { kind, system: interned(system), messages, tools: tools.length, maxTokens: options?.maxTokens ?? null, signal: options ? options.signal !== undefined : null } });
    const next = input.script[at++] ?? { error: { message: "script ended", quota: false, usage: null }, cool: false, abort: false };
    if (next.abort && input.signal === "live") controller.abort();
    if (next.cool) ProviderHealthRegistry.getInstance().recordQuotaExhausted("p1", "quota");
    if (next.error) {
      const error: any = next.error.quota ? new QuotaExhaustedError("p1", 1000, next.error.message) : new Error(next.error.message);
      if (next.error.usage) error.usage = next.error.usage;
      throw error;
    }
    if (onChunk) for (const chunk of next.chunks ?? []) onChunk(chunk);
    return {
      text: next.text, toolCalls: [], stopReason: next.stop,
      ...(next.usage ? { usage: next.usage } : {}),
      ...(next.auxiliary ? { auxiliaryUsage: next.auxiliary } : {}),
      ...(next.servedBy ? { servedBy: { provider: next.servedBy.provider, ...(next.servedBy.model ? { model: next.servedBy.model } : {}) } } : {}),
    };
  };
  const provider: any = {
    name: "p1",
    capabilities: { streaming: input.capable, maxTokens: input.maxTokens },
    chat: (s: string, m: any[], t: unknown[], o: any) => serve("chat", s, m, t, o),
    chatStream: (s: string, m: any[], t: unknown[], c: (x: string) => void, o: any) => serve("stream", s, m, t, o, c),
  };
  const decomposer = new GoalDecomposer(input.provider ? provider : undefined, input.maxDepth, input.backoff, input.streaming === null ? {} : { streamingEnabled: input.streaming });
  const c = input.context;
  if (c) {
    decomposer.setDecompositionContext({
      providerCount: c.providerCount,
      ...(c.maxTotalNodes === null ? {} : { maxTotalNodes: c.maxTotalNodes }),
      ...(c.strengths === null ? {} : { providerStrengths: c.strengths }),
      ...(c.framework === null ? {} : { frameworkKnowledge: () => c.framework }),
      ...(c.inventory === null ? {} : { projectInventory: () => c.inventory }),
      ...(c.live === null ? {} : { liveProviderCount: () => c.live }),
    });
  }
  let reported = 0;
  const onUsage = input.sink ? (u: any) => {
    events.push({ usage: { provider: u.provider, model: u.model ?? null, input: u.usage.inputTokens, output: u.usage.outputTokens } });
    // The ledger that refuses: the sink throws at the reports the case names.
    if (input.refuse?.at.includes(reported++)) throw new Error(input.refuse.message);
  } : undefined;
  let result: any;
  try {
    let tree: any;
    if (input.kind === "proactive") {
      tree = await decomposer.decomposeProactive(input.session, input.task, { signal, onUsage });
    } else {
      const t = input.tree;
      const given: any = {
        rootId: t.rootId, sessionId: t.sessionId, taskDescription: t.task, createdAt: NOW + t.createdAt, ...(t.planSummary === null ? {} : { planSummary: t.planSummary }),
        nodes: new Map(t.nodes.map((n: any) => [n.id, { ...n, createdAt: NOW + n.createdAt, updatedAt: NOW + n.updatedAt }])),
      };
      tree = await decomposer.decomposeReactive(given, input.failing, input.reflection, { onUsage });
    }
    if (tree === null) result = { none: true };
    else {
      const ids = [...tree.nodes.keys()];
      const name = (id: string | null) => (id === null ? null : id.startsWith("goal_") ? `#${ids.indexOf(id)}` : id);
      result = {
        tree: {
          rootId: name(tree.rootId), sessionId: tree.sessionId, task: tree.taskDescription, planSummary: tree.planSummary ?? null,
          nodes: [...tree.nodes.entries()].map(([key, n]: any) => ({ key: name(key), id: name(n.id), parentId: name(n.parentId), task: n.task, dependsOn: n.dependsOn.map(name), depth: n.depth, status: n.status })),
        },
      };
    }
  } catch (error: any) {
    result = { error: { name: error.name, message: error.message } };
  }
  const dir = process.env["STRADA_DECOMPOSITION_FAILURE_DIR"]!;
  const archived = JSON.stringify(readdirSync(dir).length);
  // The archive's path is this machine's and this moment's.
  for (const event of events) if (event.log?.[2]?.archived !== undefined) event.log[2].archived = "<archived>";
  return { events: [...events], result, archived: Number(archived) };
}

const TOTAL = seed === 11 ? 400 : 100; // fewer for a held-out seed
for (let i = 0; i < TOTAL; i++) {
  const input = scripted();
  await record.caseAsync(`${input.kind} ${i}`, input.kind, input, () => run(input));
}
// Cost records that fail. Written out, not drawn: the seeded cases above stay as they are.
const used = { inputTokens: 1200, outputTokens: 800, totalTokens: 2000 };
const two = (flagged: number) => JSON.stringify({ nodes: [
  { id: "s1", task: "Implement the slot service", dependsOn: [], needsFurtherDecomposition: flagged > 0 },
  { id: "s2", task: "Assemble the main scene", dependsOn: ["s1"], needsFurtherDecomposition: flagged > 1 },
] });
const reply = (flagged = 0, more: object = {}) => ({ text: two(flagged), stop: "end_turn", usage: used, servedBy: null, chunks: null, abort: false, ...more });
const failed = (message: string, more: object = {}) => ({ error: { message, quota: false, usage: used }, cool: false, abort: false, ...more });
const LOCKED = "database is locked";
const OUTAGE_WORDS = "429 from the ledger";
function refused(script: any[], at: number[], more: object = {}) {
  return {
    kind: "proactive", session: "s1", task: TASKS[0], context: null, maxDepth: 1, backoff: [0, 2, 2, 2], streaming: false,
    capable: true, maxTokens: 16384, signal: "none", cooling: false, provider: true, sink: true, script, refuse: { at, message: LOCKED }, ...more,
  };
}
const reactiveTree = {
  rootId: "root", sessionId: "s1", task: TASKS[0], createdAt: -50, planSummary: null,
  nodes: [
    { id: "root", parentId: null, task: TASKS[0], dependsOn: [], depth: 0, status: "pending", createdAt: -50, updatedAt: -50 },
    { id: "k0", parentId: "root", task: "Implement the slot service", dependsOn: [], depth: 1, status: "failed", createdAt: -20, updatedAt: -10 },
  ],
};
const REFUSALS: [string, any][] = [
  ["the reply's cost, once", refused([reply(), reply()], [0])],
  ["the reply's cost, both times", refused([reply(), reply()], [0, 1])],
  ["a failed attempt's cost stops the ladder", refused([failed("HTTP 503 Service Unavailable"), reply()], [0])],
  ["a failed attempt's cost on a quota stop", refused([failed("usage quota exhausted", { error: { message: "usage quota exhausted", quota: true, usage: used } }), reply()], [0])],
  ["a failed attempt's cost after the cancel", refused([failed("terminated", { abort: true })], [0], { signal: "live" })],
  ["the superseded attempts' cost ends the reporting", refused([reply(0, { auxiliary: used }), reply()], [0])],
  ["words of an outage reach the caller", refused([reply()], [0], { refuse: { at: [0], message: OUTAGE_WORDS } })],
  ["a failed attempt's cost in the words of an outage reaches the caller", refused([failed("HTTP 503 Service Unavailable"), reply()], [0], { refuse: { at: [0], message: OUTAGE_WORDS } })],
  ["a sub-goal's cost leaves it unexpanded", refused([reply(2), reply(), reply()], [1], { maxDepth: 3 })],
  ["a sub-goal's cost in the words of an outage ends the expanding", refused([reply(2), reply(), reply()], [1], { maxDepth: 3, refuse: { at: [1], message: OUTAGE_WORDS } })],
  ["a replan's cost", refused([reply()], [0], { kind: "reactive", maxDepth: 3, tree: reactiveTree, failing: "k0", reflection: "compile error: CS0103" })],
  ["a replan's cost in the words of an outage", refused([reply()], [0], { kind: "reactive", maxDepth: 3, tree: reactiveTree, failing: "k0", reflection: "", refuse: { at: [0], message: OUTAGE_WORDS } })],
];
for (const [name, input] of REFUSALS) await record.caseAsync(`ledger refuses ${name}`, input.kind, input, () => run(input));
for (const text of ["", "no block", "<reasoning></reasoning>", "<reasoning>   </reasoning>", "<REASONING>up</REASONING>", "<reasoning>open ended", `<reasoning>${"a".repeat(2500)}</reasoning>`, `<reasoning>${"a".repeat(2501)}</reasoning>`, `<reasoning>😀${"b".repeat(2499)}</reasoning>`, "a <reasoning> one </reasoning><reasoning> two </reasoning>"]) {
  record.case(`reasoning ${text.length} ${text.slice(0, 20)}`, "reasoning", { text }, () => extractReasoning(text) ?? null);
}
record.case("prompt lines", "table", {}, () => lines);
rmSync(archive, { recursive: true, force: true });
record.write();
