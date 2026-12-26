// Records campaign-storage.ts at its public surface: what a load and a save leave in the file,
// which rows each query picks, and what the acceptance, verdict and assumption stores give back.
// Everything is invented. SB_SEED draws held-out inputs.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createHash } from "node:crypto";
import Database from "better-sqlite3";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC4 (storage)");
const seed = Number(process.env.SB_SEED ?? 5521);
const rand = random(seed);
pin({ now: 1_800_000_000_000, seed: 1 });
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: () => T): T[] => Array.from({ length: int(most + 1) }, one);
const times = (count: number, body: (i: number) => void) => { for (let i = 0; i < count; i++) body(i); };
const root = mkdtempSync(join(tmpdir(), "w6a4-"));
let dbs = 0;
const dbPath = () => join(root, `d${dbs++}`, "c.db");
let n = 0;
const call = <I>(op: string, input: I, run: (input: I) => unknown) => {
  record.case(`${op} ${n++}`, op, JSON.parse(JSON.stringify(input)), () => run(JSON.parse(JSON.stringify(input))));
};
const sha = (s: string | Buffer) => createHash("sha256").update(s).digest("hex");

const WORDS = ["ferry", "lantern", "pier", "İskele", "é", "😀", "\n", " ", "—", "\"", "\\", "\u0000", "\u2028", "\ud800", "x"];
const words = (most = 6) => many(most, () => pick(WORDS)).join(pick([" ", ""]));
const HEX = (c: string) => c.repeat(64);

