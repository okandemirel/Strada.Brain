// Records the files of unit W1-CT3 at their exports.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-contracts/W1-CT3/record.ts \
//     rust/fixtures/sb-contracts/W1-CT3/cases.json
//
// `SB_SEED` draws other random inputs; `heldout.json` was made with one after the port.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { TypedEventBus } from "../../../../src/core/event-bus.js";
import { URGENCY_ORDER } from "../../../../src/daemon/reporting/notification-types.js";
import { goalTreeToDagPayload } from "../../../../src/dashboard/workspace-events.js";
import * as validator from "../../../../src/goals/goal-validator.js";
import * as shape from "../../../../src/goals/tree-shape.js";
import * as goals from "../../../../src/goals/types.js";
import * as chains from "../../../../src/learning/chains/chain-dag.js";

createLogger("debug", join(tmpdir(), "sb-contracts-ct3.log"));
let logged: unknown[] = [];
for (const level of ["warn", "debug"] as const) {
  getLogger()[level] = ((message: string, meta: unknown) => {
    logged.push([level, message, meta]);
    return getLogger();
  }) as never;
}

const record = recorder("sb-contracts/W1-CT3");
const rand = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const draw = (items: readonly string[], most: number, between = ""): string =>
  Array.from({ length: int(most) }, () => pick(items)).join(between);
const times = (n: number, make: (i: number) => void): void => {
  for (let i = 0; i < n; i++) make(i);
};
const list = <T>(most: number, make: (i: number) => T): T[] => Array.from({ length: int(most) }, (_, i) => make(i));
let serial = 0;
const add = (op: string, inp: unknown, call: () => unknown): void =>
  record.case(`${op} ${serial++}`, op, inp, call);

const ODD = ["\u0085", "\u180e", "\ufeff", "\u3000", "\u00a0", "\u2028", "\u200b", "\ud800", "\udc00", "😀", "é", "İ", "ſ", "K", "１"];
const SPACE = [" ", " ", " ", "  ", "\t", "\n", "\r\n", ...ODD.slice(0, 6)];
const WORDS = ["Create", "re-create", "recreate", "generate", "set up", "setup", "hook up", "write down", "write", "record", "Record", "report", "Report", "report on", "output", "document", "verify", "measure", "Measure", "call", "Call", "run", "Run", "use", "the", "invoke", "execute", "unity_measure", "unity_verify_change", "check_status", "analyze", "analyse", "analysis", "list", "explore", "vault_search", "search", "read", "Read", "review", "Please", "please", "summarise", "inventory", "extract", "map", "step", "Step", "s1", "1.", "2)", "`", "results", "count", "and", "commit", "Fix", "xcreate", "creates", "édit", "edit", "note", "state", "print", "save", "return", "capture", "store", "look", "gather", "scan", "grep", "catalog", "collect", "understand", "audit", "examine", "survey"];
const PUNCT = [".", ",", ":", ";", "-", "—", "(", ")", "`", "_", "#", "*", "…", "'", '"', "{", "}", "[", "]"];
const task = (most = 10): string => {
  let out = rand() < 0.15 ? pick(SPACE) : "";
  times(1 + int(most), () => {
    const k = rand();
    out += k < 0.7 ? pick(WORDS) : k < 0.85 ? pick(PUNCT) : pick(ODD);
    if (rand() < 0.8) out += pick(SPACE);
  });
  if (rand() < 0.3) out += pick([".", " . ", "...", " \n", ". .\t", "."]);
  return out;
};

