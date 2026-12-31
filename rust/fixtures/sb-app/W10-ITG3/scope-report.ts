// Records what the original manager says and stores for each case of
// src/campaign/campaign-scope-report.test.ts (all but the `rowsNamedBy` cases, which
// sb-acceptance already has, and the one that needs a local export of a real campaign).
// The builders below are the test's own.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-ITG3/scope-report.ts rust/fixtures/sb-app/W10-ITG3/scope-report.json
import { EventEmitter } from "node:events";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import Database from "better-sqlite3";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const { CampaignManager } = await import("../../../../src/campaign/campaign-manager.js");
const { CampaignStorage } = await import("../../../../src/campaign/campaign-storage.js");
const { buildCampaignStatus, formatCampaignStatus } = await import("../../../../src/campaign/campaign-status.js");
const { encodeRequirement } = await import("../../../../src/campaign/requirement-identity.js");
const { judgeMilestone } = await import("../../../../src/campaign/scope-verdict.js");
const { acceptanceTestRows } = await import("../../../../src/campaign/scope-report.js");
const { createLogger } = await import("../../../../src/utils/logger.js");
createLogger("error", join(tmpdir(), "w10-itg3.log"));
type CampaignManagerOptions = any; type Campaign = any; type CampaignMilestone = any; type AcceptanceSource = any;
type RequirementLedger = any; type RequirementRow = any; type ScopeVerdictRecord = any; type GreenInput = any;

const NOW = 1_800_000_000_000;
Date.now = () => NOW;
const record = recorder("sb-app/W10-ITG3");
const SYNTHETIC_FIXTURE = resolve("tests/fixtures/campaigns/synthetic-campaign.json");
const GDD_SHA = "a".repeat(64);
const REV = "0123456789abcdef0123456789abcdef01234567";
const sha256 = (text: string): string => createHash("sha256").update(text, "utf8").digest("hex");
function row(rid: string, fields: Partial<RequirementRow> = {}): RequirementRow {
  const text = fields.text ?? `Rule ${rid} holds on every observing night.`;
  return {
    rid,
    encoded: encodeRequirement({ id: rid, text, lineage: rid, gddSha256: GDD_SHA, gddRevision: 1 }),
    text,
    section: "4.2 Confirmation",
    sectionNumber: "4.2",
    line: 10,
    span: { start: 0, end: text.length },
    kind: "rule",
    source: "extracted",
    ownership: [],
    status: "open",
    checks: [],
    gddSha256: GDD_SHA,
    gddRevision: 1,
    ...fields,
  };
}

function ledger(rows: RequirementRow[], extra: Partial<RequirementLedger> = {}): RequirementLedger {
  return {
    version: 1,
    gddSha256: GDD_SHA,
    gddRevision: 1,
    extractedAtMs: 1,
    rows,
    overflow: { count: 0, sections: [] },
    numberingGaps: [],
    llmAdded: 0,
    ...extra,
  };
}

const passed = { revision: REV, atMs: 5, outcome: "pass" as const, detail: "passed in run r1" };
const testCheck = (rid: string) => ({
  kind: "test" as const,
  testName: `Strada.Acceptance.M1.Acceptance_M1.R1_${rid.slice(-6)}`,
  path: "Assets/StradaAcceptance/M1/Acceptance_M1.cs",
  bodySha: "b".repeat(64),
});

