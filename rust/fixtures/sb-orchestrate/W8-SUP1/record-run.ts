// Records whole supervisor runs of the original with scripted collaborators: the order nodes start
// and end, the provider each got, every event, every verification and the aggregated result.
// Timers and the clock are virtual (time stands still while anything can run and jumps to the next
// timer otherwise), as sb-rt's `use_virtual_time` does. Run through record.mjs.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const realImmediate = setImmediate;
const T0 = 1_790_000_000_000;
let now = T0;
let order = 0;
const timers = new Map<number, { at: number; seq: number; every?: number; run: () => void }>();
let timerId = 0;
const arm = (run: () => void, ms: number, every?: number) => {
  const id = ++timerId;
  const wait = ms >= 1 ? Math.floor(ms) : 1;
  timers.set(id, { at: now + wait, seq: ++order, every: every === undefined ? undefined : wait, run });
  return { id, unref() { return this; }, ref() { return this; } };
};
globalThis.setTimeout = ((run: (...a: unknown[]) => void, ms = 0, ...args: unknown[]) => arm(() => run(...args), ms)) as never;
globalThis.setInterval = ((run: () => void, ms = 0) => arm(run, ms, ms)) as never;
const disarm = (handle?: { id: number }) => { if (handle) timers.delete(handle.id); };
globalThis.clearTimeout = disarm as never;
globalThis.clearInterval = disarm as never;
Date.now = () => now;

async function drive<T>(work: () => Promise<T>): Promise<T> {
  let settled: { value?: T; error?: unknown; done: boolean } = { done: false };
  work().then((value) => { settled = { value, done: true }; }, (error) => { settled = { error, done: true }; });
  for (;;) {
    for (let i = 0; i < 5; i++) await new Promise((resolve) => realImmediate(resolve));
    if (settled.done) break;
    let next: [number, { at: number; seq: number; every?: number; run: () => void }] | undefined;
    for (const entry of timers) {
      if (!next || entry[1].at < next[1].at || (entry[1].at === next[1].at && entry[1].seq < next[1].seq)) next = entry;
    }
    if (!next) throw new Error("the run waits for nothing");
    const [id, timer] = next;
    now = timer.at;
    if (timer.every === undefined) timers.delete(id);
    else timers.set(id, { ...timer, at: now + timer.every, seq: ++order });
    timer.run();
  }
  timers.clear();
  if ("error" in settled) throw settled.error;
  return settled.value as T;
}
const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

const { createLogger } = await import("../../../../src/utils/logger.js");
createLogger("error", join(tmpdir(), "sup-record.log"));
const { SupervisorBrain } = await import("../../../../src/supervisor/supervisor-brain.js");
const { SupervisorDispatcher } = await import("../../../../src/supervisor/supervisor-dispatcher.js");
const { CapabilityMatcher } = await import("../../../../src/supervisor/capability-matcher.js");
const { ProviderAssigner } = await import("../../../../src/supervisor/provider-assigner.js");

// Object keys sorted and `undefined` dropped, so both sides compare one text.
const canonical = (value: unknown): string => {
  if (value === null || typeof value !== "object") return JSON.stringify(value) ?? "null";
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  const keys = Object.keys(value as object).filter((k) => (value as Record<string, unknown>)[k] !== undefined).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${canonical((value as Record<string, unknown>)[k])}`).join(",")}}`;
};
const stamped = (payload: Record<string, unknown>) => {
  const out = { ...payload };
  for (const key of ["timestamp", "startedAt", "completedAt"]) if (typeof out[key] === "number") out[key] = (out[key] as number) - T0;
  return out;
};

type Exec = { ms?: number; status?: string; output?: string; cost?: number; artifacts?: number; throws?: string; hang?: boolean; forever?: boolean; after?: number; blocked?: string; provider?: string };
type Verify = { ms?: number; verdict?: string; issues?: string[]; hang?: boolean; throws?: string };
type Scenario = {
  kind: "brain" | "dispatch";
  config: Record<string, unknown>;
  task: string;
  planningPrompt?: string;
  tree: { rootId: string; task: string; planSummary?: string; nodes: { id: string; parentId: string | null; task: string; dependsOn: string[]; status: string; result?: string }[] };
  providers: { name: string; model: string; scores: Record<string, number> }[];
  exec: Record<string, Exec>;
  verify?: Record<string, Verify> | null;
  decompose?: boolean;
  publish?: boolean;
  report?: boolean;
  lease?: "shared" | "perNode";
  abortAt?: number;
  conversationId?: string;
  taskDescription?: boolean;
  turnPaceMs?: number;
  abandonGraceMs?: number;
  storage?: boolean;
};

