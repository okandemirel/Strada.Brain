// The checker's cases for campaign-storage.ts: odd JSON under keys the port does read, milestones and
// rows removed, moved and added after a load, stored verdicts whose columns were damaged, ties.
// Everything is invented. SB_SEED draws other inputs, and twelve times as many.
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type Database from "better-sqlite3";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { buildLedger, reownLedger, rereadLedger } from "../../../../src/campaign/requirement-ledger.js";
import { applyWaiver } from "../../../../src/campaign/scope-report.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC4 (storage, checker)");
const rand = random(Number(process.env.SB_SEED ?? 60221));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const sha = (s: string) => createHash("sha256").update(Buffer.from(s, "utf8")).digest("hex");
const times = (n: number) => n * (process.env.SB_SEED === undefined ? 1 : 12);
const root = mkdtempSync(join(tmpdir(), "w6a4c-"));
let files = 0;
const open = () => new CampaignStorage(join(root, `d${files++}`, "c.db"));
const raw = (s: CampaignStorage) => (s as unknown as { db: Database.Database }).db;
const insert = (s: CampaignStorage, table: string, values: Record<string, unknown>) => {
  const keys = Object.keys(values);
  raw(s).prepare(`INSERT INTO ${table} (${keys.join(", ")}) VALUES (${keys.map(() => "?").join(", ")})`).run(...keys.map((k) => values[k]));
};
const stored = (s: CampaignStorage) => raw(s).prepare("SELECT * FROM campaigns WHERE id = 'c1'").get();

// A value of the wrong kind, written as JSON text so that a number no double holds stays as typed.
const ODD = ["null", "true", "false", "0", "-0", "1.50", "1e999", "1E2", "9007199254740993", "\"\"", "\"2\"", "\"\\ud800\"", "\"😀İ\"", "[]", "{}", "[null]", "[[]]", "[1,\"a\"]", "{\"__proto__\":{\"a\":1}}", "{\"b\":1,\"2\":0,\"1\":0}", "{\"found\":true}", "{\"rid\":\"r1\"}"];
/** `value` with `count` of its parts replaced by odd JSON, some keys moved and some written twice. */
function damage(value: unknown, count: number, keep: (path: string) => boolean): string {
  const paths: string[] = [];
  const walk = (v: unknown, path: string) => {
    if (path !== "" && keep(path)) paths.push(path);
    if (v !== null && typeof v === "object") for (const [k, x] of Object.entries(v)) walk(x, `${path}/${k}`);
  };
  walk(value, "");
  const odd = new Map(Array.from({ length: paths.length === 0 ? 0 : count }, () => [pick(paths), pick(ODD)] as const));
  const write = (v: unknown, path: string): string => {
    const hit = odd.get(path);
    if (hit !== undefined) return hit;
    if (Array.isArray(v)) return `[${v.map((x, i) => write(x, `${path}/${i}`)).join(",")}]`;
    if (v !== null && typeof v === "object") {
      const parts = Object.entries(v).map(([k, x]) => `${JSON.stringify(k)}:${write(x, `${path}/${k}`)}`);
      if (chance(3)) parts.reverse();
      if (chance(6)) parts.push(`"7":${pick(ODD)}`);
      if (chance(12) && parts.length > 0) parts.push(pick(parts));
      return `{${parts.join(pick([",", ", "]))}}`;
    }
    return JSON.stringify(v);
  };
  return write(value, "");
}

