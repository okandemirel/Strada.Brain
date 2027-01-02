// What the original says of a TLS connection it refuses, or that fails: `fetch`, the pinned client
// and an `https.request`, against servers on 127.0.0.1. `sb-net/tests/w12_net1_tls.rs` makes the
// same servers and asks the port.
//
// It listens, so it is not run through `record.mjs`, which refuses that. It cuts the network off
// itself, down to the loopback. It needs `python3` with `cryptography`, which makes the
// certificates for the run (`certs.py`). Run with an empty environment:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/record-tls.ts rust/fixtures/sb-net/W12-NET1/tls.json
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import tls from "node:tls";
import https from "node:https";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

if (!process.env.SB_TLS_CERTS) {
  const dir = mkdtempSync(path.join(tmpdir(), "sb-net-tls-"));
  execFileSync("python3", [fileURLToPath(new URL("./certs.py", import.meta.url)), dir], { stdio: "inherit" });
  const run = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], {
    stdio: "inherit",
    env: { ...process.env, SB_TLS_CERTS: dir, NODE_EXTRA_CA_CERTS: path.join(dir, "trusted.pem") },
  });
  rmSync(dir, { recursive: true, force: true });
  process.exit(run.status ?? 1);
}
const certs = process.env.SB_TLS_CERTS;
const pem = (file: string) => readFileSync(path.join(certs, file));
fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1" || host === "localhost", { listen: true });

const require = createRequire(import.meta.url);
const undici = require("undici");
const { pinnedDispatcher } = await import("../../../../src/security/browser-security.js");

/** The names `certs.py` makes: a server sends `<name>.chain.pem` and holds `<name>.key`. */
const CERTIFICATES = [
  "good", "good-intermediate", "self-signed", "self-signed-ca", "root-in-chain", "root-and-intermediate", "no-root",
  "leaf-only", "intermediate-missing", "expired", "expired-self-signed", "expired-unknown", "expired-intermediate",
  "expired-root-sent", "not-yet-valid", "not-yet-valid-self-signed", "wrong-name", "wrong-name-self-signed",
  "wrong-name-unknown", "impostor", "impostor-sent", "client-purpose", "trusted-self-signed", "trusted-self-signed-ca",
  "revoked",
];

/** Servers that answer a ClientHello with these bytes (hex) and close. */
const RAW: Record<string, string> = {
  "http 400": Buffer.from("HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").toString("hex"),
  "http 200": Buffer.from("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok").toString("hex"),
  "smtp banner": Buffer.from("220 mail.test ESMTP\r\n").toString("hex"),
  "ssh banner": Buffer.from("SSH-2.0-OpenSSH_9.6\r\n").toString("hex"),
  "ftp text": Buffer.from("hello\n").toString("hex"),
  zeroes: "0000000000000000",
  ones: "ffffffffffffffffffff",
  "one byte": "48",
  "nothing at all": "",
  "record of an unknown type": "6303030005aabbccddee",
  "handshake of an unknown kind": "16030300046300 0000".replace(" ", ""),
  "record too long": "160303ffff" + "00".repeat(40),
  "half a record": "1603030050020000",
  "bad record version": "15090900020228",
  "server hello of tls 1.1": "160302002a" + "02000026" + "0302" + "11".repeat(32) + "00" + "c013" + "00",
  "server hello of tls 1.0": "160301002a" + "02000026" + "0301" + "11".repeat(32) + "00" + "c013" + "00",
  "server hello with a cipher nobody offered": "160303002a" + "02000026" + "0303" + "11".repeat(32) + "00" + "0005" + "00",
  "warning close notify": "15030300020100",
  "warning unrecognized name": "15030300020170",
};
// Every alert TLS names, and some it does not.
for (const alert of [0, 10, 20, 21, 22, 30, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 60, 70, 71, 80, 86, 90, 100, 109, 110, 111, 112, 113, 114, 115, 116, 120, 121, 200, 255])
  RAW[`fatal alert ${alert}`] = `1503030002 02${alert.toString(16).padStart(2, "0")}`.replace(" ", "");

