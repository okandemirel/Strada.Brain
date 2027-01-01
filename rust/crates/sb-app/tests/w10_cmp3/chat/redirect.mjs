// Preloaded into the original in the chat scripts: the services' hosts are the fake server on
// loopback (`SB_FAKE_CHAT`), over plain TCP. The shadow run's own fence is loaded first, so that
// these names are looked up and connected to here and nowhere else.
import "../../../../sb-replay/node/shadow.mjs";
import dns from "node:dns";
import { syncBuiltinESMExports } from "node:module";
import net from "node:net";
import tls from "node:tls";

const port = Number(process.env.SB_FAKE_CHAT);
const services = /(^|\.)(telegram\.org|slack\.com|discord\.com|discord\.gg|discordapp\.com)$/;
/** An address that passes the check against private ones and is never connected to. */
const ADDRESS = "93.184.216.34";

const tlsConnect = tls.connect;
tls.connect = function (...args) {
  const options = typeof args[0] === "object" ? args[0] : typeof args[2] === "object" ? args[2] : {};
  const host = options.servername || options.host || (typeof args[1] === "string" ? args[1] : "");
  if (!services.test(host) && options.host !== ADDRESS) return tlsConnect.apply(this, args);
  const socket = net.connect({ host: "127.0.0.1", port });
  const done = args.findLast((a) => typeof a === "function");
  socket.once("connect", () => {
    socket.emit("secureConnect");
    done?.();
  });
  socket.alpnProtocol = false;
  socket.authorized = true;
  socket.encrypted = true;
  return socket;
};

const lookup = dns.lookup;
dns.lookup = function (host, options, callback) {
  if (!services.test(host)) return lookup.apply(this, arguments);
  const done = typeof options === "function" ? options : callback;
  process.nextTick(() => (options?.all ? done(null, [{ address: ADDRESS, family: 4 }]) : done(null, ADDRESS, 4)));
};
const lookupPromise = dns.promises.lookup;
dns.promises.lookup = async function (host, options) {
  if (!services.test(host)) return lookupPromise.apply(this, arguments);
  return options?.all ? [{ address: ADDRESS, family: 4 }] : { address: ADDRESS, family: 4 };
};
syncBuiltinESMExports();