const reason = { reasonClass: "red", code: "row-failing", detail: "d", rid: "r1", path: "p", terminal: "error" };
const playthrough = {
  found: true, stale: false, unreadable: false, bytesSha256: "00", ok: true, reasons: ["r"], outcome: "Won", autoStarted: true, actions: 3, session: 1, scene: "S", missing: "m",
  sessionCount: 2, sessions: [{ index: 1, outcome: "Won", actions: 2, seconds: 3, reachedOutcome: true, identityVerified: true, requestedIndex: 1, identitySource: "active-session", observedIndex: 0, contentFingerprint: "f" }],
  runtime: { renderers: 1, worldRenderers: 1, spriteRenderers: 1, meshRenderers: 0, canvases: 1, particleSystems: 0, audioSources: 0, audioPlaying: 0, sprites: ["a"], meshes: ["b"], primitiveMeshes: 0 },
  frames: { count: 4, flat: 0, maxMotionShare: 0.5 }, perf: { medium: "player", bootSeconds: 1, playSeconds: 2, playFrames: 3, avgFps: 60, worstFrameMs: 20 }, measuredAt: "now",
  scenarios: [{ id: "win", passed: true, detail: "x" }], allowanceNote: "n",
};
const build = { ran: true, ok: true, reasons: [], target: "Android", artifactPath: "/a", durationMs: 1, scenes: 1, sizeBytes: 1, detail: "d", measuredAt: "now", artifacts: [{ target: "Android", artifactPath: "/a" }], phoneBuild: { outcome: "built", platform: "android", detail: "d" } };
const milestone = (i: number) => ({
  id: `m${i}`, title: `Pier ${i}`, prompt: "p", status: "running", attempts: 1, coverageGap: "g", fromAudit: true,
  playerRunsByTarget: [{ target: "Android", artifactPath: "/a", ok: true, detail: "d", evidence: playthrough }],
  coverageClosed: true, coverageClosedRevision: "r", coverageJudgedAtMs: 4, deliveryFailureKinds: ["k"], coveredSections: ["S"], deliverables: ["d"], taskId: "t1", taskIds: ["t0", "t1"],
  resultExcerpt: "x", commitNote: "c", commits: ["a", "b"], capabilityGap: "g", testVerdict: "v", testVerdictUnfiltered: true, testRunSource: "nunit", suiteRunMissing: "s", testFailures: ["T"], testFailuresOmitted: 2,
  reconcileDeferred: true, reconcileDeferredSince: 5, visualEvidenceBounced: true, placeholderArtAtStart: { sprites: 1, placeholders: 0 }, artBounced: true, visualGateArmed: true,
  compileVerdict: { ok: true, ran: true, errors: 0, detail: "d", refused: "r" }, buildVerdict: build, projectBuildTarget: "Android", assetSourcingBlind: "b", assetSourcingBlindTold: true, visualEvidence: "observed",
  noWorkBounced: true, prosOnlyBounced: true, deliveryVerificationBounced: true, deliveryVerificationBounces: 1, deliveryProofsMissing: ["p"], sceneHygieneBounces: 1, sceneHygieneUnresolved: "u",
  playthroughVerdict: playthrough, deviceRuns: [{ platform: "android", status: "ran", ok: true, detail: "d", reasons: ["r"], crashLines: [], exceptionLines: [], target: { kind: "emulator", name: "n", id: "i" } }],
  visualAcceptance: { status: "checked", detail: "d", matches: true, framePath: "/f", provider: "p", unresolved: true, bounces: 1 },
  scopeVerdict: { green: false, state: "red", basis: "proven", revision: "r", reasons: [reason], caveats: ["c"], atMs: 5, mode: "shadow" },
  parked: { atMs: 1, reasons: [reason], queued: ["r2"], note: "n" }, judgementBasis: "typed", requirementIds: ["r1"], promptedRequirementIds: ["r1"],
  budgetWait: { clock: 1, taskId: "t", seenAt: 2, waitedMs: 3 }, writerRepairs: { compile: 1, rebinds: 0, disputes: 0 }, scopeBounces: 1, startedAtMs: 9,
});
const row = (i: number) => ({
  rid: `r${i}`, encoded: `e${i}`, label: `G-0${i}`, text: `t${i}`, section: "S", sectionNumber: "1.2", line: 1, span: { start: 0, end: 1 }, kind: "rule", bounds: { kind: "range", lo: 1, hi: 2, loExclusive: true, hiExclusive: false, unit: "s" },
  source: "extracted", owner: "m1", ownership: [{ milestoneId: "m1", reason: "covered-section", detail: "S", atMs: 1 }], status: "open", excludedBecause: "x", waiver: { userId: "u", atMs: 1, reason: "w" },
  checks: [{ kind: "test", testName: "T", path: "p", bodySha: "b", constructs: ["c"], supersededAtMs: 1, weak: "w" }, { kind: "scenario", requirement: "q" }, { kind: "claim", claimKind: "fps" }],
  last: { revision: "r", runId: "x", atMs: 1, outcome: "pass", detail: "d", compiledBefore: true, checkSha: "s", passedWith: "p" }, gddSha256: "s", gddRevision: 1,
});
const ledger = (n: number) => ({ version: 1, gddSha256: "s", gddRevision: 1, extractedAtMs: 2, rows: Array.from({ length: n }, (_, i) => row(i)), overflow: { count: 0, sections: [] }, numberingGaps: [{ series: "G", missing: ["G-9"], detail: "d" }], llmAdded: 0, modelPassRevision: 1 });
const columns = (milestones: string, requirements: string) => ({
  id: "c1", chat_id: "chat", channel_type: "web", user_id: "u", project_root: "/p", state: "executing", draft_attempts: 0, milestones_json: milestones, current_milestone: 0, created_at: 1, updated_at: 2, requirements_json: requirements,
});
const flags = (c: any) => ({
  checkFaults: c.checkFaults ?? null, requirementsUnreadable: c.requirementsUnreadable ?? false,
  coverageQueueUnreadable: c.coverageQueueUnreadable ?? false, deliveryReported: c.deliveryReported, startedFrom: c.startedFrom ?? null,
});

