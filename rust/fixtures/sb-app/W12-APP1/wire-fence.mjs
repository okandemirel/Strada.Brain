// `sandbox.mjs` for a recording that talks to a sink of its own: loopback only, listening allowed.
import { fence, inherit } from "../../../crates/sb-replay/node/fence.mjs";

const loopback = new Set(["127.0.0.1", "localhost"]);
fence(
  (what) => new Error(`sb-replay: no network while recording (${what})`),
  (to) => loopback.has(to.host),
  { listen: true },
);
inherit(import.meta.url);
