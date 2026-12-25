// Records the originals of scope-verdict.ts, the plan schema and the id of types.ts, and
// isAcceptanceTestName, at their public surface. Everything is invented. SB_SEED draws held-out inputs.
import {
  attributeRun, closesByLedger, judgeMilestone, legacyRunIntegrity, modelId, rowDecides, samePath, terminalReasonClass,
} from "../../../../src/campaign/scope-verdict.js";
import { isAcceptanceTestName } from "../../../../src/campaign/scope-types.js";
import { generateCampaignId, milestoneLadderSchema } from "../../../../src/campaign/types.js";
import { systemStampsIn } from "../../../../src/agents/autonomy/terminal-outcome.js";
import { getResilienceMessage } from "../../../../src/agents/resilience-messages.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC2 (verdict)");
const seed = Number(process.env.SB_SEED ?? 7301);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: () => T): T[] => Array.from({ length: int(most + 1) }, one);
/** What JSON keeps of a result. */
const plain = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
const call = (name: string, op: string, input: unknown[], run: () => unknown) => record.case(name, op, input, () => plain(run()));

const KEYS = ["done", "task_stuck", "max_steps_reached", "token_budget_exceeded", "cut_short", "error", "provider_quota", "provider_abort", "provider_ask_user", "interrupted"];
const key = () => (chance(9) ? pick(["finished", "", "Done"]) : pick(KEYS));
const words = ["the", "kiln", "must", "never", "fire", "above", "rating", "😀", "𝔸", "İ", "  ", "\n", "\t", "\u00a0", "\ufeff", "\u2028", "…", "x".repeat(40), "“quoted”"];
const text = (most = 8) => many(most, () => pick(words)).join(pick([" ", ""]));
/** A text whose clip can fall inside a surrogate pair. */
const long = (limit: number) => (chance(2) ? text() : `${"a".repeat(limit - 4 + int(5))}${pick(["😀", "𝔸", "é", " "])}${text(3)}`);
const detail = () => pick(["", "3 errors", long(300), "   ", text()]);
const RIDS = ["r1", "r2", "r3", "g1", "g2"];
const REVS = ["rev-a", "rev-b"];
const rev = () => (chance(5) ? "rev-b" : "rev-a");
const testName = (rid: string) => `Strada.Acceptance.M1.Acceptance_M1.R_${rid}`;
const PATHS = [
  "Assets/StradaAcceptance/M1/Acceptance_M1.cs", "assets\\stradaacceptance\\m1\\acceptance_m1.cs", "./Assets//StradaAcceptance/M1/Acceptance_M1.cs",
  "/home/u/p/Assets/StradaAcceptance/M1/Acceptance_M1.cs", "C:\\proj\\Assets\\StradaAcceptance\\M1\\Acceptance_M1.cs", "Assets/StradaAcceptance",
  "Assets/StradaAcceptance.meta", "Assets/StradaAcceptanceX/a.cs", "Assets/Scripts/Beam.cs", "  Assets/StradaAcceptance/x.cs  ", "İ/Assets/a.cs",
  "Acceptance_M1.cs", "M1/Acceptance_M1.cs", "", ".//x", "././x", "ASSETS/STRADAACCEPTANCE/Δ.CS",
];
const MODELS = ["worker-model", "writer-model", "opencode/Writer-Model", " Worker-MODEL ", "a/b/worker-model", "İmodel", "", "/", "x/"];

