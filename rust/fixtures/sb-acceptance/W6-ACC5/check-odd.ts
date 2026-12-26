// A second reader's cases for W6-ACC5: numbers that are none, parts that are absent, stored
// documents and rows of other shapes, and a project on disk. Everything is invented.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import { largestDeadlineThatFits, planSessionBatch } from "../../../../src/campaign/batch-plan.js";
import { assessSceneHygiene, renderSceneHygiene } from "../../../../src/campaign/scene-hygiene.js";
import { buildCampaignStatus, formatCampaignStatus, formatDuration, formatGuardianStatus, formatMeasurement, isRevivable } from "../../../../src/campaign/campaign-status.js";
import { buildBuildStatus } from "../../../../src/campaign/build-status.js";
import { DeliveryPackageStore, assembleDeliveryPackage, collectFalseGreens, gatherDeliveryPackageFacts, renderDeliveryPackage } from "../../../../src/campaign/delivery-package.js";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC5/check");
const NOW = 1_800_000_000_000;
pin({ now: NOW, seed: 1 });
let n = 0;
const call = (op: string, input: any, run: (i: any) => unknown) => record.case(`${op} ${n++}`, op, input, () => run(structuredClone(input)));
const root = mkdtempSync(join(tmpdir(), "w6a5c-"));

// ---- batch plan: numbers that are none, fractions, a catalogue nobody could play -------------------
const ODD = [NaN, Infinity, -Infinity, -0, 0.4, 1.9, 1e21];
for (const x of ODD) {
  for (const key of ["catalogue", "roundSeconds", "deadlineSeconds", "bootSeconds"]) {
    if (key === "catalogue" && x === 1e21) continue;
    call("plan", { played: [1, NaN, 2.5, -0], catalogue: 3, [key]: x }, (i) => planSessionBatch(i));
    call("plan", { played: [], deadlineSeconds: 2700, [key]: x }, (i) => planSessionBatch(i));
  }
  call("largest", { boot: x }, (i) => largestDeadlineThatFits(i.boot));
  call("largest", { boot: 1, budget: x }, (i) => largestDeadlineThatFits(i.boot, i.budget));
}
call("plan", { catalogue: 13, played: Array.from({ length: 12 }, (_, i) => i + 1), deadlineSeconds: -5 }, (i) => planSessionBatch(i));
call("plan", { catalogue: 13, played: [13, 12, 1, 1], deadlineSeconds: 200 }, (i) => planSessionBatch(i));