// ── Graphs ─────────────────────────────────────────────────────────────────
const ID_POOL = ["A", "B", "C", "D", "E", "F", "10", "2", "", "__proto__", "constructor", "a", "é", "\ud800", "\udc00", "😀"];
function graph(): Array<{ id: string; task: string; dependsOn: string[] }> {
  const n = int(8);
  const pool = rand() < 0.7 ? ID_POOL.slice(0, 2 + int(6)) : ID_POOL;
  const unique = rand() < 0.7;
  const ids = unique ? [...pool].sort(() => rand() - 0.5).slice(0, n) : Array.from({ length: n }, () => pick(pool));
  const acyclic = rand() < 0.5;
  const order = [...ids].sort(() => rand() - 0.5);
  return ids.map((id) => {
    const before = acyclic ? order.slice(0, order.indexOf(id)) : ids;
    const from = rand() < 0.07 ? pool : before;
    return { id, task: "t", dependsOn: from.length ? list(4, () => pick(from)) : [] };
  });
}
const step = (n: { id: string; dependsOn: string[] }) => ({ stepId: n.id, toolName: "t", dependsOn: n.dependsOn, reversible: false });
function dag(nodes: Array<{ id: string; task: string; dependsOn: string[] }>): void {
  add("validateDAG", nodes, () => validator.validateDAG(nodes));
  add("validateChainDAG", nodes, () => chains.validateChainDAG(nodes.map(step)));
  add("computeChainWaves", nodes, () => chains.computeChainWaves(nodes.map(step)).map((w) => w.map((s) => [s.stepId, s.dependsOn])));
}
dag([]);
dag([{ id: "A", task: "t", dependsOn: [] }, { id: "A", task: "t", dependsOn: [] }]);
dag([{ id: "A", task: "t", dependsOn: ["A"] }]);
dag([{ id: "A", task: "t", dependsOn: ["Z", "\ud800", "Z"] }]);
times(500, () => dag(graph()));
for (const [n, reversed] of [[1, false], [1500, true], [1500, false], [20000, true], [20000, false]] as const) {
  add("deepChain", { n, reversed }, () => {
    const steps = Array.from({ length: n }, (_, i) => ({ stepId: `s${i}`, toolName: "t", dependsOn: i ? [`s${i - 1}`] : [], reversible: false }));
    if (reversed) steps.reverse();
    return chains.computeChainWaves(steps).length;
  });
}

// ── Plan shape and folding ─────────────────────────────────────────────────
times(500, () => {
  const tasks = list(6, () => task());
  add("judgePlanShape", tasks, () => validator.judgePlanShape(tasks.map((t) => ({ task: t }))));
});
// Mostly looking, so that whole plans of it occur.
const NEUTRAL = ["the", "scene", "module", "files", "GDD", "and", "extract", "map", "results", "of", "xfix", "addon", "édit"];
times(200, () => {
  const tasks = list(5, () => pick(["", "1. ", "- ", "\u3000", "(", "step "]) + pick(["explore", "vault_search", "Search", "read", "Analyse", "analyze", "inventory", "list", "review", "scan", "look", "catalog", "reads", "step"]) + pick(SPACE) + draw(rand() < 0.9 ? NEUTRAL : WORDS, 4, pick(SPACE)));
  add("judgePlanShape", tasks, () => validator.judgePlanShape(tasks.map((t) => ({ task: t }))));
});
times(700, () => {
  const lead = pick(["", "", "1. ", "2) ", "- ", "\u3000", "* "]) + pick(["Call", "Run", "invoke", "Execute", "use", "Output", "Report", "Record", "Summarise", "note", "State", "print", "Document", "Review", "Audit", "Please review", "please  explain", "Read", "Analyze", "Fix", "Report on"]);
  const t = lead + pick(SPACE) + pick(["", "the ", "the\u00a0", "THE "]) + pick(["", "`"]) + pick(["unity_measure", "unity_verify_change", "count_things", "status", "gen_sprite", "lint", "Inventory", "diagnose_x", "x", "9x", "ſtatus"]) + pick(["", "`"]) + pick(SPACE) + task(6);
  add("isMeasurementOnlyNode", t, () => validator.isMeasurementOnlyNode(t));
  add("isReadOnlyRequest", t, () => validator.isReadOnlyRequest(t));
});
const measure = (): string => pick(["Run unity_verify_change and report", "Call unity_measure once. Record the count.", "Report the results", "Output the count . .", "  Report the count  ", "Run check_status", "Call measure"]) + pick(["", ".", " \n", "...\u3000", "\u0085", "\u180e."]);
const work = (): string => pick(["Implement the player", "Build the board", "  Wire the scene.  ", "Fix the error...", "Step", "Bind sprites .\ufeff", "Add tests\u200b."]);
times(700, () => {
  const ids = ["a", "b", "c", "d", "e", "f", "g"];
  const n = int(7);
  const acyclic = rand() < 0.6;
  const nodes = Array.from({ length: n }, (_, i) => {
    const id = rand() < 0.12 ? pick(ids) : ids[i]!;
    const from = rand() < 0.1 ? [...ids, "zz"] : acyclic ? ids.slice(0, i) : ids.slice(0, n);
    const node: Record<string, unknown> = { id, task: rand() < 0.55 ? measure() : work(), dependsOn: from.length ? list(4, () => pick(from)) : [] };
    if (rand() < 0.2) node.needsFurtherDecomposition = rand() < 0.5;
    return node as never;
  });
  add("foldMeasurementNodes", nodes, () => validator.foldMeasurementNodes(nodes));
});

