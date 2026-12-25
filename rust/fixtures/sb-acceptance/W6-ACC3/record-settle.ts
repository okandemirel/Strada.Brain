// Records the originals of acceptance-prompt.ts, scope-settle.ts and playmode-run.ts at their
// public surface. Everything is invented. SB_SEED draws held-out inputs.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  acceptanceBlock, acceptancePromptFor, promptedRequirementIds, rowsAwaitingPrompt, rowsJudgedFor, rowsToShowFor, unboundRowsOf,
} from "../../../../src/campaign/acceptance-prompt.js";
import { measuredAtMs, readPlaymodeRun, suiteDisagreesWithReceipt } from "../../../../src/campaign/playmode-run.js";
import {
  endedOnOutage, failsOnlyOnAcceptance, infrastructureOnly, nextScopeAction, parseWorkerLines, proseFailsOnlyOnAcceptance, publicationLost,
  recordFailsOnlyOnAcceptance, scopeBounceText, scopeDeliveryProofs, timeBoxSplit, withoutScopeBlock, workerIntegrity, writerFaultClass,
  SCOPE_GATE_MARKER,
} from "../../../../src/campaign/scope-settle.js";
import { deriveTestVerdict } from "../../../../src/tasks/test-verdict.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC3 (settle)");
const seed = Number(process.env.SB_SEED ?? 4417);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: () => T): T[] => Array.from({ length: int(most + 1) }, one);
const maybe = <T>(value: () => T, odds = 2): T | undefined => (chance(odds) ? value() : undefined);
/** What JSON keeps of a value, its keys sorted: the port's structs do not keep the order of spreads. */
const sorted = (_: string, value: unknown) =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1))) : value;
const plain = <T>(value: T): T => (value === undefined ? (null as T) : (JSON.parse(JSON.stringify(value), sorted) as T));
let n = 0;
/** One case: the input as JSON keeps it, and what the original makes of that input. */
const call = <I>(op: string, input: I, run: (input: I) => unknown) => {
  const kept = plain(input);
  record.case(`${op} ${n++}`, op, kept, () => plain(run(structuredClone(kept))));
};
const times = (count: number, body: (i: number) => void) => { for (let i = 0; i < count; i++) body(i); };

// ---- words ----------------------------------------------------------------------------------------
const WORDS = ["the", "ferry", "lantern", "must", "glow", "when", "a", "pier", "is", "lit", "Rider", "boards", "\n", "\t", "\u00a0", "  ", "😀", "𝔸", "İ", "é", "\u2028", "—", "…", "\"", "`"];
const words = (most: number) => many(most, () => pick(WORDS)).join(pick([" ", " ", ""]));
const long = () => (chance(3) ? `${"x".repeat(pick([70, 78, 79, 80, 158, 159, 160, 197, 198, 199, 200, 298, 299, 300, 498, 499, 500, 598, 599, 600]))}😀 ${words(5)}` : words(25));

