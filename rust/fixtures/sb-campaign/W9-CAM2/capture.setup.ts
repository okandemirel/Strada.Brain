// Records each call a test itself makes to an exported helper of campaign-manager.ts, under the
// test's name. Calls the module makes on itself do not pass through here.
import { basename, join } from "node:path";
import { afterAll, expect, vi } from "vitest";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const held = vi.hoisted(() => ({ cases: [] as { name: string; op: string; input: unknown; out: unknown }[], counts: new Map<string, number>() }));

vi.mock("../../../../src/campaign/campaign-manager.js", async (original) => {
  const real: any = await original();
  const copy = (v: unknown) => JSON.parse(JSON.stringify(v ?? null, (_, x) => (x === Infinity ? "Infinity" : x)));
  const out: any = { ...real };
  for (const op of [
    "isOutageCausedSettle", "isArtGap", "gddNameDistance", "repairsForRequirement", "withRepairBudget", "requirementKey",
    "stripTimeBoxDirectives", "hasUnmeasurableProof", "proofsSpanTwoRevisions", "coverageRequirementOf", "closureHolds",
    "capabilityGapWork", "reconcileCapabilityGaps", "unscheduledGaps", "openLedgerRows", "restoreLegacyWordings",
    "attemptRunId", "rememberOwnedTask", "proofSignature",
  ]) {
    out[op] = (...args: any[]) => {
      const input = copy(args);
      const ret = real[op](...args);
      const test = expect.getState().currentTestName ?? "(load)";
      const n = held.counts.get(test) ?? 0;
      held.counts.set(test, n + 1);
      // The two that change what they are given also say what they left.
      const changed = op === "reconcileCapabilityGaps" || op === "rememberOwnedTask";
      // One test calls rememberOwnedTask hundreds of times in a row; its first sixty tell it all.
      const after = op === "reconcileCapabilityGaps" ? args[0].map((m: any) => [m.status ?? "", m.coverageGap ?? null]) : args[0];
      if (n < 60) held.cases.push({ name: `${test} #${n}`, op, input, out: copy(changed ? { ret: ret ?? null, after } : ret) });
      return ret;
    };
  }
  return out;
});

afterAll(() => {
  if (held.cases.length === 0) return;
  const file = basename(expect.getState().testPath!, ".test.ts");
  const record = recorder(`sb-campaign/W9-CAM2 (${file}.test.ts)`);
  for (const c of held.cases) record.case(c.name, c.op, c.input, () => c.out);
  record.write(join(import.meta.dirname, `tests-${file.replace(/^campaign-/, "")}.json`));
});
