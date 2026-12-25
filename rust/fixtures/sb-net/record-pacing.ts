// Records the start pacing of `fetchWithRetry` under each spelling of
// PROVIDER_MIN_REQUEST_INTERVAL_MS, which the module reads as it loads.
//   node crates/sb-replay/node/record.mjs fixtures/sb-net/record-pacing.ts fixtures/sb-net/pacing.json
import { tmpdir } from "node:os";
import path from "node:path";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";

const realSetImmediate = setImmediate;
const T0 = Date.UTC(2030, 0, 1);
let now = T0;
let serial = 0;
let timers: Array<{ at: number; id: number; fn: () => void }> = [];
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
  const timer = { at: now + Math.max(1, Math.trunc(Number(ms) || 0)), id: ++serial, fn };
  timers.push(timer);
  return timer;
};
Date.now = () => now;
const tick = () => new Promise<void>((resolve) => realSetImmediate(resolve));

const { createLogger } = await import("../../../src/utils/logger.js");
createLogger("error", path.join(tmpdir(), "sb-net-pacing.log"));
const record = recorder("sb-net/W2-NET");

/** `[at, provider]`: when each call is made. */
const CALLS: Array<[number, string]> = [
  [0, "A"], [0, "A"], [0, "B"], [0, "A"], [100, "B"], [200_000, "A"], [200_000, "A"],
];
const VALUES = ["250", " 250 ", "1.9", "0.5", "0", "-3", "abc", "", "99999", "1e3", "0x40", "Infinity"];

let n = 0;
for (const value of VALUES) {
  process.env["PROVIDER_MIN_REQUEST_INTERVAL_MS"] = value;
  const retry = await import(`../../../src/common/fetch-with-retry.js?pacing=${++n}`);
  now = T0;
  await record.caseAsync(`pacing ${n}`, "pacing", { value, calls: CALLS }, async () => {
    const sent: Array<[number, number]> = [];
    let open = CALLS.length;
    CALLS.forEach(([at, provider], id) => {
      // The id rides in the URL: one stub serves every call.
      const own = () => {
        void retry
          .fetchWithRetry(`https://p.test/${id}`, {}, { callerName: provider })
          .then(() => open--);
      };
      (globalThis as any).fetch = async (url: string) => {
        sent.push([Number(url.split("/").pop()), now - T0]);
        return new Response(null, { status: 200 });
      };
      if (at === 0) own();
      else setTimeout(own, at);
    });
    for (let i = 0; i < 200 && open > 0; i++) {
      for (let t = 0; t < 4; t++) await tick();
      timers.sort((a, b) => a.at - b.at || a.id - b.id);
      const next = timers.shift();
      if (!next) continue;
      now = Math.max(now, next.at);
      next.fn();
    }
    if (open > 0) throw new Error("the case did not end");
    return sent;
  });
}
record.write();
