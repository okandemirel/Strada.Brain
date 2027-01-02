// Records what the files of unit W2-SEC2 do in the original. `sb-security/tests/w2_sec2_replay.rs`
// runs the same cases on the port.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-security/W2-SEC2/record.ts \
//     rust/fixtures/sb-security/W2-SEC2/cases.json
//
// SB_SEED draws other random inputs: `heldout.json` was made with one after the port.
// For a longer differential run, raise `scale` below.
// Folders are written as `$D` (the case's own folder).
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { maskDir, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";

/* eslint-disable @typescript-eslint/no-explicit-any */

// ── Pinned world ───────────────────────────────────────────────────────────
let trace: any[] = [];
const T0 = Date.UTC(2030, 0, 1);
let offset = 0;
Date.now = () => T0 + offset;
let ids = 0;
(crypto as any).randomUUID = () => `00000000-0000-4000-8000-${String(++ids).padStart(12, "0")}`;
(crypto as any).randomBytes = (n: number) => Buffer.alloc(n, ++ids);
syncBuiltinESMExports();

const require = createRequire(import.meta.url);
const undici = require("undici");
let respond: (url: string, init: any) => any = () => {
  throw new Error("no response");
};
let agents: any[] = [];
let agentScript: Array<{ close?: string; destroy?: string }> = [];
class FakeAgent {
  id = agents.length;
  lookup: any;
  script: { close?: string; destroy?: string };
  constructor(options: any) {
    this.lookup = options.connect.lookup;
    this.script = agentScript[this.id] ?? {};
    agents.push(this);
    trace.push(["agent", this.id]);
  }
  close(): Promise<void> {
    trace.push(["close", this.id]);
    if (this.script.close === "hang") return new Promise(() => undefined);
    if (this.script.close === "fail") return Promise.reject(new Error("close failed"));
    return Promise.resolve();
  }
  destroy(): Promise<void> {
    trace.push(["destroy", this.id]);
    if (this.script.destroy === "fail") return Promise.reject(new Error("destroy failed"));
    return Promise.resolve();
  }
}
undici.Agent = FakeAgent;
undici.fetch = (url: string, init: any) => respond(url, init);

createLogger("debug", path.join(tmpdir(), "sb-security.log"));
let logged: unknown[] = [];
for (const level of ["debug", "info", "warn", "error"] as const) {
  (getLogger() as any)[level] = (message: string, meta: unknown) => {
    logged.push([level, message, meta ?? null]);
    return getLogger();
  };
}

const browser = await import("../../../../src/security/browser-security.js");
const hostv = await import("../../../../src/security/host-validation.js");
const originv = await import("../../../../src/security/origin-validation.js");
const access = await import("../../../../src/channels/web/instance-access.js");
const authz = await import("../../../../src/channels/web/instance-authorization.js");
const { WebIdentityStore } = await import("../../../../src/channels/web/web-identity-store.js");
const { loadConfig, resetConfigCache } = await import("../../../../src/config/config.js");
const Database = require("better-sqlite3");

const record = recorder("sb-security/W2-SEC2");
const seed = Number(process.env.SB_SEED ?? 20261225);
const scale = 1;
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => rand() < p;
const draw = (items: readonly string[], most: number, between = ""): string =>
  Array.from({ length: int(most) + 1 }, () => pick(items)).join(between);
let serial = 0;
const add = (op: string, input: unknown, call: () => unknown): void =>
  record.case(`${op} ${serial++}`, op, input, call);
const addAsync = (op: string, input: unknown, call: () => Promise<unknown>): Promise<void> =>
  record.caseAsync(`${op} ${serial++}`, op, input, call);
const times = (n: number) => Array.from({ length: n * scale }, (_, i) => i);

// ── URLs ───────────────────────────────────────────────────────────────────
const schemes = ["http:", "https:", "HTTP:", "hTTps:", "ws:", "wss:", "ftp:", "file:", "data:", "javascript:", "blob:", "custom:", "a+b-.:", "1http:", ":", "", "http", "git+ssh:", "mailto:"];
const slashes = ["//", "//", "//", "//", "/", "\\\\", "/\\", "///", "////", "", ""];
const users = ["", "", "", "", "user@", "user:pw@", "@", ":@", "a@b@", "u%40:p%zz@", "ü:é@", "[@", "u/@"];
const hostAtoms = [
  "example", "com", "a", "b", "local", "localhost", "LocalHost", "nip", "io", "xn--a", "xn--nxasmq6b", "xn--", "xn--zz", "XN--Bcher-kva", "bücher", "ＥＸＡＭＰＬＥ", "１２７", "。", "．", "%41", "%2e", "%00", "%25", "%", "%zz", "%E2%80%8D", "\u00ad", "\u200d", "\u00df", "İ", "ς", "K", "ﬁ", "①", "㏕", "-", "--", "_", "~", "!", "$", "&", "'", "(", "*", "+", ",", ";", "=", "{", "}", "|", "^", "<", ">", "`", "\"", " ", "\t", "\n", "\u0000", "\u007f", "\u0080", "\ufffd", "\ud800", "😀", "א", "ب", "0", "1", "127", "255", "256", "0x7f", "0x", "0X1F", "017", "08", "4294967295", "4294967296", "999999999999999999999", "1.2.3.4", "0.0.0.0", "169.254", "10", "192.168", "[", "]", "::1", "ffff", "fe80",
];
const hostDots = [".", ".", ".", "", "", "..", "。"];
const v6Atoms = ["0", "1", "ffff", "FFFF", "fe80", "fc00", "fd12", "2001", "db8", "2002", "64", "ff9b", "100", "7f00", "a9fe", "808", "0000", "00000", "g", "10", "3fff"];
const ipv4Like = () => Array.from({ length: int(5) + 1 }, () => pick(["0", "1", "9", "10", "100", "127", "128", "169", "172", "192", "198", "203", "224", "240", "254", "255", "256", "0x7f", "0X0a", "0xffffffff", "0x100000000", "017700000001", "0177", "00", "08", "09", "2130706433", "65535", "65536", "16777215", "16777216", "15", "16", "31", "32", "64", "63", "168", "2", "18", "19", "51", "113", "", "a", "-1", "+1", "1e1", "99999999999999999999999999999999999999", "0x" + "f".repeat(300)])).join(".") + (chance(0.1) ? "." : "");
const v6 = () => {
  const n = chance(0.5) ? 8 : int(9);
  const groups = Array.from({ length: n }, () => (chance(0.45) ? "0" : pick(v6Atoms)));
  if (n > 1 && chance(0.6)) groups.splice(int(n), int(3) + 1, "");
  let out = groups.join(":");
  if (chance(0.1)) out = ":" + out;
  if (chance(0.1)) out += ":";
  if (chance(0.25)) out += (out.endsWith(":") ? "" : ":") + ipv4Like();
  if (chance(0.08)) out += "%" + pick(["eth0", "25en0", "", "a%b"]);
  return out;
};
const host = (): string => {
  const r = rand();
  if (r < 0.18) return ipv4Like();
  if (r < 0.33) return chance(0.9) ? `[${v6()}]` : v6();
  if (r < 0.38) return pick(["localhost", "localhost.", "a.localhost", "x.local", "127.0.0.1.nip.io", "xip.io", "sslip.io", "a.localtest.me", "notnip.io", "nip.io.example", "example.com", ""]);
  const n = int(4) + 1;
  let out = "";
  for (let i = 0; i < n; i++) out += (i ? pick(hostDots) : "") + pick(hostAtoms) + (chance(0.2) ? pick(hostAtoms) : "");
  return out + (chance(0.08) ? "." : "");
};
const ports = ["", "", "", "", ":", ":0", ":80", ":443", ":21", ":8080", ":3000", ":00080", ":65535", ":65536", ":99999999999", ":a", ":-1", ":8 0", ":80:80"];
const tails = ["", "", "/", "/admin", "/a/../b", "/a/./b/..", "/%2e%2E/x", "/.%2e", "/wp-admin", "/.git/config", "/etc/passwd", "\\a\\b", "/a b", "/a|b^c{d}`e", "/\"<>", "/é😀", "?q=1&x='y'", "?\"<> #", "#f f`\"<>", "/C:/x", "/C|/x", "//x//y", "/%", "/%zz", "?%", "#%", "/..;/", "/a?b?c#d#e", "  ", "\t\n", "\u0000", "/\ud800", "[]", "/[]?[]#[]"];
const url = (): string => {
  let out = pick(schemes) + pick(slashes) + pick(users) + host() + pick(ports) + pick(tails);
  if (chance(0.06)) out = pick([" ", "\n", "\u0000", "\u001f", "\u00a0", "\ufeff"]) + out + pick([" ", "\t", "\u0000", ""]);
  if (chance(0.08)) out = out.split("").map((c) => (chance(0.02) ? pick(["\t", "\n", "\r"]) : c)).join("");
  return out;
};
const bases = ["http://public.example/a/b?c#d", "https://u:p@h.example:8443/x/y/", "file:///C:/a/b", "custom:opaque", "custom://h/p", "http://[::1]:3000/", "data:text/plain,x"];
const relative = (): string => pick(["", "/", "//", "\\\\", "../", "./", "?", "#", "x", "a/b", "http:", "https:", "file:", "..", "//@", "//u@"]) + (chance(0.5) ? host() : "") + pick(ports) + pick(tails);
const wellFormed = (s: string) => !/[\ud800-\udfff]/u.test(s);
const text = (make: () => string): string => {
  for (;;) {
    const s = make();
    if (wellFormed(s)) return s;
  }
};
const props = (u: URL) => ({ href: u.href, protocol: u.protocol, hostname: u.hostname, port: u.port, host: u.host, origin: u.origin });
const parse = (input: string, base: string | null) => {
  try {
    return props(base === null ? new URL(input) : new URL(input, base));
  } catch {
    return null;
  }
};
const fixedUrls = ["blob:http://h.example/uuid", "blob:blob:http://a/", "blob:ftp://a/", "blob:https://a:443/x", "http://user@:80/", "http://@/", "http://xn--a/", "http://%78n--a.b:1/", "file://localhost/etc", "file:\\\\h\\c", "http://1.2.3.4./", "http://1.2.3.4../", "http://0x./", "http://a.1/", "http://a.0x/", "http://[::ffff:1.2.3.4]/", "http://[1:0:0:2:0:0:0:3]/", "non-spec://[::1]/", "a:/.//b", "a:/..//b", "web+demo:/.//not-a-host/", "sc://x/ y", "data:space ", "data:space  ?q", "javascript:  x  #f"];
for (const input of fixedUrls) add("url", { input, base: null }, () => parse(input, null));
for (const host of [
  "xn--a", "xn--a.é", "é.xn--a", "ｘｎ－－a", "xn--zca.é", "1.ب", "ب1a", "aب", "}.א..😀.}", "0..0.0.0.0..ب1", "xn--0x7f.İ*",
  "\u{190ea}", "\u{18d80}", "\u{323b0}", "\u{2ffff}", "\u{8cd}.é", "xn--zzb。-", "xn--zzb.é", "-\u{8ca}.é", "\u{301}.é",
  "a\u00adb", "\u00ad", "a\u200cb", "ａ。ｂ", "％４１", "a\u2024b", "ǅ", "ß.de",
]) add("url", { input: `http://${host}/`, base: null }, () => parse(`http://${host}/`, null));
for (const _ of times(1500)) {
  const input = text(url);
  add("url", { input, base: null }, () => parse(input, null));
}
for (const _ of times(500)) {
  const input = text(relative);
  const base = pick(bases);
  add("url", { input, base }, () => parse(input, base));
}

// ── Addresses ──────────────────────────────────────────────────────────────
const address = (): string => {
  const r = rand();
  let out = r < 0.4 ? ipv4Like() : r < 0.9 ? v6() : host();
  if (chance(0.15)) out = `[${out}]`;
  if (chance(0.05)) out = pick([" ", "\t", "\u00a0", "\ufeff", "\u0085"]) + out + pick([" ", "\n", ""]);
  if (chance(0.05)) out = pick(["[", "]", "%"]) + out;
  return text(() => out.replace(/[\ud800-\udfff]/gu, "x"));
};
const addressOut = (input: string) => ({
  v4: browser.parseIpv4Literal(input),
  norm: browser.normalizeIpLiteral(input),
  reason: browser.classifyForbiddenAddress(input),
  forbidden: browser.isForbiddenAddress(input),
});
for (const input of ["", "[]", "::", ":::", "1::2::3", "1:2:3:4:5:6:7::", "::1.2.3.4", "1.2.3.4::", "::1.2.3", "a::%", "%", "ＦＥ８０::1", "FE80::1", "::İ", "64:ff9b:1:0:0:1:a00:1", "100:0:0:1::", "2001:20::1"]) add("address", { input }, () => addressOut(input));
for (const _ of times(1500)) {
  const input = address();
  add("address", { input }, () => addressOut(input));
}
for (const status of [200, 204, 300, 301, 302, 303, 304, 305, 307, 308, 309, 404]) add("redirectStatus", { status }, () => browser.isRedirectStatus(status));

// ── validateUrlWithConfig ──────────────────────────────────────────────────
const patterns = ["example", "EXAMPLE\\.com", "^https:", "\\/admin", "[", "(?<n>a)\\k<n>", "a{2,1}", "\\p{L}", ".", "$^", "\\.env", "ü", "\ud83d\ude00"];
const flags = ["blockLocalhost", "blockFileProtocol", "blockDataProtocol", "blockJavascriptProtocol"];
for (const _ of times(900)) {
  const input = text(url);
  const config: any = {};
  for (const flag of flags) if (chance(0.2)) config[flag] = chance(0.3);
  if (chance(0.2)) config.blockedUrlPatterns = Array.from({ length: int(3) }, () => pick(patterns));
  if (chance(0.2)) config.allowedUrlPatterns = Array.from({ length: int(3) }, () => pick(patterns));
  add("validate", { url: input, config }, () => {
    logged = [];
    return { result: browser.validateUrlWithConfig(input, config), logged };
  });
}
add("defaults", {}, () => browser.DEFAULT_SECURITY_CONFIG);

// ── Host and origin ────────────────────────────────────────────────────────
const hostHeader = (): string => {
  const out = chance(0.5) ? host() + pick(ports) : pick(["localhost", "example.com", "strada.example", "[::1]", "10.0.0.1", "a_b", "-"]) + pick(ports);
  return chance(0.1) ? pick([" ", "\t", "\u00a0", "u@", "x/"]) + out + pick([" ", "\n", "/x", ""]) : out;
};
const entry = (): string =>
  pick([
    () => hostHeader(),
    () => pick(["strada.example", "strada.example:8443", "STRADA.example", "https://strada.example", "https://xn--a/", "http://[::1]:5/", "://x", "file:///x", "bad host", "", " ", "a:123456", "example.com:80", "http://example.com:80", "ws://u@example.com"]),
    () => url(),
  ])();
const list = (make: () => string, most: number) => Array.from({ length: int(most) }, () => text(make));
for (const _ of times(900)) {
  const header = chance(0.02) ? null : text(hostHeader);
  const allowedHosts = list(entry, 4);
  const trustedOrigins = list(entry, 3);
  add("hostHeader", { header, allowedHosts, trustedOrigins }, () => hostv.isAllowedHostHeader(header ?? undefined, { allowedHosts, trustedOrigins }));
}
for (const _ of times(100)) {
  const env: Record<string, string> = {};
  if (chance(0.8)) env.HTTP_ALLOWED_HOSTS = list(entry, 6).join(pick([",", " , ", ",,"]));
  if (chance(0.6)) env.BIND_HOST = text(entry);
  add("resolveHosts", { env }, () => hostv.resolveAllowedHosts(env as any));
}
for (const headers of [{}, { "X-A": "1" }, { "Content-Type": "text/html", "X-B": "2" }, { "5": "five", z: "1", "1": "one" }]) {
  add("rejectHost", { headers }, () => {
    const out: any = {};
    hostv.rejectDisallowedHost({ writeHead: (status: number, head: any) => Object.assign(out, { status, head: Object.entries(head) }), end: (body: string) => (out.body = body) } as any, headers);
    return out;
  });
}
const originValue = (): string =>
  chance(0.5)
    ? url()
    : pick(["http:", "https:", "ws:", "wss:", "ftp:", "HTTP:", "file:", "blob:"]) + "//" + pick(["localhost", "LOCALHOST", "127.0.0.1", "127.1", "[::1]", "[0:0::1]", "example.com", "myapp.local", "0x7f.1", "%6cocalhost", "localhost."]) + pick(["", ":80", ":443", ":3000", ":3100", ":5173", ":0", ":21"]) + pick(["", "/", "/x?y"]);
const portValue = () => pick([0, 21, 80, 443, 3000, 3100, 5173, 8080, 65535, 3000.5, -1]);
for (const _ of times(900)) {
  const origin = chance(0.02) ? null : chance(0.03) ? pick(["", "null"]) : text(originValue);
  const options: any = { selfPort: portValue() };
  if (chance(0.3)) options.extraPorts = Array.from({ length: int(3) }, portValue);
  if (chance(0.3)) options.allowedHosts = list(() => pick(["myapp.local", "myapp.local:3100", "localhost", "[::1]", "::1", "example.com", "example.com:80", "", "EXAMPLE.com"]), 3);
  if (chance(0.3)) options.trustedOrigins = list(() => (chance(0.7) && origin ? pick([origin, origin + "/p", origin.toUpperCase(), originValue()]) : originValue()), 3);
  add("origin", { origin, options }, () => originv.isAllowedOrigin(origin ?? undefined, options));
  if (origin !== null) add("normalizeOrigin", { value: origin }, () => originv.normalizeOrigin(origin) ?? null);
}

// ── The resolved target ────────────────────────────────────────────────────
const pool = ["93.184.216.34", "2606:4700::1111", "127.0.0.1", "10.0.0.5", "::1", "::ffff:8.8.8.8", "fd00::1", "not-an-address", "8.8.8.8", "169.254.169.254", "fe80::1%eth0", "64:ff9b::a00:1", ""];
const answers = () => {
  if (chance(0.12)) return { error: pick(["getaddrinfo ENOTFOUND x", "boom", ""]) };
  const n = chance(0.08) ? 0 : int(3) + 1;
  return { addresses: Array.from({ length: n }, () => { const a = chance(0.6) ? pick(["93.184.216.34", "151.101.1.1", "2606:4700::1111"]) : pick(pool); return { address: a, family: a.includes(":") ? 6 : 4 }; }) };
};
const targetUrl = () => (chance(0.6) ? pick(["http:", "https:", "ftp:", "file:"]) + "//" + pick(["public.example", "Public.EXAMPLE.", "localhost", "a.localhost", "localhost.", "127.0.0.1", "[::1]", "8.8.8.8", "[2606:4700::1111]", "0x08.010.1", "evil.example", "u:p@public.example"]) + pick(ports) + pick(tails) : url());
const resolverFor = (script: any) => async (hostname: string) => {
  trace.push(["resolve", hostname]);
  if (script.error !== undefined) throw new Error(script.error);
  return script.addresses;
};
for (const _ of times(400)) {
  const input = text(targetUrl);
  const script = answers();
  const parsed = chance(0.15) && parse(input, null) !== null;
  await addAsync("assert", { url: input, parsed, script }, async () => {
    trace = [];
    try {
      const target = await browser.assertPublicTarget(parsed ? new URL(input) : input, { resolver: resolverFor(script) });
      return { trace, target: { href: target.url.href, hostname: target.hostname, addresses: target.addresses } };
    } catch (error: any) {
      return { trace, error: { name: error.name, message: error.message, code: error.code, url: error.url, address: error.address ?? null } };
    }
  });
}

// ── The pinned lookup ──────────────────────────────────────────────────────
for (const _ of times(150)) {
  const hostname = pick(["public.example", "a.b", "xn--a.example"]);
  const addresses = Array.from({ length: int(4) }, () => (chance(0.5) ? { address: "93.184.216.34", family: 4 } : { address: "2606:4700::1111", family: 6 }));
  const asked = pick([hostname, hostname.toUpperCase(), "other.example", hostname + "."]);
  const options: any = {};
  const family = pick([undefined, 0, 4, 6, "IPv4", "IPv6", "ipv4", 5]);
  if (family !== undefined) options.family = family;
  if (chance(0.5)) options.all = chance(0.7);
  add("lookup", { hostname, addresses, asked, options }, () => {
    agents = [];
    agentScript = [];
    browser.pinnedDispatcher({ url: new URL(`http://${hostname}/`), hostname, addresses: addresses as any });
    let out: unknown;
    agents[0].lookup(asked, options, (error: any, value: any, fam: any) => {
      out = error ? { message: error.message, code: error.code } : options.all ? { all: value } : { address: value, family: fam };
    });
    return out;
  });
}

// ── fetchWithPolicy ────────────────────────────────────────────────────────
// Every collaborator call goes to `trace`, in order. `ticks` of another chain are written in
// between, so that the number of awaits shows.
const locations = ["https://cdn.example/final", "/next", "next", "//cdn.example/x", "https://public.example:8443/x", "http://public.example/p", "http://internal.corp/x", "http://127.0.0.1/", "ftp://cdn.example/", "https://[bad", "", "?q=2", "#frag", "https://u:p@cdn.example/a%20b"];
const headerNames = ["Authorization", "proxy-authorization", "Cookie", "COOKIE", "User-Agent", "accept", "X-A"];
const headerRecord = () => Object.fromEntries(Array.from({ length: int(4) }, () => [pick(headerNames), pick(["a", "Bearer s", "x=1", ""])]));
const fetchScript = () => {
  const hops = int(4);
  const responses = Array.from({ length: hops + 1 }, (_, i) => {
    if (chance(0.04)) return { fail: "socket hang up" };
    const redirect = i < hops;
    const status = redirect ? pick([301, 302, 303, 307, 308]) : pick([200, 204, 304, 404, 302]);
    const headers: Array<[string, string]> = [];
    if (redirect || chance(0.2)) headers.push(["location", redirect ? pick(locations) : ""]);
    for (let c = int(chance(0.3) ? 3 : 1); c > 0; c--) headers.push(["set-cookie", `c${c}=1`]);
    return { status, headers, body: chance(0.6) ? pick(["ok", "throws"]) : null, getter: !chance(0.08) };
  });
  const options: any = {};
  if (chance(0.4)) options.method = pick(["GET", "POST", "PUT", "HEAD", "post"]);
  if (chance(0.6)) options.headers = headerRecord();
  if (chance(0.3)) options.body = pick(["a=1", ""]);
  if (chance(0.25)) options.maxRedirects = pick([0, 1, 2, 3, 1.5, -1]);
  return {
    url: pick(["https://public.example/start", "http://public.example:80/s", "https://internal.corp/", "not a url"]),
    responses,
    options,
    onHop: chance(0.3) ? { throwAt: int(3) } : chance(0.2) ? { throwAt: -1 } : null,
    hopHeaders: chance(0.35) ? { answers: Array.from({ length: 5 }, () => (chance(0.5) ? headerRecord() : null)), sync: chance(0.5), throwAt: chance(0.1) ? int(3) : -1 } : null,
    onSetCookie: chance(0.4) ? { sync: chance(0.5), throwAt: chance(0.1) ? int(3) : -1 } : null,
    agents: Array.from({ length: 5 }, () => ({ close: chance(0.06) ? "hang" : chance(0.08) ? "fail" : undefined, destroy: chance(0.1) ? "fail" : undefined })),
    dispose: int(3),
    ticks: true,
  };
};
const table: Record<string, any> = {
  "public.example": [{ address: "93.184.216.34", family: 4 }],
  "cdn.example": [{ address: "151.101.1.1", family: 4 }],
  "internal.corp": [{ address: "10.0.0.5", family: 4 }],
};
for (const i of times(350)) {
  const script = fetchScript();
  if (i >= 340 * scale) script.ticks = false;
  await addAsync("fetch", script, async () => {
    trace = [];
    agents = [];
    agentScript = script.agents as any;
    offset = 0;
    let served = 0;
    respond = async (url, init) => {
      const at = served++;
      trace.push(["fetch", url, { method: init.method, headers: Object.entries(init.headers), body: init.body ?? null, redirect: init.redirect, agent: init.dispatcher.id }]);
      const spec: any = script.responses[at] ?? { status: 302, headers: [["location", "/again"]], body: null, getter: true };
      if (spec.fail) throw new Error(spec.fail);
      const headers = new Headers(spec.headers);
      if (!spec.getter) (headers as any).getSetCookie = undefined;
      return {
        status: spec.status,
        headers,
        body: spec.body === null ? null : { cancel: async () => { trace.push(["cancel", at]); if (spec.body === "throws") throw new Error("locked"); } },
      };
    };
    const options: any = { ...script.options, resolver: async (h: string) => { trace.push(["resolve", h]); if (!table[h]) throw new Error(`ENOTFOUND ${h}`); return table[h]; } };
    let hopCount = 0;
    if (script.onHop) options.onHop = (u: string) => { trace.push(["onHop", u]); if (hopCount++ === script.onHop!.throwAt) throw new Error("hop refused"); };
    if (script.hopHeaders) {
      let n = 0;
      const answer = (u: string, hop: any) => { trace.push(["hopHeaders", u, hop.method, hop.redirectCount]); const at = n++; if (at === script.hopHeaders!.throwAt) throw new Error("jar broke"); return script.hopHeaders!.answers[at] ?? undefined; };
      options.hopHeaders = script.hopHeaders.sync && script.hopHeaders.throwAt < 0 ? answer : async (u: string, hop: any) => answer(u, hop);
    }
    if (script.onSetCookie) {
      let n = 0;
      const take = (u: string, cookies: string[]) => { trace.push(["onSetCookie", u, cookies]); if (n++ === script.onSetCookie!.throwAt) throw new Error("jar full"); };
      options.onSetCookie = script.onSetCookie.sync && script.onSetCookie.throwAt < 0 ? take : async (u: string, c: string[]) => take(u, c);
    }
    let ticking = script.ticks;
    const tick = async () => {
      for (let i = 0; ticking && i < 200; i++) {
        trace.push(["tick", i]);
        await null;
      }
    };
    // A hanging close leaves only the unref'd grace timer: something has to keep Node up.
    const alive = setInterval(() => undefined, 50);
    void tick();
    const out: any = { trace };
    try {
      const result: any = await browser.fetchWithPolicy(script.url, options);
      trace.push(["fetched"]);
      out.finalUrl = result.finalUrl;
      out.status = result.response.status;
      for (let d = 0; d < script.dispose; d++) {
        await result.dispose();
        trace.push(["disposed"]);
      }
    } catch (error: any) {
      trace.push(["threw"]);
      out.error = { name: error.name, message: error.message };
    }
    ticking = false;
    clearInterval(alive);
    return out;
  });
}
for (const _ of times(40)) {
  const headers = headerRecord();
  add("stripCredentialHeaders", { headers: Object.entries(headers) }, () => Object.entries(browser.stripCredentialHeaders(headers)));
}
add("constants", {}, () => [browser.POLICY_MAX_REDIRECTS, browser.AGENT_CLOSE_GRACE_MS, [...browser.CROSS_ORIGIN_STRIPPED_HEADERS], hostv.HTTP_ALLOWED_HOSTS_ENV]);

// ── Limits ─────────────────────────────────────────────────────────────────
for (const _ of times(60)) {
  const max = pick([0, 1, 2, 3, 60, 2.5, -1]);
  const steps = Array.from({ length: int(25) + 1 }, () => {
    const wait = chance(0.25) ? pick([1, 999, 30000, 59000, 60000, 60001, 300000, 3600000, 3900000]) : 0;
    return { wait, op: pick(["check", "check", "check", "count", "reset"]), session: pick(["a", "b"]) };
  });
  add("limiter", { max, steps }, () => {
    offset = 0;
    const limiter = new browser.BrowserRateLimiter(max);
    const out = steps.map((s) => {
      offset += s.wait;
      return s.op === "check" ? limiter.checkLimit(s.session) : s.op === "count" ? limiter.getOperationCount(s.session) : (limiter.resetSession(s.session), null);
    });
    limiter.dispose();
    return out;
  });
}
for (const _ of times(60)) {
  const max = pick([0, 1, 2, 3, 5, 1.5]);
  const steps = Array.from({ length: int(20) + 1 }, () => ({ op: pick(["acquire", "acquire", "release", "active", "count"]), session: pick(["a", "b", "c", "d"]) }));
  add("sessions", { max, steps }, () => {
    logged = [];
    const manager = new browser.BrowserSessionManager(max);
    const out = steps.map((s) => (s.op === "acquire" ? manager.acquireSession(s.session) : s.op === "release" ? (manager.releaseSession(s.session), null) : s.op === "active" ? manager.isActive(s.session) : manager.getActiveCount()));
    return { out, logged };
  });
}

// ── The model ──────────────────────────────────────────────────────────────
const surfaces = Object.keys(access.SURFACE_POLICY) as any[];
const maybe = (items: string[]) => pick([undefined, ...items]);
const clean = (o: Record<string, unknown>) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));
for (const _ of times(1500)) {
  const req: any = clean({
    surface: pick(surfaces),
    actor: clean({ profileId: maybe(["", "owner", "guest"]), chatId: maybe(["", "c1", "c2"]), role: pick(["owner", "guest", "unidentified"]) }),
    resource: chance(0.2) ? undefined : clean({ profileId: maybe(["", "owner", "guest"]), chatId: maybe(["", "c1", "c2"]) }),
    instance: clean({ shared: chance(0.5), ownerProfileId: maybe(["", "owner"]) }),
    what: maybe(["", "thing-1", "é \"q\""]),
  });
  add("decide", req, () => access.decideInstanceAccess(req));
}
for (const profileId of [null, "", "owner", "guest", "stranger"]) {
  for (const facts of [{ shared: true }, { shared: false, ownerProfileId: "owner" }, { shared: false, ownerProfileId: "" }]) {
    add("roleOf", { profileId, facts }, () => {
      const asked: string[] = [];
      const role = access.instanceRoleOf(profileId ?? undefined, facts, (c) => (asked.push(c), c !== "stranger"));
      return { role, asked };
    });
  }
}
add("policy", {}, () => access.SURFACE_POLICY);
add("model", {}, () => access.describeAccessModel());
add("lists", {}, () => ({ setup: access.SETUP_WRITE_PROXY_PATHS, control: access.INSTANCE_CONTROL_PROXY_PATHS, routes: access.OWNER_ONLY_PROXY_ROUTES.map((r) => [r.pattern.source, r.surface]) }));
const commands = ["status", "cancel", "tasks", "detail", "help", "pause", "resume", "model", "goal", "autonomous", "persona", "daemon", "agent", "routing", "token", "retry", "continue", "vault", "run", "campaign", "measure", "guardian"] as const;
const args = ["", " ", "stop", "STOP", " Start ", "restart", "status", "on", "off", "trust", "reset", "list", "LİSTELE", "listele", "info", "bilgi", "revive", "resume", "devam", "continue", "waive", "muaf", "feragat", "preset", "init", "sync", "cancel", "CANCEL", "task-7", " task-7 ", "\u00a0x\ufeff", "\u0085", "1000"];
for (const command of commands) add("command", { command, args: [] }, () => access.commandPrivilege(command));
for (const _ of times(700)) {
  const command = pick(commands);
  const given = Array.from({ length: int(4) }, () => pick(args));
  add("command", { command, args: given }, () => access.commandPrivilege(command, given));
}
const proxyAtoms = ["/api/", "/api", "settings", "config", "providers", "switch", "routing", "preset", "budget", "models", "refresh", "personality", "profiles", "vaults", "skills", "install", "enable", "disable", "agents", "stop", "start", "daemon", "approvals", "update", "mcp", "reconnect", "delegations", "tier", "consolidation", "run", "undo", "user", "autonomous", "deployment", "check", "trigger", "circuit", "reset", "digest", "send", "notify", "x", "/", "/", "/", "/", "/", "", "?a", "not"];
for (const p of [...access.SETUP_WRITE_PROXY_PATHS, ...access.INSTANCE_CONTROL_PROXY_PATHS]) {
  for (const suffix of ["", "/", "x", "/x"]) add("proxy", { path: p + suffix }, () => access.ownerOnlyProxySurface(p + suffix) ?? null);
}
for (const _ of times(700)) {
  const p = chance(0.4)
    ? "/api/" + pick(["skills", "agents"]) + "/" + pick(["a", "a/b", "", "install", "é"]) + pick(["/enable", "/disable", "/stop", "/start", "/budget", "/install", "", "/enable/x", "/enable\n"])
    : pick(["/api/", "/api/"]) + Array.from({ length: int(5) + 1 }, () => pick(proxyAtoms)).join(pick(["/", ""]));
  add("proxy", { path: p }, () => access.ownerOnlyProxySurface(p) ?? null);
}

