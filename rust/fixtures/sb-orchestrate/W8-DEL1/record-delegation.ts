// Records whole delegations of the original (`world.ts`). Run through record.mjs.
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { quietLog, run, type Scenario } from "./world.js";

type Commit = NonNullable<Scenario["lease"]>;
const scratch = mkdtempSync(join(tmpdir(), "del1-"));
quietLog(join(scratch, "strada.log"));

const short = (ms: number) => [{ name: "code_review", tier: "cheap", timeoutMs: ms, maxIterations: 4 }];
const one = [{ type: "code_review" }];
const scenarios: Scenario[] = [
  { name: "a code review completes", calls: one },
  { name: "documentation completes", calls: [{ type: "documentation", context: "The API changed." }] },
  { name: "analysis runs on the standard tier", calls: [{ type: "analysis" }] },
  { name: "implementation runs on the standard tier", calls: [{ type: "implementation" }] },
  { name: "a long answer is cut in the log", calls: one, answers: [{ text: "x".repeat(199) + "\u{1F600}tail" }] },
  { name: "a lease is committed and released", calls: one, lease: { written: ["Assets/A.cs"] } },
  { name: "a shortfall is appended to the content", calls: one, lease: { written: ["Assets/A.cs"], conflicts: ["notes.txt"], removed: ["old.txt"], under: "/kept/conflicts" } },
  { name: "a commit that fails a file fails the delegation", calls: one, lease: { failed: ["Assets/A.cs"] } },
  { name: "a commit that throws keeps the workspace", calls: one, lease: { throws: "the write lock was not taken" } },
  { name: "a refused request escalates one tier", calls: one, answers: [{ status: 400 }, { text: "Done at last." }], lease: { written: [] } },
  { name: "a second failure is the answer", calls: one, answers: [{ status: 400 }] },
  { name: "premium has nowhere to escalate", calls: [{ type: "heavy" }], types: [{ name: "heavy", tier: "premium", timeoutMs: 60_000, maxIterations: 4 }], answers: [{ status: 400 }] },
  { name: "a run out of time is a timeout", calls: one, types: short(5000), answers: [{ hang: true }] },
  { name: "the caller cancels while it runs", calls: one, types: short(60_000), answers: [{ hang: true }], cancelAtMs: 2000, lease: { written: ["Assets/A.cs"] } },
  { name: "a cancelled caller starts nothing", calls: one, cancelBefore: true },
  { name: "shutdown cancels what runs", calls: one, types: short(60_000), answers: [{ hang: true }], shutdownAtMs: 1000, lease: { written: [] } },
  { name: "an unknown type", calls: [{ type: "nothing" }] },
  { name: "one slot, two calls", calls: [{ type: "code_review" }, { type: "documentation" }], maxConcurrent: 1, answers: [{ text: "Done.", delayMs: 500 }] },
  { name: "the agent cap is spent", calls: one, cap: 0 },
  { name: "the cap is committed by the sibling", calls: [{ type: "code_review" }, { type: "documentation" }], cap: 0.001, answers: [{ text: "Done.", delayMs: 500 }] },
  { name: "the calling run's budget is spent", calls: one, runBudget: { costUsd: 0, outputTokens: 100 } },
  { name: "three timeouts refuse the type", calls: one, history: ["timeout", "timeout", "timeout"] },
  { name: "one timeout raises the budget", calls: one, history: ["timeout"] },
  { name: "a tier outside a strict chain", calls: one, chain: ["ollama"], exhaustive: true },
  { name: "a cost the ledger refuses fails the delegation", calls: one, ledgerRefuses: true },
  { name: "an estimate the ledger refuses replaces the timeout", calls: one, types: short(5000), answers: [{ hang: true }], ledgerRefuses: true },
];

// Every seam a run awaits or calls out through, cancelled and shut down from inside it.
const ran: Commit = { written: ["Assets/A.cs"] };
for (const how of ["cancel", "shutdown"] as const) {
  for (const at of ["started", "acquire", "asked", "commit", "completed", "release"]) {
    scenarios.push({ name: `${how} at ${at}`, calls: one, lease: ran, inject: { at, how } });
  }
  for (const at of ["asked", "failed", "release"]) {
    scenarios.push({ name: `${how} at ${at} of a failing run`, calls: one, lease: { written: [] }, answers: [{ status: 400 }], inject: { at, how } });
  }
}
scenarios.push({ name: "shutdown past its deadline leaves the commit running", calls: one, lease: ran, commitDelayMs: 30_000, settleMs: 1000, inject: { at: "commit", how: "shutdown" } });

const record = recorder("W8-DEL1 delegation");
const only = process.env.DEL1_ONLY;
for (const [index, scenario] of scenarios.entries()) {
  if (only && !scenario.name.includes(only)) continue;
  console.error(`# ${scenario.name}`);
  const folder = join(scratch, `scenario-${index}`);
  mkdirSync(folder);
  await record.caseAsync(scenario.name, "delegate", scenario, () => run(scenario, index, folder));
}
record.write();
process.exit(0);
