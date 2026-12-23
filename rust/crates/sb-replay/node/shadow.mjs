// Preloaded into the original in a shadow or crash run: the only network is the local provider
// sink (`SB_SINK_ORIGIN`), and the clock and ids can be pinned (`SB_PIN_NOW`, `SB_PIN_SEED`).
import crypto from "node:crypto";
import dgram from "node:dgram";
import dns from "node:dns";
import { syncBuiltinESMExports } from "node:module";
import net from "node:net";
import { random } from "./recorder.mjs";

const sink = process.env.SB_SINK_ORIGIN ? new URL(process.env.SB_SINK_ORIGIN) : undefined;
const refused = (what) => new Error(`sb-replay: no network in a shadow run (${what})`);
const refuse = (what) => () => {
  throw refused(what);
};

const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (...args) {
  // `connect(options)`, `connect(port, host)`, or the list `net.connect` normalises them to.
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  const to = typeof first === "object" ? first : { port: first, host: args[1] };
  if (sink && Number(to?.port) === Number(sink.port) && to.host === sink.hostname) {
    return connect.apply(this, args);
  }
  throw refused("connect");
};
net.Server.prototype.listen = refuse("listen");
dgram.Socket.prototype.send = refuse("datagram");
dns.lookup = refuse("lookup");
dns.promises.lookup = refuse("lookup");
const fetch = globalThis.fetch;
globalThis.fetch = async (input, init) => {
  const url = new URL(input?.url ?? input);
  if (sink && url.origin === sink.origin) return fetch(input, init);
  throw refused(`fetch ${url.origin}`);
};

if (process.env.SB_PIN_NOW !== undefined) {
  const now = Number(process.env.SB_PIN_NOW);
  globalThis.Date = class extends Date {
    constructor(...args) {
      if (args.length === 0) super(now);
      else super(...args);
    }
    static now() {
      return now;
    }
  };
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
