// The original's side of rust/crates/sb-goals/tests/interop.rs: `goals.db` between Node and the
// port, both ways.
//
//   node --import tsx driver.ts read <file>                        what the original reads
//   node --import tsx driver.ts write <file>                       the original writes trees
//   node --import tsx driver.ts update <file> <node> <status> <result>   and reads again
import Database from "better-sqlite3";
import { GoalStorage } from "../../../../src/goals/goal-storage.js";
import type { GoalNode, GoalNodeId, GoalTree } from "../../../../src/goals/types.js";

const [mode, file, nodeId, status, result] = process.argv.slice(2) as [string, string, string?, string?, string?];
const SESSIONS = ["profile-a", "profile-b", "nobody"];

const plain = (tree: GoalTree) => ({ ...tree, nodes: [...tree.nodes.values()] });
const store = new GoalStorage(file);
store.initialize();

if (mode === "write") {
  const node = (id: string, parent: string | null, depends: string[], depth: number, status: string, more = {}): GoalNode => ({
    id: id as GoalNodeId, parentId: parent as GoalNodeId | null, task: `Task of ${id} — çağ “x”`,
    dependsOn: depends as GoalNodeId[], depth, status: status as GoalNode["status"],
    createdAt: 1_700_000_000_000 + depth, updatedAt: 1_700_000_000_500, ...more,
  });
  const tree = (rootId: string, sessionId: string, nodes: GoalNode[], more = {}): GoalTree => ({
    rootId: rootId as GoalNodeId, sessionId, taskDescription: `Tree ${rootId} 🎮`,
    nodes: new Map(nodes.map((n) => [n.id, n])), createdAt: 1_700_000_000_000 + rootId.length, ...more,
  });
  store.upsertTree(tree("n-root", "profile-a", [
    node("n-root", null, [], 0, "executing"),
    node("n-done", "n-root", [], 1, "completed", { result: "ok\nsecond line", startedAt: 5, completedAt: 9, retryCount: 2 }),
    node("n-fail", "n-root", ["n-done"], 1, "failed", { error: "it broke", reviewStatus: "review_stuck", reviewIterations: 3 }),
    node("n-run", "n-root", ["n-done", "n-fail"], 1, "executing", { startedAt: 11, redecompositionCount: 1 }),
    node("n-wait", "n-run", ["n-run"], 2, "pending"),
  ], { planSummary: "three steps" }), "executing");
  store.upsertTree(tree("n-other", "profile-b", [node("n-other", null, [], 0, "pending")]), "paused");
  // One node is written again: its row keeps its place.
  store.updateNodeStatus("n-wait" as GoalNodeId, "skipped", undefined, "not needed");
} else if (mode === "update") {
  store.updateNodeStatus(nodeId as GoalNodeId, status as GoalNode["status"], result);
}

const out = {
  sessions: SESSIONS.map((s) => store.getTreesBySession(s).map(plain)),
  interrupted: store.getInterruptedTrees().map(plain),
};
store.close();
const db = new Database(file);
const check = db.pragma("integrity_check", { simple: true });
const foreign = db.pragma("foreign_key_check");
db.close();
process.stdout.write(JSON.stringify({ ...out, check, foreign }));
