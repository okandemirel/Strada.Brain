// The checker's inputs for the campaign manager's scope words: other ledgers, waivers, row
// lists and replays than src/campaign/campaign-scope-report.test.ts makes.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-ITG3/scope-held-out.ts rust/fixtures/sb-app/W10-ITG3/scope-held-out.json
import { ID, REV, acceptanceSource, dump, ledger, ledgerCampaign, passed, record, report, row, saved, scenario } from "./scope-world.js";
import type { World } from "./scope-world.js";

const { judgeMilestone } = await import("../../../../src/campaign/scope-verdict.js");
type Any = any;
type Say = (op: string, value: unknown) => void;

const STATUSES = ["open", "passing", "failing", "check-fault", "unmeasured", "waived", "excluded"];
const KINDS = ["rule", "constant", "range", "input", "flow", "screen", "judgement", "aspiration"];
const reason = (code: string, detail: string, reasonClass = "red") => ({ reasonClass, code, detail });

/** An invented harbour's ledger: every status by every kind, long words, rows without label or number. */
function harbour(root: string, extra: Any = {}): Any {
  const rows = Array.from({ length: 46 }, (_, i) => {
    const status = STATUSES[i % STATUSES.length];
    return row(`har-${i}-x`, {
      ...(i % 3 === 0 ? {} : { label: i === 38 ? "DK.01.002" : `TD_${String(i).padStart(3, "0")}` }),
      ...(i % 9 === 8 ? { owner: undefined } : { owner: i % 4 === 0 ? "s2" : "s1" }),
      ...(i % 5 === 4 ? { sectionNumber: undefined, section: `The keeper's long appendix about lanterns and ropes ${i}` } : { sectionNumber: `${1 + (i % 4)}.${i % 11}`, section: `${1 + (i % 4)}.${i % 11} Harbour` }),
      kind: KINDS[(i * 5) % KINDS.length],
      status,
      text: i % 6 === 0 ? `Lamp ${i} ${"ışık ".repeat(27)}🌊🌊 end` : `Lamp ${i} burns until dawn.`,
      ...(i % 7 === 5 && i % 2 === 0 ? {} : status === "waived" ? { waiver: { userId: `u${i % 2}`, atMs: 86_400_000 * i, reason: `reason ${i} ${"so ".repeat(60)}` } } : {}),
      ...(status === "excluded" && i % 2 === 0 ? { excludedBecause: "a wish, not a rule" } : {}),
      ...(i % 4 === 1 ? { last: { revision: REV, atMs: 5, outcome: i % 8 === 1 ? "fail" : "not-run", detail: `seen ${i}: ${"tide ".repeat(40)}` } } : {}),
      ...(i % 8 === 2 ? { last: { revision: REV, atMs: 5, outcome: "pass", detail: "it held", passedWith: "d".repeat(64) } } : {}),
      ...(i % 4 === 2 ? {
        checks: [
          { kind: "test", testName: `Harbour.Old_${i}`, path: "a.cs", bodySha: "c".repeat(64), supersededAtMs: 3 },
          { kind: "test", testName: `Harbour.New_${i}`, path: "a.cs", bodySha: "d".repeat(64), ...(i % 8 === 2 ? { weak: `it asserts nothing ${"at all ".repeat(20)}` } : {}) },
        ],
      } : {}),
    });
  });
  const verdict = (fields: Any) => ({ green: false, revision: REV, reasons: [], atMs: 9, mode: "on", ...fields });
  return {
    ...ledgerCampaign(root),
    milestones: [
      {
        id: "s1", title: "Quay", prompt: "p", status: "green", attempts: 1, judgementBasis: "typed",
        scopeVerdict: verdict({ state: "unmeasurable", reasons: [1, 2, 3, 4, 5].map((n) => reason("row-not-run", `reason ${n} ${"wave ".repeat(60)}`, "unmeasurable")) }),
      },
      { id: "s2", title: "Lamp room", prompt: "p", status: "failed", attempts: 3, parked: { atMs: 11, queued: [], reasons: [] }, scopeVerdict: verdict({ mode: "shadow", revision: "" }) },
      { id: "S3", title: "Ferry", prompt: "p", status: "pending", attempts: 0, judgementBasis: "legacy" },
      {
        id: "s4", title: "Buoys", prompt: "p", status: "failed", attempts: 2, judgementBasis: "legacy",
        parked: { atMs: 11, queued: ["har-1-x", "har-2-x"], reasons: [1, 2, 3, 4].map((n) => reason("row-failing", `buoy ${n}`)) },
      },
      { id: "s5", title: "Nets", prompt: "p", status: "green", attempts: 1, judgementBasis: "typed", scopeVerdict: verdict({ green: true, mode: "shadow", basis: "vacuous", caveats: ["owns no row", "x".repeat(320)] }) },
      { id: "mcov1", title: "Coverage", prompt: "p", status: "pending", attempts: 0, requirementIds: ["har-10-x", "har-18-x", "har-5-x"], coverageGap: rows[42].encoded },
    ],
    requirements: ledger(rows, {
      overflow: { count: 1, sections: [] },
      numberingGaps: Array.from({ length: 7 }, (_, i) => ({ series: `N${i}-`, missing: Array.from({ length: 30 }, (_, k) => `N${i}-${k}`), detail: `gap ${i} ${"far ".repeat(40)}` })),
    }),
    pendingCoverageGaps: [rows[2].encoded, rows[8].encoded, rows[17].encoded, "a gap in plain words"],
    ...extra,
  };
}