// ---- facts -----------------------------------------------------------------------------------------
const base = (more: object = {}) => ({ id: "c_a", chatId: "h", channelType: "web", userId: "u", projectRoot: "/p", state: "done", draftAttempts: 0, milestones: [] as object[], currentMilestone: 0, createdAt: 1, updatedAt: 2, ...more });
const m = (more: object = {}) => ({ id: "m1", title: "Dock", prompt: "p", status: "green", attempts: 1, ...more });
const lone = "\ud83d";
const built = (more: object) => m({ buildVerdict: { ran: true, ok: true, ...more } });
const MILESTONES: object[][] = [
  [],
  [m({ compileVerdict: { ran: true, ok: true }, testVerdict: "", testVerdictUnfiltered: false })],
  [m({ compileVerdict: { ran: true, ok: false, errors: 0 }, testVerdict: "3 passed", testVerdictUnfiltered: true })],
  [m({ title: "", id: "", coverageGap: "", coverageClosed: true, coverageClosedRevision: "abcdefg😀h", status: "failed" })],
  [m({ title: lone, status: "running", startedAtMs: 0, timeBoxEscalations: 0.5, structureRefused: true, structureFindings: [] })],
  [m({ structureRefused: true, structureFindings: ["", "b"], sceneHygieneUnresolved: "" }), m({ id: "m2", status: "pending" })],
  [built({ sizeBytes: 1e30, durationMs: -400, artifactPath: "/P/GAME.APP" })],
  [built({ sizeBytes: 78_643.2, durationMs: 0.4, reasons: ["also asks for x"], unbuiltTargets: [] })],
  [built({ ok: false, reasons: ["", lone], detail: "d" })],
  [m({ buildVerdict: { ran: true, detail: "" } })],
  [m({ gddClaims: ["a: MET — ", "b: NOT MET —", "c: NOT MET — \u2028", lone + ": NOT MEASURED — "] }), m({ id: "m1", gddClaims: [] })],
  [m({ playthroughVerdict: { found: true, ok: true, sessions: [], frames: { count: 0, flat: 0, maxMotionShare: 0 }, actions: 0, outcome: "Won" } })],
  [m({ playthroughVerdict: { found: true, reasons: [] }, playerPlaythrough: { found: false, missing: "", stale: false } })],
  [m({ playthroughVerdict: { found: true, ok: true, scenarios: [] } })],
  [m({ playthroughVerdict: { found: true, ok: true, scenarios: [{ id: "swim", status: "reached" }] } })],
  [m({ playthroughVerdict: { found: true, ok: true, scenarios: [{ id: "swim", status: "not-measured" }] } })],
  [m({ playthroughVerdict: { found: true, ok: true, scenarios: [{ id: "swim", status: "refused" }, { id: "win", status: "not-measured" }, { id: "win", status: "reached" }] } })],
  [m({ playthroughVerdict: { found: true, ok: true, scenarios: [...Array.from({ length: 6 }, () => ({ id: "swim", status: "not-measured" })), { status: "odd" }] } })],
  [m({ parked: { atMs: 1, reasons: [{ reasonClass: "red", code: "terminal", detail: "   " }], queued: [] }, scopeVerdict: { green: true, basis: "vacuous", revision: "", reasons: [], atMs: 1, mode: "on" } })],
  [m({ deviceRuns: [{ platform: "ios", artifactPath: "a", status: "not-tried", detail: "" }], deliveryProofsMissing: [""], testFailures: ["", ""] })],
  [m({ compileVerdict: { refused: "OLD", ok: true, extra: [1], ran: true, "7": 1 }, placeholderArtAtStart: { placeholders: 1.5, more: null, sprites: -1 } })],
  Array.from({ length: 41 }, (_, i) => m({ id: `m${i}`, title: `t${i}`, status: i % 2 ? "green" : "failed", testFailures: ["x"] })),
];
const CAMPAIGNS = MILESTONES.map((milestones, i) => base({
  milestones, currentMilestone: i % 3 === 0 ? -0 : milestones.length - 1,
  ...(i % 4 === 0 ? { deliveryRoundsTotal: 1.5, coverageAuditNote: "", gddPath: "", lastError: lone, state: "failed" } : {}),
  ...(i % 5 === 0 ? { planCoverage: { covered: 0, total: -1, uncovered: ["", lone], excluded: ["  "], minMilestones: 0.1, maxMilestones: 1e21 }, pendingCoverageGaps: ["", " \u00a0"] } : {}),
  ...(i % 6 === 0 ? { independentReview: { ok: false, model: "", text: "", ms: 0, error: "\t" }, autoReviveAt: NaN } : {}),
}));
const FACTS: object[] = [
  { now: 0 },
  { diff: { commits: [], filesChanged: NaN, insertions: NaN, deletions: -0 }, spend: { usd: NaN } },
  { diff: { commits: [{ sha: "", subject: "" }], filesChanged: 1, insertions: 1e21 }, spend: { durationMs: NaN } },
  { diff: { unreadable: false, note: "", commits: [{ sha: "abcdefghijk😀", subject: lone }], filesChanged: 1.5, insertions: 0, deletions: 0, attribution: "campaign", command: "" }, spend: { usd: -0, durationMs: -1 } },
  { artifact: { onDisk: false }, howToRun: { path: "" }, recording: { path: "" }, spend: {} },
  { artifact: { onDisk: true, note: "", sha256: "" }, howToRun: { note: "" }, recording: { note: "" }, spend: { usdNote: "", durationNote: "", source: "" } },
  { spend: { usd: Infinity, durationMs: 1e300 }, receipts: [], receiptsNote: "" },
];
CAMPAIGNS.forEach((campaign, i) => {
  for (const facts of [FACTS[i % FACTS.length]!, FACTS[(i + 3) % FACTS.length]!]) {
    call("assemble", { now: 5, ...facts, campaign }, (f) => {
      const pkg = assembleDeliveryPackage(f);
      return { document: JSON.stringify(pkg), rendered: renderDeliveryPackage(pkg), greens: collectFalseGreens(f) };
    });
  }
  call("status", { campaign, tasks: [], known: true, attempts: i % 2 ? NaN : 2, box: i % 3 ? 1000.5 : -0, now: i % 7 === 0 ? NaN : NOW, ...(i % 2 ? { scopeGate: { mode: "off", writer: "", runner: true } } : {}) }, (s) => {
    const calls: string[] = [];
    const snapshot = buildCampaignStatus(s.campaign, {
      maxMilestoneAttempts: s.attempts, milestoneTimeBoxMs: s.box,
      getTask: (id) => { calls.push(`get ${id}`); return undefined; },
      listTasks: (chat) => { calls.push(`list ${chat}`); return s.tasks; },
      ...(s.scopeGate === undefined ? {} : { scopeGate: s.scopeGate }),
    });
    return { snapshot: JSON.stringify(snapshot), rendered: formatCampaignStatus(snapshot, s.now), calls, revivable: isRevivable(s.campaign) };
  });
});
for (const ms of [NaN, Infinity, -Infinity, 0.9, 59_999.9, 86_399_999.9, 1e25]) call("duration", { ms }, (i) => formatDuration(i.ms));
const guardian = { projectRoot: "/p", lastVerdict: "red", lastCheckedAt: 1.5, lastErrorCount: 0, lastDetail: lone, fixTaskStartedAt: NaN, fixTaskId: "t", fixAttempts: 0, maxFixAttempts: 3, bestErrorCount: 0, attemptsWithoutProgress: 0, escalated: true, blindStreak: 0, nextVerifyAt: NaN, lastPlayVerdict: "failed", lastPlayDetail: "x".repeat(299) + "😀", lastPlayedAt: 0.1, playFixAttempts: 0.5 };
call("guardian", { g: guardian, now: NOW }, (i) => formatGuardianStatus(i.g, i.now));
call("guardian", { g: { ...guardian, lastVerdict: "blind", lastDetail: "" }, now: NaN }, (i) => formatGuardianStatus(i.g, i.now));

