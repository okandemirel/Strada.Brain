// The checker's cases for playthrough-scenarios.ts, playthrough-verdict.ts, scope-report.ts,
// requirement-ledger.ts and review-findings.ts: cuts beside surrogate pairs, white space only
// JavaScript trims, odd numbers and dates, ties, long lists, nested and broken JSON tails.
// Everything is invented. SB_SEED draws other inputs, and twenty times as many.
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { describePlaythroughScenarios, isRequirementShownByPlaythrough, parsePlaythroughScenarios, scenariosForRequirement } from "../../../../src/campaign/playthrough-scenarios.js";
import { describePerf, describePlaythrough, playthroughDirective, readPlaythroughVerdict } from "../../../../src/campaign/playthrough-verdict.js";
import {
  applyWaiver, campaignScopeBlock, carryWaivers, countRows, describeRowCounts, describeScopeVerdict, formatRejudge, formatRows,
  ledgerLines, milestoneScopeReport, queuedRows, rejudgeCampaign, rowRef, rowsNamedBy,
} from "../../../../src/campaign/scope-report.js";
import { buildLedger, describeAmendment, describeLedgerRead, modelPassOwed, reownLedger, rereadLedger } from "../../../../src/campaign/requirement-ledger.js";
import { applyReviewFindings, parseReviewFindings, reviewGateOutcome, reviewGateRecord, reviewRowsOf } from "../../../../src/campaign/review-findings.js";
import { systemStampsIn } from "../../../../src/agents/autonomy/terminal-outcome.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC4 (play-through, report, ledger, review, checker)");
const rand = random(Number(process.env.SB_SEED ?? 90417));
const times = (n: number) => n * (process.env.SB_SEED === undefined ? 1 : 20);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));
const copy = <T>(v: T): T => JSON.parse(JSON.stringify(v));
const canon = (v: any): any =>
  Array.isArray(v) ? v.map(canon)
  : v !== null && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, canon(v[k])]))
  : v;
const call = (name: string, op: string, input: unknown, run: () => unknown) => record.case(name, op, [copy(input)], () => {
  const out = run();
  return out === undefined ? null : canon(copy(out));
});
const sha = (t: string) => createHash("sha256").update(t).digest("hex");

const BLANK = ["", " ", "\u00a0", "\ufeff", "\u2028", "\u0085", "\u200b", "\u180e", "\t\v\f"];
const MARK = ["😀", "\u{1d538}", "ß", "ŉ", "İ", "ı", "K", "e\u0301", "ﬁ", "Σς", "…", "—", "⟦", "⟧", "`", "*", "_", "\\", "$&", "$1", "%s", "<b>", "\u0000"];
/** A text that ends, is cut or turns blank right at `limit`. */
const near = (limit: number) => {
  const body = "a ".repeat(limit).slice(0, Math.max(0, limit - 3 + int(5)));
  return `${pick(BLANK)}${chance(2) ? body : body.replace(/ /g, "b")}${pick([...MARK, ...BLANK])}${pick(MARK)}${pick([...BLANK, "tail  tail"])}`;
};
const words = () => many(5, () => pick([...MARK, ...BLANK, "kiln", "must", "never", "G-04", "§7.4", "7"])).join(pick(["", " ", "\n"]));
const text = (limit = 60) => (chance(3) ? words() : near(limit));
const NUMS = [0, -0, 0.5, 1.005, 2.5, 1e21, 1e-7, 123456789.125, 9007199254740993, -1, 0.045, 99.95, 1e15 + 0.3];
const TIMES = [0, -0, 1.9, -1, 8.64e15, -8.64e15, 8.64e15 + 1, 253402300799999, 253402300800000, -62198755200000, -62198755200001];

