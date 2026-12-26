// Records which way the installed @discordjs/rest goes once the product's `installEnvProxy` has read
// the proxy variables, and what it says where no connection is made. The proxy is this script's, on
// loopback, and names are resolved by the script. As `discord-rest.ts`, it runs by itself:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-channels/F1-DIFF/discord-route.ts \
//     > rust/fixtures/sb-channels/F1-DIFF/discord-route.json
import dns from "node:dns";
import net from "node:net";
import { createRequire } from "node:module";
import { installEnvProxy } from "../../../../src/common/env-proxy.js";

/** What each invented name resolves to; any other name has no address. */
const names: Record<string, string[]> = { "one.invalid": ["127.0.0.1"], "two.invalid": ["127.0.0.1", "127.0.0.2"] };
(dns as any).lookup = (host: string, options: any, done: any) => {
  const answer = typeof options === "function" ? options : done;
  const found = (net.isIP(host) ? [host] : names[host])?.map((address) => ({ address, family: 4 }));
  process.nextTick(() => {
    if (!found) {
      const error = Object.assign(new Error(`getaddrinfo ENOTFOUND ${host}`), { errno: -3008, code: "ENOTFOUND", syscall: "getaddrinfo", hostname: host });
      return answer(error);
    }
    return options?.all ? answer(null, found) : answer(null, found[0].address, 4);
  });
};
const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (this: net.Socket, ...args: unknown[]) {
  const first: any = Array.isArray(args[0]) ? args[0][0] : args[0];
  const host = (typeof first === "object" ? first.host : args[1]) ?? "";
  if (host !== "127.0.0.1" && !host.endsWith(".invalid")) throw new Error(`no network: ${host}`);
  return (connect as any).apply(this, args);
} as never;

const require = createRequire(import.meta.url);
const { REST } = createRequire(require.resolve("discord.js"))("@discordjs/rest");

let seen: string[] = [];
const sockets = new Set<net.Socket>();
const serve = async (name: string) => {
  const server = net.createServer((socket) => {
    sockets.add(socket);
    socket.on("error", () => {});
    socket.once("data", (data) => {
      const head = data.toString("latin1");
      const line = head.split("\r\n")[0]!;
      const auth = /\r\nproxy-authorization: ([^\r]*)/i.exec(head)?.[1];
      seen.push(`${name} ${line}${auth === undefined ? "" : ` auth=${auth}`}`);
      if (line.startsWith("CONNECT ")) return void socket.end("HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n");
      const body = `{"id":"${name}"}`;
      socket.end(`HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: ${body.length}\r\nconnection: close\r\n\r\n${body}`);
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return (server.address() as net.AddressInfo).port;
};
const ports = { A: await serve("A"), B: await serve("B"), D: await serve("D") };
const fill = (text: string) => text.replace(/\{([ABD])\}/g, (_, name: "A") => String(ports[name]));
const mask = (text: string) => Object.entries(ports).reduce((t, [name, port]) => t.split(String(port)).join(`{${name}}`), text);

const A = "http://127.0.0.1:{A}";
const B = "http://127.0.0.1:{B}";
const PLAIN = "http://one.invalid:{D}/api/v10";
const given: [Record<string, string>, string][] = [
  [{}, PLAIN],
  [{ HTTP_PROXY: A }, PLAIN],
  [{ HTTP_PROXY: "http://user:p%40ss@127.0.0.1:{A}" }, PLAIN],
  [{ HTTPS_PROXY: A }, PLAIN],
  [{ HTTP_PROXY: A, NO_PROXY: "one.invalid" }, PLAIN],
  [{ HTTP_PROXY: A }, "http://127.0.0.1:{D}/api/v10"],
  [{ HTTP_PROXY: A, NODE_USE_ENV_PROXY: "0" }, PLAIN],
  [{ HTTP_PROXY: A }, "https://one.invalid/api/v10"],
  [{ HTTP_PROXY: A, HTTPS_PROXY: B }, "https://one.invalid/api/v10"],
  [{ HTTP_PROXY: "http://127.0.0.1:1" }, PLAIN],
  [{ HTTP_PROXY: "http://two.invalid:1" }, PLAIN],
  [{ HTTP_PROXY: "http://none.invalid:1" }, PLAIN],
  [{}, "http://none.invalid/api/v10"],
  [{}, "http://127.0.0.1:1/api/v10"],
  [{}, "http://one.invalid:1/api/v10"],
  [{}, "http://two.invalid:1/api/v10"],
];

const keys = ["undici.globalDispatcher.1", "undici.globalDispatcher.2"].map((key) => Symbol.for(key));
// Node makes its dispatcher at the first use.
await fetch("data:,");
const first = keys.map((key) => (globalThis as any)[key]);
const cases = [];
for (const [env, api] of given) {
  keys.forEach((key, i) => ((globalThis as any)[key] = first[i]));
  installEnvProxy(Object.fromEntries(Object.entries(env).map(([name, value]) => [name, fill(value)])));
  seen = [];
  const rest = new REST({ api: fill(api).replace("/v10", "") }).setToken("tok");
  const told = await rest.get("/gateway/bot").then(
    (v: any) => `ok ${v?.id}`,
    (e: any) => `err ${e.name}: ${e.message}`,
  );
  for (const socket of sockets) socket.destroy();
  cases.push({ env, api, names, told: mask(told), seen: seen.map(mask) });
}
process.stdout.write(JSON.stringify(cases, null, 1) + "\n");
process.exit(0);