// ---- gather: clocks that are no date, histories of other shapes ------------------------------------
const sha = "ab12".repeat(10);
const SOURCES: object[] = [
  {}, { git: [{ ok: "" }] }, { git: [{ ok: `${sha}\t\n` }, { ok: "" }, { err: "x" }] },
  { git: [{ ok: `${sha}\r\n\t${sha}\tone\ttwo\r\n` }, { ok: "a\r\na\n b/c d \n" }, { ok: "" }] },
  { ownedCommits: ["ABCDEF0", "abcdef", "ABCDEF0\n"], git: [{ ok: " \n" }, { ok: "" }, { ok: "" }] },
  { ownedCommits: [sha, "1234567"], git: [{ err: "gone" }, { ok: "1234567" }, { err: "no" }, { err: "no" }] },
  { ownedCommits: [sha], git: [{ err: "gone" }] },
  { sizes: { "/P/GAME.APP": 0 }, frame: { path: "f.png", reason: "r" }, spend: { totalUsd: NaN, entries: NaN } },
  { sizes: {}, frame: { path: "" }, howToRunPath: "", howToRunNote: "", artifactSha256: "", ledgerNote: "", ledgerRows: [], spend: { totalUsd: -0, entries: 0.5 } },
];
const CLOCKS = [{}, { createdAt: NaN }, { createdAt: 9e15, updatedAt: Infinity }, { createdAt: -1.5, updatedAt: -9 }];
SOURCES.forEach((sources, i) => CLOCKS.forEach((clock, j) => {
  const campaign = base({ milestones: MILESTONES[(i * 4 + j) % 10], ...clock });
  call("gather", { campaign, sources: { projectRoot: "/p/é", now: 5, ...sources } }, (g) => {
    const calls: string[] = [];
    const s = g.sources;
    let next = 0;
    const out = gatherDeliveryPackageFacts(g.campaign, {
      ...s,
      git: s.git && ((args: readonly string[]) => {
        calls.push(`git ${args.join(" ")}`);
        const reply = s.git[next++] ?? { err: "no more replies" };
        if (reply.err !== undefined) throw new Error(reply.err);
        return reply.ok;
      }),
      statSize: s.sizes && ((p: string) => { calls.push(`stat ${p}`); return s.sizes[p]; }),
      selectFrame: s.frame && ((r: string, since: number) => { calls.push(`frame ${r} ${since}`); return s.frame; }),
    });
    const pkg = assembleDeliveryPackage(out);
    const sortedDeep = (v: any): any => (Array.isArray(v) ? v.map(sortedDeep) : v !== null && typeof v === "object" ? Object.fromEntries(Object.entries(v).filter(([, x]) => x !== undefined).sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, x]) => [k, sortedDeep(x)])) : v);
    const { campaign: _, ...rest } = out;
    return { facts: sortedDeep(rest), document: JSON.stringify(pkg), calls };
  });
}));