// ---- play-through ---------------------------------------------------------------------------------
const IDS = ["menu-to-game", "win", "lose", "save-load", "scene-transition"];
const hash = "ab".repeat(32);
const scenario = (): any => {
  const id = pick(IDS);
  const s: any = {
    id, startAccepted: true, reached: true, actions: pick([1, 3, ...NUMS]), frames: pick([{ before: 0, after: 1 }, { before: 1.5, after: 2 }, { before: 0, after: 1e21 }, { before: "0", after: 1 }, [0, 1]]),
    fromState: pick(["Menu", text(80)]), toState: pick(["Playing", "Menu", "menu ", text(80)]), outcome: pick(["Won", "Lost", "won", " Won ", "WİN", text(80)]), reachedOutcome: pick([true, true, 1, "true"]),
    saveCompleted: true, loadCompleted: true, saveId: pick(["s", "", "\ufeff"]), loadedSaveId: pick(["s", "S"]), savedStateHash: pick([hash, hash.toUpperCase(), "x", hash + "0"]), loadedStateHash: pick([hash, hash.toUpperCase()]),
    artifact: pick(["saves/slot.bin", "", 5]), transitionCompleted: true, fromScene: pick(["a", "\u00a0a"]), toScene: pick(["b", "a", "A"]), ...(chance(6) ? { reason: text(200) } : {}), ...(chance(8) ? { missing: text(160) } : {}),
  };
  if (chance(4)) delete s[pick(Object.keys(s))];
  return s;
};
for (let i = 0; i < times(12); i++) {
  const raw = many(9, () => (chance(8) ? pick(["win", 0, true, [scenario()], { id: "WIN" }, { id: ["win"] }] as any[]) : scenario()));
  const [count, onDisk, exists] = [pick([5, 2, -0, 1e21, "2", null, 1.5]), pick([undefined, 0, 2, 1e9]), pick([undefined, true, true, false])];
  const disk = { ...(onDisk === undefined ? {} : { framesOnDisk: onDisk }), ...(exists === undefined ? {} : { artifactExists: () => exists }) };
  call(`scenarios ${i}`, "scenarios", { raw, count, onDisk, exists }, () => parsePlaythroughScenarios(raw, count, disk));
  const requirement = `${pick(["", "§7.4 ", "G-04: ", "- ", "The player can ", "THE GAME MUST "])}${pick(["win", "WİN", "lose", "save/load", "save\u00a0and load", "menu → game", "menu -> game", "scene transition", "win the game; lose the game", "win and lose", "“win”", "winn", "ﬁnish"])}${pick(["", ".", "!", "…", " ;", ";;", " 😀", "\u2028", " within 3 minutes"])}`;
  const verdict = { found: true, ok: chance(2), scenarios: parsePlaythroughScenarios(raw, 5, { framesOnDisk: 9, artifactExists: () => true }) };
  call(`flows ${i}`, "flows", { requirement, verdict }, () => ({
    ids: scenariosForRequirement(requirement), shown: isRequirementShownByPlaythrough(requirement, verdict as any),
    text: describePlaythroughScenarios(verdict as any), bare: describePlaythroughScenarios(undefined),
  }));
  const perf: any = { medium: pick(["player", "editor-playmode-batch", ""]), playSeconds: pick(NUMS), playFrames: pick(NUMS), bootSeconds: pick(NUMS), avgFps: pick(NUMS), worstFrameMs: pick(NUMS) };
  for (const key of ["bootSeconds", "avgFps", "worstFrameMs"]) if (chance(4)) delete perf[key];
  call(`perf ${i}`, "perf", perf, () => describePerf(perf));
}