const checkRef = (rid: string) => {
  switch (int(8)) {
    case 0: return { kind: "scenario", requirement: text() };
    case 1: return { kind: "claim", claimKind: "frame-rate" };
    default: return {
      kind: "test", testName: chance(8) ? "old.name" : testName(rid), path: pick(PATHS), bodySha: chance(5) ? "body-old" : `body-${rid}`,
      ...(chance(5) ? { supersededAtMs: int(9) } : {}), ...(chance(8) ? { weak: text() } : {}),
    };
  }
};
const result = () => ({
  revision: rev(), atMs: int(100), detail: long(300),
  outcome: pick(["pass", "pass", "pass", "pass", "fail", "flaky", "not-run", "check-fault", "unmeasured", ...(chance(9) ? ["passed"] : [])]),
});
const row = (rid = pick(RIDS)) => ({
  rid, encoded: "e", text: long(160), section: pick(["Kiln rules", "", "§", text(3)]),
  ...(chance(2) ? { sectionNumber: pick(["21.4", "", "7"]) } : {}), ...(chance(4) ? { label: pick(["G-04", "", "FR-3"]) } : {}),
  line: int(900), span: { start: 0, end: 3 },
  kind: chance(6) ? pick(["aspiration", "judgement"]) : pick(["rule", "constant", "range", "input", "flow", "screen", "claim"]),
  source: "extracted", ownership: [],
  status: chance(6) ? pick(["excluded", "waived"]) : pick(["open", "passing", "failing", "check-fault", "unmeasured"]),
  checks: chance(6) ? [] : many(2, () => checkRef(rid)).concat(chance(4) ? [] : [checkRef(rid)]),
  ...(chance(2) ? { last: result() } : {}), gddSha256: "s", gddRevision: 1,
});
const writer = () => ({ provider: "p", model: chance(3) ? pick(MODELS) : "writer-model", independence: chance(5) ? "same-model" : "different-model" });
const source = () => ({
  milestoneId: "m1", path: pick(PATHS), sha256: "f", source: "//", writer: writer(), revisions: 1,
  tests: RIDS.filter(() => !chance(4)).map((rid) => ({ rid, testName: testName(rid), bodySha: chance(5) ? "body-old" : `body-${rid}`, ...(chance(8) ? { writer: writer() } : {}) })),
});
const count = () => (chance(5) ? pick([1, 3, 1.5, -1, Number.NaN, Infinity, -0, 1e21]) : 0);
const names = () => many(3, () => pick([...RIDS.map(testName), ` ${testName("r1")} `, "Some.Other.Test", "", "  "]));
const compileError = () => ({
  path: pick(PATHS), ...(chance(2) ? { line: pick([0, 12, 1.5]) } : {}), ...(chance(2) ? { code: pick(["CS0246", ""]) } : {}), message: long(300),
});
const acceptanceRun = () => {
  const admitted = !chance(4);
  return {
    admitted,
    ...(!admitted || chance(9) ? (chance(8) ? {} : { refusal: { kind: pick(["no-runner", "no-assembly", "lock", "no-record", "foreign-record", "count-mismatch", "skipped", "tree-moved", "runner-error"]), detail: detail() } }) : {}),
    ...(chance(3) ? {} : { runId: pick(["run-1", ""]) }),
    revision: chance(8) ? "rev-b" : "rev-a", expected: [], failedNames: names(), unattributed: count(), flaky: chance(4) ? names() : [],
    acceptanceCompileErrors: chance(4) ? many(2, compileError) : [], tamper: chance(9) ? many(3, () => pick(PATHS)) : [],
    failures: many(3, () => ({ name: pick([...RIDS.map(testName), ` ${testName("r2")}`]), message: long(300) })),
  };
};
const integrity = () => ({
  ...(chance(9) ? {} : { terminalKeys: chance(12) ? "done" : chance(2) ? ["done"] : many(4, () => (chance(3) ? "error" : key())) }),
  worst: chance(2) ? "done" : key(), source: chance(4) ? "legacy-stamp" : "spine",
  ...(chance(9) ? {} : { workerModels: many(2, () => pick(MODELS)) }),
  ...(chance(3) ? { infrastructureErrors: pick([0, 1, 2, -1, 1.5, Number.NaN]) } : {}),
});
const gates = () => {
  const out: Record<string, string> = {};
  for (const gate of ["visualEvidence", "noWork", "art", "prosOnly"]) if (!chance(15)) out[gate] = chance(7) ? pick(["fail", "not-armed", "other"]) : "pass";
  return out;
};
const greenInput = () => {
  const vacuous = chance(4);
  const own = vacuous ? (chance(2) ? [] : [{ ...row("r1"), kind: "judgement" }]) : [row("r1"), ...many(2, () => row())];
  const regression = chance(3) ? many(2, () => row(pick(["g1", "g2", "r1"]))) : [];
  const results: Record<string, unknown> = {};
  for (const r of [...own, ...regression]) if (!chance(8)) results[r.rid] = result();
  return {
    milestoneId: "m1", mode: "on", revision: "rev-a",
    compile: { ran: !chance(9), ok: !chance(9), ...(chance(4) ? { detail: detail() } : {}) },
    tamper: chance(8) ? many(3, () => pick(PATHS)) : [],
    own, regression, results,
    ...(chance(9) ? {} : { run: acceptanceRun() }),
    sources: many(2, source).concat(chance(5) ? [] : [source()]),
    ...(chance(20) ? {} : { integrity: integrity() }),
    ...(chance(20) ? {} : { gates: gates() }),
    proseFailure: chance(9),
    ...(chance(5) ? { unbound: { r1: { missingObservable: long(300), told: chance(2) }, r2: { missingObservable: text(), told: chance(2) } } } : {}),
  };
};

