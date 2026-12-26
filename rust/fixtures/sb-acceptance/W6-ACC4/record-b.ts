// Records the originals of playthrough-scenarios.ts, playthrough-verdict.ts, scope-report.ts,
// requirement-ledger.ts and review-findings.ts at their public surface. Everything is invented.
// SB_SEED draws held-out inputs. Into a file named *rejudge* it records only the cases that replay stored
// verdicts, which need the campaign codec.
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, posix, win32 } from "node:path";
import {
  describePlaythroughScenarios, isRequirementShownByPlaythrough, parsePlaythroughScenarios, scenariosForRequirement,
} from "../../../../src/campaign/playthrough-scenarios.js";
import {
  describePerf, describePlaythrough, isInsideRoot, isProjectScopedRelativePath, playthroughDirective, readPlaythroughVerdict,
} from "../../../../src/campaign/playthrough-verdict.js";
import {
  applyWaiver, campaignScopeBlock, carryWaivers, countRows, describeRowCounts, describeScopeVerdict, formatRejudge, formatRows,
  ledgerLines, milestoneScopeReport, queuedRows, rejudgeCampaign, rowRef, rowsNamedBy,
} from "../../../../src/campaign/scope-report.js";
import {
  adoptInFlightIdentities, buildLedger, carryPromptedIds, completeLedgerByModel, describeAmendment, describeLedgerRead,
  modelPassOwed, reownLedger, rereadLedger, syncRequirementIds,
} from "../../../../src/campaign/requirement-ledger.js";
import {
  applyReviewFindings, parseReviewFindings, reviewGateOutcome, reviewGateRecord, reviewRowsOf,
} from "../../../../src/campaign/review-findings.js";
import { systemStampsIn } from "../../../../src/agents/autonomy/terminal-outcome.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC4 (b)");
const seed = Number(process.env.SB_SEED ?? 8842);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));
/** What JSON keeps, keys sorted: the port returns records, which hold no key order. */
const canon = (v: any): any =>
  Array.isArray(v) ? v.map(canon)
  : v !== null && typeof v === "object"
    ? Object.fromEntries(Object.keys(v).sort().filter((k) => v[k] !== undefined).map((k) => [k, canon(v[k])]))
    : typeof v === "number" && !Number.isFinite(v) ? null : v;
const sorted = (v: unknown) => (v === undefined ? null : canon(JSON.parse(JSON.stringify(v))));
const copy = <T>(v: T): T => JSON.parse(JSON.stringify(v));
const call = (name: string, op: string, input: unknown, run: () => unknown) => record.case(name, op, [copy(input)], () => sorted(run()));

const words = ["the", "kiln", "must", "never", "fire", "above", "rating", "😀", "İ", "  ", "\n", "\u00a0", "…", "x".repeat(40), "“quoted”"];
const text = (most = 8) => many(most, () => pick(words)).join(pick([" ", ""]));
const long = (limit: number) => (chance(2) ? text() : `${"a".repeat(limit - 4 + int(5))}${pick(["😀", "𝔸", "é", " "])}${text(3)}`);

const REJUDGE_ONLY = (process.env.SB_REPLAY_OUT ?? "").includes("rejudge");

// ---- scenarios --------------------------------------------------------------------------------
const IDS = ["menu-to-game", "win", "lose", "save-load", "scene-transition"];
const word = () => pick(["Menu", "Playing", "Won", "Lost", "Refused", "a", "b", "", "  ", "x"]);
const hex = (c: string) => c.repeat(64);
const maybe = (o: Record<string, () => unknown>) =>
  Object.fromEntries(Object.entries(o).filter(() => !chance(3)).map(([k, f]) => [k, f()]));
const good = (id: string) => ({
  id, startAccepted: true, reached: true, actions: 3, frames: { before: 0, after: 1 }, fromState: "Menu", toState: "Playing",
  outcome: id === "lose" ? "Lost" : "Won", reachedOutcome: true, saveCompleted: true, loadCompleted: true, saveId: "s1", loadedSaveId: "s1",
  savedStateHash: hex("a"), loadedStateHash: hex("a"), artifact: "saves/slot.bin", transitionCompleted: true, fromScene: "a", toScene: "b",
});
const scenarioRow = () => {
  const id = pick([...IDS, "other"]);
  const base: any = good(id);
  if (chance(2)) {
    for (let i = int(3); i >= 0; i--) {
      const key = pick(Object.keys(base));
      if (chance(2)) delete base[key];
      else base[key] = pick([word(), true, false, 0, -1, 1.5, 2, 9007199254740993, null, {}, { before: 1, after: 1 }, { before: 0 }]);
    }
  }
  if (chance(8)) base.reason = text(3);
  if (chance(12)) base.missing = pick(["no driver", " "]);
  if (chance(12)) base.startAccepted = false;
  return base;
};
const rawScenarios = () => (chance(12) ? pick([null, "x", {}, 5]) : many(7, () => (chance(15) ? pick([null, [], 3]) : scenarioRow())));
const verdictOf = () => ({
  found: !chance(6), ...(chance(6) ? { stale: true } : {}), ...(chance(8) ? { unreadable: true } : {}), ...(chance(6) ? {} : { ok: !chance(4) }),
  ...(chance(8) ? {} : { scenarios: parsePlaythroughScenarios(rawScenarios(), 5, { framesOnDisk: 5, artifactExists: () => true }) }),
});