const treeOf = (s: Scenario) => ({
  rootId: s.tree.rootId, sessionId: "session", taskDescription: s.tree.task, createdAt: T0,
  ...(s.tree.planSummary === undefined ? {} : { planSummary: s.tree.planSummary }),
  nodes: new Map(s.tree.nodes.map((n) => [n.id, { ...n, depth: n.parentId === null ? 0 : 1, createdAt: T0, updatedAt: T0 }])),
});

const shownResult = (r: any) => ({
  nodeId: r.nodeId, status: r.status, output: r.output, blockedReason: r.blockedReason,
  artifacts: r.artifacts.length, provider: r.provider, model: r.model, cost: r.cost, duration: r.duration,
  terminalKey: r.terminalKey, infrastructureFault: r.infrastructureFault,
});

async function run(s: Scenario): Promise<string[]> {
  now = T0;
  timers.clear();
  const trace: string[] = [];
  const at = () => now - T0;
  const emitter = { emit: (type: string, payload: any) => { trace.push(`emit ${type} ${canonical(stamped(payload))}`); } };
  const controller = new AbortController();

  const executor = async (node: any, ctx: any, signal: AbortSignal) => {
    const script = s.exec[node.id] ?? {};
    const seen = ctx?.goalTree
      ? node.dependsOn.map((d: string) => `${d}=${ctx.goalTree.nodes.get(d)?.result ?? "-"}`).join(";")
      : "";
    trace.push(`exec+ ${node.id} ${node.assignedProvider ?? "-"} ${node.assignedModel ?? "-"} at=${at()} deps=${seen} notice=${node.timeBudgetNotice ? node.timeBudgetNotice.slice(0, 60) : "-"}`);
    if (script.forever) await new Promise<void>(() => {});
    if (script.hang) {
      await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true }));
      await sleep(script.after ?? 1);
    } else {
      await sleep(script.ms ?? 1);
    }
    trace.push(`exec- ${node.id} at=${at()}`);
    if (script.throws !== undefined) throw new Error(script.throws);
    return {
      nodeId: node.id, status: script.status ?? "ok", output: script.output ?? `done ${node.id}`,
      ...(script.blocked === undefined ? {} : { blockedReason: script.blocked }),
      artifacts: Array.from({ length: script.artifacts ?? 0 }, (_, i) => ({ path: `f${i}`, action: "modify" })),
      toolResults: [], provider: script.provider ?? node.assignedProvider ?? "unknown",
      model: node.assignedModel ?? "unknown", cost: script.cost ?? 0.01, duration: script.ms ?? 1,
    };
  };

  if (s.abortAt !== undefined) setTimeout(() => controller.abort(), s.abortAt);

  if (s.kind === "dispatch") {
    const tagged = s.tree.nodes.filter((n) => n.id !== s.tree.rootId).map((n, i) => ({
      ...n, depth: 1, createdAt: T0, updatedAt: T0,
      capabilityProfile: { primary: ["code-gen"], preference: "quality", confidence: 1, source: "heuristic" },
      assignedProvider: s.providers[i % (s.providers.length || 1)]?.name, assignedModel: s.providers[i % (s.providers.length || 1)]?.model,
    }));
    const dispatcher = new SupervisorDispatcher({
      executeNode: (node: any, signal: AbortSignal) => executor(node, undefined, signal) as never,
      config: {
        maxParallelNodes: s.config.maxParallelNodes as number, nodeTimeoutMs: s.config.nodeTimeoutMs as number,
        maxFailureBudget: s.config.maxFailureBudget as number, turnPaceMs: () => s.turnPaceMs,
        ...(s.abandonGraceMs === undefined ? {} : { abandonGraceMs: s.abandonGraceMs }),
      },
      eventEmitter: emitter,
      rootId: s.tree.rootId,
      ...(s.conversationId ? { conversationId: s.conversationId } : {}),
      ...(s.taskDescription === false ? {} : { taskDescription: s.task }),
      onLiveness: () => trace.push("liveness"),
    });
    const results = await drive(() => dispatcher.dispatch(tagged as never, controller.signal));
    trace.push(`results ${canonical(results.map(shownResult))}`);
    trace.push(`end at=${at()}`);
    return trace;
  }

  const assigner = new ProviderAssigner(s.providers as never, () => true);
  const verify = s.verify
    ? async (node: any) => {
        const script = s.verify![node.nodeId] ?? {};
        trace.push(`verify+ ${node.nodeId} at=${at()}`);
        if (script.hang) await new Promise<void>(() => {});
        await sleep(script.ms ?? 1);
        trace.push(`verify- ${node.nodeId} at=${at()}`);
        if (script.throws !== undefined) throw new Error(script.throws);
        return { verdict: script.verdict ?? "approve", ...(script.issues ? { issues: script.issues } : {}), verifierProvider: "reviewer" };
      }
    : undefined;
  const brain = new SupervisorBrain({
    config: s.config as never,
    decomposer: {
      shouldDecompose: () => true,
      decomposeProactive: async (_session: string, task: string) => {
        trace.push(`decompose ${task}`);
        await sleep(3);
        return treeOf(s) as never;
      },
    },
    capabilityMatcher: new CapabilityMatcher(),
    providerAssigner: assigner,
    eventEmitter: emitter,
    ...(verify ? { verifyNode: verify as never } : {}),
    ...(s.storage
      ? { goalStorage: { updateNodeStatus: (id: string, status: string, result?: string, error?: string, retry?: number) => { trace.push(`store ${id} ${status} ${canonical({ result, error, retry })}`); } } }
      : {}),
  });
  brain.setExecuteNode(executor as never);
  const context: any = {
    chatId: "chat",
    signal: controller.signal,
    userContent: "u",
    ...(s.conversationId ? { conversationId: s.conversationId } : {}),
    ...(s.planningPrompt ? { planningPrompt: s.planningPrompt } : {}),
    ...(s.decompose ? {} : { goalTree: treeOf(s) }),
    ...(s.publish ? { onGoalDecomposed: (tree: any) => trace.push(`publish ${tree.rootId} ${[...tree.nodes.values()].map((n: any) => `${n.id}:${n.task}`).join("|")}`) } : {}),
    ...(s.report ? { reportUpdate: async (markdown: string) => { trace.push(`report ${markdown}`); } } : {}),
    ...(s.lease ? { workspaceLease: {} } : {}),
    ...(s.lease === "perNode" ? { nodeWorkspaces: "per-node" } : {}),
    onLiveness: () => trace.push("liveness"),
  };
  try {
    const result = await drive(() => brain.execute(s.task, context));
    trace.push(
      result === null
        ? "result null"
        : `result ${canonical({ ...result, nodeResults: result.nodeResults.map(shownResult) })}`,
    );
  } catch (error) {
    trace.push(`throw ${(error as Error).message}`);
  }
  trace.push(`end at=${at()}`);
  return trace;
}

