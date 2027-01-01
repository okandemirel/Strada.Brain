// The network fence of the original: what a recording and a shadow run preload. A Node process
// that inherits the environment is fenced too; any other program it starts is not, and neither
// is a Node process given an environment of its own.
import dgram from "node:dgram";
import dns from "node:dns";
import { syncBuiltinESMExports } from "node:module";
import net from "node:net";

/** Cuts the network off, but for the connections `allowed({ host, port })` lets through. */
export function fence(refused, allowed = () => false, { listen = false } = {}) {
  const refuse = (what) => () => {
    throw refused(what);
  };
  const connect = net.Socket.prototype.connect;
  net.Socket.prototype.connect = function (...args) {
    // `connect(options)`, `connect(port, host)`, or the list `net.connect` normalises them to.
    const first = Array.isArray(args[0]) ? args[0][0] : args[0];
    const to = typeof first === "object" ? first : { port: first, host: args[1] };
    if (allowed(to)) return connect.apply(this, args);
    throw refused("connect");
  };
  if (!listen) net.Server.prototype.listen = refuse("listen");
  dgram.Socket.prototype.send = refuse("datagram");
  // The module's own functions, and those of a resolver the program makes for itself.
  const asks = /^(lookup|resolve|reverse)/;
  for (const where of [dns, dns.promises, dns.Resolver.prototype, dns.promises.Resolver.prototype]) {
    for (const name of Object.getOwnPropertyNames(where)) {
      if (!asks.test(name)) continue;
      const real = where[name];
      // A server that may listen on loopback asks for the address it was given.
      where[name] =
        listen && name === "lookup"
          ? function (host, ...rest) {
              if (host === "127.0.0.1" || host === "localhost" || host === "::1") return real.call(this, host, ...rest);
              throw refused("lookup");
            }
          : refuse("lookup");
    }
  }
  syncBuiltinESMExports();
}

/** Has every Node process started from here on preload `url` as well. */
export function inherit(url) {
  const options = process.env.NODE_OPTIONS ?? "";
  if (!options.includes(url)) process.env.NODE_OPTIONS = `${options} --import=${url}`.trim();
}