// ---- rows -----------------------------------------------------------------------------------------
const RIDS = ["req-001-aaaaaa", "req-002-bbbbbb", "req-003-cccccc", "req-004-dddddd", "req-005-eeeeee", "req-006-ffffff", "req-007-gggggg"];
const OUTCOMES = ["pass", "fail", "flaky", "not-run", "check-fault", "unmeasured"];
const testName = (i: number) => `Strada.Acceptance.M1.Acceptance_M1.R00${i}_abc`;
const check = () => pick([
  () => ({ kind: "test", testName: pick([testName(int(9)), "", "Ferry.Tests.Dock.Opens"]), path: "Assets/StradaAcceptance/Acceptance_M1.cs", bodySha: "b", ...(chance(3) ? { supersededAtMs: pick([0, 5]) } : {}) }),
  () => ({ kind: "scenario", requirement: "r" }),
])();
const row = (rid = pick(RIDS)) => ({
  rid, encoded: rid,
  ...(chance(4) ? {} : { label: pick(["EF-1", "EF-22", "", "FR-😀", "K".repeat(int(60))]) }),
  text: long(), section: pick(["Ferry Rules", "  Dock\n  rules ", "", words(6)]),
  line: pick([1, 8, 42, 1000]), span: { start: pick([0, 10, 10, 20, 30]), end: 99 },
  kind: pick(["rule", "rule", "rule", "constant", "screen", "aspiration", "judgement"]), source: "extracted", ownership: [],
  ...(chance(3) ? { owner: pick(["m1", "m2", ""]) } : {}),
  status: pick(["open", "open", "open", "passing", "failing", "check-fault", "unmeasured", "excluded", "waived"]),
  checks: many(3, check),
  ...(chance(2) ? { last: { revision: pick(["0123456789abcdef", "abc", "", "1234567😀89"]), atMs: 1, outcome: pick(OUTCOMES), detail: chance(5) ? pick(["", "  \n "]) : long() } } : {}),
  gddSha256: "sha", gddRevision: 1,
});
const rows = (most = 9) => many(most, () => row(chance(6) ? pick(RIDS) : `req-${int(40)}-${int(999)}`));
const listedRows = () => many(8, () => row());
const reason = () => {
  const code = pick(["row-failing", "row-unbound", "row-unbound", "terminal", "run-not-admitted", "row-unmeasured", "compile-failed", "tamper", "gate-failed", "row-not-run", "regression"]);
  return {
    reasonClass: pick(["red", "red", "unmeasurable", "check-fault"]), code, detail: long(),
    ...(chance(2) ? { rid: pick([...RIDS, ""]) } : {}),
    ...(chance(3) ? { testName: pick([testName(1), testName(2), ""]) } : {}),
    ...(code === "terminal" && !chance(4) ? { terminal: pick(["provider_quota", "provider_abort", "provider_ask_user", "error", "interrupted", "task_stuck", "done"]) } : {}),
  };
};
const unboundReason = () => ({ reasonClass: "unmeasurable", code: "row-unbound", detail: long(), ...(chance(6) ? {} : { rid: pick(RIDS) }) });
const notGreen = (most = 4) => ({ green: false, state: pick(["red", "unmeasurable", "check-fault"]), reasons: chance(5) ? many(3, unboundReason) : many(most, reason) });
const judgement = () => (chance(8) ? { green: true, basis: "proven", caveats: [] } : notGreen());
const milestone = () => ({
  id: pick(["m1", "m1", "m2"]),
  ...(chance(5) ? {} : { requirementIds: many(8, () => pick([...RIDS, "req-unknown"])) }),
  ...(chance(3) ? { promptedRequirementIds: many(5, () => pick(RIDS)) } : {}),
  ...(chance(2) ? { scopeVerdict: { green: false, state: "red", revision: "r", atMs: 1, reasons: many(6, () => (chance(2) ? unboundReason() : reason())) } } : {}),
});
const ledger = (most = 9) => ({ version: 1, gddSha256: "sha", gddRevision: 1, extractedAtMs: 1, rows: chance(2) ? listedRows() : rows(most), overflow: { count: 0, sections: [] }, numberingGaps: [], llmAdded: 0 });

// ---- the prompt block -----------------------------------------------------------------------------
const MODES = ["off", "shadow", "on", "on", "shadow"];
times(140, () => call("show", { ledger: ledger(), milestone: milestone() }, (i) => ({
  show: rowsToShowFor(i.ledger as never, i.milestone).map((r) => r.rid),
  judged: rowsJudgedFor(i.ledger as never, i.milestone).map((r) => r.rid),
  awaiting: rowsAwaitingPrompt(i.ledger as never, i.milestone).map((r) => r.rid),
  unbound: [...unboundRowsOf(i.milestone as never)],
})));
times(60, () => call("prompted", { ledger: maybe(ledger, 1) && !chance(5) ? ledger() : undefined, milestone: milestone(), mode: pick(MODES) }, (i) =>
  promptedRequirementIds({ requirements: i.ledger as never }, i.milestone, i.mode as never)));
times(220, (k) => {
  const list = k % 7 === 0 ? many(45, () => row(`req-${int(400)}-${int(999)}`)) : rows();
  const unbound = many(3, () => [pick([...list.map((r) => r.rid), "req-none"]), long()] as [string, string]);
  const input = {
    mode: pick(MODES), rows: list,
    ...(chance(3) ? {} : { gddPath: pick(["docs/GDD.md", "", "g"]) }),
    ...(chance(2) ? { unbound: [...new Map(unbound)] } : {}),
    ...(chance(2) ? { maxChars: pick([0, 100, 900, 1200, 1500, 1800, 2000, 2400, 2900, 3500, 4200, 6000, 20_000, -5]) + int(120) } : {}),
  };
  call("block", input, (i) => acceptanceBlock({ ...i, unbound: i.unbound && new Map(i.unbound) } as never));
});
// Enough rows past the cap that the line naming them is cut too.
times(12, () => {
  const list = Array.from({ length: 40 + int(60) }, (_, i) => ({ ...row(`req-${i}-zzzzzz`), text: "short", owner: undefined, label: chance(2) ? `R${"9".repeat(int(30))}${i}` : undefined }));
  call("block", { mode: "on", rows: list, maxChars: pick([0, 1200, 2000, 3000]) }, (i) => acceptanceBlock(i as never));
});
times(120, () => call("promptFor", { ledger: chance(6) ? undefined : ledger(), gddPath: maybe(() => "docs/GDD.md"), milestone: milestone(), mode: pick(MODES) }, (i) =>
  acceptancePromptFor({ requirements: i.ledger as never, gddPath: i.gddPath }, i.milestone as never, i.mode as never)));