/** The store, or that it is what the step before left. */
const last = new Map<World, string>();
const store = (w: World, say: Say) => {
  const now = JSON.stringify(dump(w));
  say("store", now === last.get(w) ? "same" : JSON.parse(now));
  last.set(w, now);
};
/** For each milestone, the rows its checks are written for and the ones that must still pass. */
const judged = (w: World, say: Say) => {
  const campaign = w.storage.get(ID)!;
  say("judged", campaign.milestones.map((m: Any) => {
    const own = w.manager.scopeRowsOf(campaign, m).map((r: Any) => r.rid);
    return [m.id, own, w.manager.regressionRowsFor(campaign, new Set(own)).map((r: Any) => r.rid)];
  }));
};
const rows = (w: World, say: Say, id: string | null) => say("rows", [id, w.manager.describeRows("chat-1", id ?? undefined)]);
const waive = async (w: World, say: Say, chat: string, user: string, target: string, why: string) => {
  const before = w.told.length;
  const answer = await w.manager.waiveByCommand(chat, user, target, why);
  say("waive", [chat, user, target, why, answer, w.told.slice(before)]);
  store(w, say);
};
const rejudge = (w: World, say: Say, chat: string, id: string | null) => say("rejudge", [chat, id, w.manager.rejudgeByCommand(chat, id ?? undefined) ?? null]);

