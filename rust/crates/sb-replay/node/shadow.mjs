// Preloaded into the original in a shadow or crash run: the only network is the local provider
// sink (`SB_SINK_ORIGIN`), and the clock and ids can be pinned (`SB_PIN_NOW`, `SB_PIN_SEED`).
import crypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { fence, inherit } from "./fence.mjs";
import { random } from "./recorder.mjs";

const sink = process.env.SB_SINK_ORIGIN ? new URL(process.env.SB_SINK_ORIGIN) : undefined;
const refused = (what) => new Error(`sb-replay: no network in a shadow run (${what})`);

// A daemon under test also listens on loopback and talks to the fakes the test runs:
// `SB_FENCE_LOCAL` names the ports it may reach there, its own among them.
const local = new Set((process.env.SB_FENCE_LOCAL ?? "").split(",").filter(Boolean).map(Number));
const loopback = (host) => host === undefined || host === "127.0.0.1" || host === "localhost" || host === "::1";
fence(
  refused,
  (to) =>
    (sink && Number(to?.port) === Number(sink.port) && to.host === sink.hostname) ||
    (local.has(Number(to?.port)) && loopback(to.host)),
  { listen: local.size > 0 },
);
const fetch = globalThis.fetch;
globalThis.fetch = async (input, init) => {
  const url = new URL(input?.url ?? input);
  if (sink && url.origin === sink.origin) return fetch(input, init);
  if (local.has(Number(url.port)) && loopback(url.hostname)) return fetch(input, init);
  // A daemon reports what it could not reach, as it would with nothing there.
  if (local.size > 0) throw new TypeError("fetch failed");
  throw refused(`fetch ${url.origin}`);
};
inherit(import.meta.url);

if (process.env.SB_PIN_NOW !== undefined) {
  const now = Number(process.env.SB_PIN_NOW);
  const Real = Date;
  Real.now = () => now;
  // A proxy, not a subclass: a date made natively stays a `Date`, and `Date()` still answers.
  globalThis.Date = new Proxy(Real, {
    construct: (target, args, as) => Reflect.construct(target, args.length ? args : [now], as),
    apply: () => new Real(now).toString(),
  });
  Real.prototype.constructor = globalThis.Date;
}
if (process.env.SB_PIN_SEED !== undefined) {
  const next = random(Number(process.env.SB_PIN_SEED));
  Math.random = next;
  crypto.randomUUID = () => {
    const hex = Array.from({ length: 32 }, () => Math.floor(next() * 16).toString(16)).join("");
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-4${hex.slice(13, 16)}-a${hex.slice(17, 20)}-${hex.slice(20)}`;
  };
}
syncBuiltinESMExports();
