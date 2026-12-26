// Records scenarios of the goal store: what each call answers and what goals.db holds after it.
// Times are written as offsets from a base instant. SB_SEED draws other scenarios.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import Database from "better-sqlite3";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { GoalStorage } from "../../../../src/goals/goal-storage.js";

const BASE = 1_790_000_000_000;
const rand = random(Number(process.env.SB_SEED ?? 7));
pin({ now: BASE });
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (n: number) => int(n) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));

const TEXTS = ["a task", "İstanbul için plan", "quote \" and \\ back", "😀 emoji", "", "line\nbreak", "nul\u0000inside", "lone \ud800 half", "x".repeat(300), "[1,2]"];
const STATUS = ["pending", "executing", "completed", "failed", "skipped"] as const;
const ROOTS = ["root_a", "root_b", "root_c"];
const NODES = ["n1", "n2", "n3", "n4", "root_a", "root_b"];

function tree() {
  const rootId = pick(ROOTS);
  const nodes = many(4, () => {
    const node: any = {
      id: pick(NODES), parentId: pick([null, rootId, "", "n1"]), task: pick(TEXTS), dependsOn: many(2, () => pick(NODES)),
      depth: int(3), status: pick(STATUS), createdAt: -int(1000), updatedAt: -int(1000),
    };
    if (chance(3)) node.result = pick(TEXTS);
    if (chance(4)) node.error = pick(TEXTS);
    if (chance(3)) node.startedAt = pick([0, 5, -BASE]);
    if (chance(3)) node.completedAt = pick([0, 9]);
    if (chance(4)) node.retryCount = int(3);
    if (chance(4)) node.redecompositionCount = int(3);
    if (chance(3)) node.reviewStatus = pick(["none", "spec_review", "quality_review", "review_passed", "review_stuck"]);
    if (chance(4)) node.reviewIterations = int(4);
    return node;
  });
  return { rootId, sessionId: pick(["s1", "s2", ""]), task: pick(TEXTS), createdAt: -int(100_000), planSummary: chance(2) ? null : pick(TEXTS), nodes };
}

const at = (offset: number | undefined) => (offset === undefined ? undefined : BASE + offset);
const built = (t: ReturnType<typeof tree>): any => ({
  rootId: t.rootId, sessionId: t.sessionId, taskDescription: t.task, createdAt: BASE + t.createdAt,
  ...(t.planSummary === null ? {} : { planSummary: t.planSummary }),
  nodes: new Map(t.nodes.map((n) => [n.id, { ...n, createdAt: at(n.createdAt), updatedAt: at(n.updatedAt) }])),
});
const off = (v: unknown) => (typeof v === "number" && Math.abs(v - BASE) < 1e10 ? v - BASE : v);
const shown = (t: any) => t === null ? null : {
  rootId: t.rootId, sessionId: t.sessionId, task: t.taskDescription, createdAt: off(t.createdAt), planSummary: t.planSummary ?? null,
  nodes: [...t.nodes.entries()].map(([key, n]: any) => ({
    key, id: n.id, parentId: n.parentId, task: n.task, dependsOn: n.dependsOn, depth: n.depth, status: n.status, result: n.result ?? null, error: n.error ?? null,
    createdAt: off(n.createdAt), updatedAt: off(n.updatedAt), startedAt: off(n.startedAt ?? null), completedAt: off(n.completedAt ?? null),
    retryCount: n.retryCount, redecompositionCount: n.redecompositionCount, reviewStatus: n.reviewStatus ?? null, reviewIterations: n.reviewIterations,
  })),
};

/** The whole file: the schema text, the journal mode and every row with the type of each value. */
function dump(path: string) {
  const db = new Database(path);
  try {
    const schema = db.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name").all();
    const rows = (table: string) => {
      const columns = (db.pragma(`table_info(${table})`) as Array<{ name: string }>).map((c) => c.name);
      if (columns.length === 0) return [];
      const select = columns.map((c) => `typeof(${c}), ${c}`).join(", ");
      return db.prepare(`SELECT ${select} FROM ${table} ORDER BY rowid`).raw().all().map((row: any) => row.map(off));
    };
    return { schema, journal: db.pragma("journal_mode", { simple: true }), trees: rows("goal_trees"), nodes: rows("goal_nodes") };
  } finally {
    db.close();
  }
}