for (const mode of [undefined, "shadow", "on"]) {
  await scenario(`harbour: report and rows, gate ${mode ?? "unset"}`, mode ? { scopeGateMode: mode } : {}, (w, say) => {
    const campaign = harbour(w.dir);
    w.storage.save(campaign);
    w.storage.putAcceptance(ID, acceptanceSource("s1", "same-model"), 3);
    w.storage.putAcceptance(ID, { ...acceptanceSource("s4", "different-model"), tests: [{ rid: "har-1-x", testName: "Harbour.T", bodySha: "b".repeat(64), writer: { provider: "other", model: "m2", independence: "same-model" } }] }, 3);
    say("saved", dump(w));
    say("report", report(w, ID));
    judged(w, say);
    for (const id of mode ? ["s4"] : [null, "s1", " S2 ", "s3", "s4", "queued", "QUEUED", "s9", " "]) rows(w, say, id);
    rejudge(w, say, "chat-1", null);
  });
  await scenario(`no ledger, gate ${mode ?? "unset"}`, mode ? { scopeGateMode: mode } : {}, async (w, say) => {
    saved(w, say, harbour(w.dir, { requirements: undefined }));
    say("report", report(w, ID));
    rows(w, say, "s1");
    await waive(w, say, "chat-1", "u1", "TD_001", "never built");
  });
}
await scenario("harbour: one waiver after another", { scopeGateMode: "on" }, async (w, say) => {
  saved(w, say, harbour(w.dir));
  for (const [user, target, why] of [
    ["u1", "td 1", "never\n  built"],
    ["u1", "TD-0001", "again"],
    ["u1", "HAR-2-X", "by its id"],
    ["u1", "har-10-x", "carried by the coverage sprint"],
    ["u1", "dk.001.2", "two padded numbers"],
    ["u1", "§ 2.", "the quay is cut"],
    ["u1", "§2.", "the quay is cut again"],
    ["u1", "§3.1", "one subsection"],
    ["u1", "§", "nothing"],
    ["u1", "  ", "nothing"],
    ["u2", "§1", "not mine"],
    ["", "§1", "nobody"],
    ["u1", "har-6-x", "excluded by the plan"],
    ["u1", "har-8-x", "queued"],
    ["u1", "§1", `long ${"reason ".repeat(50)}`],
  ]) {
    await waive(w, say, "chat-1", user, target, why);
    judged(w, say);
  }
  say("report", report(w, ID));
  rows(w, say, null);
});
await scenario("a waiver from another chat", {}, async (w, say) => {
  saved(w, say, harbour(w.dir));
  await waive(w, say, "chat-2", "u1", "TD_001", "from elsewhere");
  await waive(w, say, "chat-2", "u9", "TD_002", "from elsewhere");
  await waive(w, say, "chat-1", "u9", "TD_002", "another person");
});
await scenario("no campaign", {}, async (w, say) => {
  say("saved", dump(w));
  await waive(w, say, "chat-1", "u1", "TD_001", "why");
  rejudge(w, say, "chat-1", null);
  rejudge(w, say, "chat-1", " campaign_x ");
});

const input = (id: string, fields: Any = {}): Any => ({
  milestoneId: id, mode: "on", revision: REV, compile: { ran: true, ok: true }, tamper: [], own: [], regression: [], results: {}, sources: [],
  integrity: { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: [] },
  gates: { visualEvidence: "pass", noWork: "pass", art: "pass", prosOnly: "pass" }, proseFailure: false, ...fields,
});
await scenario("stored verdicts the replay does and does not agree with", { scopeGateMode: "on" }, (w, say) => {
  w.storage.save(ledgerCampaign(w.dir));
  const keep = (id: string, key: string, given: Any, judgement: Any) => w.storage.appendJudgement({ campaignId: ID, attemptKey: key, atMs: 20, input: given, judgement });
  const green = input("m1");
  const broken = input("m2", { compile: { ran: true, ok: false, detail: "error CS0103: tide" }, tamper: ["Assets/StradaAcceptance/M2/x.cs"] });
  keep("m1", "m1#1", green, { green: false, state: "red", reasons: [reason("terminal", "the run was stuck")] });
  keep("m2", "m2#1", green, judgeMilestone(green));
  keep("m2", "m2#2", { ...broken, milestoneId: "m2" }, judgeMilestone(broken));
  keep("m3", "m3#1", input("m3", { gates: { visualEvidence: "fail", noWork: "pass", art: "not-armed", prosOnly: "pass" } }), { green: true, basis: "vacuous", caveats: [] });
  keep("m4", "m4#1", input("m4", { own: [row("q", { owner: "m4", status: "passing", last: passed })], integrity: { terminalKeys: ["task_stuck"], worst: "task_stuck", source: "text", workerModels: ["w"] } }), { green: true, basis: "proven", caveats: [] });
  say("saved", dump(w));
  rejudge(w, say, "chat-1", null);
  rejudge(w, say, "chat-2", ` ${ID} `);
  store(w, say);
});
record.write();
