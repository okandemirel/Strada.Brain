// Proactive and reactive goal decomposition with the real decomposer over a scripted provider.
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { GoalDecomposer } from "../../../../src/goals/goal-decomposer.js";
import { runProactiveGoalDecomposition, runReactiveGoalDecomposition } from "../../../../src/agents/orchestrator-goal-decomposition.js";
import { build, capabilities, channel, logs } from "./common.js";

pin({ now: 1_800_000_000_000, seed: 4 });
const rec = recorder("W8-AG1-goals");

/** Node ids are random: each is named by the order it is first seen in. */
function named(value: unknown) {
  const ids = new Map<string, string>();
  const text = JSON.stringify(value).replace(/goal_\d+_[0-9a-f]{8}/g, (id) => {
    if (!ids.has(id)) ids.set(id, `goal#${ids.size}`);
    return ids.get(id)!;
  });
  return JSON.parse(text);
}

const PLAN = JSON.stringify({ nodes: [{ id: "a", task: "Read the player code", dependsOn: [] }, { id: "b", task: "Write the fix 😀", dependsOn: ["a"] }] });
const RECOVERY = JSON.stringify({ nodes: [{ id: "c", task: "Find the failing line", dependsOn: [] }, { id: "d", task: "Change it", dependsOn: ["c"] }] });
const LONG = "Refactor the authentication module, migrate the database schema and add integration tests for both of them";

const node = (id: string, status: string, depth: number, parentId: string | null) => ({ id, parentId, task: `do ${id}`, dependsOn: [], depth, status, createdAt: 1, updatedAt: 1 });
const tree = (nodes: any[]) => ({ rootId: nodes[0]?.id ?? "r", sessionId: "scope-1", taskDescription: "the whole task", createdAt: 1, nodes: new Map(nodes.map((n) => [n.id, n])) });

interface Input {
  op: "proactive" | "reactive";
  message?: string;
  reply?: string;
  throws?: string;
  noDecomposer?: boolean;
  noMonitor?: boolean;
  storageThrows?: boolean;
  sendNoticeFails?: boolean;
  plan?: string | null;
  language?: string;
  nodes?: Array<[string, string, number, string | null]>;
  usage?: boolean;
  onUsage?: boolean;
  /** A signal is passed: already aborted, aborted by the first call, or never. */
  signal?: "before" | "during" | "never";
  retries?: boolean;
}

const CASES: Array<[string, Input]> = [
  ["no decomposer", { op: "proactive", message: LONG, noDecomposer: true }],
  ["short message", { op: "proactive", message: "fix it", reply: PLAN }],
  ["planned", { op: "proactive", message: LONG, reply: PLAN, usage: true }],
  ["planned with a plan", { op: "proactive", message: LONG, reply: PLAN, plan: "1. look" }],
  ["planned without monitor", { op: "proactive", message: LONG, reply: PLAN, noMonitor: true }],
  ["storage throws", { op: "proactive", message: LONG, reply: PLAN, storageThrows: true }],
  ["unparsable", { op: "proactive", message: LONG, reply: "I cannot plan this." }],
  ["provider error", { op: "proactive", message: LONG, throws: "400 bad request" }],
  ["outage", { op: "proactive", message: LONG, throws: "All providers failed: fetch failed" }],
  ["outage in turkish", { op: "proactive", message: LONG, throws: "All providers failed: fetch failed", language: "tr" }],
  ["outage, notice fails", { op: "proactive", message: LONG, throws: "All providers failed: fetch failed", sendNoticeFails: true }],
  ["billed to the run", { op: "proactive", message: LONG, reply: PLAN, usage: true, onUsage: true }],
  ["reactive billed to the run", { op: "reactive", reply: RECOVERY, usage: true, onUsage: true, nodes: [["r", "pending", 0, null], ["y", "executing", 1, "r"]] }],
  ["signal never aborted", { op: "proactive", message: LONG, reply: PLAN, signal: "never" }],
  ["outage retried", { op: "proactive", message: LONG, throws: "All providers failed: fetch failed", retries: true }],
  ["cancelled before", { op: "proactive", message: LONG, throws: "All providers failed: fetch failed", retries: true, signal: "before" }],
  ["cancelled during", { op: "proactive", message: LONG, throws: "All providers failed: fetch failed", retries: true, signal: "during" }],
  ["reactive no tree", { op: "reactive", reply: RECOVERY }],
  ["reactive nothing executing", { op: "reactive", reply: RECOVERY, nodes: [["r", "completed", 0, null]] }],
  ["reactive restructure", { op: "reactive", reply: RECOVERY, usage: true, nodes: [["r", "pending", 0, null], ["x", "completed", 1, "r"], ["y", "executing", 1, "r"]] }],
  ["reactive without monitor", { op: "reactive", reply: RECOVERY, noMonitor: true, nodes: [["r", "pending", 0, null], ["y", "executing", 1, "r"]] }],
  ["reactive depth limit", { op: "reactive", reply: RECOVERY, nodes: [["r", "pending", 0, null], ["y", "executing", 3, "r"]] }],
  ["reactive unparsable", { op: "reactive", reply: "no", nodes: [["r", "pending", 0, null], ["y", "executing", 1, "r"]] }],
  ["reactive throws", { op: "reactive", throws: "boom", nodes: [["r", "pending", 0, null], ["y", "executing", 1, "r"]] }],
];