const REQUIREMENTS = [
  "menu to game", "Menu → Game.", "menu->gameplay", "Start the game from the main menu!", "The player can win", "win the session", "reach a victory state",
  "lose", "The game must lose the game", "save and load progress", "save/load", "save-load", "save and restore progress", "scene transition",
  "change scenes", "win; lose", "win; lose; win", "win with every beacon lit", "", ";", "WİN", "Players shall save and load", "  VICTORY  ",
  "transition between scenes; save load game", "player should reach a defeat",
];

// ---- ledgers -----------------------------------------------------------------------------------
const rid = (i: number) => `req-${i + 1}-${createHash("sha256").update(`r${i}`).digest("hex").slice(0, 12)}`;
const check = (name: string) => {
  switch (int(6)) {
    case 0: return { kind: "scenario", requirement: text(3) };
    case 1: return { kind: "claim", claimKind: "fps" };
    default: return {
      kind: "test", testName: `Strada.Acceptance.M1.${name}`, path: "Assets/StradaAcceptance/M1/a.cs", bodySha: "b",
      ...(chance(4) ? { supersededAtMs: pick([7, 500]) } : {}), ...(chance(5) ? { weak: pick([long(80), ""]) } : {}),
    };
  }
};
const lastResult = () => ({ revision: pick(["rev-a-123456789", "rev-b", "abc"]), atMs: int(100), outcome: pick(["pass", "fail", "flaky", "not-run", "check-fault", "unmeasured"]), detail: long(160) });
const LABELS = ["G-04", "g04", "G4", "FR-3", "fr_003", "A 1", "", "İ-01", "§x"];
const SECTIONS = ["7.4", "7.4.1", "7.40", "3", "21.4", ""];
const row = (i: number) => ({
  rid: rid(i), encoded: chance(3) ? "plain words" : `Kiln ${i} ⟦rid:${rid(i)};lin:${rid(chance(3) ? i + 20 : i)}⟧`,
  ...(chance(2) ? { label: pick(LABELS) } : {}), text: long(140), section: pick(["Kiln rules", "", long(40)]),
  ...(chance(2) ? { sectionNumber: pick(SECTIONS) } : {}), line: int(900), span: { start: 0, end: 3 },
  kind: chance(5) ? pick(["aspiration", "judgement"]) : pick(["rule", "constant", "range", "input", "flow", "screen", "claim"]),
  source: "extracted", ...(chance(3) ? {} : { owner: pick(["m1", "m2", "m3", "mcov1"]) }), ownership: [],
  status: pick(["open", "passing", "failing", "check-fault", "unmeasured", "excluded", "waived"]),
  ...(chance(5) ? { excludedBecause: pick([long(120), "", "excluded by the plan: shop"]) } : {}),
  ...(chance(3) ? { waiver: { userId: "u1", atMs: pick([0, 1_790_000_000_000, -1, 8.64e15, 253_402_300_800_000, ...(chance(6) ? [9e15] : [])]), reason: long(160) } } : {}),
  checks: many(3, (n) => check(`R_${i}_${n}`)), ...(chance(2) ? { last: lastResult() } : {}), gddSha256: "s", gddRevision: 1,
});
const ledgerOf = (rows = many(chance(20) ? 40 : 4, row)) => ({
  version: 1, gddSha256: pick(["0123456789abcdef", "abc", ""]), gddRevision: pick([1, 2, 1.5]), extractedAtMs: 1, rows,
  overflow: { count: chance(3) ? int(50) : 0, sections: chance(3) ? [] : many(12, () => text(4)) },
  numberingGaps: many(chance(5) ? 7 : 1, () => ({ series: pick(["G", "FR-", text(2)]), missing: many(30, (n) => `G-${n}`), detail: long(120) })),
  llmAdded: chance(3) ? int(5) : 0,
});
const reason = () => ({ reasonClass: pick(["red", "unmeasurable", "check-fault"]), code: "row-failing", detail: long(chance(2) ? 200 : 240) });
const scopeVerdict = () => ({
  green: chance(2), ...(chance(4) ? {} : { state: pick(["red", "unmeasurable", "check-fault"]) }), ...(chance(3) ? {} : { basis: pick(["proven", "vacuous"]) }),
  revision: pick(["", "0123456789", "r"]), reasons: many(5, reason), ...(chance(2) ? {} : { caveats: many(3, () => long(300)) }), atMs: 1, mode: pick(["shadow", "on", "off"]),
});
const milestone = (id: string) => ({
  id, title: pick(["Kiln sprint", "Ferry", long(20)]), prompt: "p", status: pick(["pending", "running", "green", "failed"]), attempts: 0,
  ...(chance(4) ? { parked: { atMs: 1, reasons: many(5, reason), queued: many(3, (i) => rid(i)) } } : {}),
  ...(chance(4) ? { judgementBasis: pick(["legacy", "typed"]) } : {}), ...(chance(2) ? { scopeVerdict: scopeVerdict() } : {}),
  ...(chance(3) ? { compileVerdict: { ran: !chance(4), ok: !chance(3), ...(chance(3) ? { detail: pick(["", "3 errors"]) } : {}), ...(chance(5) ? { refused: pick(["", "locked"]) } : {}) } } : {}),
  ...(chance(3) ? { visualEvidence: pick(["observed", "none-gate-not-demanded", "none-gate-spent"]) } : {}),
  ...(chance(5) ? { visualEvidenceBounced: chance(2) } : {}), ...(chance(6) ? { noWorkBounced: chance(2) } : {}),
  ...(chance(6) ? { artBounced: true } : {}), ...(chance(6) ? { prosOnlyBounced: true } : {}),
});
const writer = () => ({ provider: pick(["p", "q"]), model: pick(["writer-model", "worker-model"]), independence: chance(3) ? "same-model" : "different-model" });
const source = (id = pick(["m1", "m2"])) => ({
  milestoneId: id, path: "Assets/StradaAcceptance/M1/a.cs", sha256: "f", source: "//", writer: writer(), revisions: 1,
  tests: many(3, (i) => ({ rid: rid(i), testName: "t", bodySha: "b", ...(chance(3) ? { writer: writer() } : {}) })),
});
const campaignOf = () => ({
  id: "campaign_b_1", milestones: ["m1", "m2", "M3"].slice(0, 1 + int(3)).map(milestone),
  ...(chance(6) ? {} : { requirements: ledgerOf() }), ...(chance(12) ? { requirementsUnreadable: true } : {}),
});
const MODES = ["off", "shadow", "on"] as const;
const gap = (r: any) => pick([r.encoded, `Other ask ⟦rid:${r.rid};lin:${r.rid}⟧`, `Kin ⟦rid:${rid(40)};lin:${r.rid}⟧`, "Shop: absent", `New ⟦rid:${rid(41)};lin:${rid(41)}⟧`]);

