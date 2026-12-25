// Records `src/identity/crash-recovery.ts` and `src/dashboard/metrics.ts`.
import { buildCrashRecoveryContext, formatDowntime } from "../../../../src/identity/crash-recovery.js";
import { MetricsCollector } from "../../../../src/dashboard/metrics.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { START, chance, int, pick, plain, rand, setNow, thrown, world } from "./world.js";

const record = recorder("sb-records/W4-REC1/misc");
const durations = [0, -5, 1, 59999, 60000, 61000, 119999, 120000, 3599999, 3600000, 3660000, 7200000, 7320000, 86399999, 86400000, 90000000, 172800000, 176400000, 1e15, 1e300, NaN, Infinity];
for (let i = 0; i < 40; i++) durations.push(int(400_000_000) - 1000 + (chance(0.3) ? 0.5 : 0));
durations.forEach((ms, i) => record.case(`downtime ${i}`, "formatDowntime", ms, () => formatDowntime(ms)));

const trees = [{ rootId: "g", sessionId: "s", taskDescription: "t", nodes: [], createdAt: 1 }];
let n = 0;
for (const wasCrash of [true, false]) {
  for (const previous of [undefined, 0, START - 90_000]) {
    for (const interrupted of [null, [], trees]) {
      setNow(START);
      const state = { lastActivityTs: START - 5000, bootCount: 3, ...(previous === undefined ? {} : { previousSessionActivityTs: previous }) };
      record.case(`context ${n++}`, "context", { wasCrash, state, interrupted: interrupted?.length ?? null }, () => {
        const context = buildCrashRecoveryContext(wasCrash, state as any, interrupted as any);
        return context && { ...context, interruptedTrees: context.interruptedTrees.length };
      });
    }
  }
}

type Step = [string, ...any[]];
function session(name: string, steps: Step[]) {
  const w = world();
  setNow(START);
  const metrics = new MetricsCollector();
  const kept: any[] = [];
  const seen: any[] = [];
  const run = ([op, ...a]: Step): unknown => {
    switch (op) {
      case "now": setNow(a[0]); return undefined;
      case "observe":
        metrics.setToolCallObserver(
          a[0] === "off" ? undefined : (name, ms, success) => {
            seen.push([name, ms, success]);
            if (a[0] === "throws") throw new Error("boom");
          },
        );
        return undefined;
      case "seen": return seen.slice();
      case "keep": kept.push(metrics.getSnapshot(a[0] ?? undefined)); return undefined;
      case "kept": return JSON.stringify(kept[a[0]]);
      // As the text, so that the order of the keys is compared too.
      case "snapshot": return JSON.stringify(metrics.getSnapshot(a[0] ?? undefined));
      case "errors": return JSON.stringify(metrics.getRecentToolErrors());
      default: return plain((metrics as any)[op](...a.map((x) => (x === null ? undefined : x))));
    }
  };
  const out = steps.map((step) => {
    try {
      return { ok: run(step) };
    } catch (error) {
      return thrown(error, w.clean);
    }
  });
  record.case(name, "session", { steps }, () => out);
  w.done();
}

session("basics", [
  ["getStartTime"], ["snapshot"], ["recordMessage"], ["recordTokenUsage", 10, 20, "a"], ["now", START + 1234], ["recordTokenUsage", 1.5, -2, "b"],
  ["setActiveSessions", 3], ["getActiveSessions"], ["setReadOnlyMode", true], ["recordSecretSanitized"], ["recordSecretSanitized", 4], ["recordSecretSanitized", 0], ["recordToolBlocked"],
  ["snapshot", { totalEntries: 2, hasAnalysisCache: false }],
  ["observe", "throws"], ["recordToolCall", "shell", 12, false, "failed: password=hunter2hunter2 at /srv"], ["observe", "on"], ["recordToolCall", "10", 1, true], ["recordToolCall", "2", 1, false, ""], ["recordToolCall", "read", 3, false], ["observe", "off"], ["recordToolCall", "2", 1, false, "nope \ud800"],
  ["seen"], ["snapshot"], ["errors"], ["keep"], ["recordToolCall", "shell", 1, false, "second"], ["recordToolCall", "new", 1, false, "third"], ["recordMessage"], ["kept", 0], ["snapshot"],
]);
session("limits", [
  ["keep"],
  ...Array.from({ length: 105 }, (_, i): Step => ["recordTokenUsage", i, i, `p${i % 3}`]),
  ...Array.from({ length: 23 }, (_, i): Step => ["recordToolCall", "t", i, false, `e${i}`]),
  ["keep"], ["recordToolCall", "t", 0, false, "last"], ["kept", 0], ["kept", 1], ["snapshot"],
]);
for (let i = 0; i < 6; i++) {
  session(`drawn ${i}`, [...Array.from({ length: 80 }, (): Step => pick<() => Step>([
    () => ["recordMessage"], () => ["recordTokenUsage", int(1000), rand(), pick(["x", "y", ""])], () => ["setActiveSessions", int(9)],
    () => ["recordToolCall", pick(["a", "b", "3", "1", "__proto__"]), int(50), chance(0.4), pick([null, "", "m", "token=abcdefghijklmnop123456"])],
    () => ["now", START + int(100000)], () => ["recordToolBlocked"],
  ])()), ["snapshot"], ["errors"]]);
}
record.write();
