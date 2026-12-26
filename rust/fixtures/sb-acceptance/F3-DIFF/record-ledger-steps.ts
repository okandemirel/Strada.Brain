// Records F3-DIFF 6: rows read from a database the original wrote go through several changes in one
// process before they are judged and saved, so keys are assigned, dropped and assigned again.
// Everything is invented. With `SB_SEED` set it records every sequence of up to
// three steps, to check the port against more than the fixture holds.
import { mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { rereadLedger, reownLedger } from "../../../../src/campaign/requirement-ledger.js";
import { assignOwners, requirementLedgerFrom } from "../../../../src/campaign/requirement-rows.js";
import { applyReviewFindings } from "../../../../src/campaign/review-findings.js";
import { applyWaiver, carryWaivers } from "../../../../src/campaign/scope-report.js";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/F3-DIFF-ledger-steps");
pin({ now: 1_800_000_000_000, seed: 1 });

const GDD = "# Harbour\n\n## Ferry\n- The ferry must dock in 30 seconds.\n- The lantern must light at night.\n\n## Scores\n- The score must reach 100.\n\nA bell rings.\n";
const milestones = [{ id: "m1", coveredSections: ["Ferry"] }, { id: "m2", coveredSections: ["Scores"] }];
const extracted = requirementLedgerFrom({ gddText: GDD, gddSha256: "a".repeat(64), gddRevision: 1 }, { atMs: 1 })!;
const own = (row: any) => ({ ...row, owner: "m1", ownership: [...row.ownership, { milestoneId: "m1", reason: "covered-section", atMs: 2 }] });
const last = { revision: "r1", runId: "run", atMs: 3, outcome: "pass", detail: "docked", checkSha: "s" };
const test = { kind: "test", testName: "T.a", path: "p.cs", bodySha: "s", constructs: ["for"] };

const HISTORIES: Record<string, (row: any, i: number) => any> = {
  "extracted": (r) => r,
  "passing with a test": (r) => ({ ...own(r), checks: [test], last, status: "passing" }),
  "its test has more": (r) => ({ ...own(r), checks: [{ bodySha: "s0", note: "kept", ...test, supersededAtMs: 1 }, { note: "kept", ...test }], last, status: "passing" }),
  "excluded after a result": (r) => ({ ...r, last, status: "excluded", excludedBecause: "plan excluded: Scores: later" }),
  "added by the model": (r, i) => (i === 2 ? { ...own(r), text: "A bell rings.", source: "llm-added", checks: [test], last, status: "failing" } : own(r)),
};
const GDDS: Record<string, string> = {
  reread: GDD,
  reworded: GDD.replace("30 seconds", "40 seconds"),
  cosmetic: GDD.replace("The ferry must dock", "The  Ferry must dock,"),
  moved: GDD.replace("- The lantern must light at night.\n", "").replace("## Scores\n", "## Scores\n- The lantern must light at night.\n"),
};
const step = (name: string, ledger: any, stored: any, n: number): any => {
  const atMs = 10 + n;
  const campaign = { requirements: ledger } as any;
  switch (name) {
    case "waive":
      applyWaiver(campaign, { target: ledger.rows[0].rid, reason: "later", userId: "u", atMs });
      return campaign.requirements;
    case "carry":
      carryWaivers({ ...stored, rows: ledger.rows.map((r: any) => ({ ...r, status: "waived", waiver: { userId: "w", atMs, reason: "kept" } })) }, campaign);
      return campaign.requirements;
    case "measure":
      return { ...ledger, rows: ledger.rows.map((r: any) => ({ ...r, last: { revision: "r2", atMs, outcome: "pass", detail: "ok" }, status: "passing" })) };
    case "review":
      return applyReviewFindings(ledger, { found: true, weakChecks: ledger.rows.map((r: any) => ({ rid: r.rid, why: "thin" })), missing: [], unreadable: [] }, { gddText: GDD, atMs }).ledger;
    // What the add-only pass ends with: owners for the rows that have none.
    case "own":
      return { ...ledger, rows: assignOwners(ledger.rows, milestones, { atMs }).rows };
    case "own-excluding":
      return { ...ledger, rows: assignOwners(ledger.rows, milestones, { atMs, excluded: ["Ferry: later"] }).rows };
    case "reown":
      return reownLedger(ledger, milestones, { atMs });
    case "exclude":
      return reownLedger(ledger, milestones, { atMs, excluded: ["Ferry: later"] });
    default:
      return rereadLedger(ledger, GDDS[name]!, { gddSha256: "b".repeat(64), gddRevision: 2 + n }, milestones, { atMs }).ledger;
  }
};

const NAMES = ["waive", "carry", "measure", "review", "own", "own-excluding", "reown", "exclude", ...Object.keys(GDDS)];
const SEQUENCES: string[][] = process.env["SB_SEED"] !== undefined
  ? NAMES.flatMap((a) => [[a], ...NAMES.flatMap((b) => [[a, b], ...NAMES.map((c) => [a, b, c])])])
  : [
      ["review"], ["waive", "measure"], ["waive", "reown"], ["carry", "reown", "measure"], ["measure", "reown"], ["measure", "exclude", "reown"],
      ["review", "measure"], ["exclude", "waive", "reown"], ["cosmetic", "waive", "measure"], ["moved", "measure", "reown"], ["measure", "own"], ["review", "own-excluding", "measure"], ["carry", "own", "measure"], ["reworded", "review", "reread"],
    ];

for (const [historyName, history] of Object.entries(HISTORIES)) {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "f3s-")));
  const db = join(dir, "campaigns.db");
  const storage = new CampaignStorage(db);
  const raw = new Database(db);
  const column = (sql: string) => raw.prepare(sql).pluck().get() as string;
  for (const [at, steps] of SEQUENCES.entries()) {
    const id = `c${at}`;
    storage.save({
      id, chatId: "h", channelType: "web", userId: "u", projectRoot: "/p", state: "executing", draftAttempts: 0,
      milestones: [], currentMilestone: 0, createdAt: 1, updatedAt: 2, requirements: { ...extracted, rows: extracted.rows.map(history) },
    } as never);
    const stored = column(`SELECT requirements_json FROM campaigns WHERE id = '${id}'`);
    record.case(`${historyName}: ${steps.join(", ")}`, steps.join(" "), { stored }, () => {
      const campaign = storage.get(id)!;
      const read = storage.get(id)!.requirements;
      steps.forEach((name, n) => { campaign.requirements = step(name, campaign.requirements, read, n); });
      const judged = storage.appendJudgement({
        campaignId: id, attemptKey: "m1#1", atMs: 10,
        input: {
          milestoneId: "m1", mode: "shadow", revision: "r2", compile: { ran: true, ok: true }, tamper: [],
          own: campaign.requirements!.rows, regression: [], results: {}, sources: [], gates: {}, proseFailure: false,
        },
        judgement: { green: true, basis: "proven", caveats: [] },
      } as never);
      storage.save(campaign);
      return { sha256: judged.inputSha256, saved: column(`SELECT requirements_json FROM campaigns WHERE id = '${id}'`) };
    });
  }
  raw.close();
  rmSync(dir, { recursive: true, force: true });
}
record.write();