const record = recorder("W8-SUP1 runs");
const add = async (name: string, scenario: Scenario) => {
  const trace = await run(scenario);
  record.case(name, "run", scenario, () => trace);
};

const CONFIG = {
  enabled: true, complexityThreshold: "moderate", maxParallelNodes: 4, nodeTimeoutMs: 60_000, verificationMode: "always",
  verificationBudgetPct: 100, triageProvider: "groq", maxFailureBudget: 3, diversityCap: 0.6,
};
const scores = (bias: Record<string, number>) => ({
  reasoning: 0.5, vision: 0.5, "code-gen": 0.5, "tool-use": 0.5, "long-context": 0.5, speed: 0.5, cost: 0.5, quality: 0.5, creative: 0.5, ...bias,
});
const PROVIDERS = [
  { name: "claude", model: "model-a", scores: scores({ reasoning: 0.95, quality: 0.95 }) },
  { name: "deepseek", model: "model-b", scores: scores({ "code-gen": 0.9, cost: 0.9 }) },
  { name: "kimi", model: "model-c", scores: scores({ vision: 0, speed: 0.9 }) },
];
const TASK = "Build the inventory screen, wire its data model, write the tests and check the result carefully";
type NodeSpec = [string, string, string[]?, string?, string?];
const tree = (nodes: NodeSpec[], more: Partial<Scenario["tree"]> = {}): Scenario["tree"] => ({
  rootId: "root", task: TASK,
  nodes: [{ id: "root", parentId: null, task: TASK, dependsOn: [], status: "pending" },
    ...nodes.map(([id, task, dependsOn = [], parentId = "root", status = "pending"]) => ({ id, parentId, task, dependsOn, status }))],
  ...more,
});
const base = (nodes: NodeSpec[], more: Partial<Scenario> = {}): Scenario => ({
  kind: "brain", config: CONFIG, task: TASK, tree: tree(nodes), providers: PROVIDERS, exec: {}, verify: {}, report: true, ...more,
});
const dispatch = (nodes: NodeSpec[], more: Partial<Scenario> = {}, config: Record<string, unknown> = {}): Scenario => ({
  ...base(nodes), kind: "dispatch", config: { ...CONFIG, ...config }, ...more,
});