// ── The identity store ─────────────────────────────────────────────────────
const root = fs.mkdtempSync(path.join(tmpdir(), "w2sec2-"));
let folders = 0;
const folder = () => {
  const dir = path.join(root, `d${folders++}`);
  fs.mkdirSync(dir);
  return dir;
};
const mask = (value: unknown, dir: string): any => JSON.parse(maskDir(JSON.stringify(value ?? null), dir, "$D"));
const dump = (file: string) => {
  const db = new Database(file, { readonly: true });
  const rows = (sql: string) => db.prepare(sql).all().map((r: any) => Object.fromEntries(Object.entries(r).map(([k, v]) => [k, Buffer.isBuffer(v) ? v.toString("hex") : typeof v === "number" && v > 1e11 ? `+${v - T0}` : v])));
  const out = {
    schema: rows("SELECT type, name, sql FROM sqlite_master ORDER BY name"),
    identities: rows("SELECT rowid, * FROM web_identities ORDER BY rowid"),
    meta: rows("SELECT * FROM web_instance_meta ORDER BY key"),
    tombstones: rows("SELECT * FROM web_identity_tombstones ORDER BY profile_id"),
    mode: db.pragma("journal_mode"),
  };
  db.close();
  return out;
};
const profiles = ["", " ", "alice", "bob", " carol ", "dave", "é😀", "00000000-0000-4000-8000-000000000001"];
const storeStep = () => ({
  wait: chance(0.3) ? pick([1, 1000, 86400000, 29 * 86400000, 31 * 86400000]) : 0,
  op: pick(["issue", "issue", "issue", "issueAnon", "claim", "reassign", "owner", "isOwner", "count", "has", "verify", "verify", "seen", "seenAt", "messaged", "prune", "pruneAt", "reopen"]),
  profile: pick(profiles),
  token: int(6),
});
for (const n of times(60)) {
  const inMemory = n % 10 === 9;
  const legacy = !inMemory && n % 7 === 3;
  const abandonedAfter = pick([null, null, 0, 1000, 86400000]);
  const steps = Array.from({ length: int(25) + 3 }, storeStep);
  add("store", { inMemory, legacy, abandonedAfter, steps }, () => {
    offset = 0;
    ids = 0;
    logged = [];
    const dir = folder();
    const file = inMemory ? ":memory:" : path.join(dir, "sub", "web-identities.db");
    if (legacy) {
      fs.mkdirSync(path.dirname(file));
      const raw = new Database(file);
      raw.exec("CREATE TABLE web_identities (profile_id TEXT PRIMARY KEY, token_hash BLOB NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)");
      const insert = raw.prepare("INSERT INTO web_identities VALUES (?, ?, ?, ?)");
      insert.run("legacy-b", Buffer.alloc(32), 5, 5);
      insert.run("legacy-a", Buffer.alloc(32), 5, 5);
      raw.close();
    }
    const open = () => new WebIdentityStore(file, abandonedAfter ?? undefined);
    let store = open();
    const tokens: string[] = ["", "wrong"];
    const out = steps.map((s) => {
      offset += s.wait;
      const p = s.profile;
      switch (s.op) {
        case "issue": { const i = store.issue(p); tokens.push(i.profileToken); return i; }
        case "issueAnon": { const i = store.issue(); tokens.push(i.profileToken); return i; }
        case "claim": return store.claimOwner(p) ?? null;
        case "reassign": return store.reassignOwner(p) ?? null;
        case "owner": return store.ownerProfileId() ?? null;
        case "isOwner": return [store.isOwner(p), store.isOwner(undefined)];
        case "count": return store.count();
        case "has": return store.has(p);
        case "verify": { const t = tokens[(tokens.length - 1 - (s.token % tokens.length) + tokens.length) % tokens.length]!; return [store.verify(p, t), store.verify(p, ` ${t} `)]; }
        case "seen": return (store.markSeen(p), null);
        case "seenAt": return (store.markSeen(p, T0 + offset - 5 * 86400000), null);
        case "messaged": return (store.markMessaged(p), null);
        case "prune": return store.pruneAbandoned();
        case "pruneAt": return store.pruneAbandoned(T0 + offset + 40 * 86400000);
        case "reopen":
          if (inMemory) return null;
          store.close();
          store = open();
          return "reopened";
      }
    });
    const tables = inMemory ? null : dump(file);
    store.close();
    store.close();
    return { out, tables, logged };
  });
}
// What a closed store says, and a file that is no database.
for (const op of ["issue", "claim", "reassign", "owner", "count", "has", "verify", "seen", "messaged", "prune"]) {
  add("closedStore", { op }, () => {
    const store = new WebIdentityStore(":memory:");
    store.close();
    const calls: Record<string, () => unknown> = { issue: () => store.issue("a"), claim: () => store.claimOwner("a"), reassign: () => store.reassignOwner("a"), owner: () => store.ownerProfileId(), count: () => store.count(), has: () => store.has("a"), verify: () => store.verify("a", "b"), seen: () => store.markSeen("a"), messaged: () => store.markMessaged("a"), prune: () => store.pruneAbandoned() };
    return calls[op]!();
  });
}
const faults: Array<[string, (dir: string) => string]> = [
  ["garbage", (dir) => { const f = path.join(dir, "x.db"); fs.writeFileSync(f, "this is not a sqlite database"); return f; }],
  ["directory", (dir) => { const f = path.join(dir, "x.db"); fs.mkdirSync(f); return f; }],
  ["file-parent", (dir) => { fs.writeFileSync(path.join(dir, "f"), ""); return path.join(dir, "f", "x.db"); }],
  ["file-grandparent", (dir) => { fs.writeFileSync(path.join(dir, "f"), ""); return path.join(dir, "f", "sub", "x.db"); }],
  ["meta-view", (dir) => { const f = path.join(dir, "x.db"); const raw = new Database(f); raw.exec("CREATE VIEW web_instance_meta AS SELECT 1 AS key"); raw.close(); return f; }],
];
for (const [fault, make] of faults) {
  add("brokenStore", { fault }, () => {
    const dir = folder();
    const file = make(dir);
    try {
      new WebIdentityStore(file).close();
      return { opened: true };
    } catch (error: any) {
      return mask({ name: error.name, message: error.message }, dir);
    }
  });
}