/** m1 owns one row of every status; m2 is parked; m3 went green before the gate; the rest are disclosed or queued. */
function ledgerCampaign(root: string, overrides: Partial<Campaign> = {}): Campaign {
  const rows = [
    row("req-1-aaaaaa", { label: "OBS-311", owner: "m1", status: "passing", last: passed, checks: [testCheck("req-1-aaaaaa")] }),
    row("req-2-bbbbbb", {
      label: "OBS-312",
      owner: "m1",
      status: "failing",
      checks: [testCheck("req-2-bbbbbb")],
      last: { revision: REV, atMs: 5, outcome: "fail", detail: "Expected 47 but was 44" },
    }),
    row("req-3-cccccc", { label: "OBS-313", owner: "m1", status: "check-fault" }),
    row("req-4-dddddd", { label: "OBS-315", owner: "m1", status: "unmeasured" }),
    row("req-5-eeeeee", {
      label: "OBS-316",
      owner: "m1",
      status: "waived",
      waiver: { userId: "u1", atMs: 7, reason: "deferred until the spectrograph is fitted" },
    }),
    row("req-6-ffffff", { label: "OBS-318", owner: "m2", status: "failing", sectionNumber: "5.2", section: "5.2 Dome care" }),
    row("req-7-gggggg", { owner: "m3", status: "open", sectionNumber: "5.3", section: "5.3 Log viewer", kind: "screen" }),
    row("req-8-hhhhhh", {
      status: "excluded",
      kind: "aspiration",
      text: "The dome's running cost must stay under 83% of its funding.",
      excludedBecause: "a funding goal",
      sectionNumber: "6",
      section: "6 Funding",
    }),
    row("req-9-iiiiii", {
      status: "open",
      kind: "judgement",
      text: "Dawn over the dome should read as cold and quiet.",
      sectionNumber: "1",
      section: "1 Night Sky",
    }),
    row("req-10-jjjjjj", { status: "open", sectionNumber: "2.1", section: "2.1 Mirrors" }),
  ];
  const shadow: ScopeVerdictRecord = {
    green: false,
    state: "red",
    revision: REV,
    reasons: [
      {
        reasonClass: "red",
        code: "row-failing",
        detail: 'OBS-312 (§4.2, line 10): "Rule req-2-bbbbbb holds on every observing night." fails on 01234567: Expected 47 but was 44',
        rid: "req-2-bbbbbb",
      },
    ],
    atMs: 9,
    mode: "shadow",
  };
  const proven: ScopeVerdictRecord = {
    green: true,
    basis: "proven",
    revision: REV,
    reasons: [],
    caveats: [
      'the run ended "task_stuck", but every owned row passed checks written by a model that did not work on the milestone (scope proven)',
    ],
    atMs: 10,
    mode: "on",
  };
  const milestones: CampaignMilestone[] = [
    { id: "m1", title: "Sprint 1", prompt: "p1", status: "green", attempts: 1, scopeVerdict: shadow, judgementBasis: "typed" },
    {
      id: "m2",
      title: "Sprint 2",
      prompt: "p2",
      status: "failed",
      attempts: 2,
      parked: {
        atMs: 11,
        queued: ["req-6-ffffff"],
        reasons: [{ reasonClass: "red", code: "row-failing", detail: "OBS-318 (§5.2, line 10): the shutter stays open after dawn", rid: "req-6-ffffff" }],
      },
    },
    { id: "m3", title: "Sprint 3", prompt: "p3", status: "green", attempts: 1, judgementBasis: "legacy" },
    { id: "m4", title: "Sprint 4", prompt: "p4", status: "green", attempts: 1, scopeVerdict: proven, judgementBasis: "typed" },
  ];
  return {
    id: "campaign_scope_1",
    chatId: "chat-1",
    channelType: "cli",
    userId: "u1",
    projectRoot: root,
    state: "done",
    draftAttempts: 0,
    currentMilestone: 3,
    createdAt: 1,
    updatedAt: 2,
    milestones,
    gddPath: "docs/GDD.md",
    gddSha256: GDD_SHA,
    gddRevision: 1,
    requirements: ledger(rows, {
      overflow: { count: 3, sections: ["9 Orbit tables"] },
      numberingGaps: [
        {
          series: "OBS-",
          missing: ["OBS-314", "OBS-317"],
          detail: "6 OBS-* label(s) defined (OBS-311…OBS-318); OBS-314, OBS-317 are never defined",
        },
      ],
      llmAdded: 2,
    }),
    pendingCoverageGaps: [
      row("req-10-jjjjjj").encoded,
      row("req-6-ffffff", { sectionNumber: "5.2", section: "5.2 Dome care" }).encoded,
      "a legacy gap with no identity tail",
    ],
    ...overrides,
  };
}

function acceptanceSource(milestoneId: string, independence: "different-model" | "same-model"): AcceptanceSource {
  const source = `// acceptance file for ${milestoneId}\n`;
  return {
    milestoneId,
    path: `Assets/StradaAcceptance/${milestoneId.toUpperCase()}/Acceptance_${milestoneId.toUpperCase()}.cs`,
    sha256: sha256(source),
    source,
    writer: { provider: "deepseek", model: "deepseek-v4", independence },
    revisions: 1,
    tests: [{ rid: "req-1-aaaaaa", testName: testCheck("req-1-aaaaaa").testName, bodySha: "b".repeat(64) }],
  };
}

interface FixtureMilestone extends Record<string, unknown> {
  id: string;
  title: string;
  status: CampaignMilestone["status"];
  attempts: number;
  taskId: string;
  tip: {
    id: string;
    status: string;
    createdAt: number;
    completedAt: number;
    verification: unknown;
    stamps: Record<string, number>;
    evidenceLines: Array<{ line: number; text: string }>;
  } | null;
}