// ---- columns --------------------------------------------------------------------------------------
const json = (value: unknown) => JSON.stringify(value);
const junk = () => pick(["{not json", "", "   ", "null", "[]", "{}", "7", "\"x\"", "[1,2]", "true", "1e999", "{\"__proto__\":1}"]);
const numberish = () => pick([0, 1, 2, 3.5, -1, 1_700_000_000_000, 9007199254740993]);
const digest = () => pick([HEX("a"), HEX("b"), HEX("0"), "a".repeat(63), HEX("A"), "zz"]);
const perf = () => pick([
  () => ({ avgFps: pick([60, "60", null]), worstFrameMs: pick([16.5, -1]), bootSeconds: pick([3, "1e999"]) }),
  () => ({}), () => 5, () => null, () => [1], () => ({ bootSeconds: 2, extra: 1 }),
])();
const sessions = () => json({
  artifact: pick([HEX("a"), "build", "", 7]),
  indices: pick([[1, 3, 6], [3, 1, 3], [], [0], [1.5], "1", [2, 1, 10, 9], [-0], [1e21]]),
  ...(chance(2) ? { byArtifact: Object.fromEntries(many(3, () => [digest(), pick([[2, 1], [], [0], "x", [4]])])) } : {}),
  ...(chance(2) ? { catalogueByArtifact: pick([Object.fromEntries(many(3, () => [digest(), pick([1, 4, 0, 2.5, "3"])])), [], null]) } : {}),
  ...(chance(2) ? { perfByArtifact: Object.fromEntries(many(3, () => [digest(), perf()])) } : {}),
});
const planCoverage = () => pick([junk(), json({
  covered: pick([1, "1", 0, 2.5]), total: pick([3, null, 4]),
  uncovered: pick([["a", 1, null, true, [2, null, [3]], {}], "x", [], [{ toString: 1 }], [words()], [1e21, 0.1, -0]]),
  excluded: pick([[], ["b"], null, [{ valueOf: 2 }]]),
  ...(chance(2) ? { minMilestones: pick([2, "2"]), maxMilestones: 9 } : {}),
})]);
const review = () => pick([junk(), json({
  ok: pick([true, false, "yes", true]), model: pick(["m", "", 5, "m2"]), text: pick([words(), 4]), ms: pick([12, "12", 0.5]),
  ...(chance(2) ? { error: pick([words(), 9]) } : {}),
  ...(chance(2) ? { gate: pick([
    { reopened: ["a"], added: [], disclosed: [words()] },
    { reopened: ["a"], added: [1], disclosed: [] },
    { reopened: [], added: [], disclosed: [], mode: pick(["on", "shadow", "off"]) },
    "gate", null, [],
  ]) } : {}),
  extra: 1,
})]);
const gaps = () => pick([junk(), json(["Save: absent"]), json(["a", null, 7, " "]), json([null]), json([words(), words()]), "[\"a\"", "  [\"b\"]  "]);
const terminal = () => pick(["done", "error", "task_stuck"]);
const milestone = (i: number) => ({
  id: `m${i}`, title: words(), prompt: words(), status: pick(["pending", "running", "green", "failed"]), attempts: pick([0, 1, 2]),
  ...(chance(2) ? { taskId: "task_1", taskIds: ["task_0", "task_1"] } : {}),
  ...(chance(3) ? { structureRefused: pick([true, false]) } : {}),
  ...(chance(3) ? { reconcileDeferred: true, acceptanceFile: "A.cs", timeBoxSplitFrom: "m0" } : {}),
  ...(chance(3) ? { somethingNew: { deep: [1, { z: null, a: "b" }] } } : {}),
  ...(chance(3) ? { requirementIds: ["r1", "r2"] } : {}),
  ...(chance(4) ? { visualEvidence: pick(["observed", "other", 5]) } : {}),
  ...(chance(3) ? { compileVerdict: { ok: true, ran: true, errors: 0 } } : {}),
  ...(chance(3) ? { playthroughVerdict: { found: true, ok: false, reasons: [words()], session: 1, frames: { count: 3, flat: 0, maxMotionShare: 0.25 }, sessions: [{ index: 1, seconds: 4, identityVerified: pick([true, "false", null]) }], perf: { bootSeconds: 2 }, odd: 1 } } : {}),
  ...(chance(3) ? { scopeVerdict: { green: false, state: "red", revision: "abc", reasons: [{ reasonClass: "red", code: "terminal", detail: words(), terminal: terminal() }], atMs: 5, mode: "shadow" } } : {}),
  ...(chance(4) ? { parked: { atMs: 1, reasons: [], queued: ["r2"] } } : {}),
  ...(chance(4) ? { budgetWait: { clock: 1, taskId: "t", seenAt: 2, waitedMs: 3 }, scopeBounces: 2 } : {}),
  ...(chance(5) ? { writerRepairs: { compile: 1, rebinds: 0, disputes: 0 } } : {}),
});
const milestones = () => pick([
  () => json(Array.from({ length: int(4) }, (_, i) => milestone(i + 1))),
  () => json(Array.from({ length: int(4) }, (_, i) => milestone(i + 1))),
  () => junk(),
  () => json([null, 1, "m", {}]),
  () => " [ {\"id\":\"m1\",\"b\":1,\"a\":2,\"title\":\"t\",\"n\":1e999,\"s\":\"\\ud800\"} ] ",
])();
const row = (rid: string) => ({
  rid, encoded: words(), text: words(), section: "S", kind: pick(["rule", "screen", "judgement", "aspiration"]),
  status: pick(["open", "passing", "failing", "check-fault", "waived", "excluded"]), ownership: pick([[], [{ milestoneId: "m1", reason: "covered-section", atMs: 1 }]]),
  checks: pick([[], [{ kind: "test", testName: "N", path: "p", bodySha: "b", weak: "w", extra: 1 }], [{ kind: "claim", claimKind: "rule" }, { kind: "scenario", requirement: "r" }]]),
  ...(chance(2) ? { owner: "m1" } : {}), ...(chance(3) ? { bounds: pick([{ kind: "range", hi: 2, lo: 1 }, { kind: "range", lo: 0.5 }, { kind: "exact", value: 3, tolerance: 0, unit: "s" }]) } : {}),
  ...(chance(3) ? { waiver: { userId: "u", atMs: 2, reason: words() } } : {}),
  line: 3, span: { start: 1, end: 9 }, source: "extracted", gddSha256: "s", gddRevision: 1,
  ...(chance(4) ? { unknownKey: [true] } : {}),
});
const ledger = () => ({
  version: pick([1, 1, 1, 2]), gddSha256: "s", gddRevision: pick([1, 1, "1"]), extractedAtMs: 5, rows: pick([
    [], Array.from({ length: 1 + int(3) }, (_, i) => row(`r${i}`)), [row("r1"), row("r1")], [row("r1"), null], [{ ...row("r1"), status: "x" }],
  ]), overflow: pick([{ count: 0, sections: [] }, { count: 0, sections: [] }, {}]), numberingGaps: pick([[], [], {}]), llmAdded: 0,
  ...(chance(3) ? { modelPassRevision: 1, later: "kept" } : {}),
});
const requirements = () => (chance(6) ? junk() : json(ledger()));
const maybeColumn = <T>(value: () => T, odds = 2): T | null => (chance(odds) ? value() : null);
const columns = () => ({
  id: "c1", chat_id: pick(["chat", "İ", ""]), channel_type: "web", user_id: "u",
  conversation_id: maybeColumn(() => pick(["", "conv"])), project_root: "/p", state: pick(["drafting-gdd", "awaiting-approval", "planning", "executing", "done", "failed", "cancelled"]),
  idea_text: maybeColumn(() => words()), gdd_path: maybeColumn(() => "docs/G.md"), gdd_text: maybeColumn(() => words(20)),
  draft_task_id: maybeColumn(() => "t"), draft_attempts: int(3), milestones_json: milestones(), current_milestone: int(3),
  created_at: numberish(), updated_at: numberish(), last_error: maybeColumn(() => pick(["NOT DELIVERED — x", words()])),
  auto_revive_at: maybeColumn(numberish), coverage_audit_note: maybeColumn(() => words()), gdd_sha256: maybeColumn(() => "s"), gdd_revision: maybeColumn(numberish),
  unmeasurable_revives: maybeColumn(numberish), implementation_revives: maybeColumn(numberish), pending_coverage_gaps: maybeColumn(gaps),
  delivery_revives: maybeColumn(numberish), stop_requested_at: maybeColumn(numberish), stop_generation: maybeColumn(numberish),
  delivery_rounds_total: maybeColumn(numberish), delivery_proofs_signature: maybeColumn(() => words()), draft_deferred_since: maybeColumn(numberish),
  delivery_reported: pick([0, 1, 2]), plan_coverage: maybeColumn(planCoverage), independent_review: maybeColumn(review),
  coverage_queue_unreadable: maybeColumn(() => pick([0, 1, 2])), verified_sessions: maybeColumn(() => (chance(5) ? junk() : sessions())),
  requirements_json: maybeColumn(requirements), scope_gate_since: maybeColumn(numberish), gdd_to_confirm: maybeColumn(() => pick([0, 1])),
  started_from: maybeColumn(() => pick(["idea", "named-design", "confirmed-design", "other"])),
});
const raw = (storage: CampaignStorage) => (storage as unknown as { db: Database.Database }).db;
const insert = (storage: CampaignStorage, values: Record<string, unknown>) => {
  const keys = Object.keys(values);
  raw(storage).prepare(`INSERT INTO campaigns (${keys.join(", ")}) VALUES (${keys.map(() => "?").join(", ")})`).run(...keys.map((k) => values[k]));
};
const stored = (storage: CampaignStorage, id: string) => raw(storage).prepare("SELECT * FROM campaigns WHERE id = ?").get(id);
const flags = (c: any) => ({
  checkFaults: c.checkFaults ?? null, requirementsUnreadable: c.requirementsUnreadable ?? false,
  coverageQueueUnreadable: c.coverageQueueUnreadable ?? false, deliveryReported: c.deliveryReported, startedFrom: c.startedFrom ?? null,
});