// Any part of a ledger may be the odd one: which ledgers read, which are kept as unreadable.
for (let i = 0; i < times(30); i++) {
  const input = columns(damage([milestone(1), milestone(2)], int(6), () => true), damage(ledger(2), 1 + int(2), () => true));
  record.case(`row ${i}`, "row", input, () => {
    const [first, second] = [open(), open()];
    insert(first, "campaigns", input);
    const loaded = first.get("c1")!;
    second.save(loaded);
    first.save(loaded);
    const out = { flags: flags(loaded), fresh: stored(second), over: stored(first) };
    first.close(); second.close();
    return out;
  });
}

// Changes after a load that read. The ids and what the ledger is checked for stay whole.
const reads = (text: string) => {
  const s = open();
  insert(s, "campaigns", columns("[]", text));
  const c = s.get("c1");
  s.close();
  return c?.requirements !== undefined;
};
const mild = (n: number): string => {
  for (;;) {
    const text = damage(ledger(n), 1 + int(5), (p) => !/^\/rows(\/\d+(\/(rid|status))?)?$/.test(p));
    if (reads(text)) return text;
  }
};
for (let i = 0; i < times(30); i++) {
  const milestones = damage([milestone(1), milestone(2), milestone(3)].slice(0, 1 + int(3)), int(9), (p) => !/^\/\d+(\/(id|status))?$/.test(p));
  // A verdict that is no object reads as none in the port: removing it changes nothing there (see the record).
  const verdict = JSON.parse(milestones)[0].compileVerdict;
  const input = {
    columns: columns(milestones, mild(2 + int(3))),
    status: pick(["green", "failed", "running"]), taskId: pick(["t1", "t9", ""]), rowStatus: pick(["waived", "open", "passing"]), drop: verdict !== null && typeof verdict === "object" && !Array.isArray(verdict) && chance(2),
    moves: Array.from({ length: int(4) }, () => [pick(["drop", "swap", "add"]), pick(["milestones", "rows"]), int(3)]),
  };
  record.case(`change ${i}`, "change", input, () => {
    const s = open();
    insert(s, "campaigns", input.columns);
    const loaded: any = s.get("c1")!;
    const m = loaded.milestones[0];
    m.status = input.status;
    m.taskId = input.taskId;
    if (input.drop) delete m.compileVerdict;
    loaded.requirements.rows[1].status = input.rowStatus;
    input.moves.forEach(([what, which, at], n) => {
      const list: any[] = which === "rows" ? loaded.requirements.rows : loaded.milestones;
      const k = at as number;
      if (what === "drop") list.splice(k, 1);
      else if (what === "swap") { if (k + 1 < list.length) [list[k], list[k + 1]] = [list[k + 1], list[k]]; }
      else if (which === "milestones") list.splice(Math.min(k, list.length), 0, { id: `new${n}`, title: "N", prompt: "q", status: "pending", attempts: 0 });
    });
    s.save(loaded);
    const out = stored(s);
    s.close();
    return out;
  });
}

// Stored verdicts, as a damaged file or another writer may leave them.
const LISTS = ["[]", "[\"c\"]", "[{\"reasonClass\":\"red\",\"code\":\"x\",\"detail\":\"\\ud800\"},null,3]", "{}", "null", "", "[", "\"[]\"", "\ufeff[]", " [1e999] "];
const INPUTS = ["{}", "null", "7", "[1]", "{\"b\":1,\"a\":\"İ😀\"}", "", "{", "{\"n\":1.0,\"__proto__\":2}", "\u0000", "\"\\ud83d\""];
for (let i = 0; i < times(50); i++) {
  const rows = Array.from({ length: int(7) }, () => {
    const input_json = pick(INPUTS);
    return {
      campaign_id: pick(["c1", "c1", "c2"]), milestone_id: pick(["m1", "m2", "İ"]), attempt_key: pick(["m1#1", "", "😀"]), at: pick([1, 1, 2, 0, -1, 1.5]),
      mode: pick(["on", "shadow", "other"]), green: pick([1, 0, 1, 0, 2]), state: pick([null, "red", "unmeasurable", "odd"]), basis: pick([null, "proven", "vacuous", "odd"]), revision: pick(["r", ""]),
      reasons_json: pick(LISTS), caveats_json: pick(LISTS), input_json, input_sha256: chance(4) ? pick(["", sha("x"), sha(input_json).toUpperCase()]) : sha(input_json),
    };
  });
  const input = { rows, milestone: pick([null, "m1", "İ", "none", ""]) };
  record.case(`judgements ${i}`, "judgements", input, () => {
    const s = open();
    for (const r of rows) insert(s, "campaign_judgements", r);
    const out = JSON.parse(JSON.stringify(s.listJudgements("c1", input.milestone ?? undefined)));
    s.close();
    return out;
  });
}