// ── Readers of model text ──────────────────────────────────────────────────
function loose(depth = 0): unknown {
  const k = int(depth > 1 ? 4 : 6);
  if (k === 0) return pick([null, true, false, 0, 1, -1, 1.5, 1440, 1441, 1e-9, 1e300]);
  if (k === 1) return pick(["", "a", "s1", "x".repeat(64), "x".repeat(65), "😀".repeat(32), "😀".repeat(33), "\ud800"]);
  if (k === 4) return list(3, () => loose(depth + 1));
  if (k === 5) return { [pick(["id", "task", "dependsOn", "x"])]: loose(depth + 1) };
  return pick(["b", "do it", ""]);
}
function planObject(block: boolean): unknown {
  const count = rand() < 0.05 ? 20 + int(3) : int(5);
  const ids: string[] = [];
  const nodes = Array.from({ length: count }, (_, i) => {
    const id = rand() < 0.1 && ids.length ? pick(ids) : pick(["s", "n", "\ud800", "é", ""]) + i;
    ids.push(id);
    const node: Record<string, unknown> = { id, task: pick(["do {it}", "a", task(4), 'say "}" now', "\\{"]) };
    if (rand() < 0.8) node.dependsOn = i && rand() < 0.7 ? [pick(ids.slice(0, i))] : rand() < 0.1 ? ["zz"] : [];
    if (rand() < 0.2) node.needsFurtherDecomposition = rand() < 0.5;
    // `defineProperty`: assigning `__proto__` would set the prototype, not a key.
    if (rand() < 0.1) Object.defineProperty(node, pick(["id", "task", "dependsOn", "needsFurtherDecomposition", "extra", "__proto__"]), { value: loose(), enumerable: true, writable: true, configurable: true });
    return rand() < 0.03 ? loose() : node;
  });
  const out: Record<string, unknown> = {};
  if (block) {
    if (rand() < 0.95) out.isGoal = rand() < 0.95 ? rand() < 0.8 : loose();
    if (rand() < 0.95) out.estimatedMinutes = rand() < 0.8 ? pick([1, 30, 1440, 0.5]) : loose();
  }
  if (rand() < 0.97) out.nodes = rand() < 0.97 ? nodes : loose();
  if (rand() < 0.1) out.extra = loose();
  return rand() < 0.03 ? loose() : out;
}
times(250, () => {
  const block = rand() < 0.5;
  const value = planObject(block);
  const schema = block ? goals.goalBlockSchema : goals.llmDecompositionSchema;
  add(block ? "goalBlockSchema" : "llmDecompositionSchema", value, () => {
    const result = schema.safeParse(value);
    return result.success ? { data: result.data } : { message: result.error.message };
  });
});
const json = (block: boolean): string => {
  const text = JSON.stringify(planObject(block), null, pick([0, 0, 2]));
  return rand() < 0.05 ? text.slice(0, int(text.length)) : text;
};
const listLine = (i: number): string =>
  pick(["", "  ", "- ", "* ", "• ", "\u3000", "\u0085"]) + pick(["", "", "step ", "Step", "STEP\u00a0"]) + pick([`${i}`, `s${i}`, `S${i}`, `${i}${i}`, "１", "ſ1"]) + pick([". ", ") ", ": ", " | ", " - ", "|", " ", "."]) +
  pick(["Measure things", "Re-bake, then verify", "abc", "ab", "😀😀", "do it |", "| lead", "x (y)", task(5).replace(/[\r\n]/g, " ")]) +
  pick(["", "", "", " | deps: s1", " (after 1)", " (after 1 and 2)", " depends on: s1, s2 & 3", " requires S1", " AFTER S1 AND S2", " deps 1and2", " (dependson s1,)", " after1", " | ", " (deps: s1 & S2 , 3 )", " after: ", " |\u3000deps:\u00a0s1\ufeff"]);
