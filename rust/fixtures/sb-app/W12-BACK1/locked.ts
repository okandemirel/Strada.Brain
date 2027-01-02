// What the original's goal storage does while another connection holds `goals.db` with BEGIN
// IMMEDIATE, for less and for more than the 5000 ms busy_timeout: the outcome of a save and of a
// node update, and the rows left. Replayed by rust/crates/sb-goals/tests/locked.rs.
import Database from "better-sqlite3";
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { GoalStorage } from "../../../../src/goals/goal-storage.js";
import type { GoalNode, GoalNodeId, GoalTree } from "../../../../src/goals/types.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const repository = fileURLToPath(new URL("../../../../", import.meta.url));
const record = recorder("sb-app/W12-BACK1/locked");

/** Holds the write lock of `file` for `ms`, or until its input ends when `ms` is 0. */
async function holder(file: string, ms: number) {
  const code = `
    const Database = require("better-sqlite3");
    const db = new Database(process.argv[1]);
    db.exec("BEGIN IMMEDIATE");
    const done = () => { db.exec("COMMIT"); db.close(); process.exit(0); };
    const ms = Number(process.argv[2]);
    if (ms > 0) setTimeout(done, ms); else process.stdin.on("end", done).resume();
    process.stdout.write("held\\n");`;
  const child = spawn(process.execPath, ["-e", code, file, String(ms)], { cwd: repository, stdio: ["pipe", "pipe", "inherit"] });
  await new Promise<void>((held) => child.stdout.once("data", () => held()));
  return async () => {
    const ended = child.exitCode !== null ? Promise.resolve() : new Promise((done) => child.once("exit", done));
    child.stdin.end();
    await ended;
  };
}

const node = (id: string, parent: string | null): GoalNode => ({
  id: id as GoalNodeId, parentId: parent as GoalNodeId | null, task: `Task ${id}`, dependsOn: [],
  depth: parent ? 1 : 0, status: "pending", createdAt: 1_700_000_000_000, updatedAt: 1_700_000_000_000,
});
const tree = (root: string): GoalTree => ({
  rootId: root as GoalNodeId, sessionId: "s", taskDescription: `Tree ${root}`,
  nodes: new Map([root, `${root}-a`].map((id) => [id as GoalNodeId, node(id, id === root ? null : root)])),
  createdAt: 1_700_000_000_000,
});
const rows = (file: string) => {
  const db = new Database(file, { readonly: true });
  const out = [
    db.prepare("SELECT root_id, status FROM goal_trees ORDER BY root_id").raw().all(),
    db.prepare("SELECT id, status FROM goal_nodes ORDER BY id").raw().all(),
  ];
  db.close();
  return out;
};

const ACTS: Record<string, (store: GoalStorage) => void> = {
  save: (store) => store.upsertTree(tree("new"), "executing"),
  update: (store) => store.updateNodeStatus("old-a" as GoalNodeId, "completed", "done"),
  read: (store) => { if (!store.getTree("old" as GoalNodeId)) throw new Error("the tree is gone"); },
};

// 1500 ms is let go while the statement waits; 0 is held until the statement has answered.
for (const [hold, ms] of [["less than the busy timeout", 1500], ["more than the busy timeout", 0]] as const) {
  for (const [act, call] of Object.entries(ACTS)) {
    await record.caseAsync(`${act}, held for ${hold}`, "locked", { act, ms }, async () => {
      const dir = mkdtempSync(join(tmpdir(), "w12-locked-"));
      const file = join(dir, "goals.db");
      const store = new GoalStorage(file);
      store.initialize();
      store.upsertTree(tree("old"), "executing");
      const release = await holder(file, ms);
      const started = Date.now();
      let error: { name: string; message: string; code: string } | null = null;
      try {
        call(store);
      } catch (e) {
        error = { name: (e as Error).name, message: (e as Error).message, code: (e as { code: string }).code };
      }
      const waitedThroughTimeout = Date.now() - started >= 4_900;
      await release();
      const after = rows(file);
      // The connection is as good as before: the same statement goes through.
      call(store);
      const again = rows(file);
      store.close();
      rmSync(dir, { recursive: true, force: true });
      return { error, waitedThroughTimeout, after, again };
    });
  }
}
record.write();
