// Preloaded into the smoke under record: nothing but loopback is reached, and what it would
// send to a provider goes to the local sink, the provider's host first in the path.
import { fence } from "../../../../crates/sb-replay/node/fence.mjs";

fence(
  (what) => new Error(`W11-COMPACT1: no network while recording (${what})`),
  (to) => to.host === "127.0.0.1" || to.path !== undefined,
  // tsx, which the persisted configuration goes through, listens on a pipe.
  { listen: true },
);
const sink = process.env.W11_SINK;
const real = globalThis.fetch;
globalThis.fetch = (input, init) => {
  const text = input instanceof Request ? input.url : String(input);
  // What is no URL is `fetch`'s own to refuse, in its words.
  const url = URL.canParse(text) ? new URL(text) : undefined;
  if (url === undefined || url.hostname === "127.0.0.1") return real(input, init);
  return real(`http://127.0.0.1:${sink}/${url.host}${url.pathname}${url.search}`, init);
};