// ── authorizeInstanceRequest ───────────────────────────────────────────────
const env = (memory: string) => ({ ANTHROPIC_API_KEY: "sk-" + "ant-test-0000000000000000", UNITY_PROJECT_PATH: root, MEMORY_DB_PATH: memory, PROVIDER_CHAIN: "claude" });
const useConfig = (memory: string | null) => {
  resetConfigCache();
  if (memory !== null) {
    Object.assign(process.env, env(memory));
    loadConfig();
  }
};
const failingStore = (script: any) => ({
  verify: (id: string, t: string) => { trace.push(["verify", id, t]); if (script.fail === "verify") throw new Error("malformed"); return script.pairs[id] === t; },
  ownerProfileId: () => { trace.push(["ownerProfileId"]); if (script.fail === "owner") throw new TypeError("gone"); return script.owner ?? undefined; },
  has: (id: string) => { trace.push(["has", id]); if (script.fail === "has") throw new Error("malformed"); return id in script.pairs; },
  count: () => { trace.push(["count"]); if (script.fail === "count") throw new Error("malformed"); return script.count; },
});
const headersFor = (pairs: Record<string, string>) => {
  if (chance(0.15)) return undefined;
  const headers: any = {};
  const id = pick([...Object.keys(pairs), "stranger", " alice ", ""]);
  const token = chance(0.7) ? (pairs[id.trim()] ?? "nope") : pick(["", "guess", " t1 "]);
  if (chance(0.9)) headers["x-strada-profile-id"] = chance(0.1) ? [id, "other"] : id;
  if (chance(0.9)) headers["x-strada-profile-token"] = chance(0.1) ? (chance(0.5) ? [token] : []) : token;
  return headers;
};
const request = (pairs: Record<string, string>) => ({
  headers: headersFor(pairs) ?? null,
  surface: pick(surfaces),
  what: pick(["POST /api/x", "", "thing"]),
  resource: chance(0.5) ? null : clean({ profileId: maybe(["alice", "bob", "stranger", ""]), chatId: maybe(["c"]) }),
});
const authorize = (r: any) => authz.authorizeInstanceRequest(r.headers ?? undefined, r.surface, r.what, r.resource ?? undefined);
for (const _ of times(300)) {
  const pairs: Record<string, string> = pick([{ alice: "t1" }, { alice: "t1", bob: "t2" }, {}]);
  const script = { pairs, owner: chance(0.8) ? "alice" : null, count: pick([0, 1, 2, 5]), fail: chance(0.25) ? pick(["verify", "owner", "has", "count"]) : null };
  const r = request(pairs);
  add("authorizeInjected", { script, request: r }, () => {
    trace = [];
    logged = [];
    authz.setInstanceIdentityStore(failingStore(script) as any);
    const out = { verdict: authorize(r), viewer: authz.verifiedRequestViewer(r.headers ?? undefined), trace, logged };
    authz.setInstanceIdentityStore(null);
    return out;
  });
}
const worlds = ["no-config", "no-db", "seeded", "one", "garbage", "loop", "file-dir", "empty-config-path", "corrupted-after", "deleted-after"];
for (const n of times(60)) {
  const world = worlds[n % worlds.length]!;
  const requests = Array.from({ length: int(3) + 1 }, () => request({ alice: "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE", bob: "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI" }));
  add("authorizeFile", { world, requests }, () => {
    authz.setInstanceIdentityStore(null);
    offset = 0;
    ids = 0;
    logged = [];
    const dir = folder();
    let memory: string | null = dir;
    const file = path.join(dir, "web-identities.db");
    const seed = (count: number) => {
      const store = new WebIdentityStore(file);
      store.issue("alice");
      if (count > 1) store.issue("bob");
      store.close();
    };
    if (world === "no-config") memory = null;
    if (world === "seeded" || world === "corrupted-after" || world === "deleted-after") seed(2);
    if (world === "one") seed(1);
    if (world === "garbage") fs.writeFileSync(file, "this is not a sqlite database");
    if (world === "loop") fs.symlinkSync(file, file);
    if (world === "file-dir") { fs.writeFileSync(path.join(dir, "f"), ""); memory = path.join(dir, "f"); }
    if (world === "empty-config-path") memory = dir + "/nothing/here/";
    useConfig(memory);
    logged = [];
    const state = () => { const s: any = authz.instanceIdentityState(); return { kind: s.kind, why: s.why ?? null }; };
    const out: any[] = [state()];
    for (const r of requests) out.push({ verdict: authorize(r), viewer: authz.verifiedRequestViewer(r.headers ?? undefined) });
    if (world === "corrupted-after") { for (const s of ["", "-wal", "-shm"]) fs.writeFileSync(file + s, "this is not a sqlite database"); out.push(state(), state()); }
    if (world === "deleted-after") { for (const s of ["", "-wal", "-shm"]) fs.rmSync(file + s, { force: true }); out.push(state(), state()); }
    authz.setInstanceIdentityStore(null);
    useConfig(null);
    return mask({ out, logged }, dir);
  });
}

try {
  fs.rmSync(root, { recursive: true, force: true });
} catch (error) {
  // Windows lets nobody remove a database that is still open.
  if (process.platform !== "win32") throw error;
}
record.write();
process.exit(0);