/** In front of the good server: flips the last byte of the first application record it sends. */
async function damaged(behind: number): Promise<net.Server> {
  const server = net.createServer((socket) => {
    const upstream = net.connect(behind, "127.0.0.1");
    let waiting = Buffer.alloc(0);
    let asked = false;
    let done = false;
    socket.on("error", () => upstream.destroy());
    upstream.on("error", () => socket.destroy());
    // The request is the third thing a client sends: its hello, its finished, then the request.
    socket.on("data", (part) => {
      if (socket.bytesRead > 0 && part.includes(Buffer.from([0x17, 3, 3]))) asked = true;
      upstream.write(part);
    });
    upstream.on("data", (part) => {
      waiting = Buffer.concat([waiting, part]);
      while (waiting.length >= 5 && waiting.length >= 5 + waiting.readUInt16BE(3)) {
        const record = Buffer.from(waiting.subarray(0, 5 + waiting.readUInt16BE(3)));
        waiting = waiting.subarray(record.length);
        if (!done && asked && record[0] === 0x17) {
          record[record.length - 1]! ^= 1;
          done = true;
        }
        socket.write(record);
      }
    });
    upstream.on("end", () => socket.end());
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return server;
}

type Kind = { damaged: true } | { certificate: string } | { raw: string } | { server: "tls 1.1 only" | "h2 only" | "h2 or http/1.1" | "asks for a certificate" };

async function listen(kind: Kind): Promise<net.Server> {
  const ok = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";
  const http = (socket: tls.TLSSocket) => {
    socket.on("error", () => {});
    socket.once("data", () => socket.end(ok));
  };
  let server: net.Server;
  if ("raw" in kind) {
    server = net.createServer((socket) => {
      socket.on("error", () => {});
      socket.once("data", () => socket.end(Buffer.from(RAW[kind.raw]!, "hex")));
    });
  } else {
    const name = "certificate" in kind ? kind.certificate : "good";
    const options: tls.TlsOptions = { key: pem(`${name}.key`), cert: pem(`${name}.chain.pem`), ALPNProtocols: ["http/1.1"] };
    if ("server" in kind) {
      if (kind.server === "tls 1.1 only") Object.assign(options, { minVersion: "TLSv1.1", maxVersion: "TLSv1.1", ciphers: "DEFAULT@SECLEVEL=0" });
      if (kind.server === "h2 only") options.ALPNProtocols = ["h2"];
      if (kind.server === "h2 or http/1.1") options.ALPNProtocols = ["h2", "http/1.1"];
      if (kind.server === "asks for a certificate") Object.assign(options, { requestCert: true, rejectUnauthorized: true });
    }
    if ("server" in kind && kind.server.startsWith("h2")) {
      const h2 = require("node:http2").createSecureServer({ key: options.key, cert: options.cert, allowHTTP1: kind.server !== "h2 only" });
      h2.on("request", (_request: any, response: any) => response.end("ok"));
      h2.on("sessionError", () => {});
      h2.on("unknownProtocol", (socket: net.Socket) => socket.destroy());
      server = h2;
    } else {
      server = tls.createServer(options, http);
    }
    server.on("tlsClientError", () => {});
  }
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return server;
}

// OpenSSL's messages carry the address of the thread that made them, which changes with the run.
const stable = (text: unknown) => String(text).replace(/\b[0-9A-F]+(:error:)/u, "{thread}$1");
const port = (text: string, server: net.Server) => text.split(String((server.address() as net.AddressInfo).port)).join("{port}");
const error = (e: any): any =>
  e && { name: e.name, message: stable(e.message), ...(e.code === undefined ? {} : { code: e.code }), ...(e.cause ? { cause: error(e.cause) } : {}) };

async function ask(client: "fetch" | "pinned" | "request", server: net.Server): Promise<unknown> {
  const at = (server.address() as net.AddressInfo).port;
  const url = `https://localhost:${at}/`;
  const signal = AbortSignal.timeout(20_000);
  if (client === "request") {
    return new Promise((done) => {
      const request = https.request({ host: "localhost", port: at, path: "/", family: 4, agent: false, signal }, (response) => {
        let body = "";
        response.on("data", (part) => (body += part));
        response.on("end", () => done({ status: response.statusCode, body }));
      });
      request.on("error", (e) => done({ error: error(e) }));
      request.end();
    });
  }
  let dispatcher: any;
  try {
    let response: any;
    if (client === "pinned") {
      dispatcher = pinnedDispatcher({ hostname: "localhost", addresses: [{ address: "127.0.0.1", family: 4 }] } as any);
      response = await undici.fetch(url, { signal, dispatcher });
    } else response = await fetch(url, { signal });
    return { status: response.status, body: await response.text() };
  } catch (e) {
    return { error: error(e) };
  } finally {
    await dispatcher?.destroy();
  }
}

const kinds: Kind[] = [
  ...CERTIFICATES.map((certificate) => ({ certificate })),
  ...Object.keys(RAW).map((raw) => ({ raw })),
  { server: "tls 1.1 only" },
  { server: "h2 only" },
  { server: "h2 or http/1.1" },
  { server: "asks for a certificate" },
];
const cases: unknown[] = [];
for (const kind of [...kinds, { damaged: true } as Kind]) {
  const behind = "damaged" in kind ? await listen({ certificate: "good" }) : undefined;
  const server = behind ? await damaged((behind.address() as net.AddressInfo).port) : await listen(kind as any);
  const said: Record<string, unknown> = {};
  for (const client of ["fetch", "pinned", "request"] as const) said[client] = JSON.parse(port(JSON.stringify(await ask(client, server)), server));
  cases.push({ ...kind, ...said });
  (server as any).closeAllConnections?.();
  server.close();
  behind?.close();
}
// NODE_TLS_REJECT_UNAUTHORIZED, which Node reads whenever it connects: the environment is set
// here as `.env` sets it, while the process runs.
const warnings: string[] = [];
process.removeAllListeners("warning");
process.on("warning", (warning) => warnings.push(`${warning.name}: ${warning.message}`));
const unchecked: unknown[] = [];
for (const value of ["false", "1", "", "00", "0"]) {
  process.env.NODE_TLS_REJECT_UNAUTHORIZED = value;
  const names = value === "0"
    ? ["self-signed", "self-signed-ca", "leaf-only", "expired", "not-yet-valid", "wrong-name", "impostor", "client-purpose", "good"]
    : ["self-signed"];
  for (const certificate of names) {
    const server = await listen({ certificate });
    const said: Record<string, unknown> = {};
    for (const client of ["fetch", "pinned", "request"] as const) said[client] = JSON.parse(port(JSON.stringify(await ask(client, server)), server));
    await new Promise((done) => setImmediate(done));
    unchecked.push({ value, certificate, ...said, warnings: warnings.length });
    (server as any).closeAllConnections?.();
    server.close();
  }
}
const raw = Object.fromEntries(Object.entries(RAW));
writeFileSync(process.argv[2]!, `${JSON.stringify({ raw, cases, unchecked, warnings }, null, 1)}\n`);
process.exit(0);
