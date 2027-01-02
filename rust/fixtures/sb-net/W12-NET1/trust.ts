// What the original says of a server's name, and of a chain that ends in `NODE_EXTRA_CA_CERTS`:
// `fetch` to this machine, and the pinned client to other names. `sb-net/tests/w12_net1_trust.rs`
// makes the same certificates and servers.
//
// It listens, so it is not run through `record.mjs`; it lets connections to loopback through only.
// It needs `python3` with `cryptography` (`trust.py`).
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/trust.ts rust/fixtures/sb-net/W12-NET1/trust.json
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import type net from "node:net";
import tls from "node:tls";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

/** `issuer` absent: issued by itself. `key`: the key of another one. */
type Certificate = { cn: string; issuer?: string; ca?: true; time?: "expired" | "future"; san?: string[]; key?: string };
const certificates: Record<string, Certificate> = {
  root: { cn: "a root", ca: true },
  "old root": { cn: "an old root", ca: true, time: "expired" },
  "future root": { cn: "a future root", ca: true, time: "future" },
  unknown: { cn: "an unknown root", ca: true },
  "lone intermediate": { cn: "a lone intermediate", ca: true, issuer: "unknown" },
  intermediate: { cn: "an intermediate", ca: true, issuer: "root" },
  "old intermediate": { cn: "an old intermediate", ca: true, issuer: "root", time: "expired" },
  renewed: { cn: "a renewed root", ca: true },
  "before renewal": { cn: "a renewed root", ca: true, time: "expired", key: "renewed" },
  "old twin": { cn: "a twin root", ca: true, time: "expired" },
  twin: { cn: "a twin root", ca: true },
  "own by name": { cn: "localhost", ca: true },
  "own by another name": { cn: "another name" },
  "own and old": { cn: "localhost", ca: true, time: "expired" },
};
const trusted = Object.keys(certificates).filter((name) => name !== "unknown");
trusted.push("trusted leaf");
certificates["trusted leaf"] = { cn: "a trusted leaf", issuer: "unknown", san: ["DNS:localhost"] };

/** What a server sends, its own certificate first, and the host it is asked as. */
const cases: Array<{ sends: string[]; host: string; said?: unknown }> = [];
const server = (name: string, certificate: Certificate, hosts: string[], ...sent: string[]) => {
  certificates[name] = certificate;
  for (const host of hosts) cases.push({ sends: [name, ...sent], host });
};
const local = ["localhost", "127.0.0.1"];
const leaf = { cn: "leaf", issuer: "root" };
const named = ["DNS:localhost"];

server("an address", { ...leaf, san: ["IP:127.0.0.1"] }, local);
server("another address", { ...leaf, san: ["DNS:localhost", "IP:127.0.0.2"] }, local);
server("many names", { ...leaf, san: ["DNS:a.test", "IP:10.0.0.1", "IP:2001:db8::1", "URI:https://x.test/", "email:a@b.test", "DNS:*.b.test"] }, [...local, "a.b.test", "a.c.test"]);
server("no name but a URI", { ...leaf, san: ["URI:https://x.test/"] }, local);
server("a common name", { ...leaf, cn: "localhost" }, local);
server("a common name and an address", { ...leaf, cn: "localhost", san: ["IP:10.0.0.1"] }, local);
server("a common name beside another", { ...leaf, cn: "localhost", san: ["DNS:a.test"] }, ["localhost"]);
server("another common name", { ...leaf, cn: "other.test" }, local);
server("no common name", { ...leaf, cn: "" }, local);
server("a common wildcard", { ...leaf, cn: "*.b.test" }, ["a.b.test", "b.test"]);
server("a wildcard", { ...leaf, san: ["DNS:*.b.test"] }, ["a.b.test", "A.b.test", "a.b.test.", "a.a.b.test", "b.test"]);
server("a wide wildcard", { ...leaf, san: ["DNS:*.test"] }, ["a.test"]);
server("part of a wildcard", { ...leaf, san: ["DNS:f*o.b.test"] }, ["foo.b.test", "fo.b.test", "f.b.test", "bar.b.test"]);
server("two wildcards", { ...leaf, san: ["DNS:*o*.b.test"] }, ["foo.b.test"]);
server("a capital name", { ...leaf, san: ["DNS:A.B.Test."] }, ["a.b.test"]);