// What a load and a save leave: into a second file (every column), and over the row itself.
times(170, () => call("row", columns(), (input) => {
  const first = new CampaignStorage(dbPath());
  const second = new CampaignStorage(dbPath());
  insert(first, input);
  const loaded = first.get("c1")!;
  second.save(loaded);
  first.save(loaded);
  const out = { flags: flags(loaded), fresh: stored(second, "c1"), over: stored(first, "c1") };
  first.close(); second.close();
  return out;
}));

// A load, a change and a save: what was not changed keeps its stored form.
times(70, () => call("change", {
  columns: { ...columns(), milestones_json: json(Array.from({ length: 1 + int(3) }, (_, i) => milestone(i + 1))), requirements_json: json({ ...ledger(), version: 1, gddRevision: 1, overflow: { count: 0, sections: [] }, numberingGaps: [], rows: [row("r0"), row("r1")] }) },
  status: pick(["green", "failed", "pending"]), taskId: pick(["task_9", "task_1"]), rowStatus: pick(["waived", "open", "passing"]), drop: chance(2),
}, (input) => {
  const storage = new CampaignStorage(dbPath());
  insert(storage, input.columns);
  const loaded: any = storage.get("c1")!;
  const m = loaded.milestones[0];
  m.status = input.status;
  m.taskId = input.taskId;
  if (input.drop) delete m.compileVerdict;
  loaded.requirements.rows[1].status = input.rowStatus;
  storage.save(loaded);
  const out = stored(storage, "c1");
  storage.close();
  return out;
}));

