// Preloaded into the original by the scenario `heartbeat_at` (W12-CMP4): the first of the
// imports that `src/core/bootstrap.ts` makes between starting the heartbeat and making the
// reasoning loop takes `SB_CMP2_CORE_DELAY_MS` longer. The port is delayed at the same place.
import { registerHooks } from "node:module";

const ms = Number(process.env.SB_CMP2_CORE_DELAY_MS ?? 0);
let slept = false;

registerHooks({
  resolve(specifier, context, next) {
    if (!slept && specifier.endsWith("agent-core/agent-core.js")) {
      slept = true;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
    }
    return next(specifier, context);
  },
});