// ---- the worker's own runs ------------------------------------------------------------------------
const NAMES = [testName(1), testName(2), " Strada.Acceptance.M2.X ", "Strada.Acceptance", "Strada.Acceptance.", "Ferry.Tests.Dock.Opens", "Strada.AcceptanceX.Y", ""];
const names = () => (chance(8) ? Array.from({ length: pick([49, 50, 51]) }, (_, i) => testName(i)) : many(4, () => (chance(6) ? pick(NAMES) : testName(int(9)))));
const workerRecord = () => ({
  found: !chance(5),
  ...(chance(6) ? { stampMissing: !chance(3) } : {}),
  ...(chance(6) ? {} : { redOnlyByFailures: !chance(5) }),
  ...(chance(8) ? {} : { total: pick([1, 2, 9]) }),
  ...(chance(8) ? {} : { failed: pick([0, 1, 2, 3]) }),
  ...(chance(8) ? {} : { failedNames: names() }),
});
times(120, () => call("failsOnly", { names: maybe(names, 1) && !chance(8) ? names() : undefined, omitted: pick([undefined, 0, 1, 3]) }, (i) =>
  failsOnlyOnAcceptance(i.names ?? undefined, i.omitted ?? undefined)));
times(150, () => call("recordOnly", { record: chance(10) ? undefined : workerRecord() }, (i) => recordFailsOnlyOnAcceptance(i.record)));
const A1 = testName(1);
const A2 = testName(2);
const six = Array.from({ length: 6 }, (_, i) => `Strada.Acceptance.M1.Acceptance_M1.R00${i}_cccccc`);
const LINES = [
  "PlayMode verification FAILED: 1 of 9 tests failed (unfiltered — the whole PlayMode suite).",
  "PlayMode verification FAILED: 2 of 9 tests failed (unfiltered — the whole PlayMode suite).",
  "EditMode tests all passed, but the game threw while running. A passing assertion does not mean nothing broke.",
  "PlayMode verification FAILED: the scene did not load",
  "PlayMode verification FAILED: no test executed, because the project does not compile — the test assembly was never built. Fix these first:",
  `PlayMode verification FAILED: 2 of 2 tests failed (filter: ${A1};${A2})`,
  `PlayMode verification FAILED: 2 of 2 tests failed (filter: ${A1};Ferry.Tests.Dock.Opens)`,
  `PlayMode verification FAILED: 6 of 6 tests failed (filter: ${six.join(";")})`,
];
// The verdicts production derives; scope-settle.test.ts's Rust counterparts read them by line.
LINES.forEach((line, i) => record.case(`derive ${i}`, "derive", { line }, () => plain(deriveTestVerdict([{ toolName: "unity_playmode_verify", content: line }]))));
const DETAILS = ["1 of 9 tests failed", "2 OF 2 TEST FAILED", "1 of 1 test failed", "01 of 009 tests failed", "3 of 9 tests failed then 1 of 9 tests failed", "١ of ٩ tests failed", "nothing compiled", "", "😀 1 of 2 tests failed", "1 of  2 tests failed"];
times(220, () => {
  const prose = chance(10) ? undefined : {
    detail: pick(DETAILS),
    ...(chance(2) ? { failedTests: chance(2) ? many(3, () => testName(int(5))) : many(3, () => pick(NAMES)) } : {}),
    ...(chance(3) ? { failedTestsOmitted: pick([0, 1, 4]) } : {}),
  };
  const rec = chance(6) ? undefined : chance(2) ? { found: true, redOnlyByFailures: true, total: pick([1, 2, 9]), failed: 1, failedNames: [A1] } : workerRecord();
  call("proseOnly", { prose, record: rec }, (i) => proseFailsOnlyOnAcceptance(i.prose, i.record));
});