// ---- the queries ----------------------------------------------------------------------------------
const listed = () => many(8, () => ({
  chat_id: pick(["a", "a", "b"]), user_id: pick(["u", "v"]), channel_type: pick(["web", "cli"]), conversation_id: pick(["k", null, ""]),
  project_root: pick(["/p", "/q"]), state: pick(["drafting-gdd", "awaiting-approval", "planning", "executing", "done", "failed", "cancelled"]),
  created_at: int(5), updated_at: int(5), last_error: pick([null, "NOT DELIVERED — y", "not delivered", "boom"]),
  auto_revive_at: pick([null, 5]), delivery_reported: pick([0, 1]), milestones_json: pick(["[]", "[{\"structureRefused\":true}]", "[{\"structureRefused\":false}]"]),
}));
times(50, () => call("query", { rows: listed(), chat: pick(["a", "b"]), root: pick(["/p", "/q"]), limit: pick([0, 1, 2, 10, -1]), failed: chance(2), from: { chatId: pick(["a", "z"]), channelType: pick(["web", "cli"]), userId: pick(["u", ""]), conversationId: pick(["k", "", undefined]) } }, (input) => {
  const storage = new CampaignStorage(dbPath());
  input.rows.forEach((r, i) => insert(storage, { id: `c${i}`, ...r }));
  const ids = (list: any[]) => list.map((c) => c.id);
  const one = (c: any) => c?.id ?? null;
  const belongs = (c: any) => c.projectRoot === input.root;
  const out = {
    active: ids(storage.listActive()), terminal: ids(storage.listRecentTerminal(input.limit, input.failed)), unreported: ids(storage.listUnreportedDeliveries()),
    revive: ids(storage.listAwaitingAutoRevive()),
    finds: [undefined, belongs].map((b) => [one(storage.findLatestRevivable(input.chat, b)), one(storage.findParkedForChat(input.chat, b)),
      one(storage.findAwaitingApproval(input.chat, b)), one(storage.findActiveForChat(input.chat, b)), storage.hasActiveForChat(input.chat, b)]),
    moved: storage.followRequester(input.from as never),
    after: raw(storage).prepare("SELECT id, chat_id FROM campaigns ORDER BY id").all(),
  };
  storage.close();
  return out;
}));

// ---- acceptance files -----------------------------------------------------------------------------
const PATHS = ["Assets/StradaAcceptance/M1/A.cs", "Assets/StradaAcceptance/B.cs", "Assets/StradaAcceptance", "Assets/StradaAcceptance/../x", "Assets/StradaAcceptance//x", "x/A.cs", "Assets\\StradaAcceptance\\A.cs", "Assets/StradaAcceptance/\"é\u0001", "Assets/StradaAcceptance/.", "Assets/StradaAcceptance/.x"];
const writer = () => ({ provider: "p", model: pick(["m", words(2).replace("\ud800", "")]), independence: pick(["different-model", "same-model"]) });
const file = () => {
  const source = words(12);
  return {
    milestoneId: pick(["m1", "m2"]), path: pick([...PATHS, PATHS[0]!, PATHS[0]!, PATHS[1]!]), sha256: chance(6) ? "0".repeat(64) : sha(Buffer.from(source, "utf8")), source,
    writer: writer(), revisions: int(3),
    tests: many(2, () => ({ rid: "r", testName: "t", bodySha: "b", ...(chance(2) ? { constructs: ["c"] } : {}), ...(chance(3) ? { writer: writer() } : {}) })),
  };
};
const attempt = (run: () => unknown) => { try { return { ok: run() ?? null }; } catch (e) { return { err: String((e as Error).message) }; } };
const TAMPER = [
  null, null, "UPDATE campaign_acceptance SET source = CAST('tampered' AS BLOB)", "UPDATE campaign_acceptance SET meta_json = '{\"writer\":'",
  "UPDATE campaign_acceptance SET meta_json = '{\"writer\":{\"provider\":\"p\",\"model\":\"m\",\"independence\":\"x\"},\"revisions\":1,\"tests\":[]}'",
  "UPDATE campaign_acceptance SET meta_json = '{\"writer\":{\"provider\":\"p\",\"model\":\"m\",\"independence\":\"same-model\"},\"revisions\":1e999,\"tests\":[]}'",
  "UPDATE campaign_acceptance SET meta_json = '{\"writer\":{\"provider\":\"p\",\"model\":\"m\",\"independence\":\"same-model\"},\"revisions\":1,\"tests\":[{\"rid\":\"r\",\"testName\":\"t\"}]}'",
  "UPDATE campaign_acceptance SET source = CAST(source AS TEXT)",
];
times(60, () => call("acceptance", { files: many(4, () => [pick(["c1", "c2"]), file()] as const), tamper: pick(TAMPER), milestone: pick([null, "m1"]) }, (input) => {
  const storage = new CampaignStorage(dbPath());
  const puts = input.files.map(([campaign, f], i) => attempt(() => storage.putAcceptance(campaign, f as never, 100 + i)));
  if (input.tamper) raw(storage).exec(input.tamper);
  const out = { puts, listed: attempt(() => storage.listAcceptance("c1", input.milestone ?? undefined)) };
  storage.close();
  return out;
}));