for (let i = 0; i < 500; i++) {
  const input = greenInput();
  call(`judge-${i}`, "judge", [input], () => judgeMilestone(input as never));
}
for (let i = 0; i < 220; i++) {
  const run = acceptanceRun();
  const expected = many(4, () => ({ testName: pick([...RIDS.map(testName), ` ${testName("r1")}`]), path: pick(PATHS) }));
  const before = many(3, () => testName(pick(RIDS)));
  call(`attribute-${i}`, "attribute", [run, expected, before], () => attributeRun(run as never, expected, new Set(before)));
}
for (let i = 0; i < 120; i++) {
  const r = { ...row(), ...(chance(4) ? {} : { last: { ...result(), outcome: "pass" } }) };
  const revision = pick([...REVS, "rev-a", "rev-a", "", " "]);
  call(`closes-${i}`, "closes", [r, revision], () => closesByLedger(r as never, revision));
  call(`decides-${i}`, "decides", [r], () => rowDecides(r as never));
}
const stamps = ["task_stuck", "provider_quota", "max_steps_reached"].flatMap((k) => ["en", "tr", "de"].map((l) => getResilienceMessage(k as never, l)));
for (let i = 0; i < 60; i++) {
  const tip = chance(9) ? (chance(2) ? undefined : "") : many(3, () => (chance(2) ? pick(stamps) : text())).join("\n\n");
  call(`legacy-${i}`, "legacy", [tip ?? null], () => legacyRunIntegrity(tip, systemStampsIn));
}
for (const k of KEYS) call(`class-${k}`, "class", [k], () => terminalReasonClass(k as never));
MODELS.forEach((m, i) => call(`model-${i}`, "model", [m], () => modelId(m)));
for (const [i, a] of PATHS.entries()) for (const [j, b] of PATHS.entries()) call(`path-${i}-${j}`, "path", [a, b], () => samePath(a, b));
["Strada.Acceptance.M2.T", "  Strada.Acceptance.x\u00a0", "Strada.Acceptance.", "Strada.Acceptance", "x.Strada.Acceptance.y", "Strada.Acceptance. ", "\ufeffStrada.Acceptance.a"].forEach((n, i) =>
  call(`name-${i}`, "name", [n], () => isAcceptanceTestName(n)));

const planText = () => pick(["", "x", "a".repeat(int(3) * 100), "p".repeat(pick([39, 40, 41, 160, 161, 199, 200, 201, 8000, 8001])), "😀".repeat(pick([20, 100, 101]))]);
const list = (one: () => unknown, most: number) => (chance(8) ? pick([null, "x", 3, {}]) : Array.from({ length: chance(9) ? most + 1 : int(3) }, one));
const milestone = () => (chance(12) ? pick([null, "m", 4, []]) : {
  ...(chance(8) ? {} : { title: chance(5) ? pick([7, null, planText()]) : "A title" }),
  ...(chance(8) ? {} : { prompt: chance(4) ? planText() : "p".repeat(60) }),
  ...(chance(3) ? { coveredSections: list(() => (chance(6) ? planText() : "§1"), 40) } : {}),
  ...(chance(3) ? { deliverables: list(() => (chance(6) ? planText() : "scene"), 30) } : {}),
  ...(chance(6) ? { extra: 1 } : {}),
});
for (let i = 0; i < 180; i++) {
  const value = chance(15) ? pick([null, 1, "s", [], {}]) : {
    milestones: chance(10) ? pick([null, "x", {}]) : Array.from({ length: pick([0, 1, 2, 2, 2, 3, 24, 25]) }, milestone),
    ...(chance(3) ? { excluded: list(() => (chance(5) ? planText() : "multiplayer"), 30) } : {}),
  };
  call(`ladder-${i}`, "ladder", [value], () => {
    const parsed = milestoneLadderSchema.safeParse(value);
    return parsed.success ? { ok: parsed.data } : { error: parsed.error.message };
  });
}

const suffixes = [0, 0.5, 1 / 36, 0.999999999999, 1e-9, 2 ** -30, 35 / 36, 0.1, 0.25];
for (let i = 0; i < 200; i++) suffixes.push(rand());
for (let i = 0; i < 40; i++) suffixes.push(int(36 ** 3) / 36 ** 3, rand() * 1e-5);
suffixes.forEach((value, i) => {
  const now = 1_700_000_000_000 + i;
  Date.now = () => now;
  Math.random = () => value;
  call(`id-${i}`, "id", [now, value], () => generateCampaignId());
});

record.write();