// ---- stored verdicts (need the codec) -------------------------------------------------------------
const greenInput = (id: string) => {
  const own = many(3, row).map((r) => ({ ...r, owner: id }));
  return {
    milestoneId: id, mode: "on", revision: "rev-a", compile: { ran: true, ok: !chance(4) }, tamper: [], own, regression: [],
    results: Object.fromEntries(own.filter(() => !chance(3)).map((r) => [r.rid, { revision: "rev-a", atMs: 1, outcome: pick(["pass", "pass", "fail"]), detail: "d" }])),
    sources: [], integrity: { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: ["worker-model"] },
    gates: { visualEvidence: "pass", noWork: "pass", art: "pass", prosOnly: "pass" }, proseFailure: false,
  };
};
const storedOf = (m: any) => {
  const input = greenInput(m.id);
  return {
    campaignId: "campaign_b_1", milestoneId: m.id, attemptKey: "a", atMs: pick([0, 1_790_000_000_000]), mode: "on", revision: "rev-a",
    judgement: chance(2) ? { green: true, basis: pick(["proven", "vacuous"]), caveats: [] } : { green: false, state: pick(["red", "unmeasurable"]), reasons: [] },
    ...(chance(5) ? {} : { input }), inputSha256: "x", ...(chance(5) ? { unreadable: long(120) } : {}),
  };
};
const rejudge = (name: string, stored: boolean) => {
  const campaign: any = campaignOf();
  delete campaign.requirementsUnreadable;
  const judgements = stored ? campaign.milestones.flatMap((m: any) => (chance(4) ? [] : [storedOf(m)])) : (chance(3) ? campaign.milestones.map((m: any) => { const s: any = storedOf(m); delete s.input; return s; }) : []);
  const sources = many(3, () => source());
  const tips: Record<string, unknown> = {};
  for (const m of campaign.milestones) {
    if (chance(4)) continue;
    tips[m.id] = {
      status: pick(["completed", "failed", "blocked", "cancelled", "executing"]),
      ...(chance(4) ? {} : { result: pick(["", "all good", "[provider_quota] x", "⟪strada:task_stuck⟫", "FAIL: it failed", text()]) }),
      ...(chance(3) ? { verification: { runIntegrity: { terminalKeys: ["done"], worst: pick(["done", "error", "bogus"]), source: "spine", workerModels: ["w"] } } } : {}),
    };
  }
  const prose = chance(2);
  const mode = pick(["shadow", "on"] as const);
  call(name, "rejudge", { campaign, judgements, sources, tips, prose, mode }, () => {
    const judged = rejudgeCampaign(campaign, {
      judgements, sources, tipOf: (m) => tips[m.id] as any, stampsIn: systemStampsIn, proseFailure: (t) => prose && t.length > 0, mode,
    });
    return { judged, text: formatRejudge(campaign, judged) };
  });
};