// A ledger read from the document, amended, waived and given new owners, each time through a save
// and a load: the text the first save left, then what the file holds after each step, keys sorted
// (the port keeps the stored order of a row's keys where the original builds the row anew).
const sorted = (v: any): any =>
  Array.isArray(v) ? v.map(sorted)
  : v !== null && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, sorted(v[k])]))
  : v;
const DRAFTS = [
  "## 3 Kiln rules\n\n- G-01: The kiln must never fire above its rated heat.\n- G-02: Each ferry must carry at most 12 crates.\n\n## 4 Shop\n\n- The shop must restock every 3 days.\n- A round must last between 4 and 6 minutes.\n- The harbour should feel calm and warm.\n",
  "## 3 Kiln rules\n\n- G-01: The kiln must never fire above its rated heat!\n- G-02: Each ferry must carry at most 13 crates.\n\n## 5 Shop\n\n- The shop must restock every 3 days.\n- The lighthouse must turn once every 8 seconds.\n- The harbour should feel calm and warm.\n",
  "## 4 Shop\n\n- A round must last between 4 and 6 minutes.\n- The shop must restock every 3 days.\n\n## 3 Kiln rules\n\n- G-02: Each ferry must carry at most 12 crates.\n",
];
const STEPS = ["amend", "amend", "waive", "own", "pass"];
for (let i = 0; i < times(12); i++) {
  const plans = [[{ id: "m1", prompt: "§3", coveredSections: ["Kiln rules"] }, { id: "m2", prompt: "§4" }], [{ id: "m1", prompt: "x", coveredSections: ["Shop"] }], []];
  const input = {
    columns: columns("[]", null as never), gddText: pick(DRAFTS), milestones: pick(plans), excluded: pick([[], ["Shop: later"]]),
    steps: Array.from({ length: 1 + int(6) }, () => ({ what: pick(STEPS), gddText: pick(DRAFTS), milestones: pick(plans), excluded: pick([[], ["Shop: later"]]), target: pick(["G-01", "G-02", "Shop", "§3"]) })),
  };
  record.case(`life ${i}`, "life", input, () => {
    const s = open();
    insert(s, "campaigns", input.columns);
    const texts: unknown[] = [];
    const keep = (change: (c: any) => void) => {
      const c: any = s.get("c1")!;
      change(c);
      s.save(c);
      const text = (stored(s) as any).requirements_json;
      texts.push(texts.length === 0 ? text : sorted(JSON.parse(text)));
    };
    const owned = (list: any[]) => list.map((m) => ({ ...m, title: m.id }));
    keep((c) => { c.requirements = buildLedger({ gddText: input.gddText, gddSha256: "a", gddRevision: 1 } as never, owned(input.milestones) as never, { atMs: 1, excluded: input.excluded })?.ledger; });
    input.steps.forEach((step, n) => keep((c) => {
      const options = { atMs: 10 + n, excluded: step.excluded };
      if (step.what === "amend") c.requirements = rereadLedger(c.requirements, step.gddText, { gddSha256: `s${n}`, gddRevision: n + 2 }, owned(step.milestones) as never, options).ledger;
      else if (step.what === "own") c.requirements = reownLedger(c.requirements, owned(step.milestones) as never, options);
      else if (step.what === "waive") applyWaiver(c, { target: step.target, reason: "cut", userId: "u", atMs: 5 });
      else {
        const row = c.requirements.rows[n % c.requirements.rows.length];
        row.status = "passing";
        row.last = { revision: "r", atMs: n, outcome: "pass", detail: "d" };
      }
    }));
    s.close();
    return texts;
  });
}

rmSync(root, { recursive: true, force: true });
record.write();