const OLD_SCHEMA = [
  "CREATE TABLE goal_trees (root_id TEXT PRIMARY KEY, session_id TEXT NOT NULL, task_description TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)",
  "CREATE TABLE goal_nodes (id TEXT PRIMARY KEY, root_id TEXT NOT NULL, parent_id TEXT, task TEXT NOT NULL, depends_on TEXT NOT NULL DEFAULT '[]', depth INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'pending', result TEXT, error TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)",
  "INSERT INTO goal_trees VALUES ('root_a', 's1', 'old', 'executing', 1, 2)",
  "INSERT INTO goal_nodes VALUES ('n1', 'root_a', NULL, 'old node', '[\"n2\"]', 1, 'executing', NULL, NULL, 1, 2)",
];
const BROKEN = [
  "INSERT INTO goal_trees (root_id, session_id, task_description, status, created_at, updated_at) VALUES ('root_b', 's1', 'broken', 'executing', 5, 5)",
  "INSERT INTO goal_nodes (id, root_id, task, depends_on, created_at, updated_at) VALUES ('bad', 'root_b', 'bad', '[1,', 5, 5)",
];

function op(step: number) {
  const kind = pick(["upsert", "upsert", "upsert", "upsert", "get", "getStatus", "update", "update", "update", "bySession", "delete", "interrupted", "treeStatus", "pruneOld", "pruneStale"]);
  const when = step * 1000 + int(1000);
  switch (kind) {
    case "upsert": return { kind, at: when, tree: tree(), status: pick([null, "pending", "executing", "completed", "failed", "blocked", "paused"]) };
    case "get": case "getStatus": case "delete": return { kind, at: when, root: pick([...ROOTS, "none"]) };
    case "update": return {
      kind, at: when, node: pick([...NODES, "none"]), status: pick([...STATUS, ...STATUS, "bogus"]),
      result: chance(2) ? null : pick(TEXTS), error: chance(3) ? pick(TEXTS) : null, retry: chance(2) ? null : int(3), redecomposition: chance(2) ? null : int(3),
      review: chance(2) ? null : pick(["none", "review_passed", "review_stuck"]), iterations: chance(2) ? null : int(3),
    };
    case "bySession": return { kind, at: when, session: pick(["s1", "s2", "", "s9"]) };
    case "interrupted": return { kind, at: when };
    case "treeStatus": return { kind, at: when, root: pick([...ROOTS, "none"]), status: pick(["executing", "paused", "completed", "failed", "blocked", "pending"]) };
    case "pruneOld": return { kind, at: when, maxAge: pick([null, 0, 1000, 5000, 1e9]) };
    default: return { kind, at: when, maxAge: pick([0, 1000, 5000, 1e9]), keep: many(2, () => pick(ROOTS)), now: chance(2) ? null : when + int(10_000) };
  }
}