/** An exported campaign record as a stored campaign, and its lineage tips as the task manager holds them. */
function loadExport(path: string, root: string): { campaign: Campaign; tasks: Map<string, FakeTask>; milestones: FixtureMilestone[] } {
  const fixture = JSON.parse(readFileSync(path, "utf8")) as {
    campaign: Record<string, unknown> & { id: string; state: Campaign["state"]; currentMilestone: number; createdAt: number; updatedAt: number };
    milestones: FixtureMilestone[];
  };
  const tasks = new Map<string, FakeTask>();
  const milestones = fixture.milestones.map((m) => {
    const { tip, sectionRefs: _refs, promptChars: _chars, promptSha256: _sha, ...fields } = m;
    if (tip && !("missing" in tip)) {
      tasks.set(m.taskId, {
        id: tip.id,
        status: tip.status,
        result: tip.evidenceLines.map((l) => l.text).join("\n"),
        ...(tip.verification ? { verification: tip.verification } : {}),
        title: m.title,
        createdAt: tip.createdAt,
        updatedAt: tip.completedAt,
        progress: [],
      });
    }
    return { ...fields, prompt: "(omitted from the fixture)" } as unknown as CampaignMilestone;
  });
  const { projectName: _name, ...campaignFields } = fixture.campaign;
  return {
    campaign: {
      ...(campaignFields as unknown as Campaign),
      chatId: "chat-export",
      channelType: "cli",
      userId: "u1",
      projectRoot: root,
      milestones,
    },
    tasks,
    milestones: fixture.milestones,
  };
}

interface FakeTask { id: string; status: string; result?: string; verification?: unknown; title: string; createdAt: number; updatedAt: number; progress: never[] }

interface World {
  manager: any; storage: any; dir: string; tasks: Map<string, FakeTask>; told: string[]; steps: unknown[]; db: string;
}

function build(extra: Partial<CampaignManagerOptions> = {}, tasks = new Map<string, FakeTask>()): World {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "strada-scope-report-")));
  const db = join(dir, "campaigns.db");
  const storage = new CampaignStorage(db);
  const taskManager = Object.assign(new EventEmitter(), {
    getStatus: (id: string) => tasks.get(id) ?? null,
    findLatestLineageTask: (id: string) => tasks.get(id) ?? null,
    listTasks: () => [],
  });
  const told: string[] = [];
  const manager = new CampaignManager({
    storage,
    planner: { planMilestones: () => {} } as never,
    taskManager: taskManager as never,
    messenger: async (chatId: string, text: string) => { told.push(text); },
    projectRoot: dir,
    ...extra,
  });
  return { manager, storage, dir, tasks, told, steps: [], db };
}

/** Every row of every table, with the project's folder masked. */
function dump(w: World): unknown {
  const db = new Database(w.db, { readonly: true });
  const tables = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").all() as Array<{ name: string }>;
  const out = tables
    .map(({ name }) => [name, db.prepare(`SELECT * FROM "${name}"`).all()])
    .filter(([, rows]) => (rows as unknown[]).length > 0);
  db.close();
  return JSON.parse(JSON.stringify(out).split(w.dir).join("<project>"));
}

const masked = (w: World, text: unknown) => (typeof text === "string" ? text.split(w.dir).join("<project>") : text ?? null);
const extraOf = (o: any) => (o.scopeGateMode ? { scopeGateMode: o.scopeGateMode } : {});

async function scenario(name: string, extra: any, body: (w: World, say: (op: string, value: unknown) => void) => unknown) {
  const w = build(extra);
  const say = (op: string, value: unknown) => w.steps.push([op, typeof value === "string" ? masked(w, value) : value ?? null]);
  await record.caseAsync(name, "scope", { extra: extraOf(extra) }, async () => {
    await body(w, say);
    return { steps: w.steps, told: w.told.map((t) => masked(w, t)) };
  });
  await w.manager.dispose();
  rmSync(w.dir, { recursive: true, force: true });
}

/** Saves the campaign and records the store the Rust side starts from. */
function saved(w: World, say: (op: string, value: unknown) => void, campaign: Campaign) {
  w.storage.save(campaign);
  say("saved", dump(w));
}

const report = (w: World, id: string) => (w.manager as any).buildDeliveryReport(w.storage.get(id));
const reportOf = (w: World, campaign: Campaign) => (w.manager as any).buildDeliveryReport(campaign);
const ID = "campaign_scope_1";
const plainOf = (c: Campaign) => {
  c.milestones = c.milestones.map(({ scopeVerdict: _v, parked: _p, judgementBasis: _b, ...m }: any) => ({ ...m }));
  return c;
};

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