const NOW = 1_790_000_000_000;
const DATES = ["2026-09-21T14:13:20.000Z", "2026-09-21T14:13:20Z", "2026-09-21T14:13:20+00:00", "2026-09-21T16:13:20+02:00", "2026-09-21T14:13:20", "2026-09-21", "Mon, 21 Sep 2026 14:13:20 GMT", "2026-09-21 14:13:20Z", "2026-9-21", "1790000000000", "+002026-09-21T14:13:20Z", "2026-09-21T24:00:00Z", "2026-09-21T14:13:20.0001234Z", " 2026-09-21T14:13:20Z ", "2026-02-30T00:00:00Z"];
const scratch = mkdtempSync(join(tmpdir(), "w6c-"));
const realNow = Date.now;
Date.now = () => NOW;
for (let i = 0; i < times(16); i++) {
  const session = () => ({ index: pick([1, 2, 3, 2, 1.5, -0]), outcome: pick(["Won", "Lost", "", text(60)]), actions: pick(NUMS), seconds: pick(NUMS), reachedOutcome: pick([true, false, null]), identityVerified: pick([true, false, true]), requestedIndex: pick([1, 2]), identitySource: pick(["start-acceptance", "active-session"]), observedIndex: pick([0, 1]), contentFingerprint: pick(["f", "f", text(8)]), startAccepted: true });
  const body: any = {
    ok: !chance(3), reasons: chance(2) ? [] : many(12, () => text(200)),
    record: {
      outcome: pick(["Won", text(60)]), startAccepted: pick([true, true, false]), autoStarted: chance(2), actions: pick([3, ...NUMS]), session: pick([1, 1e21]), scene: text(60), sessionCount: pick([3, 30, 0.5, 1e21]),
      sessions: many(chance(4) ? 30 : 4, session), scenarios: many(3, scenario), runtime: { renderers: pick(NUMS), canvases: pick(NUMS), sprites: many(45, (n) => (n % 7 === 3 ? text(80) : `s${n}`)), meshes: [text(80)], primitiveMeshes: 1, audioSources: 2, audioPlaying: pick([0, 1]) },
      ...(chance(6) ? { missing: text(200) } : {}),
    },
    frames: { count: pick([3, 2, ...NUMS]), flat: pick([0, 1, ...NUMS]), maxMotionShare: pick(NUMS) },
    perf: { medium: pick(["player", "editor-playmode-batch"]), bootSeconds: pick(NUMS), playSeconds: pick(NUMS), playFrames: pick(NUMS), avgFps: pick(NUMS), worstFrameMs: pick(NUMS) },
    measuredAt: !chance(4) ? DATES[0] : pick(DATES), runId: pick(["run-1", "run-1", "\ufeffrun-1", "RUN-1"]),
  };
  if (chance(4)) delete body[pick(Object.keys(body))];
  let content = JSON.stringify(body);
  if (chance(10)) content = pick([`\ufeff${content}`, `${content}\u0000`, content.slice(0, -1), ` \n${content}\n`, `[${content}]`, `{"ok":false,${content.slice(1)}`]);
  const world = {
    rel: "Recordings/playthrough/playthrough-verdict.json", content, mtimeMs: pick([NOW, NOW, NOW - 1]), save: "slot",
    frames: pick([["frame_00000.png", "frame_00001.png", "frame_00002.png"], [], ["frame_1.PNG", "Frame_2.png", "frame_3.png.tmp", "frame_ 4.png", "frame_٣.png"]]), frameDirs: [], sinceMs: pick([NOW - 1000, NOW - 1000, NOW + 1]), expect: pick([undefined, "run-1"]),
  };
  const dir = join(scratch, `p${i}`);
  for (const sub of ["saves", "dir", dirname(world.rel)]) mkdirSync(join(dir, sub), { recursive: true });
  for (const at of ["saves/slot.bin", "dir/save..bak", "../out.bin"]) writeFileSync(join(dir, at), world.save);
  symlinkSync("slot.bin", join(dir, "saves/link"));
  symlinkSync(join("..", "..", "out.bin"), join(dir, "saves/out"));
  writeFileSync(join(dir, world.rel), content);
  utimesSync(join(dir, world.rel), world.mtimeMs / 1000, world.mtimeMs / 1000);
  for (const frame of world.frames) writeFileSync(join(dir, dirname(world.rel), frame), "f");
  call(`verdict ${i}`, "verdict", world, () => {
    const read = readPlaythroughVerdict(dir, world.sinceMs, world.rel, world.expect);
    return { read, text: describePlaythrough(read), directive: playthroughDirective(read) };
  });
}
Date.now = realNow;
rmSync(scratch, { recursive: true, force: true });