const DIAMOND: NodeSpec[] = [
  ["a", "Design the data model for items"],
  ["b", "Implement the list view code", ["a"]],
  ["c", "Implement the detail view code", ["a"]],
  ["d", "Verify and review the whole screen", ["b", "c"]],
];
await add("diamond", base(DIAMOND, { exec: { b: { ms: 30 }, c: { ms: 10 } } }));
await add("diamond decomposed and published", base(DIAMOND, { decompose: true, publish: true, planningPrompt: `  ${TASK} with context  `, conversationId: "conv-1" }));
await add("diamond no verifier no report", base(DIAMOND, { verify: null, report: false }));
await add("shared lease serializes", base(DIAMOND, { lease: "shared" }));
await add("per node lease", base(DIAMOND, { lease: "perNode" }));
await add("failure skips dependents", base(DIAMOND, { exec: { b: { status: "failed", output: "compile error" } } }));
await add("throw becomes failed", base(DIAMOND, { exec: { a: { throws: "boom" } } }));
await add("rejection invalidates", base(DIAMOND, { storage: true, verify: { a: { verdict: "reject", issues: ["wrong field"] }, b: { verdict: "flag_issues", issues: ["naming"] } } }));
await add("critical only", base(DIAMOND, { config: { ...CONFIG, verificationMode: "critical-only" } }));
await add("disabled verification", base(DIAMOND, { config: { ...CONFIG, verificationMode: "disabled" } }));
await add("verifier never answers", base(DIAMOND, { verify: { a: { hang: true } } }));
await add("verifier throws", base(DIAMOND, { verify: { a: { throws: "reviewer down" } } }));
await add("abort during execution", base(DIAMOND, { exec: { b: { hang: true }, c: { hang: true } }, abortAt: 20 }));
await add("abort during planning", base(DIAMOND, { decompose: true, abortAt: 2 }));
await add("abort during verification", base(DIAMOND, { verify: { a: { ms: 50 }, b: { ms: 50 } }, abortAt: 20 }));
await add("too many nodes", base(Array.from({ length: 51 }, (_, i): NodeSpec => [`n${i}`, `Task number ${i}`])));
await add("scaffolding rewired", base([
  ["p", "Build the backend"], ["p1", "Write the storage code", [], "p"], ["p2", "Write the service code", ["p1"], "p"], ["s", "Wire the screen", ["p"]],
]));
await add("completed plan resumes", base([["a", "First step", [], "root", "completed"], ["b", "Second step ".repeat(20), ["a"], "root", "completed"]]));
await add("completed plan rejected on resume", base(
  [["a", "First step", [], "root", "completed"], ["b", "Second step", ["a"], "root", "completed"], ["c", "Third step", [], "root", "completed"]],
  { storage: true, verify: { a: { verdict: "reject", issues: ["bad"] } } },
));
await add("completed plan hangs on resume", base([["a", "First step", [], "root", "completed"]], { verify: { a: { hang: true } } }));
await add("completed plan without verifier", base([["a", "First step", [], "root", "completed"]], { verify: null }));
await add("half finished plan", base(
  [["a", "Done step", [], "root", "completed"], ["b", "Open step", ["a"]], ["c", "Other open step"]],
));
await add("cycle", base([["a", "Loop one", ["b"]], ["b", "Loop two", ["a"]], ["c", "Free step"]]));
await add("turkish", base(DIAMOND, { task: "Envanter ekranını güncelle ve testlerini yaz, sonra sonucu dikkatlice doğrula lütfen" }));
await add("no nodes", base([]));