// ---- the store and the renderer over stored rows of other shapes -----------------------------------
const stored = (more: object) => JSON.stringify({ schemaVersion: 1, campaignId: "c_a", title: "T", completeness: { of: 1, present: 1, failed: 0, missing: 0, notMeasured: 0 }, pieces: [], falseGreens: [], receipts: [], ...more });
const p = (more: object) => stored({ pieces: [{ state: "present", title: "t", summary: "s", source: "o", ...more }] });
const DOCUMENTS = [
  stored({}), stored({ title: undefined }), stored({ title: null, receiptsNote: 0 }), stored({ title: [1, null, ["é😀"]], receiptsNote: { a: 1 } }), stored({ title: { toString: 1 } }),
  stored({ completeness: undefined }), stored({ completeness: null }), stored({ completeness: 5 }), stored({ completeness: "abc" }), stored({ completeness: [] }),
  stored({ pieces: [null] }), stored({ pieces: [7, "x", [], true] }),
  p({ state: "odd" }), p({ state: ["present"] }), p({ state: null }), p({ state: [["failed"]] }),
  p({ locators: null, missing: null, itemsOmitted: "2" }), p({ itemsOmitted: -1 }), p({ itemsOmitted: [] }), p({ itemsOmitted: false }),
  p({ locators: {} }), p({ locators: 5 }), p({ locators: "" }), p({ locators: "ab" }), p({ locators: true }), p({ locators: [null] }), p({ locators: [{}, 3] }),
  p({ missing: {} }), p({ missing: 0 }), p({ missing: "a😀" }), p({ missing: lone }), p({ missing: false }), p({ missing: [null, { a: 1 }, [1, 2]] }),
  stored({ falseGreens: undefined }), stored({ falseGreens: null }), stored({ falseGreens: 4 }), stored({ falseGreens: "" }), stored({ falseGreens: "a😀" }), stored({ falseGreens: {} }),
  stored({ falseGreens: { length: 2 } }), stored({ falseGreens: { length: "0" } }), stored({ falseGreens: { length: "1" } }), stored({ falseGreens: { length: [3] } }), stored({ falseGreens: { length: null } }), stored({ falseGreens: { length: { a: 1 } } }),
  stored({ falseGreens: { length: { valueOf: 1 } } }), stored({ falseGreens: { length: { toString: 1 } } }), stored({ falseGreens: { length: true } }),
  stored({ falseGreens: [null] }), stored({ falseGreens: [{ claim: 1 }], falseGreensOmitted: "x" }), stored({ falseGreens: [], falseGreensOmitted: 3 }),
  stored({ receipts: undefined }), stored({ receipts: null, receiptsNote: "n" }), stored({ receipts: "" , receiptsNote: "n" }), stored({ receipts: "ab" }), stored({ receipts: { length: 1 } }), stored({ receipts: { length: 0 }, receiptsNote: "n" }), stored({ receipts: 5, receiptsNote: true }),
  stored({ receipts: [null, 1, { a: 1 }, ["b", null]] }),
];
let dbs = 0;
const withStore = (json: string | undefined, sql: readonly string[], ops: readonly any[]) => {
  const path = join(root, `d${dbs++}`, "p.db");
  const store = new DeliveryPackageStore(path);
  const pkg = assembleDeliveryPackage({ campaign: base() as never, now: 1 });
  store.put(pkg, 1);
  const db = new Database(path);
  if (json !== undefined) db.prepare("UPDATE delivery_packages SET document_json = ?").run(json);
  for (const s of sql) db.exec(s);
  db.close();
  const read = (f: () => unknown) => {
    try { return f(); } catch (error) { return `threw ${(error as Error).message}`; }
  };
  const out = ops.map((o) => read(() => {
    switch (o.op) {
      case "render": { const x = store.latest("c_a"); return x === undefined ? "none" : renderDeliveryPackage(x.package); }
      case "latest": return JSON.stringify(store.latest("c_a") ?? null);
      case "get": return JSON.stringify(store.get("c_a", o.revision) ?? null);
      case "history": return JSON.stringify(store.history(o.id ?? "c_a", o.limit));
      case "index": return JSON.stringify(store.index(o.limit));
      default: return JSON.stringify(store.put(assembleDeliveryPackage({ campaign: base(o.changed ? { state: "failed" } : {}) as never, now: 2 }), o.now));
    }
  }));
  store.close();
  return out;
};
for (const json of DOCUMENTS) call("rows", { json, sql: [], ops: [{ op: "render" }, { op: "put", now: 4 }] }, (i) => withStore(i.json, i.sql, i.ops));
const all = [{ op: "render" }, { op: "latest" }, { op: "history" }, { op: "index" }, { op: "put", now: 3 }, { op: "put", now: 4, changed: true }, { op: "history" }];
const set = (what: string) => `UPDATE delivery_packages SET ${what}`;
const ROWS: string[][] = [
  [set("task_id = 5")], [set("task_id = 1.5, title = 7")], [set("present = 'x', failed = '12abc', missing = 2.5, not_measured = ' 0x1f ', piece_count = ''")],
  [set("document_json = CAST(document_json AS BLOB)")], [set("title = x'c3a9', campaign_state = x'ff41', task_id = x''")], [set("present = x'3132', failed = x'', missing = x'78'")],
  [set("document_json = x'ff'")], [set("document_json = '\u00a0' || document_json")], [set("document_json = ' ' || document_json || char(10)")], [set("document_json = document_json || char(0)")],
  [set("revision = 9007199254740993")], [set("revision = 2.5")], [set("revision = -3")], [set("stored_at = 1e300")], [set("document_sha256 = 'x'")], [set("campaign_id = 'C_A'")],
  ["DROP TABLE delivery_packages"], ["ALTER TABLE delivery_packages DROP COLUMN task_id"],
];
for (const sql of ROWS) call("rows", { sql, ops: all }, (i) => withStore(i.json, i.sql, i.ops));
call("rows", { sql: [], ops: [
  ...[0, 1.5, -1, NaN, Infinity, 1e300].flatMap((limit) => [{ op: "history", limit }, { op: "index", limit }]),
  ...[NaN, 1.0, -0, Infinity].map((revision) => ({ op: "get", revision })),
  ...[NaN, Infinity, 1e300, -0.5].map((now) => ({ op: "put", now, changed: true })), { op: "index" }, { op: "history", id: "" },
] }, (i) => withStore(i.json, i.sql, i.ops));