if (REJUDGE_ONLY) {
  for (let i = 0; i < 50; i++) rejudge(`stored ${i}`, true);
  record.write();
} else {
  await main();
}

async function main() {
  // scenarios
  for (let i = 0; i < 160; i++) {
    const raw = rawScenarios();
    const count = pick([5, 2, 1, 0, undefined, "5", 2.5, -1, 100]);
    const onDisk = pick([undefined, 0, 1, 3, 9]);
    const exists = pick([undefined, true, false]);
    const disk = { ...(onDisk === undefined ? {} : { framesOnDisk: onDisk }), ...(exists === undefined ? {} : { artifactExists: () => exists }) };
    call(`scenarios ${i}`, "scenarios", { raw, count, onDisk, exists }, () => parsePlaythroughScenarios(raw, count, disk));
  }
  REQUIREMENTS.forEach((requirement, i) => {
    for (let n = 0; n < 2; n++) {
      const verdict = verdictOf();
      call(`flows ${i}-${n}`, "flows", { requirement, verdict }, () => ({
        ids: scenariosForRequirement(requirement),
        shown: isRequirementShownByPlaythrough(requirement, verdict as any),
        text: describePlaythroughScenarios(verdict as any),
        bare: describePlaythroughScenarios(undefined),
      }));
    }
  });

  // verdicts on disk
  const NOW = 1_790_000_000_000;
  const iso = (ms: number) => new Date(ms).toISOString();
  const session = () => (chance(10) ? pick([null, 3, "x", []]) : maybe({
    index: () => pick([1, 2, 0, "1", 1e999]), outcome: () => pick(["Won", "Lost", "", 3]), startAccepted: () => chance(2), actions: () => pick([0, 3, 2.5]),
    reachedOutcome: () => pick([true, false, "false"]), identityVerified: () => pick([true, false, null]), requestedIndex: () => pick([1, "1"]),
    identitySource: () => pick(["start-acceptance", "active-session", "", "other", 2]), observedIndex: () => pick([-1, 0, 2]),
    contentFingerprint: () => pick(["f", ""]), seconds: () => pick([0, 31.5, "3"]),
  }));
  const body = () => {
    if (chance(12)) return pick(["", "null", "[]", "5", "{", '"x"', "\ufeff{}", "{}", '{"ok":true}', '{"record":0,"frames":"x","perf":[]}']);
    const record_ = chance(8) ? pick([null, 0, 5, "x", [], false]) : maybe({
      outcome: () => pick(["Won", "Lost", "Ended", "Refused", "", 4]), startAccepted: () => !chance(5), autoStarted: () => pick([true, false, "true"]),
      actions: () => pick([12, 0, 0.5, "3", -1]), session: () => pick([1, "1", 0]), scene: () => pick(["Boot", ""]), missing: () => pick([undefined, "", "no driver", 2]),
      sessionCount: () => pick([3, -1, 1e999, "3", 0]), sessions: () => (chance(6) ? pick([[], "x", {}]) : Array.from({ length: pick([1, 2, 3, 26]) }, session)),
      runtime: () => (chance(6) ? pick([null, [], 3, "x"]) : maybe({ renderers: () => pick([3, "3", 1e999]), canvases: () => 1, sprites: () => pick([["a", 3, "b"], "x", Array.from({ length: 44 }, (_, i) => `s${i}`)]), meshes: () => [{ toString: null }], audioPlaying: () => 0, primitiveMeshes: () => -2 })),
      scenarios: () => rawScenarios(),
    });
    return JSON.stringify(maybe({
      ok: () => pick([true, true, true, false, "true"]), reasons: () => pick([[], ["slow", 3, "stuck"], "x", Array.from({ length: 11 }, (_, i) => `r${i}`), [{ toString: null }]]),
      record: () => record_, frames: () => (chance(8) ? pick([null, "x", 0]) : maybe({ count: () => pick([5, 2, 1, 0, 0.5, "4"]), flat: () => pick([0, 1, "1"]), maxMotionShare: () => pick([0.1234, 0, 1, 0.0005, 1e999]) })),
      perf: () => (chance(6) ? pick([null, "x", 0]) : maybe({ medium: () => pick(["player", "editor-playmode-batch", "", "other", 3]), bootSeconds: () => pick([1.25, 0, "1", 2.345]), playSeconds: () => pick([3, "3"]), playFrames: () => pick([600, 0.5]), avgFps: () => pick([59.95, 0, 1e21]), worstFrameMs: () => pick([33.5, 0.4999, -0]) })),
      measuredAt: () => pick([iso(NOW), iso(NOW - 1000), iso(NOW - 3_600_000), iso(NOW + 3_600_000), iso(NOW + 299_000), "", "  ", "soon", "2000-01-01", 5]),
      runId: () => pick(["run-1", " run-1 ", "run-2", "", "  ", 7]),
    }));
  };
  const goodBody = () => JSON.stringify({
    ok: true, record: { outcome: "Won", actions: 9, scene: "Boot", sessionCount: 2, scenarios: IDS.map((id) => ({ ...good(id), artifact: pick(["saves/slot.bin", "saves/slot.bin", "saves", "saves/link", "../out.bin", "/etc/x", "Recordings/playthrough/playthrough-verdict.json", "Recordings/playthrough/frame_00001.png", "saves/none", "saves\\slot.bin", " ", "dir/save..bak", "saves/out"]) })) },
    frames: { count: pick([2, 5]), flat: 0, maxMotionShare: 0.25 }, measuredAt: iso(NOW),
  });
  const SAVE = "state-of-the-game";
  const saveSha = createHash("sha256").update(SAVE).digest("hex");
  const scratch = mkdtempSync(join(tmpdir(), "w6b-"));
  const realNow = Date.now;
  Date.now = () => NOW;
  for (let i = 0; i < 180; i++) {
    const rel = chance(5) ? "Recordings/player-playthrough/playthrough-verdict.json" : "Recordings/playthrough/playthrough-verdict.json";
    let content: string | null = chance(10) ? null : chance(3) ? goodBody() : body();
    if (content !== null) content = content.split(hex("a")).join(pick([saveSha, saveSha, saveSha.toUpperCase(), hex("b")]));
    const world = {
      rel,
      content,
      mtimeMs: pick([NOW, NOW, NOW, NOW - 10_000, NOW - 40, NOW - 60]),
      frames: pick([[], ["frame_00000.png", "frame_00001.png"], ["frame_00000.PNG", "frame_1.jpg", "frame_2.jpeg", "frame_.png", "notes.txt", "frame_3.gif"], ["frame_00098.png"]]),
      frameDirs: chance(5) ? ["frame_00009.png"] : [],
      save: SAVE,
      sinceMs: pick([NOW - 5_000, NOW - 5_000, NOW, NOW + 20]),
      expect: pick([undefined, "run-1", ""]),
    };
    const root = join(scratch, `p${i}`);
    mkdirSync(join(root, dirname(rel)), { recursive: true });
    mkdirSync(join(root, "saves"), { recursive: true });
    mkdirSync(join(root, "dir"), { recursive: true });
    writeFileSync(join(root, "saves/slot.bin"), SAVE);
    writeFileSync(join(root, "dir/save..bak"), SAVE);
    writeFileSync(join(scratch, "out.bin"), SAVE);
    symlinkSync("slot.bin", join(root, "saves/link"));
    symlinkSync(join("..", "..", "out.bin"), join(root, "saves/out"));
    if (content !== null) {
      writeFileSync(join(root, rel), content);
      utimesSync(join(root, rel), world.mtimeMs / 1000, world.mtimeMs / 1000);
    }
    for (const frame of world.frames) writeFileSync(join(root, dirname(rel), frame), "f");
    for (const frame of world.frameDirs) mkdirSync(join(root, dirname(rel), frame));
    call(`verdict ${i}`, "verdict", world, () => {
      const read = readPlaythroughVerdict(root, world.sinceMs, rel, world.expect);
      return { read, text: describePlaythrough(read), directive: playthroughDirective(read) };
    });
  }
  Date.now = realNow;
  rmSync(scratch, { recursive: true, force: true });
  call("nothing to describe", "nothing", {}, () => ({ text: describePlaythrough(undefined), directive: playthroughDirective(undefined) }));

  const PATHS = ["", " ", "a", "a/b", "../a", "a/../b", "a\\..\\b", "..", "...", "save..bak", "/a", "\\a", "C:\\a", "c:a", "a//b", "//a/b", "./a", "a/", "\\\\s\\share\\x"];
  const ROOTS = ["/w/p", "/w/p/", "C:\\w\\p", "c:\\W\\P", "\\\\s\\share\\p", "/"];
  const CANDS = ["/w/p", "/w/p/a", "/w/pa", "/w", "/w/p/..a/b", "/w/p/../q", "C:\\w\\p\\a", "C:\\w\\p", "C:\\w\\q", "D:\\w\\p\\a", "\\\\s\\share\\p\\a", "/a", "/w/p/a/.."];
  for (let i = 0; i < 90; i++) {
    const [p, root, cand, windows] = [pick(PATHS), pick(ROOTS), pick(CANDS), chance(2)];
    const rules = windows ? win32 : posix;
    call(`paths ${i}`, "paths", { p, root, cand, windows }, () => ({ scoped: isProjectScopedRelativePath(p, rules), inside: isInsideRoot(root, cand, rules) }));
  }
  for (let i = 0; i < 40; i++) {
    const perf: any = { medium: pick(["player", "editor-playmode-batch", "x", ""]), playSeconds: 1, playFrames: pick([0, 600, 1.5]), ...maybe({ bootSeconds: () => pick([0, 1.25, 1e21, -0.04, 2.675]), avgFps: () => pick([59.95, 0, 0.05]), worstFrameMs: () => pick([0.5, 1.5, 33.4999, -1]) }) };
    call(`perf ${i}`, "perf", perf, () => describePerf(perf));
  }

  // rows, report, waivers
  for (let i = 0; i < 50; i++) {
    const ledger: any = ledgerOf();
    call(`rows ${i}`, "rows", ledger, () => ({
      counts: describeRowCounts(countRows(ledger.rows)), lines: ledgerLines(ledger), queued: queuedRows(ledger).map((r) => r.rid), refs: ledger.rows.map(rowRef),
    }));
  }
  for (let i = 0; i < 80; i++) {
    const v: any = scopeVerdict();
    call(`scope verdict ${i}`, "scopeVerdict", v, () => describeScopeVerdict(v));
  }
  for (let i = 0; i < 60; i++) {
    const campaign: any = campaignOf();
    const m: any = pick(campaign.milestones);
    const sources = many(3, () => source(m.id));
    const mode = pick(MODES);
    call(`report ${i}`, "report", { campaign, m, sources, mode }, () => ({
      milestone: milestoneScopeReport(campaign, m, sources), block: campaignScopeBlock(campaign, mode),
    }));
  }
  for (let i = 0; i < 60; i++) {
    const campaign: any = campaignOf();
    const milestoneId = pick([undefined, "", "  ", "m1", " M2 ", "m3", "queued", "QUEUED", "m9", "İ"]);
    const mode = pick(MODES);
    call(`format ${i}`, "format", { campaign, milestoneId, mode }, () => formatRows(campaign, { milestoneId, mode }));
  }
  const TARGETS = ["§7.4", "§ 7.4.", " §7 ", "§3", "§21.4", "7.4", "G-04", "g4", "G 004", "fr-3", "a1", "", "  ", "-_", "İ-1", "nothing", rid(0), rid(1).toUpperCase()];
  for (let i = 0; i < 60; i++) {
    const ledger: any = ledgerOf(many(7, row));
    const target = pick(TARGETS);
    call(`named ${i}`, "named", { ledger, target }, () => {
      const found = rowsNamedBy(ledger, target);
      return { how: found.how, rows: found.rows.map((r) => r.rid) };
    });
    const queue = ledger.rows.length > 0 ? many(5, () => gap(pick(ledger.rows as any[]))) : ["Shop: absent"];
    const campaign: any = { requirements: ledger, ...(chance(5) ? {} : { pendingCoverageGaps: queue }) };
    const request = { target, reason: long(160), userId: "u7", atMs: 1_790_000_000_000 };
    const before = copy(campaign);
    call(`waiver ${i}`, "waiver", { campaign: before, request }, () => ({ outcome: applyWaiver(campaign, request), campaign }));
    const stored: any = copy(campaign.requirements);
    const saving: any = copy(before);
    call(`carry ${i}`, "carry", { stored, saving: copy(saving) }, () => (carryWaivers(stored, saving), saving));
  }
  for (let i = 0; i < 60; i++) rejudge(`record ${i}`, false);

  // the ledger over its life
  const RULES = [
    "The kiln must never fire above its rated heat.", "Each ferry must carry at most 12 crates.", "A round must last between 4 and 6 minutes.",
    "Pressing the space key must light the lamp.", "The player cannot sell a cracked pot.", "The shop must restock every 3 days.",
    "Revenue target: 2 million in the first year.", "The harbour should feel calm and warm.", "Frame rate must stay at 60 fps.",
    "The lighthouse must turn once every 8 seconds.", "A storm must end after 90 seconds.", "Fener asla sönmemeli.", "The score must never go below 0.",
  ];
  const HEADS = ["## 3 Kiln rules", "## 4 Ferry", "## 5 Shop", "### 5.1 Stock", "## Main Menu screen", "## 9 Targets", "## Harbour"];
  const PROSE = [
    "Gulls circle the quay whenever a crate drops into the water.", "Somebody rings a bell at dusk and the stalls fold away.",
    "Ropes creak while the tide lifts every moored boat.", "Old nets hang beside the door of the chandlery all winter.",
  ];
  const gddOf = (lines: string[]) => lines.join("\n");
  const draft = () => {
    const lines: string[] = ["# Invented harbour game", ""];
    for (const head of HEADS.filter(() => !chance(3))) {
      lines.push(head, "");
      for (const rule of many(3, () => pick(RULES))) lines.push(`- ${chance(3) ? `G-0${int(9)}: ` : ""}${rule}`);
      lines.push("");
      if (chance(2)) lines.push(pick(PROSE), "");
    }
    return lines;
  };
  const amend = (lines: string[]) =>
    lines.flatMap((line) => {
      if (!line.startsWith("- ")) return chance(12) ? [] : [line];
      switch (int(7)) {
        case 0: return [line.replace("must", "must always")];
        case 1: return [line.replace(/\d+/, (n) => String(Number(n) + 1))];
        case 2: return [line.replace(/\.$/, "!").replace("The ", "the ")];
        case 3: return [];
        case 4: return [line, `- ${pick(RULES)}`];
        default: return [line];
      }
    });
  const sha = (t: string) => createHash("sha256").update(t).digest("hex");
  const planned = () => [
    { id: "m1", coveredSections: pick([["Kiln rules"], ["3 Kiln rules", "Ferry"], []]), prompt: pick(["Build §3.", "Build the ferry", ""]) },
    { id: "m2", coveredSections: pick([["Shop"], ["Harbour"]]), prompt: pick(["§5", "§4-§5", "x"]) },
    { id: pick(["mcov1", "m3"]), prompt: "§9" }, { id: pick(["mfinal", "m4"]), prompt: "prove it" },
  ];
  const excluded = () => pick([[], ["Harbour: out of scope"], ["Shop: later", "Targets: KPI"], ["Kiln rules: cut"]]);
  const decide = (ledger: any) => {
    for (const r of ledger.rows) {
      if (chance(3)) r.status = pick(["passing", "failing", "unmeasured", "waived", "check-fault"]);
      if (r.status === "waived") r.waiver = { userId: "u1", atMs: 5, reason: "cut" };
      if (r.status === "passing") r.last = lastResult();
      if (chance(3)) r.checks = [check("A"), check("B")];
      if (chance(10)) r.owner = "m1";
    }
  };
  for (let i = 0; i < 45; i++) {
    const lines = draft();
    const gddText = gddOf(lines);
    const campaign = { ...(chance(10) ? {} : { gddText: chance(15) ? "  " : gddText }), ...(chance(3) ? {} : { gddSha256: sha(gddText) }), ...(chance(3) ? {} : { gddRevision: pick([1, 3]) }) };
    const milestones = planned();
    const options: any = { atMs: 1_000 + i, excluded: excluded(), ...(chance(5) ? { maxRows: pick([0, 2, 5]) } : {}) };
    const first = buildLedger(campaign, milestones as any, options);
    const inFlight = first ? many(4, () => { const r: any = pick(first.ledger.rows.length ? first.ledger.rows : [{ text: "Shop: absent" }]); return pick([`${r.text} ⟦rid:${rid(int(5))};lin:${rid(int(3))}⟧`, `Shop: absent`, `${r.text.toUpperCase()} ⟦rid:${rid(7)}⟧`, r.encoded ?? r.text]); }) : [];
    call(`build ${i}`, "build", { campaign, milestones, options, inFlight }, () => buildLedger(campaign, milestones as any, { ...options, inFlight }) ?? null);
    if (!first) continue;
    const ledger: any = copy(first.ledger);
    decide(ledger);
    call(`adopt ${i}`, "adopt", { rows: ledger.rows, inFlight, gdd: { gddSha256: "n", gddRevision: 9 } }, () => adoptInFlightIdentities(ledger.rows, inFlight, { gddSha256: "n", gddRevision: 9 }));
    const next = planned();
    const again = { atMs: 2_000 + i, excluded: excluded() };
    call(`reown ${i}`, "reown", { ledger, milestones: next, options: again }, () => reownLedger(copy(ledger), next as any, again));
    const amended = gddOf(chance(6) ? lines : amend(lines));
    const gdd = { gddSha256: sha(amended), gddRevision: ledger.gddRevision + 1 };
    const llm = copy(ledger);
    if (llm.rows.length > 0 && chance(2)) for (const r of llm.rows) if (chance(3)) r.source = pick(["llm-added", "review-added", "audit-added"]);
    if (chance(3)) llm.modelPassRevision = 1;
    if (chance(3)) for (const r of llm.rows) { r.status = "waived"; r.waiver = { userId: "u2", atMs: 6, reason: "cut" }; }
    call(`reread ${i}`, "reread", { previous: llm, gddText: amended, gdd, milestones: next, options: again }, () => {
      const out = rereadLedger(copy(llm), amended, gdd, next as any, again);
      return { ...out, renamed: [...out.renamed], words: describeAmendment(out), owed: modelPassOwed(out.ledger) };
    });
    const ids = next.map((m) => ({ id: m.id }));
    call(`read ${i}`, "read", { ledger, ids: ids.map((m) => m.id) }, () => describeLedgerRead(ledger, ids));
    const prompted = ledger.rows.slice(0, 4).map((r: any) => r.rid);
    const renamed: [string, string][] = prompted.filter(() => chance(2)).map((id: string) => [id, `${id}-new`]);
    const ms: any[] = next.map((m) => ({ ...m, ...(chance(2) ? { promptedRequirementIds: prompted } : {}) }));
    call(`sync ${i}`, "sync", { milestones: ms, rows: ledger.rows, renamed }, () => {
      const copied = copy(ms);
      syncRequirementIds(copied, ledger.rows);
      carryPromptedIds(copied, new Map(renamed));
      return copied.map((m: any) => ({ requirementIds: m.requirementIds ?? null, prompted: m.promptedRequirementIds ?? null }));
    });

    // the model pass
    const rules = lines.filter((l) => l.startsWith("- ")).map((l) => l.slice(2));
    const quoted = [...rules, ...lines.filter((l) => PROSE.includes(l))];
    const reply = () => (chance(5) ? null : pick([
      "[]", "nothing here", JSON.stringify(many(3, () => { const q = quoted.length && !chance(4) ? pick(quoted) : "Not in the document at all, not once"; return { requirement: chance(5) ? "something else" : q, quote: q }; })),
      JSON.stringify({ rows: [{ requirement: quoted[0] ?? "x", quote: quoted[0] ?? "x" }] }),
    ]));
    const replies = Array.from({ length: 14 }, reply);
    await record.caseAsync(`model ${i}`, "model", [copy({ ledger, gddText, replies, milestones, options })], async () => {
      let at = 0;
      const asked: string[] = [];
      const pass = await completeLedgerByModel(copy(ledger), gddText, async (system: string, user: string) => {
        asked.push(sha(system + "\u0000" + user));
        const r = replies[at++ % replies.length];
        if (r === null) throw new Error("model down");
        return r!;
      }, milestones as any, options);
      return sorted({ ...pass, asked });
    });

    // the review
    const reviewed: any = copy(ledger);
    if (reviewed.rows.length > 0 && !chance(5)) for (const r of reviewed.rows) if (chance(2)) r.checks = [check("A"), ...(chance(2) ? [{ kind: "test", testName: "old", path: "p", bodySha: "b", supersededAtMs: 77, weak: "old" }] : [])];
    const ridOf = () => (reviewed.rows.length ? (() => { const r: any = pick(reviewed.rows); return chance(3) ? r.label ?? r.rid : chance(6) ? ` ${r.rid} ` : r.rid; })() : "req-x");
    const weak = () => (chance(8) ? pick([null, 3, "x", {}, { rid: " " }, { rid: 4 }, { why: "w" }]) : { rid: ridOf(), ...(chance(5) ? {} : { why: pick([long(300), "", "  ", 4]) }) });
    const missing = () => (chance(8) ? pick([null, [], { gddQuote: "" }, { gddQuote: 3 }]) : { gddQuote: chance(5) || !quoted.length ? pick(["Nothing of the sort", "G", " "]) : pick(quoted.concat(RULES)), why: "w" });
    const tail = chance(10) ? pick(["no tail", '{"weakChecks": {"rid":"a"}}', '{"missing":null}', '{"weakChecks":[}', ""]) : JSON.stringify({ ...(chance(6) ? {} : { weakChecks: chance(8) ? Array.from({ length: 14 }, weak) : many(3, weak) }), ...(chance(6) ? {} : { missing: chance(8) ? RULES.map((q) => ({ gddQuote: q })) : many(3, missing) }), note: "}" });
    const answer = pick([`Looks fine.\n${tail}`, `\`\`\`json\n${tail}\n\`\`\`\nVERDICT: ok }`, `{"weakChecks":[{"rid":"first"}]} then ${tail} }}`, tail]);
    call(`findings ${i}`, "findings", answer, () => parseReviewFindings(answer));
    const atMs = pick([9_000, 77]);
    const gddNow = pick([gddText, gddText, gddText, undefined, amended]);
    reviewed.gddSha256 = sha(gddText);
    const mode = pick(["shadow", "on"] as const);
    call(`review ${i}`, "review", { ledger: reviewed, answer, gddText: gddNow ?? null, atMs, mode }, () => {
      const applied = applyReviewFindings(copy(reviewed), parseReviewFindings(answer), { gddText: gddNow, atMs });
      return { rows: reviewRowsOf(reviewed), applied, record: reviewGateRecord(applied, mode), outcome: reviewGateOutcome(applied) };
    });
  }
  record.write();
}
