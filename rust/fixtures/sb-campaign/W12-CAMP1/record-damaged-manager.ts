// Records, with the recorder of W9-CAM3 (record-settle.ts), what the manager does with a campaign
// whose stored ladder is damaged while a sprint runs: a value of the wrong type, a key that is
// gone, or one id held twice. The steps around the damage are those of the W9-CAM3 cases.
//   node rust/crates/sb-replay/node/record.mjs <this file> <fixture.json>
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const all: any[] = ["settle-scenarios", "held-out-scenarios"].flatMap((f) => JSON.parse(readFixtureText(join(here, "../W9-CAM3", `${f}.json`))));

// Each case with the sprint that runs when the damage lands.
const BASES: [string, number, number][] = [
  ["sprint green, the next one starts, then nothing proves the last", 0, 99],
  ["failed until the attempts are spent, then revived, then stopped", 0, 17],
  ["the time box is narrowed, then ends it", 0, 99],
  ["a gap sprint moves on to the next gap", 1, 99],
  ["a pending final proof sprint is run", 2, 99],
  ["an old final: a repair is owed for good", 2, 99],
  ["rules on: failed until it is parked", 0, 99],
  ["delivered", 0, 99],
];
const DAMAGE: Record<string, (k: number) => string> = {
  "status is no status": (k) => `json_set(M,'$[${k}].status','weird')`,
  "status is a number": (k) => `json_set(M,'$[${k}].status',3)`,
  "status is gone": (k) => `json_remove(M,'$[${k}].status')`,
  "the others have no status": (k) => `json_remove(M,'$[${k === 0 ? 1 : 0}].status')`,
  "title is a number": (k) => `json_set(M,'$[${k}].title',5)`,
  "title is gone": (k) => `json_remove(M,'$[${k}].title')`,
  "texts are numbers": (k) => `json_set(M,'$[${k}].resultExcerpt',7,'$[${k}].commitNote',3,'$[${k}].testVerdict',5,'$[${k}].capabilityGap',4)`,
  "proofs are wrong": (k) => `json_set(M,'$[${k}].deliveryProofsMissing','bad','$[${k}].testFailures','bad','$[${k}].structureFindings',4)`,
  "the next sprint has its id": (k) => `json_set(M,'$[${k + 1}].id',json_extract(M,'$[${k}].id'))`,
  "the sprint before has its id": (k) => `json_set(M,'$[${Math.max(0, k - 1)}].id',json_extract(M,'$[${k}].id'))`,
  "two sprints of one id, neither is first": (k) => `json_insert(json_set(M,'$[#]',json('{"id":"mx","title":"Spare","prompt":"Spare.","status":"pending","attempts":0}')),'$[#]',json('{"id":"mx","title":"Spare too","prompt":"Spare too.","status":"pending","attempts":0}'))`,
};
// The damage that needs a next sprint, and the cases where the port still prints or keeps another
// value (RECORD-W12-CAMP1.md, "Differences that remain").
const NO_NEXT = BASES.filter(([, k], i) => k === 2 || i === 7).map(([name]) => `${name}: the next sprint has its id`);
const LEFT_OUT = new Set([
  ...NO_NEXT,
  ...["a gap sprint moves on to the next gap", "a pending final proof sprint is run", "an old final: a repair is owed for good"].map((name) => `${name}: texts are numbers`),
  ...["an old final: a repair is owed for good", "delivered"].flatMap((name) => [`${name}: title is a number`, `${name}: title is gone`]),
  "an old final: a repair is owed for good: proofs are wrong",
]);
const scenarios: any[] = [];
for (const [name, k, last] of BASES) {
  const base = all.find((s) => s.name === name);
  const at = base.steps.findIndex((s: any) => s[0] === "task" || (s[0] === "advance" && s[1] > 1e7));
  for (const [damage, sql] of Object.entries(DAMAGE)) {
    const full = `${name}: ${damage}`;
    if (LEFT_OUT.has(full)) continue;
    const step = ["sql", `UPDATE campaigns SET milestones_json=${sql(k).split("M,").join("milestones_json,")} WHERE id='{id1}'`];
    scenarios.push({ name: full, options: base.options, steps: [...base.steps.slice(0, at), step, ...base.steps.slice(at, last)] });
  }
}
// The same, where the place of the damage matters: the steps run before it, then what is added.
const spent = (k: number) => `json_set(M,'$[${k}].attempts','2','$[${k}].status',3)`;
// An older green sprint with the id of sprint k goes before the whole ladder.
const older = (k: number, all: number[]) =>
  `json_array(json_remove(json_set(json_extract(M,'$[${k}]'),'$.title','Older','$.status','green'),'$.taskId','$.taskIds'),${all.map((i) => `json_extract(M,'$[${i}]')`).join(",")}), current_milestone=${k + 1}`;