await add("wide wave budget one rejects at once", dispatch(
  Array.from({ length: 8 }, (_, i): NodeSpec => [`n${i}`, `Step ${i}`]),
  { exec: Object.fromEntries(Array.from({ length: 8 }, (_, i) => [`n${i}`, { throws: "no" }])) },
  { maxParallelNodes: 8, maxFailureBudget: 1 },
));
await add("narrow wave budget two", dispatch(
  Array.from({ length: 6 }, (_, i): NodeSpec => [`n${i}`, `Step ${i}`]).concat([["z", "Last", ["n0"]]]),
  { exec: { n0: { status: "failed", ms: 5 }, n1: { throws: "x", ms: 5 }, n2: { ms: 20 } } },
  { maxParallelNodes: 2, maxFailureBudget: 2 },
));
await add("deadline keeps work", dispatch(
  [["a", "Slow step"], ["b", "After it", ["a"]], ["c", "Slow and unfinished"], ["d", "Fast step"]],
  { exec: { a: { hang: true, artifacts: 2, output: "kept it", after: 5 }, c: { hang: true, artifacts: 1, status: "failed", after: 7 }, d: { ms: 4 } }, abandonGraceMs: 40 },
  { nodeTimeoutMs: 1000 },
));
await add("deadline with nothing and a run that never ends", dispatch(
  [["a", "Slow step"], ["b", "Never ends"], ["c", "After", ["a", "b"]]],
  { exec: { a: { hang: true, after: 5 }, b: { forever: true } }, abandonGraceMs: 40 },
  { nodeTimeoutMs: 1000 },
));
await add("pace raises the budget", dispatch([["a", "Slow step"]], { exec: { a: { ms: 2000 } }, turnPaceMs: 100.4 }, { nodeTimeoutMs: 1000 }));
await add("external abort in flight", dispatch(
  [["a", "One"], ["b", "Two"], ["c", "Three"], ["d", "After", ["a"]]],
  { exec: { a: { hang: true, after: 3 }, b: { ms: 2 } }, abortAt: 10, abandonGraceMs: 40 },
  { maxParallelNodes: 2 },
));
await add("aborted before dispatch", dispatch([["a", "One"]], { abortAt: 0 }));
await add("skipped results and blocked", dispatch(
  [["a", "One"], ["b", "Two", ["a"]]], { exec: { a: { status: "skipped", output: "nothing to do", blocked: "which one?" } } },
));
await add("no narration", dispatch(DIAMOND, { taskDescription: false }));

// Drawn plans: parallel branches, ties in time, failures, rejections, leases and odd graphs.
const rand = random(Number(process.env.SB_SEED ?? 8_1));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (n: number) => int(n) === 0;
const WORDS = ["Implement", "Design", "Review", "Test", "Draw", "Summarize", "Refactor the code of", "Analyze why", "Look at the screenshot of"];
for (let i = 0; i < 90; i++) {
  const ids = Array.from({ length: 1 + int(7) }, (_, k) => `n${k}`);
  const parents: Record<string, string> = {};
  const nodes: NodeSpec[] = ids.map((id, k) => {
    const parent = k > 0 && chance(6) ? ids[int(k)]! : "root";
    parents[id] = parent;
    const deps = ids.filter((other, j) => other !== id && (j < k ? chance(3) : chance(40)));
    return [id, `${pick(WORDS)} part ${id}`, deps, parent, chance(8) ? "completed" : "pending"];
  });
  const exec: Record<string, Exec> = {};
  const verify: Record<string, Verify> = {};
  for (const id of ids) {
    exec[id] = { ms: pick([1, 1, 2, 5, 5, 9]), cost: pick([0, 0.01, 0.5]) };
    if (chance(7)) exec[id] = { ...exec[id], status: pick(["failed", "skipped", "cancelled"]), output: pick(["", "bad input", "   "]) };
    if (chance(12)) exec[id] = { ...exec[id], throws: pick(["boom", "compile failed"]) };
    verify[id] = { ms: pick([1, 3, 3, 8]), verdict: pick(["approve", "approve", "approve", "flag_issues", "reject", "skipped"]), ...(chance(2) ? { issues: [pick(["naming", "missing file", "x".repeat(250)])] } : {}) };
  }
  const config = {
    ...CONFIG,
    maxParallelNodes: pick([1, 2, 3, 4, 8]),
    maxFailureBudget: pick([1, 2, 3, 99]),
    verificationMode: pick(["always", "always", "critical-only", "disabled"]),
    diversityCap: pick([0.3, 0.6, 1]),
  };
  const more = {
    exec, verify: chance(6) ? null : verify, storage: chance(2), report: chance(2), publish: chance(4),
    ...(chance(5) ? { conversationId: "conv" } : {}),
    ...(chance(10) ? { abortAt: 1 + int(20) } : {}),
    ...(chance(8) ? { lease: "shared" as const } : {}),
    ...(chance(8) ? { decompose: true } : {}),
    providers: chance(8) ? [] : PROVIDERS.slice(0, 1 + int(3)),
  };
  await add(`drawn ${i}`, i % 3 === 0 ? dispatch(nodes, more, config) : base(nodes, { ...more, config }));
}
record.write();
