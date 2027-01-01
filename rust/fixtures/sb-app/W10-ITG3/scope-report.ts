// Records what the original manager says and stores for each case of
// src/campaign/campaign-scope-report.test.ts (all but the `rowsNamedBy` cases, which
// sb-acceptance already has, and the one that needs a local export of a real campaign).
// The builders are in scope-world.ts.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-ITG3/scope-report.ts rust/fixtures/sb-app/W10-ITG3/scope-report.json
import {
  ID, REV, SYNTHETIC_FIXTURE, acceptanceSource, dump, ledgerCampaign, loadExport, passed, plainOf, record, report, reportOf, row, saved, scenario,
} from "./scope-world.js";
import type { World } from "./scope-world.js";

const { buildCampaignStatus, formatCampaignStatus } = await import("../../../../src/campaign/campaign-status.js");
const { judgeMilestone } = await import("../../../../src/campaign/scope-verdict.js");
const { acceptanceTestRows } = await import("../../../../src/campaign/scope-report.js");
type RequirementRow = any; type GreenInput = any;

await scenario("delivery report: counts the rows", { scopeGateMode: "shadow" }, (w, say) => {
  const campaign = ledgerCampaign(w.dir);
  w.storage.save(campaign);
  w.storage.putAcceptance(campaign.id, acceptanceSource("m1", "different-model"), 3);
  w.storage.putAcceptance(campaign.id, acceptanceSource("m4", "same-model"), 3);
  say("saved", dump(w));
  say("report", reportOf(w, campaign));
});
await scenario("delivery report: gate off", {}, (w, say) => {
  const plain = plainOf(ledgerCampaign(w.dir, { requirements: undefined, pendingCoverageGaps: undefined }));
  saved(w, say, plain);
  say("report", reportOf(w, plain));
});
await scenario("delivery report: unreadable ledger", { scopeGateMode: "shadow" }, (w, say) => {
  const campaign = ledgerCampaign(w.dir, { requirements: undefined, requirementsUnreadable: true });
  saved(w, say, ledgerCampaign(w.dir));
  say("report", reportOf(w, campaign));
});
await scenario("status: snapshot and its text", {}, (w, say) => {
  const opts = { maxMilestoneAttempts: 2, milestoneTimeBoxMs: 1000, getTask: () => null, listTasks: () => [] };
  const campaign = ledgerCampaign("/p");
  saved(w, say, campaign);
  const gate = { mode: "shadow" as const, writer: null, runner: false };
  say("status", formatCampaignStatus(buildCampaignStatus(campaign, { ...opts, scopeGate: gate }), 100));
  const plain = plainOf(ledgerCampaign("/p", { requirements: undefined }));
  saved(w, say, plain);
  say("before", formatCampaignStatus(buildCampaignStatus(plain, opts), 100));
  say("quiet", formatCampaignStatus(buildCampaignStatus(plain, { ...opts, scopeGate: { mode: "off", writer: null, runner: false } }), 100));
});
await scenario("status: describeStatus", { scopeGateMode: "shadow" }, (w, say) => {
  saved(w, say, ledgerCampaign(w.dir, { state: "executing" }));
  const snapshot = w.manager.describeStatus("chat-1");
  say("scopeGate", snapshot.scopeGate);
  say("rows", snapshot.milestones[0].rows);
});
await scenario("rows: summary and one milestone", { scopeGateMode: "shadow" }, (w, say) => {
  saved(w, say, ledgerCampaign(w.dir));
  say("all", w.manager.describeRows("chat-1"));
  say("M1", w.manager.describeRows("chat-1", "M1"));
  say("m9", w.manager.describeRows("chat-1", "m9"));
});
await scenario("rows: no ledger", {}, (w, say) => {
  saved(w, say, ledgerCampaign(w.dir, { requirements: undefined }));
  say("all", w.manager.describeRows("chat-1"));
});
const waive = async (w: World, say: (op: string, value: unknown) => void, user: string, target: string, why: string) => {
  say("waive", [user, target, why, await w.manager.waiveByCommand("chat-1", user, target, why)]);
  say("store", dump(w));
};
await scenario("waive: not the owner", {}, async (w, say) => {
  saved(w, say, ledgerCampaign(w.dir));
  await waive(w, say, "someone-else", "OBS-312", "not needed");
});
await scenario("waive: no reason", {}, async (w, say) => {
  saved(w, say, ledgerCampaign(w.dir));
  await waive(w, say, "u1", "OBS-312", "   ");
});
await scenario("waive: recorded, disclosed, dequeued", { scopeGateMode: "shadow" }, async (w, say) => {
  saved(w, say, ledgerCampaign(w.dir));
  await waive(w, say, "u1", "OBS-318", "dome care is cut from the MVP");
  const stored = w.storage.get(ID);
  const waived = stored.requirements.rows.find((r: any) => r.rid === "req-6-ffffff");
  const input = (rows: RequirementRow[]): GreenInput => ({
    milestoneId: "m2", mode: "on", revision: REV, compile: { ran: true, ok: true }, tamper: [], own: rows, regression: [],
    results: { "req-11-kkkkkk": passed },
    run: { admitted: true, revision: REV, expected: ["t"], total: 1, failedNames: [], unattributed: 0, flaky: [], acceptanceCompileErrors: [], tamper: [], failures: [] },
    sources: [{ ...acceptanceSource("m2", "different-model"), tests: [{ rid: "req-11-kkkkkk", testName: "t", bodySha: "c".repeat(64) }] }],
    integrity: { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: ["worker-model"] },
    gates: { visualEvidence: "pass", noWork: "pass", art: "not-armed", prosOnly: "not-armed" },
    proseFailure: false,
  });
  const other = row("req-11-kkkkkk", { owner: "m2", status: "passing", last: passed });
  const before = ledgerCampaign(w.dir).requirements.rows.find((r: any) => r.rid === "req-6-ffffff");
  for (const own of [[before, other], [waived, other]]) {
    const given = input(own);
    say("judge", [JSON.parse(JSON.stringify(given)), judgeMilestone(given).green]);
  }
  say("report", report(w, ID));
});
await scenario("waive: a section", {}, async (w, say) => {
  saved(w, say, ledgerCampaign(w.dir));
  await waive(w, say, "u1", "§4", "section 4 is the prototype's, not the game's");
});
await scenario("waive: nothing matches", {}, async (w, say) => {
  saved(w, say, ledgerCampaign(w.dir));
  await waive(w, say, "u1", "OBS-398", "no such row");
});
await scenario("waive: a stale copy saved after", {}, async (w, say) => {
  saved(w, say, ledgerCampaign(w.dir));
  const stale = w.storage.get(ID);
  await waive(w, say, "u1", "OBS-318", "cut from the MVP");
  (w.manager as any).persist(stale);
  say("store", dump(w));
});
await scenario("waive: not among the next rows", {}, async (w, say) => {
  saved(w, say, ledgerCampaign(w.dir));
  say("next", acceptanceTestRows(w.storage.get(ID), "m2").map((r: any) => r.rid));
  await waive(w, say, "u1", "OBS-318", "cut from the MVP");
  say("next", acceptanceTestRows(w.storage.get(ID), "m2").map((r: any) => r.rid));
});
await scenario("rejudge: the synthetic campaign", {}, (w, say) => {
  const loaded = loadExport(SYNTHETIC_FIXTURE, w.dir);
  for (const [id, task] of loaded.tasks) w.tasks.set(id, task);
  say("tasks", [...loaded.tasks]);
  saved(w, say, loaded.campaign);
  say("text", w.manager.rejudgeByCommand("another-chat", loaded.campaign.id));
  say("store", dump(w));
});
await scenario("rejudge: a stored verdict", {}, (w, say) => {
  const campaign = ledgerCampaign(w.dir);
  w.storage.save(campaign);
  const input: GreenInput = {
    milestoneId: "m4", mode: "on", revision: REV, compile: { ran: true, ok: true }, tamper: [], own: [], regression: [], results: {}, sources: [],
    integrity: { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: [] },
    gates: { visualEvidence: "pass", noWork: "pass", art: "pass", prosOnly: "pass" }, proseFailure: false,
  };
  w.storage.appendJudgement({ campaignId: campaign.id, attemptKey: "m4#1", atMs: 20, input, judgement: judgeMilestone(input) });
  say("saved", dump(w));
  say("text", w.manager.rejudgeByCommand("chat-1"));
});
await scenario("rejudge: another project", {}, (w, say) => {
  saved(w, say, ledgerCampaign("/somewhere/else"));
  say("text", w.manager.rejudgeByCommand("chat-1", ID));
});
record.write();