const fragment = (block: boolean): string =>
  pick([
    () => "<reasoning>", () => "</reasoning>", () => "<Reasoning>", () => "```json\n", () => "```\n", () => "```goal\n", () => "```goal \u00a0\n\n", () => "\n```", () => "\n\u3000```", () => "```", () => json(block), () => json(block), () => "{", () => "}", () => '"', () => "\\", () => "\n", () => "\r\n", () => "\u2028", () => "\u0085", () => "Here is the plan: ", () => listLine(int(4)), () => `\n${listLine(int(4))}\n`, () => pick(ODD), () => " ",
  ])();
times(600, () => {
  const block = rand() < 0.3;
  let text = list(9, () => fragment(block)).join("");
  if (rand() < 0.2) text = pick(["\ufeff", "\u0085", "\u180e", "  "]) + "<reasoning>" + text;
  add("parseLLMOutput", text, () => goals.parseLLMOutput(text));
  add("balancedObjects", text, () => goals.balancedObjects(text));
});
times(600, () => {
  const fence = pick(["```goal\n", "```goal\n", "```goal \n\n", "```goal\u00a0\r\n", "``` goal\n", "```Goal\n", "```goal"]);
  const end = pick(["\n```", "\n```", "\n  ```", "```", "\n\u3000\n```", "\r\n```"]);
  const body = rand() < 0.9 ? pick(["", "", " ", "\ufeff", "\u0085", "\u180e"]) + json(true) + pick(["", "", " ", "\u3000"]) : pick(["", "   ", "{}", "null"]);
  const text = draw(["Sure. ", "x\n", "```\n", "`"], 3) + fence + body + end + draw([" done", "\n```goal\n{}\n```"], 2);
  add("parseGoalBlock", text, () => goals.parseGoalBlock(text));
});
times(600, () => {
  const text = list(6, (i) => listLine(i + 1)).join(pick(["\n", "\n", "\r\n", "\n\n", "\r"]));
  add("parsePlanList", text, () => goals.parsePlanList(text));
});