// ---- a project on disk: the default reader, and the default measurer -------------------------------
const settings = (...paths: string[]) => paths.map((path) => `  - enabled: 1\n    path: ${path}\n`).join("");
const DISKS: Record<string, string | null>[] = [
  {}, { "ProjectSettings/EditorBuildSettings.asset": null }, { "ProjectSettings/EditorBuildSettings.asset": "" },
  { "ProjectSettings/EditorBuildSettings.asset": settings("Assets/A.unity", "Assets/Gone.unity", "Assets/Dir.unity", "Assets/Bom.unity"), "Assets/A.unity": "GameObject:\nGameObject:\n", "Assets/Dir.unity": null, "Assets/Bom.unity": "\ufeffGameObject:\nGameObject:\n" },
  { "ProjectSettings/EditorBuildSettings.asset": settings("Assets/A.unity", "Assets/A.unity", "../out.unity", "/Assets/A.unity"), "Assets/A.unity": "GameObject:\rPrefabInstance:\u2029GameObject:" },
  { "ProjectSettings/EditorBuildSettings.asset": "enabled: 1 path: x\nenabled:\n1\n\n path:\n Assets/B.unity \nenabled: 1\npath: \nenabled: 10\npath: C\n", "Assets/B.unity": "GameObject:" },
  { "ProjectSettings/EditorBuildSettings.asset": settings("Assets/", "Assets/x/..", ".unity", "Assets/.unity"), "Assets/.unity": "GameObject:" },
];
let disks = 0;
const disk = (files: Record<string, string | null>) => {
  const at = join(root, `p${disks++}`);
  mkdirSync(at);
  for (const [name, text] of Object.entries(files)) {
    if (text === null) mkdirSync(join(at, name), { recursive: true });
    else { mkdirSync(dirname(join(at, name)), { recursive: true }); writeFileSync(join(at, name), text); }
  }
  return at;
};
for (const files of DISKS) {
  call("disk", { files }, (i) => {
    const at = disk(i.files);
    return renderSceneHygiene(assessSceneHygiene(at)).replaceAll(at, "<root>");
  });
  const input = { files };
  await record.caseAsync(`walk ${n++}`, "walk", input, async () => {
    const at = disk(input.files);
    const status = await buildBuildStatus({ campaign: undefined, guardian: undefined, projectRoot: at, measure: true, now: 5.5 });
    return JSON.stringify(status).replaceAll(at, "<root>");
  });
}
call("measure", { report: { measured: true, shippedScenes: [{ scene: "" }], shippedRenderers: 0, shippedWorldRenderers: 0, shippedProjectRefs: 0, shippedBuiltInRefs: 0, shippedMeshRenderers: 0, shippedSpriteRenderers: 0, artInventory: { prefabs: 0, models: 0, sprites: 0, placeholderSprites: 0, audio: 0, duplicateAudio: 0, shortAudio: 0 }, unboundPrefabs: [], unboundModels: [], unboundSprites: [], boundPlaceholderSprites: 0, primitiveScripts: [], primitiveCallSites: 3, refusal: "\u0085", incomplete: ["\u180e", "\ufeff"] }, root: "`", now: NaN }, (i) => formatMeasurement(i.report, i.root, i.now));
rmSync(root, { recursive: true, force: true });
record.write();
