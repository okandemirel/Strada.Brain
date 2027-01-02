// Records, with the recorder of W9-CAM3 (record-settle.ts), the branches of the settle that none of
// the earlier cases went through: a look check that throws, a parked last sprint, and the catch arms
// around the test record and around getStatus. The steps before each are those of the held-out
// "delivered" case.
//   node rust/crates/sb-replay/node/record.mjs <this file> <fixture.json>
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

const held = JSON.parse(readFixtureText(join(dirname(fileURLToPath(import.meta.url)), "../W9-CAM3/held-out-scenarios.json")));
const delivered = held.find((s: any) => s.name === "delivered");
// Ladder of one sprint, the proofs and the scenes; then the play-through record and the settle.
const before: any[] = delivered.steps.slice(0, -5);
const played: any[] = delivered.steps.slice(-5, -3);
const done: any[] = delivered.steps.slice(-3);
const frame = held.find((s: any) => s.name === "delivered with a frame to show").steps.find((s: any) => s[0] === "file64");
const look = held.find((s: any) => s.name === "the look does not match").steps.find((s: any) => s[0] === "file" && s[1] === "docs/GDD.md");
const milestone = (sets: string) => ["sql", `UPDATE campaigns SET milestones_json=json_set(milestones_json,${sets}) WHERE id='{id1}'`];
const two = ["set", "ladder", { milestones: [1, 2].map((n) => ({ title: `Sprint ${n}`, prompt: "Build.", coveredSections: ["Loop"], deliverables: ["a scene"] })), excluded: [], uncoveredSections: [], totalSections: 3, minMilestones: 1, maxMilestones: 4 }];
const twoSprints: any[] = before.slice(0, 4).map((s) => (s[1] && s[0] === "set" && s[1] === "ladder" ? two : s));
const end = (status: string, output: string) => [["task", "t1", { status }], ["emit", `task:${status}`, "t1", output], ["advance", 100_000]];

const scenarios: any[] = [];
const add = (name: string, steps: any[], options: object = {}) => scenarios.push({ name, options: { ...delivered.options, ...options }, steps });

add(
  "the look bounce cannot be submitted",
  [...before.map((s) => (s[0] === "file" && s[1] === "docs/GDD.md" ? look : s)), ["set", "vision", { text: "It is a square.\nMATCH: no" }], ...played, ["advance", 1_000], frame, ["set", "throws", ["submit"]], ...done],
  { vision: true },
);
add(
  "the last sprint is parked and gaps are scheduled before delivery",
  // It asks for a frame that is never captured, and its bounces are spent: the scope gate parks it.
  [...before.map((s) => (s[0] === "set" && s[1] === "ladder" ? ["set", "ladder", { ...s[2], milestones: [{ ...s[2].milestones[0], prompt: "Build the whole game. Capture a frame." }] }] : s)), ["set", "audit", ["the storm never comes"]], ["set", "resolve", { all: "open" }], milestone(`'$[0].scopeBounces',9`), ...played, ...done, ...played, ...done.map((s) => s.map((x: any) => (x === "t1" ? "t2" : x)))],
  { scopeGateMode: "on" },
);
for (const nth of [1, 2, 3, 4]) {
  add(`a verdict of an earlier attempt, lineage read ${nth} fails`, [...twoSprints, milestone(`'$[0].testVerdict','9 of 9 passed earlier','$[0].testRunSource','nunit','$[0].testVerdictUnfiltered',json('true')`), ["set", "throws", [`findLatestLineageTask#${nth}`]], ...done]);
}
for (const nth of [1, 2, 3, 4, 5, 6]) {
  add(`cancelled by nobody with the attempts spent, status read ${nth} fails`, [...twoSprints, milestone(`'$[0].attempts',9`), ["set", "throws", [`getStatus#${nth}`]], ...end("cancelled", "")]);
}

const at = join(mkdtempSync(join(tmpdir(), "w12-branches-")), "scenarios.json");
writeFileSync(at, JSON.stringify(scenarios));
// As the held-out recording: the planner answers "complete", and an unchanged row is written "=".
(globalThis as any).cam3Held = true;
(globalThis as any).cam3Scenarios = at;
await import("../W9-CAM3/record-settle.js");
