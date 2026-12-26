// The budget and limit functions, the supervisor run budget, the flag ids and the factory's
// refusal, on drawn inputs: what each answers, what it asked of the budget manager, in order,
// and what it logged.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, int, maybe, pick, seed, some } from "../../sb-turn/W7-TURN1/common.js";
import { logs } from "../../sb-turn/W7-TURN1/logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import * as budget from "../../../../src/agent-core/engine/budget.js";
import { resolveFlagSetById } from "../../../../src/agent-core/runner/flags.js";
import { selectAgentRunner } from "../../../../src/agent-core/runner/runner-factory.js";
import { supervisorRunBudget } from "../../../../src/agents/orchestrator-supervisor-budget.js";

pin({ now: 1_800_000_000_000, seed });
createLogger("debug", join(tmpdir(), "eng1-surfaces.log"));
const rec = recorder("W7-ENG1-surfaces");

const money = () => pick([0, 1, 2.5, 10, -1, 0.1]);
const manager = () =>
  chance(0.15) ? null : {
    config: maybe(0.85, () => ({ interactiveTokenBudget: maybe(0.9, () => pick([-1, -2, 0, 1000, 500.5, -1.5, null])) ?? null })),
    snapshot: maybe(0.8, () => ({
      global: { daily: { usedUsd: money(), limitUsd: money() }, monthly: { usedUsd: money(), limitUsd: money() } },
      estimates: maybe(0.6, () => ({ outstandingUsd: money(), reconciledUsd: maybe(0.7, money) })),
    })),
  };
const task = () => ({
  interactiveTokenBudget: pick([-1, 0, 4000, 123.5]), interactiveMaxIterations: pick([0, 1, 25, -3]),
  backgroundEpochMaxIterations: pick([0, 1, 40]), backgroundAutoContinue: chance(0.6), interactiveAutoContinue: chance(0.5),
  backgroundMaxEpochs: pick([0, 1, 3]),
});

const depsOf = (x: any, calls: string[]) => ({
  unifiedBudgetManager: () => {
    calls.push("get");
    const m = x.manager;
    return m && {
      getConfig: () => { calls.push("config"); return m.config; },
      getSnapshot: () => { calls.push("snapshot"); return m.snapshot; },
    };
  },
  taskConfig: x.task, maxIterations: x.maxIterations,
  streamInitialTimeoutMs: x.initial, streamStallTimeoutMs: x.stall,
});

const J = (v: any) => JSON.stringify(v, (_k, n) => (typeof n === "number" && !Number.isFinite(n) ? String(n) : n));

logs();
for (let i = 0; i < 400; i++) {
  const x = { manager: manager(), task: task(), maxIterations: maybe(0.5, () => pick([0, 1, 10, 100])), initial: pick([600000, 1]), stall: pick([300000, 2]), completed: int(5) };
  await rec.caseAsync(`budget ${i}`, "budget", x, async () => {
    const out: string[] = [];
    const run = async (name: string, f: (deps: any) => unknown) => {
      const calls: string[] = [];
      const value = J(f(depsOf(x, calls)));
      // The logger hands its lines to the ring on a later turn.
      await new Promise((resolve) => setImmediate(resolve));
      out.push(`${name} ${value} ${calls.join(",")} ${logs().join(";")}`);
    };
    await run("live", budget.getLiveInteractiveTokenBudget);
    await run("cap", budget.resolveLiveOutputTokenCap);
    await run("cost", budget.resolveLiveCostCapUsd);
    await run("unreserved", budget.resolveUnreservedCostCapUsd);
    await run("seed", budget.buildPolicySeed);
    await run("limit", budget.getInteractiveIterationLimit);
    await run("epochLimit", budget.getBackgroundEpochIterationLimit);
    await run("interactiveOn", (d) => budget.canAutoContinueInteractiveEpoch(d, x.completed));
    await run("backgroundOn", (d) => budget.canAutoContinueBackgroundEpoch(d, x.completed));
    return out;
  });
}

for (let i = 0; i < 80; i++) {
  const x = { manager: manager(), spends: some(4, () => pick([0, 0.3, 2, 100])) };
  await rec.caseAsync(`supervisor ${i}`, "supervisor", x, async () => {
    const calls: string[] = [];
    const scope = supervisorRunBudget(depsOf(x, calls).unifiedBudgetManager);
    const out: string[] = [];
    for (const usd of x.spends) {
      await scope.within(async (b) => {
        out.push(J([b.remainingCostUsd(), b.remainingOutputTokens()]));
        b.debit({ inputTokens: 1, outputTokens: 2, costUsd: usd });
        out.push(J([b.remainingCostUsd(), b.spentOutputTokens()]));
      });
      out.push(calls.join(","));
    }
    return out;
  });
}

const IDS = [
  undefined, "", "   ", "all-v1", " all-v1 ", "v1-driver+failure-ledger-only", "v1-driver+failure-ledger+run-clock",
  "v1-driver+failure-ledger+run-clock+silence-accumulator", "v1-driver+full-control-plane", "v2-worker-only+full-control-plane",
  "v2-worker+background+full-control-plane", "v2-all-routes+full-control-plane", "v2-all+scoring+capability",
  "v2-all+scoring+capability+streaming", "\uFEFFv2-all+scoring+capability\u00a0", "\nv2-all+scoring+capability\t", "nope", "ALL-V1",
  "v2-all", "a\"b", "😀", "\u200bv2-all+scoring+capability", "\u180eall-v1",
];
IDS.forEach((id, i) => rec.case(`flags ${i}`, "flags", { id }, () => {
  const f = resolveFlagSetById(id);
  return [f.id, f.capabilityRegistry, f.streamVisibleTokens];
}));

for (const mode of ["interactive", "background", "worker", "supervisor-node"] as const) {
  rec.case(`factory ${mode}`, "factory", { mode }, () => { selectAgentRunner({} as any, mode); return null; });
}
rec.write();