server("of an old root", { ...leaf, issuer: "old root", san: named }, ["localhost"]);
server("of an old root, by another name", { ...leaf, issuer: "old root", san: ["DNS:a.test"] }, ["localhost"]);
server("of a future root", { ...leaf, issuer: "future root", san: named }, ["localhost"]);
server("of a lone intermediate", { ...leaf, issuer: "lone intermediate", san: named }, ["localhost"]);
cases.push({ sends: ["of a lone intermediate", "lone intermediate"], host: "localhost" });
cases.push({ sends: ["of a lone intermediate", "lone intermediate", "unknown"], host: "localhost" });
server("of an intermediate", { ...leaf, issuer: "intermediate", san: named }, ["localhost"]);
server("of an old intermediate", { ...leaf, issuer: "old intermediate", san: named }, ["localhost"]);
server("of a renewed root", { ...leaf, issuer: "renewed", san: named }, ["localhost"]);
server("of a twin", { ...leaf, issuer: "twin", san: named }, ["localhost"]);
server("of an old twin", { ...leaf, issuer: "old twin", san: named }, ["localhost"]);
for (const own of ["trusted leaf", "own by name", "own by another name", "own and old"]) cases.push({ sends: [own], host: "localhost" });

const dir = process.env.SB_TLS_CERTS;
if (!dir) {
  const made = mkdtempSync(path.join(tmpdir(), "sb-net-trust-"));
  execFileSync("python3", [fileURLToPath(new URL("./trust.py", import.meta.url)), made], { input: JSON.stringify({ certificates, trusted, cases }), stdio: ["pipe", "inherit", "inherit"] });
  const run = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], {
    stdio: "inherit",
    env: { ...process.env, SB_TLS_CERTS: made, NODE_EXTRA_CA_CERTS: path.join(made, "trusted.pem") },
  });
  rmSync(made, { recursive: true, force: true });
  process.exit(run.status ?? 1);
}
fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === undefined || local.includes(host) || host.replace(/\.$/u, "").endsWith("test"), { listen: true });
const undici = createRequire(import.meta.url)("undici");
const { pinnedDispatcher } = await import("../../../../src/security/browser-security.js");

for (const [index, spec] of cases.entries()) {
  const pem = (kind: string) => readFileSync(path.join(dir, `${index}.${kind}`));
  const listening = tls.createServer({ key: pem("key"), cert: pem("pem"), ALPNProtocols: ["http/1.1"] }, (socket) => {
    socket.on("error", () => {});
    socket.once("data", () => socket.end("HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"));
  });
  listening.on("tlsClientError", () => {});
  await new Promise<void>((done) => listening.listen(0, "127.0.0.1", done));
  const url = `https://${spec.host}:${(listening.address() as net.AddressInfo).port}/`;
  const pinned = !local.includes(spec.host);
  try {
    const dispatcher = pinned ? pinnedDispatcher({ hostname: new URL(url).hostname, addresses: [{ address: "127.0.0.1", family: 4 }] } as any) : undefined;
    const response: any = pinned ? await undici.fetch(url, { dispatcher }) : await fetch(url);
    spec.said = { status: response.status };
  } catch (error: any) {
    // The port's pinned client gives no cause.
    spec.said = pinned ? { message: error.message } : { code: error.cause.code, message: error.cause.message };
  }
  listening.close();
}
writeFileSync(process.argv[2]!, `${JSON.stringify({ certificates, trusted, cases }, null, 1)}\n`);
process.exit(0);