// Every write of the campaign's row after the first is refused, as if the process died there.
const oneWrite = [
  ["sql", "CREATE TABLE crash(n INTEGER)"],
  ["sql", "INSERT INTO crash VALUES(1)"],
  ["sql", "CREATE TRIGGER die BEFORE UPDATE ON campaigns WHEN (SELECT n FROM crash)<=0 BEGIN SELECT RAISE(ABORT,'killed'); END"],
  ["sql", "CREATE TRIGGER counted AFTER UPDATE ON campaigns BEGIN UPDATE crash SET n=n-1; END"],
];
const noTitle = (k: number) => DAMAGE["title is gone"]!(k);
// The steps of the base that follow are three unless the last number says otherwise.
const PLACED: [string, string, string, number, unknown[][], number?][] = [
  ["a pending final proof sprint is run", "an older sprint has its id", older(2, [0, 1, 2]), 8, []],
  ["queued gaps are drained before the final proofs", "an older sprint has its id", older(1, [0, 1]), -3, []],
  ["failed until the attempts are spent, then revived, then stopped", "attempts and status are wrong at a revival that dies after one write", spent(0), 10, oneWrite],
  ["provider outage waits and resubmits", "status is a number at a retry", DAMAGE["status is a number"]!(0), 7, []],
  ["sprint green, the next one starts, then nothing proves the last", "the last sprint has no title", noTitle(1), 4, [], 99],
  ["failed until the attempts are spent, then revived, then stopped", "no title, and a stop is recorded before a restart", noTitle(0), 4, [["sql", "UPDATE campaigns SET stop_requested_at=1 WHERE id='{id1}'"], ["restart"], ["advance", 1000]], 0],
  ["failed until the attempts are spent, then revived, then stopped", "no title, and the sprint is cancelled before its retry", noTitle(0), 10, [["task", "t2", { status: "cancelled", cancelReason: "user", deliberate: true }], ["advance", 3_600_000]], 0],
  ["a queued gap goes before a green final, which runs again", "the final's attempts and flag are text", "json_set(M,'$[2].attempts','9','$[2].deliveryVerificationBounced','yes')", -13, []],
  ["the time box is narrowed, then ends it", "status is a number at the last overrun", DAMAGE["status is a number"]!(0), -4, [], 4],
  ["completed over a red run record", "the red names are text and the record has none", "json_set(M,'$[0].testFailures','bad')", 5, []],
  ["an old final: a repair is owed for good", "the repair's closed revision is a number", "json_set(M,'$[2].coverageClosedRevision',5)", 20, [], 99],
];
for (const [name, damage, sql, place, extra, rest = 3] of PLACED) {
  const base = all.find((s) => s.name === name);
  const step = ["sql", `UPDATE campaigns SET milestones_json=${sql.split("M,").join("milestones_json,")} WHERE id='{id1}'`];
  const before = base.steps.slice(0, place);
  scenarios.push({ name: `${name}: ${damage}`, options: base.options, steps: [...before, step, ...extra, ...base.steps.slice(before.length, before.length + rest)] });
}
const at = join(mkdtempSync(join(tmpdir(), "w12-damaged-")), "scenarios.json");
writeFileSync(at, JSON.stringify(scenarios));
// As the held-out recording: an unchanged row is written "=".
(globalThis as any).cam3Held = true;
(globalThis as any).cam3Scenarios = at;
await import("../W9-CAM3/record-settle.js");