// ---- report ---------------------------------------------------------------------------------------
const rid = (i: number) => `req-${i + 1}-${sha(`r${i}`).slice(0, 12)}`;
const LABELS = ["G-04", "G-4", "G-0", "G-000", "FR_12", "fr 12", "ß", "SS", "İ", "i̇", "-", "§1", "１", "A-1-2", "\u212a-1", "k1"];
const result = () => ({ revision: pick(["rev-a-123456789", "a😀bcdefgh😀", ""]), atMs: pick(TIMES), outcome: pick(["pass", "fail", "flaky", "not-run", "check-fault", "unmeasured"]), detail: text(160) });
const row = (i: number, extra: object = {}) => ({
  rid: rid(i), encoded: `${text(20)} ⟦rid:${rid(i)};lin:${rid(i)}⟧`, ...(chance(3) ? {} : { label: pick(LABELS) }), text: pick([text(140), text(120), "", " "]), section: pick([text(40), "", "Kiln"]),
  ...(chance(3) ? {} : { sectionNumber: pick(["7.4", "7.4.", "7", "07.4", "7.4.10", " 7.4"]) }), line: pick([1, 1, 5]), span: { start: 0, end: 3 }, kind: pick(["rule", "aspiration", "judgement", "claim", "screen"]), source: pick(["extracted", "llm-added", "review-added", "audit-added"]),
  ...(chance(4) ? {} : { owner: pick(["m1", "m1", "m2", "gone"]) }), ownership: [], status: pick(["open", "passing", "failing", "check-fault", "unmeasured", "excluded", "waived"]), ...(chance(3) ? { excludedBecause: text(120) } : {}),
  ...(chance(3) ? { waiver: { userId: pick(["u", "", "😀"]), atMs: pick(TIMES), reason: text(160) } } : {}),
  checks: many(2, (n) => ({ kind: "test", testName: `N.${n}`, path: "p", bodySha: "b", ...(chance(3) ? { weak: text(80) } : {}), ...(chance(4) ? { supersededAtMs: pick([0, 5]) } : {}) })), ...(chance(2) ? { last: result() } : {}), gddSha256: "s", gddRevision: 1, ...extra,
});
const ledgerOf = (rows: any[]) => ({
  version: 1, gddSha256: pick([sha("x"), "", "short"]), gddRevision: pick([1, 1e21, 0.5]), extractedAtMs: 1, rows, overflow: { count: pick([0, 1, 1e21]), sections: many(12, () => text(40)) },
  numberingGaps: many(8, () => ({ series: pick(LABELS), missing: many(14, (n) => `G-${n}`), detail: text(120) })), llmAdded: pick([0, 1, 7]), ...(chance(2) ? { modelPassRevision: 1 } : {}),
});
const why = () => ({ reasonClass: pick(["red", "unmeasurable", "check-fault"]), code: pick(["row-failing", "terminal", "compile-failed"]), detail: pick([text(200), text(240), text(300)]) });
const milestone = (id: string) => ({
  id, title: text(60), prompt: "p", status: pick(["pending", "running", "green", "failed"]), attempts: 0, ...(chance(3) ? { parked: { atMs: pick(TIMES), reasons: many(7, why), queued: many(3, (i) => rid(i)) } } : {}),
  ...(chance(3) ? { judgementBasis: pick(["legacy", "typed"]) } : {}), ...(chance(3) ? {} : { scopeVerdict: { green: chance(2), state: pick(["red", "unmeasurable", "check-fault"]), basis: pick(["proven", "vacuous"]), revision: pick(["", "a😀bcdefgh😀", "0123456789"]), reasons: many(10, why), caveats: many(9, () => text(300)), atMs: pick(TIMES), mode: pick(["shadow", "on"]) } }),
  ...(chance(2) ? { compileVerdict: { ran: chance(2), ok: chance(2), detail: pick(["", text(100)]), ...(chance(3) ? { refused: pick(["", text(100)]) } : {}) } } : {}),
});
const campaignOf = (most = 6): any => ({ id: "campaign_c", milestones: ["m1", "m2", "M1"].slice(0, 1 + int(3)).map(milestone), requirements: ledgerOf(many(most, (i) => row(i))) });
for (let i = 0; i < times(16); i++) {
  const c = campaignOf(chance(4) ? 45 : 6);
  const l = c.requirements;
  call(`rows ${i}`, "rows", l, () => ({ counts: describeRowCounts(countRows(l.rows)), lines: ledgerLines(l), queued: queuedRows(l).map((r) => r.rid), refs: l.rows.map(rowRef) }));
  const m = pick(c.milestones as any[]);
  if (m.scopeVerdict) call(`scope verdict ${i}`, "scopeVerdict", m.scopeVerdict, () => describeScopeVerdict(m.scopeVerdict));
  const mode = pick(["off", "shadow", "on"] as const);
  const sources: any[] = many(4, (n) => ({ milestoneId: pick(["m1", m.id]), path: `Assets/StradaAcceptance/${text(9)}${n}.cs`, sha256: "f", source: "", revisions: 1, writer: { provider: "p", model: pick(["w", "W", text(9)]), independence: pick(["same-model", "different-model"]) }, tests: many(3, (k) => ({ rid: rid(k), testName: "t", bodySha: "b", ...(chance(2) ? { writer: { provider: "p", model: "o", independence: pick(["same-model", "different-model"]) } } : {}) })) }));
  call(`report ${i}`, "report", { campaign: c, m, sources, mode }, () => ({ milestone: milestoneScopeReport(c, m, sources), block: campaignScopeBlock(c, mode) }));
  const milestoneId = pick([undefined, "\ufeff m1 ", "M1", "queued", "\u00a0QUEUED", "gone", "İ", "\u2028"]);
  call(`format ${i}`, "format", { campaign: c, milestoneId, mode }, () => formatRows(c, { milestoneId, mode }));
  const target = pick(["§7.4", "§7.4.", "§ 7", "§07.4", "§", "§§7.4", "§7.4 §7", "\u00a07.4", "7", "K-1", "ss", "i", "ı", "g0", "G-", "g-00004", "fr-012", "1", "a12", rid(1), ` ${rid(2).toUpperCase()}`, "req-1", "", "\ufeff"]);
  call(`named ${i}`, "named", { ledger: l, target }, () => { const f = rowsNamedBy(l, target); return { how: f.how, rows: f.rows.map((r) => r.rid) }; });
  const queue = many(6, () => pick([...l.rows.map((r: any) => r.encoded), "Shop: absent", `x ⟦rid:${rid(0)}⟧`, `⟦rid:${rid(0)};lin:${rid(1)}⟧`, "⟦rid:⟧", ""]));
  const before: any = { requirements: l, pendingCoverageGaps: queue };
  const request = { target, reason: text(160), userId: pick(["u", "", "😀"]), atMs: pick(TIMES) };
  const after = copy(before);
  call(`waiver ${i}`, "waiver", { campaign: before, request }, () => ({ outcome: applyWaiver(after, request), campaign: after }));
  const saving: any = { requirements: pick([l, ledgerOf([...l.rows].reverse()), undefined]), pendingCoverageGaps: queue };
  const kept = copy(saving);
  call(`carry ${i}`, "carry", { stored: after.requirements, saving }, () => { carryWaivers(copy(after.requirements), kept); return kept; });
  const tips: any = {};
  for (const x of c.milestones) if (!chance(5)) tips[x.id] = { status: pick(["completed", "completed", "failed", "blocked", "cancelled", "Completed", ""]), ...(chance(5) ? {} : { result: pick(["", text(40), "[provider_quota] x", "⟪strada:task_stuck⟫ ⟪strada:done⟫", "⟪strada:nobody⟫"]) }) };
  const prose = chance(2);
  const judging = pick(["shadow", "on"] as const);
  call(`rejudge ${i}`, "rejudge", { campaign: c, judgements: [], sources, tips, prose, mode: judging }, () => {
    const judged = rejudgeCampaign(c, { judgements: [], sources, tipOf: (x) => tips[x.id], stampsIn: systemStampsIn, proseFailure: (t) => prose && t.length > 0, mode: judging });
    return { judged, text: formatRejudge(c, judged) };
  });
}

