// A damaged milestones_json read, changed and saved by the original's storage: what the stored
// text is afterwards. Every row is invented.
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-campaign/W12-CAMP1 (damaged rows)");

const good = (id: string, more: Record<string, unknown> = {}) => ({ id, title: `T ${id}`, prompt: `p ${id}`, status: "pending", attempts: 0, ...more });
const LADDERS: Record<string, unknown[]> = {
  wrongScalars: [good("m1", { title: 5, status: "weird", visualGateArmed: "true", startedAtMs: "12", resultExcerpt: 7, commitNote: null, unknownKey: { a: [1, null] } }), good("m2")],
  wrongLists: [good("m1", { coveredSections: "x", requirementIds: [1, "R1"], taskIds: {}, commits: [null], deviceRuns: "no", testFailures: [1] }), good("m2")],
  wrongObjects: [good("m1", { compileVerdict: "bad", buildVerdict: 3, scopeVerdict: [], parked: { atMs: "x", reasons: 5 }, budgetWait: { clock: "1" }, placeholderArtAtStart: { sprites: "3" } }), good("m2", { compileVerdict: { ok: "yes", ran: 1, errors: "3" } })],
  wrongAttempts: [good("m1", { attempts: "2", scopeBounces: "1", timeBoxEscalations: {} }), good("m2")],
  notAnObject: [good("m1"), 3, "row", good("m2")],
  noId: [good("m1", { id: 7 }), good("m2")],
  twins: [good("m1", { title: "first twin", note: "a" }), good("m1", { title: "second twin", note: "b" }), good("m2")],
  twinsSame: [good("m1"), good("m1"), good("m2")],
  twinsWrong: [good("m1", { resultExcerpt: 1 }), good("m1", { resultExcerpt: 2 }), good("m2")],
};
type Op = [string, ...unknown[]];
const OPS: Record<string, Op[]> = {
  none: [],
  green0: [["status", 0, "green"]],
  green1: [["status", 1, "green"]],
  title1: [["title", 1, "renamed"]],
  excerpt0: [["excerpt", 0, "done"]],
  excerpt1: [["excerpt", 1, "done"]],
  task1: [["task", 1, "task_9"]],
  insertFirst: [["insert", 0]],
  insertLast: [["insert", 99]],
  drop0: [["drop", 0]],
  reverse: [["reverse"]],
  swapAndGreen: [["reverse"], ["status", 0, "green"]],
};

let n = 0;
for (const [ladder, rows] of Object.entries(LADDERS)) {
  for (const [opName, ops] of Object.entries(OPS)) {
    const db = join(tmpdir(), `damaged-${n++}.db`);
    const storage = new CampaignStorage(db);
    storage.save({ id: "c1", chatId: "chat", channelType: "cli", userId: "u", projectRoot: "/p", state: "running", milestones: [], currentMilestone: 0, draftAttempts: 0, createdAt: 1, updatedAt: 1 } as never);
    const raw = new Database(db);
    const stored = JSON.stringify(rows);
    raw.prepare("UPDATE campaigns SET milestones_json = ? WHERE id = 'c1'").run(stored);
    record.case(`${ladder} ${opName}`, "save", { stored, ops }, () => {
      const campaign = storage.get("c1")!;
      const list = campaign.milestones as unknown as Record<string, unknown>[];
      for (const [op, a, b] of ops) {
        const at = a as number;
        const row = list[at] as Record<string, unknown> | undefined;
        const isRow = typeof row === "object" && row !== null;
        if (op === "status" && isRow) row.status = b;
        if (op === "title" && isRow) row.title = b;
        if (op === "excerpt" && isRow) row.resultExcerpt = b;
        if (op === "task" && isRow) row.taskId = b;
        if (op === "insert") list.splice(at, 0, good("mcov1"));
        if (op === "drop") list.splice(at, 1);
        if (op === "reverse") list.reverse();
      }
      storage.save(campaign);
      return (raw.prepare("SELECT milestones_json AS m FROM campaigns WHERE id = 'c1'").get() as { m: string }).m;
    });
    raw.close();
    storage.close();
  }
}
record.write();