// ── Trees ──────────────────────────────────────────────────────────────────
/** Ids and times are pinned by name: the n-th id to appear is `goal#n`. */
function pinned(tree: goals.GoalTree): unknown {
  const names = new Map<string, string>();
  const name = (id: string): string => {
    if (!/^goal_\d+_[0-9a-f]{8}$/.test(id)) throw new Error(`id ${id}`);
    if (!names.has(id)) names.set(id, `goal#${names.size}`);
    return names.get(id)!;
  };
  const entries = [...tree.nodes].map(([id, n]) => {
    if (n.createdAt !== tree.createdAt || n.updatedAt !== tree.createdAt) throw new Error("time");
    const { createdAt: _c, updatedAt: _u, ...rest } = n;
    return [name(id), { ...rest, id: name(n.id), parentId: n.parentId === null ? null : name(n.parentId), dependsOn: n.dependsOn.map(name) }];
  });
  return { rootId: name(tree.rootId), sessionId: tree.sessionId, taskDescription: tree.taskDescription, planSummary: tree.planSummary, nodes: entries };
}
times(150, () => {
  const ids = ["a", "b", "c", "d", "e", ""];
  const block = { isGoal: true, estimatedMinutes: 1, nodes: list(6, () => ({ id: pick(ids), task: task(3), dependsOn: list(4, () => pick([...ids, "zz"])) })) };
  const summary = pick([undefined, "", "plan", "x".repeat(4095) + "😀tail", "y".repeat(4096) + "z", "\ud800"]);
  const inp = { block, sessionId: pick(["s", ""]), task: task(3), planSummary: summary };
  add("buildGoalTreeFromBlock", inp, () => pinned(goals.buildGoalTreeFromBlock(block, inp.sessionId, inp.task, summary)));
});
times(350, () => {
  const ids = ["r", "a", "b", "c", "d", "e"];
  const entries = list(8, () => {
    const id = pick(ids);
    const node: Record<string, unknown> = {
      id,
      parentId: rand() < 0.4 ? null : pick([...ids, "zz"]),
      task: pick([task(4), "x".repeat(199), "x".repeat(200), "x".repeat(201), "x".repeat(199) + "😀", "é".repeat(300)]),
      dependsOn: list(3, () => pick(ids)),
      depth: int(4),
      status: pick(["pending", "executing", "completed", "failed", "skipped"]),
    };
    if (rand() < 0.4) node.reviewStatus = pick(["none", "spec_review", "quality_review", "review_passed", "review_stuck"]);
    return [id, node] as const;
  });
  const inp = { rootId: pick([...ids, "r", "r"]), nodes: entries, conversationId: pick([undefined, "", "chat-1"]) };
  const tree = { rootId: inp.rootId, sessionId: "s", taskDescription: "t", createdAt: 0, nodes: new Map(entries as never) } as unknown as goals.GoalTree;
  add("tree", inp, () => ({
    count: shape.countDispatchableGoals(tree),
    warrants: shape.warrantsSupervisor(tree),
    payload: goalTreeToDagPayload(tree, inp.conversationId),
  }));
});
add("warrantsSupervisorNone", null, () => shape.warrantsSupervisor(undefined));
add("constants", null, () => ({ urgency: Object.entries(URGENCY_ORDER) }));

// ── The bus of `createWorkspaceBus` and the learning pipeline ──────────────
let now = 0;
const realNow = Date.now;
Date.now = () => now;
for (let run = 0; run < 12; run++) {
  const steps = list(14, () => ({ wait: pick([0, 1, 59_999, 60_000, 30_000]), event: pick(["tool:result", "goal:retry"]), fail: pick(["no", "throw", "reject"]), message: pick(["boom", "", "\ud800 é"]) }));
  const bus = new TypedEventBus<Record<string, unknown>>();
  for (const event of ["tool:result", "goal:retry"]) {
    bus.on(event, (p) => {
      const s = p as { fail: string; message: string };
      if (s.fail === "throw") throw new Error(s.message);
      if (s.fail === "reject") return Promise.reject(s.message);
      return undefined;
    });
  }
  logged = [];
  now = 0;
  await record.caseAsync(`listenerErrors ${run}`, "listenerErrors", steps, async () => {
    for (const s of steps) {
      now += s.wait;
      bus.emit(s.event, s);
      // The logger is imported on the first report, which takes more than a tick.
      await new Promise((r) => setTimeout(r, 5));
    }
    return logged;
  });
}
Date.now = realNow;

record.write();
