// A stored review status the code does not know: what a read hands on, what a save writes back.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import Database from "better-sqlite3";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { GoalStorage } from "../../../../src/goals/goal-storage.js";
import { goalTreeToDagPayload } from "../../../../src/dashboard/workspace-events.js";

const record = recorder("sb-goals W12-DATA1 review status");
const STORED: Array<string | null> = [null, "", "none", "spec_review", "quality_review", "review_passed", "review_stuck", "later_review", "None", " none", "İnceleme 😀", "x".repeat(300)];

for (const [i, stored] of STORED.entries()) {
  await record.caseAsync(`status ${i}`, "review", { stored }, async () => {
    const dir = mkdtempSync(join(tmpdir(), "w12-review-"));
    const path = join(dir, "goals.db");
    try {
      const storage = new GoalStorage(path);
      storage.initialize();
      const node = { id: "n1", parentId: null, task: "a task", dependsOn: [], depth: 0, status: "pending", createdAt: 1, updatedAt: 2 };
      storage.upsertTree({ rootId: "r1", sessionId: "s1", taskDescription: "t", createdAt: 1, nodes: new Map([["n1", node]]) } as any);
      const raw = new Database(path);
      raw.prepare("UPDATE goal_nodes SET review_status = ?").run(stored);
      raw.close();
      const stored_as = () => {
        const db = new Database(path);
        const row = db.prepare("SELECT typeof(review_status) AS type, review_status AS value FROM goal_nodes").get();
        db.close();
        return row;
      };
      const tree = storage.getTree("r1" as any)!;
      const read = tree.nodes.get("n1" as any)!;
      storage.upsertTree(tree);
      const saved = stored_as();
      // The supervisor's write-back of a node it read.
      storage.updateNodeStatus("n1" as any, "failed", undefined, undefined, 0, 0, read.reviewStatus, 0);
      const updated = stored_as();
      storage.close();
      return { read: read.reviewStatus, dag: goalTreeToDagPayload(tree).nodes[0]!.reviewStatus, saved, updated };
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
record.write();