// ---- how the run ended ----------------------------------------------------------------------------
const KEYS = ["done", "task_stuck", "max_steps_reached", "token_budget_exceeded", "cut_short", "error", "error", "error", "provider_quota", "provider_abort", "provider_ask_user", "interrupted"];
const TEXTS = [undefined, "", "Done.", "PUBLICATION FAILED: the commit threw.", "ok\n\n  PUBLICATION FAILED: x", "note PUBLICATION FAILED: no", "PUBLICATION FAILED:none", "a\rPUBLICATION FAILED: x", "a\u2028PUBLICATION FAILED: x", "\ufeffPUBLICATION FAILED: ", "publication failed: x"];
const integrity = () => ({
  terminalKeys: many(4, () => pick(KEYS)), worst: pick(KEYS), source: chance(5) ? "legacy-stamp" : "spine", workerModels: many(2, () => "m"),
  ...(chance(2) ? { infrastructureErrors: pick([0, 1, 2, 3, -1, 1.5]) } : {}),
  ...(chance(5) ? { nodes: 3, unverifiedNodes: 1 } : {}),
});
times(60, () => call("lost", { text: pick([...TEXTS, words(8)]) }, (i) => publicationLost(i.text)));
times(250, () => call("ending", { integrity: chance(10) ? undefined : integrity(), text: chance(3) ? pick(TEXTS) : undefined }, (i) => ({
  infrastructureOnly: infrastructureOnly(i.integrity as never, i.text),
  worker: workerIntegrity(i.integrity as never, i.text) ?? null,
  outage: endedOnOutage(i.integrity as never),
})));
for (const cause of ["no-writer", "call-failed", "unparseable", "missing", "lint", "budget", "no-row"]) call("faultClass", { cause }, (i) => writerFaultClass(i.cause as never));

// ---- what a worker writes back --------------------------------------------------------------------
const PREFIXES = ["ACCEPTANCE DISPUTE ", "- ACCEPTANCE DISPUTE ", "  * ACCEPTANCE   DISPUTE ", ">ACCEPTANCE\tDISPUTE ", "ACCEPTANCE\u00a0DISPUTE ", "acceptance dispute ", "> > ACCEPTANCE DISPUTE ", "Note: ACCEPTANCE DISPUTE ", "ACCEPTANCEDISPUTE ", "\ufeffACCEPTANCE DISPUTE "];
const TARGETS = ["req-001-aaaaaa", "`req-001-aaaaaa`", "\"R2\"", "'", "``", testName(1), "a b", "😀", "EF-2", ""];
const dispute = () => `${pick(PREFIXES)}${pick(TARGETS)}${pick([":", ": ", " : ", "  :  ", " "])}${chance(4) ? long() : pick(["it times out", "  ", "", "wrong scene ", "x\rz", "x\u2028z", "second thoughts — no"])}`;
times(200, () => {
  const lines = many(8, () => (chance(3) ? words(6) : dispute()));
  if (chance(8)) lines.push(...Array.from({ length: pick([48, 49, 50, 51]) }, (_, i) => `line ${i}`));
  if (chance(4)) lines.push("");
  call("parse", { output: chance(20) ? undefined : lines.join(pick(["\n", "\r\n", "\n", "\r"])) }, (i) => parseWorkerLines(i.output));
});

// ---- the time box and the next step ---------------------------------------------------------------
times(120, () => call("split", { rows: many(9, () => { const r = row(`r${pick(["1", "2", "10", "a", "B", "😀", "\uff21"])}`); return { ...r, line: pick([1, 2, 3]) }; }) }, (i) => {
  const { kept, moved } = timeBoxSplit(i.rows as never);
  const key = (r: { rid: string; line: number; span: { start: number } }) => [r.rid, r.span.start, r.line];
  return { kept: kept.map(key), moved: moved.map(key) };
}));
times(300, () => call("next", { judgement: judgement(), budgets: { bounces: int(4), maxBounces: pick([0, 1, 2, 3]), resubmits: int(3) } }, (i) =>
  nextScopeAction(i.judgement as never, i.budgets)));

