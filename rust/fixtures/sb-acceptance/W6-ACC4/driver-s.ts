// The Node half of `sb-acceptance/tests/interop_w6.rs` for campaigns.db: `write` makes a file
// with the original class and reports what it reads back; `read` reports what it reads from a
// file, after adding to it what only the original can prove writable.
import Database from "better-sqlite3";
import { createHash } from "node:crypto";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";

const [mode, file] = process.argv.slice(2) as ["write" | "read", string];
const sha = (s: string) => createHash("sha256").update(s).digest("hex");
const storage = new CampaignStorage(file);
const source = "// ferry 😀\n";
if (mode === "write") {
  storage.save({
    id: "c1", chatId: "chat", channelType: "web", userId: "u", projectRoot: "/p", state: "executing", draftAttempts: 1,
    milestones: [{ id: "m1", title: "Pier", prompt: "p", status: "running", attempts: 1, extra: { z: 1, a: [null] }, reconcileDeferred: true } as never],
    currentMilestone: 0, createdAt: 5, updatedAt: 6, ideaText: "a ferry", startedFrom: "idea",
    pendingCoverageGaps: ["Save: absent"], verifiedSessions: { artifact: "a".repeat(64), indices: [1, 2] },
    requirements: {
      version: 1, gddSha256: "s", gddRevision: 1, extractedAtMs: 2, llmAdded: 0, numberingGaps: [], overflow: { count: 0, sections: [] },
      rows: [{ rid: "r1", encoded: "e", text: "t", section: "S", line: 1, span: { start: 0, end: 1 }, kind: "rule", source: "extracted", ownership: [], status: "open", checks: [], gddSha256: "s", gddRevision: 1 }],
    },
  } as never);
  storage.putAcceptance("c1", { milestoneId: "m1", path: "Assets/StradaAcceptance/M1/A.cs", sha256: sha(source), source, writer: { provider: "p", model: "m", independence: "same-model" }, revisions: 1, tests: [{ rid: "r1", testName: "T", bodySha: "b" }] }, 9);
  storage.appendJudgement({ campaignId: "c1", attemptKey: "m1#1", atMs: 3, input: { milestoneId: "m1", mode: "shadow", revision: "abc", compile: { ran: true, ok: true }, tamper: [], own: [], regression: [], results: {}, sources: [], integrity: { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: [] }, gates: { visualEvidence: "pass", noWork: "pass", art: "pass", prosOnly: "pass" }, proseFailure: false }, judgement: { green: true, basis: "proven", caveats: ["c"] } });
  storage.recordAssumption({ campaignId: "c1", atMs: 4, kind: "platform", what: "orientation", value: "portrait", why: "none stated", source: "project-identity" });
}
const read = {
  campaigns: [storage.get("c1"), storage.get("c2")].map((c) => c ?? null),
  active: storage.listActive().map((c) => c.id),
  acceptance: storage.listAcceptance("c1"),
  judgements: storage.listJudgements("c1"),
  assumptions: storage.listAssumptions("c1"),
};
storage.close();
const db = new Database(file);
process.stdout.write(JSON.stringify({ read, dump: dump(db) }));
db.close();