const record = recorder("W6-GOAL storage");
const home = mkdtempSync(join(tmpdir(), "sb-goals-"));
const scenario = (name: string, input: { preload: string[]; ops: any[] }) => {
  const path = join(home, `${name.replaceAll(" ", "-")}.db`);
  if (input.preload.length > 0) {
    const db = new Database(path);
    for (const sql of input.preload) db.exec(sql);
    db.close();
  }
  record.case(name, "scenario", input, () => {
    const store = new GoalStorage(path);
    const steps: unknown[] = [];
    Date.now = () => BASE;
    for (const step of [{ kind: "init", at: 0 }, ...input.ops] as any[]) {
      Date.now = () => BASE + step.at;
      try {
        let out: unknown = null;
        switch (step.kind) {
          case "init": store.initialize(); break;
          case "close": store.close(); break;
          case "upsert": store.upsertTree(built(step.tree), step.status ?? undefined); break;
          case "get": out = shown(store.getTree(step.root)); break;
          case "getStatus": out = store.getTreeStatus(step.root); break;
          case "update": store.updateNodeStatus(step.node, step.status, step.result ?? undefined, step.error ?? undefined, step.retry ?? undefined, step.redecomposition ?? undefined, step.review ?? undefined, step.iterations ?? undefined); break;
          case "bySession": out = store.getTreesBySession(step.session).map(shown); break;
          case "delete": store.deleteTree(step.root); break;
          case "interrupted": out = store.getInterruptedTrees().map(shown); break;
          case "treeStatus": store.updateTreeStatus(step.root, step.status); break;
          case "pruneOld": out = store.pruneOldTrees(step.maxAge ?? undefined); break;
          case "pruneStale": out = store.pruneStaleActiveTrees(step.maxAge, new Set(step.keep), step.now === null ? undefined : BASE + step.now); break;
        }
        steps.push({ ok: out });
      } catch (error: any) {
        steps.push({ err: { name: error.name, message: error.message } });
      }
    }
    store.close();
    return { steps, file: dump(path) };
  });
};

for (let i = 0; i < 70; i++) scenario(`random ${i}`, { preload: [], ops: Array.from({ length: 1 + int(14) }, (_, s) => op(s + 1)) });
scenario("old schema", { preload: OLD_SCHEMA, ops: [{ kind: "interrupted", at: 1 }, { kind: "update", at: 2, node: "n1", status: "completed", result: "r", error: null, retry: 1, redecomposition: null, review: null, iterations: null }, { kind: "get", at: 3, root: "root_a" }] });
scenario("broken depends_on", { preload: [], ops: [] });
scenario("broken row", { preload: [...OLD_SCHEMA, ...BROKEN.map((s) => s.replace("depends_on, created_at", "depends_on, created_at"))], ops: [{ kind: "interrupted", at: 1 }, { kind: "get", at: 2, root: "root_b" }, { kind: "bySession", at: 3, session: "s1" }, { kind: "get", at: 4, root: "root_a" }] });
scenario("before initialize and after close", { preload: [], ops: [{ kind: "close", at: 1 }, { kind: "get", at: 2, root: "root_a" }, { kind: "getStatus", at: 2, root: "root_a" }, { kind: "upsert", at: 3, tree: tree(), status: null }, { kind: "update", at: 3, node: "n1", status: "failed", result: null, error: null, retry: null, redecomposition: null, review: null, iterations: null }, { kind: "bySession", at: 4, session: "s1" }, { kind: "delete", at: 4, root: "root_a" }, { kind: "interrupted", at: 4 }, { kind: "treeStatus", at: 4, root: "root_a", status: "x" }, { kind: "pruneOld", at: 4, maxAge: null }, { kind: "pruneStale", at: 4, maxAge: 1, keep: [], now: null }, { kind: "init", at: 5 }] });

// A database file the original wrote, for the port to read as it is.
{
  const path = join(home, "from-the-original.db");
  Date.now = () => BASE;
  const store = new GoalStorage(path);
  store.initialize();
  const trees = [tree(), tree(), tree(), tree()];
  trees.forEach((t, i) => store.upsertTree(built({ ...t, rootId: `root_${i}`, sessionId: "s1", nodes: t.nodes.map((n) => ({ ...n, id: `${n.id}_${i}` })) }), i % 2 ? "executing" : undefined));
  store.close();
  const file = readFileSync(path).toString("hex");
  record.case("a file the original wrote", "read", { file }, () => {
    const reader = new GoalStorage(path);
    reader.initialize();
    const out = { session: reader.getTreesBySession("s1").map(shown), interrupted: reader.getInterruptedTrees().map(shown) };
    reader.close();
    return out;
  });
}

rmSync(home, { recursive: true, force: true });
record.write();