// ---- the words the worker reads -------------------------------------------------------------------
const failures = () => [...new Map(many(3, () => [pick([testName(1), testName(2), ""]), long()] as [string, string]))];
times(130, (k) => {
  const reasons = k % 5 === 0 ? many(20, reason) : many(5, reason);
  if (chance(3) && reasons[0]) Object.assign(reasons[0], { code: "row-failing", testName: testName(1) });
  const said = failures();
  if (chance(3) && said[0] && reasons[0]) reasons[0].detail = `before ${said[0][1].replace(/\s+/g, " ").trim().slice(0, pick([40, 79, 200]))} after`;
  call("bounce", { state: pick(["red", "unmeasurable", "check-fault"]), reasons, revision: pick(["0123456789abcdef", "abc", "", "1234567😀89"]), failures: said }, (i) =>
    scopeBounceText({ green: false, state: i.state, reasons: i.reasons } as never, i.revision, new Map(i.failures)));
});
times(20, (k) => {
  // Cuts at the cap, a surrogate pair across it among them.
  const reasons = Array.from({ length: 12 }, () => ({ reasonClass: "red", code: "row-failing", detail: `${"a".repeat(k)}${"😀".repeat(300)}` }));
  call("bounce", { state: "red", reasons, revision: "r", failures: [] }, (i) => scopeBounceText({ green: false, state: "red", reasons: i.reasons } as never, i.revision, new Map()));
});
times(60, () => call("strip", { prompt: many(4, () => pick(["do the work", SCOPE_GATE_MARKER, "[SCOPE GATE — latest measurement]", "\n\n", "😀", ""])).join("") }, (i) => withoutScopeBlock(i.prompt)));
times(190, () => {
  const all = chance(2) ? listedRows() : rows(6);
  if (chance(5)) all.forEach((r) => { r.text = `${"😀".repeat(60)}`; r.label = "L".repeat(int(40)); });
  const verdict = chance(8) ? undefined : chance(8) ? { green: true, basis: "proven", caveats: [] } : {
    green: false, state: pick(["red", "unmeasurable", "check-fault"]),
    reasons: many(6, () => ({ ...reason(), ...(chance(3) && all.length > 0 ? { rid: pick(all).rid, reasonClass: "red" } : {}) })),
  };
  call("proofs", { verdict, revision: pick(["0123456789abcdef", "", "1234567😀89"]), rows: all, checkFaultRows: chance(3) ? many(6, () => row()) : [] }, (i) =>
    scopeDeliveryProofs(i as never));
});

