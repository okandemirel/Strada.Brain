// Preloaded into every recording: nothing may leave the machine while a case is recorded.
import dgram from "node:dgram";
import dns from "node:dns";
import net from "node:net";

const refuse = (what) => () => {
  throw new Error(`sb-replay: no network while recording (${what})`);
};
net.Socket.prototype.connect = refuse("connect");
net.Server.prototype.listen = refuse("listen");
dgram.Socket.prototype.send = refuse("datagram");
dns.lookup = refuse("lookup");
dns.promises.lookup = refuse("lookup");
globalThis.fetch = refuse("fetch");
