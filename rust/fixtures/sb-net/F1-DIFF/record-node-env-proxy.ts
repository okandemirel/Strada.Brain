// Where Node's own `fetch` and `http.get` send a request when the process starts with proxy
// variables, and what the product's `installEnvProxy` decides on top. Each case is a process of its
// own, started with exactly the case's variables and fenced to 127.0.0.1. It listens, so it is not
// run through `record.mjs`:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-net/F1-DIFF/record-node-env-proxy.ts <fixture>
import { spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import { createServer, type AddressInfo } from "node:net";
import { fileURLToPath, pathToFileURL } from "node:url";

let seen: string[] = [];
const serve = async (name: string) => {
  const server = createServer((socket) => {
    socket.on("error", () => {});
    socket.once("data", (data) => {
      const head = data.toString("latin1");
      const line = head.split("\r\n")[0]!;
      const auth = /\r\nproxy-authorization: ([^\r]*)/i.exec(head)?.[1];
      seen.push(`${name} ${line}${auth === undefined ? "" : ` auth=${auth}`}`);
      if (line.startsWith("CONNECT ")) return void socket.end("HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n");
      socket.end(`HTTP/1.1 200 OK\r\ncontent-length: ${name.length}\r\nconnection: close\r\n\r\n${name}`);
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return (server.address() as AddressInfo).port;
};
const ports = { A: await serve("A"), B: await serve("B"), D: await serve("D") };
const fill = (text: string) => text.replace(/\{([ABD])\}/g, (_, name: "A") => String(ports[name]));
const mask = (text: string) => Object.entries(ports).reduce((t, [name, port]) => t.split(String(port)).join(`{${name}}`), text);

const repository = fileURLToPath(new URL("../../../../", import.meta.url));
const fence = pathToFileURL(`${repository}rust/crates/sb-replay/node/fence.mjs`).href;
const product = pathToFileURL(`${repository}src/common/env-proxy.ts`).href;
const child = `
  import { fence } from ${JSON.stringify(fence)};
  fence((what) => Object.assign(new Error("fenced " + what), { code: "FENCED" }), (to) => to.path !== undefined || process.argv[2].split(",").includes(String(to.port)));
  const { installEnvProxy } = await import(${JSON.stringify(product)});
  const kind = installEnvProxy().kind;
  const url = process.argv[1];
  let result;
  try { result = await (await fetch(url, { signal: AbortSignal.timeout(3000) })).text(); }
  catch { result = "failed"; }
  console.log(JSON.stringify({ kind, result }));
`;
const run = (env: Record<string, string>, url: string) =>
  new Promise<{ kind: string; result: string }>((done, failed) => {
    const node = spawn(process.execPath, ["--import", "tsx", "--input-type=module", "-e", child, url, Object.values(ports).join(",")], {
      cwd: repository,
      env: { PATH: process.env.PATH, ...env },
    });
    let out = "";
    let err = "";
    node.stdout.on("data", (data) => (out += String(data)));
    node.stderr.on("data", (data) => (err += String(data)));
    node.on("close", () => {
      try {
        done(JSON.parse(out.trim().split("\n").pop()!) as { kind: string; result: string });
      } catch {
        // A process that did not get as far as its script.
        done({ kind: "exit", result: /Error[^\n]*/.exec(err)?.[0] ?? "no output" });
      }
    });
    node.on("error", failed);
  });

const A = "http://127.0.0.1:{A}";
const B = "http://127.0.0.1:{B}";
const HTTP = "http://target.test/x";
const LOOP = "http://127.0.0.1:{D}/x";
const on = { NODE_USE_ENV_PROXY: "1" };
const given: Array<[Record<string, string>, string]> = [];
for (const value of ["1", "0", "true", "yes", " 1", "1 ", "", "01"]) {
  given.push([{ NODE_USE_ENV_PROXY: value, HTTP_PROXY: A }, HTTP]);
}
given.push(
  [{ ...on }, HTTP],
  [{ ...on, HTTP_PROXY: A, http_proxy: B }, HTTP],
  [{ ...on, HTTP_PROXY: A, http_proxy: "" }, HTTP],
  [{ ...on, http_proxy: B }, HTTP],
  [{ ...on, HTTPS_PROXY: A }, HTTP],
  [{ ...on, HTTP_PROXY: A }, "https://target.test/x"],
  [{ ...on, HTTPS_PROXY: A, https_proxy: B }, "https://target.test/x"],
  [{ ...on, HTTP_PROXY: A, HTTPS_PROXY: B }, "https://target.test:8443/x"],
  [{ ...on, HTTP_PROXY: "127.0.0.1:{A}" }, HTTP],
  [{ ...on, HTTP_PROXY: "  " }, HTTP],
  [{ ...on, HTTP_PROXY: ` ${A} ` }, HTTP],
  [{ ...on, HTTP_PROXY: "http://us%65r:p%40@127.0.0.1:{A}" }, HTTP],
  [{ ...on, HTTP_PROXY: A }, LOOP],
  [{ ...on, HTTP_PROXY: A }, "http://localhost:{D}/x"],
  [{ HTTP_PROXY: A }, LOOP],
  [{ NODE_USE_ENV_PROXY: "0", HTTP_PROXY: A }, LOOP],
  [{ ...on, HTTP_PROXY: "ftp://127.0.0.1:{A}" }, HTTP],
  [{ ...on, HTTP_PROXY: "http://[" }, HTTP],
  [{ ...on, HTTP_PROXY: A, HTTPS_PROXY: "http://[" }, HTTP],
  [{ ...on, HTTP_PROXY: "socks5://127.0.0.1:{A}" }, HTTP],
  [{ ...on, HTTP_PROXY: "http://127.0.0.1:{A}/path" }, HTTP],
);
for (const [name, list] of [
  ["NO_PROXY", "target.test"],
  ["no_proxy", "target.test"],
  ["NO_PROXY", ".test"],
  ["NO_PROXY", "*.test"],
  ["NO_PROXY", "test"],
  ["NO_PROXY", "*"],
  ["NO_PROXY", "other.test, target.test"],
  ["NO_PROXY", "other.test target.test"],
  ["NO_PROXY", "target.test:80"],
  ["NO_PROXY", "target.test:81"],
  ["NO_PROXY", "TARGET.TEST"],
  ["NO_PROXY", "target.test."],
  ["NO_PROXY", "et.test"],
] as const) {
  given.push([{ ...on, HTTP_PROXY: A, [name]: list }, HTTP]);
}
given.push(
  [{ ...on, HTTP_PROXY: A, NO_PROXY: "other.test", no_proxy: "target.test" }, HTTP],
  [{ ...on, HTTP_PROXY: A, NO_PROXY: "target.test", no_proxy: "other.test" }, HTTP],
);

const cases = [];
for (const [env, url] of given) {
  seen = [];
  const filled = Object.fromEntries(Object.entries(env).map(([name, value]) => [name, fill(value)]));
  const answered = await run(filled, fill(url));
  cases.push({ env, url, kind: answered.kind, result: answered.result.startsWith("failed") ? answered.result : mask(answered.result), seen: seen.map(mask) });
}
writeFileSync(process.argv[2]!, `${JSON.stringify(cases, null, 1)}\n`);
process.exit(0);
