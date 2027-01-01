// The held-out golden runs: the scripts of heldout-scripts.json walked by the original's own
// harness. Whole-chain scripts and scripts with seats need different module edges, so each has a
// file of its own (heldout-whole.ts, heldout-seats.ts) that calls this.
import { readFileSync } from "node:fs";
import { test } from "vitest";
import { textOf, type ProviderCall, type Step } from "../../../../src/tests/helpers/golden-run-edges.js";
import { GOLDEN_RUN_TIMEOUT_MS, runGolden, settledWhenAnswered } from "../../../../src/tests/helpers/golden-run-harness.js";

interface ScriptedStep {
  readonly step: string;
  readonly seat?: string;
  /** What the call's first or last message must hold. */
  readonly holds?: string;
  readonly text?: string;
  readonly calls?: ReadonlyArray<{ id: string; name: string; input: Record<string, unknown> }>;
  readonly error?: string;
}
interface Script {
  readonly name: string;
  readonly chain?: readonly string[];
  readonly request: string;
  readonly steps: readonly ScriptedStep[];
}

/** `{{text*n}}` is the text n times over. */
const expand = (source: string): string =>
  source.replace(/\{\{(.+?)\*(\d+)\}\}/gu, (_all, text: string, times: string) => text.repeat(Number(times)));

const toStep = (s: ScriptedStep): Step => ({
  step: s.step,
  ...(s.seat === undefined ? {} : { seat: s.seat }),
  check: (call: ProviderCall) =>
    s.holds === undefined || textOf(call.messages[0]).includes(s.holds) || textOf(call.messages.at(-1)).includes(s.holds)
      ? undefined
      : `neither end of the talk holds "${s.holds}"`,
  reply:
    s.error !== undefined
      ? new Error(s.error)
      : { text: s.text ?? "", toolCalls: [...(s.calls ?? [])], stopReason: s.calls ? "tool_use" : "end_turn" },
});

export function heldout(seats: boolean): void {
  const scripts = JSON.parse(expand(readFileSync(new URL("./heldout-scripts.json", import.meta.url), "utf8"))) as Script[];
  const only = process.env["SB_HELDOUT_ONLY"]?.split(",");
  for (const script of scripts.filter((s) => (s.chain !== undefined) === seats)) {
    if (only && !only.includes(script.name)) continue;
    test(script.name, async () => {
      await runGolden({
        name: script.name,
        request: script.request,
        script: script.steps.map(toStep),
        ...(script.chain ? { chain: script.chain } : {}),
        settled: settledWhenAnswered,
      });
      // A run's vault may still say that its database is closed: not in the next run's lines.
      await new Promise((resolve) => setTimeout(resolve, 500));
    }, GOLDEN_RUN_TIMEOUT_MS);
  }
}