// ---- ledger and review ----------------------------------------------------------------------------
const RULES = ["The kiln must never fire above its rated heat.", "Each ferry must carry at most 12 crates.", "A round must last between 4 and 6 minutes.", "Hız en fazla 7,5 m/s olmalıdır.", "The İskele lamp must blink 3 times 😀.", "The player must have 1,500 coins at most.", "The storm must end after 90 seconds."];
const gdd = () => ["# Harbour", ...many(4, (h) => [`${pick(["##", "###", "#"])} ${pick(["7", "7.4", "Kiln", "Ferry", "1.2.3 Shop", "😀"])}${h}`, ...many(4, () => `${pick(["- ", "* ", "", "1. "])}${chance(3) ? `${pick(["G-01", "G-03", "FR-2"])}: ` : ""}${pick(RULES)}`)].join(pick(["\n", "\r\n", "\n\n"])))].join(pick(["\n", "\r\n"]));
for (let i = 0; i < times(16); i++) {
  const first = gdd();
  const ms: any[] = [{ id: "m1", prompt: "Build §7 and §7.4.", coveredSections: many(2, () => pick(["Kiln0", "7.4", "KILN1", " Ferry0 "])) }, { id: "m1", prompt: "" }, { id: "mfinal", prompt: "§" }].slice(0, int(4));
  const options: any = { atMs: 1, excluded: many(2, () => pick(["Kiln0: cut", "7.4: later", ":", "", "Ferry0"])), ...(chance(3) ? { maxRows: pick([0, 1, 3, -1]) } : {}) };
  const source: any = { gddText: pick([first, first, first, `\ufeff${first}`, "", " \u00a0"]), ...(chance(2) ? { gddSha256: pick([sha(first), ""]) } : {}), ...(chance(2) ? { gddRevision: pick([0, 2]) } : {}) };
  const inFlight = many(3, () => pick(RULES.map((r) => `${r} ⟦rid:${rid(9)};lin:${rid(8)}⟧`).concat("", "⟦rid:x⟧")));
  const built = buildLedger(source, ms, { ...options, inFlight });
  call(`build ${i}`, "build", { campaign: source, milestones: ms, options, inFlight }, () => built ?? null);
  if (!built) continue;
  const ledger: any = copy(built.ledger);
  for (const r of ledger.rows) {
    if (chance(3)) Object.assign(r, { status: "waived", waiver: { userId: "u", atMs: 5, reason: text(160) } });
    else if (chance(3)) Object.assign(r, { status: "passing", last: result() });
    if (chance(3)) r.checks = [{ kind: "test", testName: "T", path: "p", bodySha: "b" }];
    if (chance(8)) r.source = pick(["llm-added", "review-added", "audit-added"]);
    if (chance(12)) r.text = "";
    if (chance(12)) r.label = pick(LABELS);
  }
  const second = chance(4) ? gdd() : first.split("\n").filter(() => !chance(5)).map((l) => (chance(5) ? l.replace("must", pick(["MUST", "must  ", "should", "must not"])).replace("12", "13") : l)).join("\n");
  const to = { gddSha256: sha(second), gddRevision: 2 };
  call(`reread ${i}`, "reread", { previous: ledger, gddText: second, gdd: to, milestones: ms, options }, () => {
    const out = rereadLedger(copy(ledger), second, to, ms, options);
    return { ...out, renamed: [...out.renamed], words: describeAmendment(out), owed: modelPassOwed(out.ledger) };
  });
  call(`reown ${i}`, "reown", { ledger, milestones: ms, options }, () => reownLedger(copy(ledger), ms, options));
  call(`read ${i}`, "read", { ledger, ids: ms.map((m) => m.id) }, () => describeLedgerRead(ledger, ms));
  const who = () => (ledger.rows.length === 0 || chance(6) ? pick(["req-9", "", " "]) : (() => { const r: any = pick(ledger.rows as any[]); return pick([r.rid, r.rid, r.label ?? r.rid, r.rid.toUpperCase(), `\u00a0${r.rid}`]); })());
  const quotes = [...RULES, ...RULES.map((r) => r.toUpperCase()), first.slice(0, 40), "the", ...(chance(5) ? ["}", "{\"weakChecks\":[]}"] : []), ...first.split(/\r?\n/)];
  const tail = JSON.stringify({ ...(chance(5) ? { note: { "}": "{" } } : {}), weakChecks: many(chance(4) ? 14 : 3, () => ({ rid: who(), why: pick([text(200), text(300), "", null, { a: 1 }]) })), missing: many(chance(4) ? 14 : 3, () => ({ gddQuote: pick(quotes), why: pick([text(200), 3]) })) }, null, pick([0, 2, "\t"]));
  const answer = pick([tail, `prose } { "x": 1 }\n${tail}\n`, `${tail}\n${tail.slice(0, -1)}`, `{"weakChecks":[]}\n\`\`\`json\n${tail}\n\`\`\``, `${tail} trailing { brace`, `[${tail}]`, `{"outer":${tail}}`, "{".repeat(300) + tail, tail.replace("\"missing\"", "\"Missing\""), `"{" ${tail}`]);
  call(`findings ${i}`, "findings", answer, () => parseReviewFindings(answer));
  const mode = pick(["shadow", "on"] as const);
  const gddText = pick([first, first, second, "", undefined]);
  call(`review ${i}`, "review", { ledger, answer, gddText: gddText ?? null, atMs: 9, mode }, () => {
    const applied = applyReviewFindings(copy(ledger), parseReviewFindings(answer), { gddText, atMs: 9 });
    return { rows: reviewRowsOf(ledger), applied, record: reviewGateRecord(applied, mode), outcome: reviewGateOutcome(applied) };
  });
}
record.write();