// ---- the run record -------------------------------------------------------------------------------
const NOW = 1_800_000_000_000;
pin({ now: NOW });
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-playmode-")));
let folders = 0;
function read(input: { body?: string; bytes?: number[]; dir?: boolean; mtimeS: number; sinceMs: number; expect?: string }): unknown {
  const at = join(root, String(folders++));
  const path = join(at, "Recordings", "tests", "playmode-last.json");
  mkdirSync(join(at, "Recordings", "tests"), { recursive: true });
  if (input.dir) mkdirSync(path);
  else if (input.body !== undefined || input.bytes !== undefined) writeFileSync(path, input.bytes ? Uint8Array.from(input.bytes) : input.body!);
  else return readPlaymodeRun(at, input.sinceMs, input.expect);
  utimesSync(path, input.mtimeS, input.mtimeS);
  return readPlaymodeRun(at, input.sinceMs, input.expect);
}
const SINCE = NOW - 60_000;
const MTIME = (NOW - 30_000) / 1000;
const stamp = (ms: number) => new Date(ms).toISOString();
const STAMPS = () => [
  stamp(SINCE + 1000), stamp(SINCE - 24 * 3_600_000), stamp(SINCE - 300_000), stamp(SINCE - 299_999), stamp(SINCE - 300_001), stamp(NOW + 300_000), stamp(NOW + 300_001), "2099-01-01T00:00:00.000Z",
  "2027-01-15", "2027-01-15T08:00:00+03:00", "not a date", "", "  ", 5, null, true,
];
const count = () => pick([0, 0, 1, 2, 8, 9, 10, 42, 99, 100, -1, -0, 1.5, 1e21, "3", null, true]);
const STRINGS = () => [null, "", "  ", "Smoke", " Tollgate.* ", "x😀", "\ud800", 4];
const body = () => {
  const total = chance(30) ? undefined : pick([0, 1, 9, 10, 100, 9, 9, count()]);
  const failed = chance(30) ? undefined : pick([0, 0, 1, 2, count()]);
  const skipped = chance(2) ? pick([0, 0, 1, 5, 99, count()]) : undefined;
  const fit = typeof total === "number" && typeof failed === "number" ? total - failed - (typeof skipped === "number" ? skipped : 0) : 0;
  return {
    ...(total === undefined ? {} : { total }), ...(failed === undefined ? {} : { failed }), ...(skipped === undefined ? {} : { skipped }),
    ...(chance(2) ? { passed: chance(3) ? count() : fit } : {}),
    ...(chance(3) ? { failedNames: chance(8) ? "A.B" : chance(8) ? Array.from({ length: 55 }, (_, i) => `T.${i}`) : many(4, () => pick(["A.B.C", "", "  ", 3, null, { toString: null }, "😀", "\udc00"])) } : {}),
    ...(chance(2) ? { unfiltered: pick([true, true, true, false, "true", 1]) } : {}),
    ...(chance(5) ? { filter: pick(STRINGS()) } : {}),
    ...(chance(5) ? { categories: pick(STRINGS()) } : {}),
    ...(chance(3) ? { result: pick(["Passed", " passed ", "Failed", "Failed(Child)", "FAILED(CHILD)", "Failed(Error)", "Inconclusive", "OK", "success", "Succeeded", "", 3, null]) } : {}),
    ...(chance(4) ? { exitCode: pick([0, 0, 2, 2, 3, -1, 42, "2", null, 2.5]) } : {}),
    ...(chance(4) ? { reason: pick(["tests-failed", " tests-failed ", "run-failed", "threw", "", 4, null]) } : {}),
    ...(chance(5) ? { exceptions: pick([0, 1, 2, -1, "1", null]) } : {}),
    ...(chance(3) ? { measuredAt: pick(STAMPS()) } : {}),
    ...(chance(4) ? { runId: pick(["m3-1-17", " m3-1-17 ", "m3-0-16", "", "  ", 7]) } : {}),
  };
};
const readCase = (input: Parameters<typeof read>[0]) => call("read", input, read);
times(700, () => readCase({ body: JSON.stringify(body()), mtimeS: MTIME, sinceMs: pick([0, SINCE, SINCE]), ...(chance(3) ? { expect: pick(["m3-1-17", " m3-1-17 ", ""]) } : {}) }));
for (const text of ["null", "42", "[]", "{", '"green"', "", "\ufeff{}", "{}", "{\"total\":1e999,\"failed\":0}", "{\"total\":1,\"failed\":0,\"total\":2,\"passed\":2}", "{\"total\":42}", "{\"failed\":0,\"passed\":42}"]) {
  readCase({ body: text, mtimeS: MTIME, sinceMs: SINCE });
}
readCase({ bytes: [...Buffer.from('{"total":1,"failed":0,"runId":"'), 0xff, 0xf0, 0x80, ...Buffer.from('"}')], mtimeS: MTIME, sinceMs: 0 });
readCase({ mtimeS: MTIME, sinceMs: 0 });
readCase({ dir: true, mtimeS: MTIME, sinceMs: 0 });
for (const past of [-1000, 0, 49, 50, 51, 1000, 3_600_000]) readCase({ body: '{"total":1,"failed":0}', mtimeS: MTIME, sinceMs: MTIME * 1000 + past });
readCase({ dir: true, mtimeS: MTIME, sinceMs: MTIME * 1000 + 1000 });
times(60, () => call("measured", { value: chance(4) ? words(4) : pick(STAMPS()) }, (i) => measuredAtMs(i.value) ?? null));
times(250, () => {
  const small = () => pick([0, 1, 2, 9]);
  const run = { found: true, ...(chance(8) ? {} : { total: small() }), ...(chance(8) ? {} : { passed: small() }), ...(chance(8) ? {} : { failed: small() }), ...(chance(2) ? { skipped: small() } : {}) };
  const field = (own: unknown) => (chance(6) ? pick([count(), undefined]) : chance(4) ? small() : own);
  const payload = chance(12) ? undefined : {
    total: field(run.total), passed: field(run.passed), failed: field(run.failed), ...(chance(2) ? { skipped: field(run.skipped ?? 0) } : {}),
    ...(chance(5) ? { filter: pick([...STRINGS(), ` ${"a".repeat(79)}😀tail`]) } : {}), ...(chance(5) ? { categories: pick(STRINGS()) } : {}),
  };
  call("receipt", { payload, run }, (i) => suiteDisagreesWithReceipt(i.payload, i.run) ?? null);
});

rmSync(root, { recursive: true, force: true });
record.write();
