// Records F3-DIFF 6: ledger rows are read from a database the original wrote, changed (or not),
// judged and saved. The hash of a verdict's input depends on each row's key order.
// Everything is invented.
import { mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { rereadLedger, reownLedger } from "../../../../src/campaign/requirement-ledger.js";
import { requirementLedgerFrom } from "../../../../src/campaign/requirement-rows.js";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/F3-DIFF-ledger");
pin({ now: 1_800_000_000_000, seed: 1 });

const GDD = "# Harbour\n\n## Ferry\n- The ferry must dock in 30 seconds.\n- The lantern must light at night.\n\n## Scores\n- The score must reach 100.\n";
const milestones = [{ id: "m1", prompt: "Build the Ferry section" }, { id: "m2", prompt: "Build the Scores section" }];
const extracted = requirementLedgerFrom({ gddText: GDD, gddSha256: "a".repeat(64), gddRevision: 1 }, { atMs: 1 })!;
const base = extracted.rows as any[];
const last = { revision: "r1", atMs: 3, outcome: "pass", detail: "docked" };
const waiver = { userId: "u", atMs: 4, reason: "later" };
const owned = (row: any, id = "m1") => ({ ...row, owner: id, ownership: [...row.ownership, { milestoneId: id, reason: "covered-section", atMs: 2 }] });

// Each as some history of the original leaves it.
const HISTORIES: Record<string, (row: any) => any> = {
  "as extracted": (r) => r,
  "owned": (r) => owned(r),
  "measured then waived": (r) => ({ ...owned(r), last, status: "waived", waiver }),
  "waived then owned": (r) => owned({ ...r, status: "waived", waiver }),
  "measured before owned": (r) => owned({ ...r, status: "passing", last }),
  "check marked weak": (r) => ({ ...owned(r), checks: [{ kind: "test", testName: "T.b", path: "q.cs", bodySha: "s", weak: "thin" }], last }),
  "excluded by plan": (r) => ({ ...r, status: "excluded", excludedBecause: "plan excluded: Scores: later" }),
  "keys nothing reads": (r) => ({ note: "kept", 7: "first", ...owned(r), checks: [{ extra: 1, kind: "test", testName: "T.a", path: "p.cs", bodySha: "s" }], last: { note: 2, ...last } }),
};
const CHANGES: Record<string, (ledger: any) => any> = {
  "read": (l) => l,
  "reowned": (l) => reownLedger(l, milestones, { atMs: 9 }),
  "reread": (l) => rereadLedger(l, GDD, { gddSha256: "b".repeat(64), gddRevision: 2 }, milestones, { atMs: 9 }).ledger,
  "reworded": (l) => rereadLedger(l, GDD.replace("30 seconds", "40 seconds"), { gddSha256: "c".repeat(64), gddRevision: 2 }, milestones, { atMs: 9 }).ledger,
  "measured and waived": (l) => {
    const rows = l.rows.map((r: any) => ({ ...r, last: { ...last, atMs: 8 }, status: "passing" }));
    for (const row of rows) row.waiver = waiver;
    return { ...l, rows };
  },
};

for (const [historyName, history] of Object.entries(HISTORIES)) {
  for (const [changeName, change] of Object.entries(CHANGES)) {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "f3l-")));
    const db = join(dir, "campaigns.db");
    const storage = new CampaignStorage(db);
    const requirements = { ...extracted, rows: base.map(history) };
    storage.save({
      id: "c1", chatId: "h", channelType: "web", userId: "u", projectRoot: "/p", state: "executing", draftAttempts: 0,
      milestones: [], currentMilestone: 0, createdAt: 1, updatedAt: 2, requirements,
    } as never);
    const raw = new Database(db);
    const column = (sql: string) => raw.prepare(sql).pluck().get() as string;
    const stored = column("SELECT requirements_json FROM campaigns");
    record.case(`${historyName}, ${changeName}`, changeName, { stored }, () => {
      const campaign = storage.get("c1")!;
      campaign.requirements = change(campaign.requirements);
      const rows = campaign.requirements!.rows;
      const judged = storage.appendJudgement({
        campaignId: "c1", attemptKey: "m1#1", atMs: 10,
        input: {
          milestoneId: "m1", mode: "shadow", revision: "r2", compile: { ran: true, ok: true }, tamper: [],
          own: rows, regression: [], results: {}, sources: [], gates: {}, proseFailure: false,
        },
        judgement: { green: true, basis: "proven", caveats: [] },
      } as never);
      storage.save(campaign);
      return {
        input: column("SELECT input_json FROM campaign_judgements"),
        sha256: judged.inputSha256,
        saved: column("SELECT requirements_json FROM campaigns"),
      };
    });
    raw.close();
    rmSync(dir, { recursive: true, force: true });
  }
}
record.write();