for (const [name, input] of CASES) {
  await rec.caseAsync(name, input.op, input, async () => {
    const calls: any[] = [];
    const controller = new AbortController();
    if (input.signal === "before") controller.abort();
    const signal = input.signal ? controller.signal : undefined;
    const onUsage = input.onUsage ? () => {} : undefined;
    const sent: unknown[] = [];
    const provider = {
      name: "mock",
      capabilities: capabilities(),
      chat: async (system: string, messages: unknown[]) => {
        calls.push(["chat", system.length, messages]);
        if (input.signal === "during") controller.abort();
        if (input.throws) throw new Error(input.throws);
        return { text: input.reply ?? "", toolCalls: [], stopReason: "end_turn", usage: input.usage ? { inputTokens: 11, outputTokens: 7, totalTokens: 18 } : undefined };
      },
    };
    const ch = channel(sent);
    if (input.sendNoticeFails) ch.sendText = ch.sendMarkdown = async () => { throw new Error("channel gone"); };
    const o = build({ channel: ch });
    const session = o.sessionManager.getOrCreateSession("chat-1");
    const trees = new Map<string, any>();
    if (input.nodes) trees.set("scope-1", tree(input.nodes.map((n) => node(...n))));
    const dag = (t: any) => [...t.nodes.values()].map((n: any) => [n.id, n.task, n.status, n.depth, n.parentId ?? null, n.dependsOn]);
    const deps: any = {
      goalDecomposer: input.noDecomposer ? null : new GoalDecomposer(provider as never, 3, input.retries ? [0, 1, 1] : [0], { streamingEnabled: false }),
      activeGoalTrees: trees,
      sessionManager: o.sessionManager,
      monitorLifecycle: input.noMonitor ? undefined : {
        goalDecomposed: (scope: string, t: any) => calls.push(["decomposed", scope, dag(t)]),
        goalRestructured: (scope: string, t: any) => calls.push(["restructured", scope, dag(t)]),
        requestEnd: (scope: string, failed: boolean) => calls.push(["end", scope, failed]),
      },
      eventEmitter: { emit: (event: string, payload: any) => calls.push(["emit", event, payload]) },
      workspaceBus: null,
      goalStorage: { upsertTree: (t: any, status: string) => { calls.push(["upsert", status, t.nodes.size]); if (input.storageThrows) throw new Error("disk full"); } },
      recordProviderUsage: (p: string, u: any, h: unknown, m: unknown) => calls.push(["usage", p, u ? [u.inputTokens, u.outputTokens] : null, m ?? null, h === onUsage && h !== undefined]),
    };
    logs();
    let returned: unknown = null;
    let thrown: unknown = null;
    try {
      if (input.op === "proactive") {
        const state: any = await runProactiveGoalDecomposition(deps, {
          conversationScope: "scope-1", userMessage: input.message!, chatId: "chat-1", session,
          agentState: { plan: input.plan ?? null } as never, language: input.language, signal, onUsage,
        });
        returned = state.plan ?? null;
      } else {
        await runReactiveGoalDecomposition(deps, { conversationScope: "scope-1", chatId: "chat-1", session, responseText: "the test failed", onUsage });
      }
    } catch (error: any) {
      thrown = [error.name, error.message];
    }
    return named({
      returned, thrown, calls, sent,
      trees: [...trees.entries()].map(([scope, t]) => [scope, dag(t)]),
      logs: logs().filter((l) => /ecompos/.test(l) && /^(warn|info)/.test(l)).map((l) => l.replace(/"archived":"[^"]*"/, '"archived":"<file>"')),
    });
  });
}

rec.write();