// ---- assumptions ----------------------------------------------------------------------------------
times(30, () => call("assumption", { entries: many(6, () => ({ campaignId: pick(["c1", "c2"]), ...(chance(2) ? { milestoneId: pick(["m1", ""]) } : {}), atMs: int(5), kind: pick(["art", "scope"]), what: pick(["a", "b", words(2)]), value: pick(["v", "w"]), why: words(), source: "s" })) }, (input) => {
  const storage = new CampaignStorage(dbPath());
  input.entries.forEach((e) => storage.recordAssumption(e as never));
  const out = storage.listAssumptions("c1");
  storage.close();
  return out;
}));

// ---- older files ----------------------------------------------------------------------------------
const BASE = "id TEXT PRIMARY KEY, chat_id TEXT NOT NULL, channel_type TEXT NOT NULL, user_id TEXT NOT NULL, conversation_id TEXT, project_root TEXT NOT NULL, state TEXT NOT NULL, idea_text TEXT, gdd_path TEXT, gdd_text TEXT, draft_task_id TEXT, draft_attempts INTEGER NOT NULL DEFAULT 0, milestones_json TEXT NOT NULL DEFAULT '[]', current_milestone INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_error TEXT";
const ADDED = ["auto_revive_at INTEGER", "coverage_audit_note TEXT", "delivery_reported INTEGER NOT NULL DEFAULT 0", "requirements_json TEXT", "verified_sessions TEXT"];
times(24, () => call("open", { added: ADDED.filter(() => chance(2)), states: many(3, () => pick(["done", "executing", "failed"])), readOnly: chance(3) }, (input) => {
  const path = dbPath();
  new CampaignStorage(path).close();
  const db = new Database(path);
  db.exec("DROP TABLE campaigns; DROP TABLE campaign_acceptance; DROP TABLE campaign_judgements; DROP TABLE campaign_assumptions;");
  db.exec(`CREATE TABLE campaigns (${[BASE, ...input.added].join(", ")})`);
  input.states.forEach((state, i) => db.prepare("INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, created_at, updated_at) VALUES (?, 'c', 'web', 'u', '/p', ?, 1, ?)").run(`c${i}`, state, i));
  db.close();
  const storage = new CampaignStorage(path, { readOnly: input.readOnly });
  const out = {
    columns: (raw(storage).prepare("PRAGMA table_info(campaigns)").all() as any[]).map((c) => c.name),
    reported: storage.listUnreportedDeliveries === undefined ? [] : attempt(() => storage.listUnreportedDeliveries().map((c) => [c.id, c.deliveryReported])),
    got: input.states.map((_, i) => flags(storage.get(`c${i}`))),
    acceptance: attempt(() => storage.listAcceptance("c0")),
    judgements: attempt(() => storage.listJudgements("c0")),
    assumptions: attempt(() => storage.listAssumptions("c0")),
    save: attempt(() => storage.save(storage.get("c0") ?? ({ id: "n", chatId: "c", channelType: "web", userId: "u", projectRoot: "/p", state: "planning", draftAttempts: 0, milestones: [], currentMilestone: 0, createdAt: 1, updatedAt: 1 } as never))),
  };
  storage.close();
  return out;
}));

rmSync(root, { recursive: true, force: true });
record.write();
