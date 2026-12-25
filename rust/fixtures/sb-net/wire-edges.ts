// The edges: answers no well-behaved server gives, requests nobody writes, and what a second
// request makes of the connection of the first. `record-wire.ts` runs them with SB_EDGES set.
import { brotliCompressSync, constants, deflateRawSync, deflateSync, gzipSync, zstdCompressSync } from "node:zlib";
import type { Reply, Server, Spec, Step } from "./record-wire.js";

export interface Tools {
  add: (label: string, spec: Spec) => Promise<void>;
  int: (n: number) => number;
  pick: <T>(items: readonly T[]) => T;
  chance: (p: number) => boolean;
  answer: (status: string, headers?: string[], body?: string) => Reply;
  raw: (send: string, close?: boolean) => Reply;
  one: (replies: Reply[], steps: Step[], extra?: Partial<Spec>) => Spec;
  get: (url?: string) => Step;
}

const bytes = (b: Buffer): string => b.toString("latin1");
const text = "compressed text ".repeat(20);
const flipped = (b: Buffer, at: number): Buffer => {
  const copy = Buffer.from(b);
  const where = (at + copy.length) % copy.length;
  copy[where] = copy[where]! ^ 1;
  return copy;
};

export async function edges({ add, int, pick, chance, answer, raw, one, get }: Tools): Promise<void> {
const sink = (kind: "http" | "https" = "http"): Server => ({ kind, replies: [answer("200 OK")] });
const both = async (label: string, replies: Reply[], step: (origin: string) => Step[], retry = false): Promise<void> => {
  await add(label, one(structuredClone(replies), step("http://127.0.0.1:{A}")));
  await add(`pinned ${label}`, one(structuredClone(replies), step("http://sink.test:{A}"), { client: "pinned" }));
  if (retry) await add(`retry ${label}`, one(structuredClone(replies), step("http://127.0.0.1:{A}"), { client: "retry" }));
};
const at = (path = "/", extra: Partial<Step> = {}) => (origin: string): Step[] => [{ url: origin + path, ...extra }];
for (const status of ["407 P", "421 Misdirected", "401 U", "408 T", "425 E", "205 Reset", "600 Big", "999 Big", "304 N", "203 N", "300 M", "305 U", "306 S"]) {
  await both(`status ${status}`, [answer(status), answer("200 OK", [], "again")], at("/", {}), true);
}
await both("421 twice", [answer("421 M"), answer("421 M", [], "still"), answer("200 OK")], at("/", { method: "POST", body: "b" }), true);
await both("205 empty", [answer("205 R", [], ""), answer("200 OK")], (o) => [{ url: o + "/1" }, { url: o + "/2" }]);
await both("421 redirect", [answer("302 F", ["location: /x"]), answer("421 M"), answer("200 OK")], at());
for (const reason of ["caf\xe9", "caf\xc3\xa9", "\xe6\x88\x90\xe5\x8a\x9f", "a\x01b", "a\tb", " two  spaces ", "\x7f"]) {
  await both(`reason ${JSON.stringify(reason)}`, [raw(`HTTP/1.1 200 ${reason}\r\ncontent-length: 2\r\n\r\nok`)], at(), true);
}
for (const line of ["HTTP/1.1 200", "HTTP/1.1 200 ", "HTTP/1.1  200 OK", "HTTP/1.1 2000 OK", "HTTP/1.1 20 OK", "HTTP/1.1 000 Zero", "HTTP/1.1 099 Low", "HTTP/1.1 199 Low", "HTTP/2.0 200 OK", "HTTP/0.9 200 OK", "HTTP/1.2 200 OK", "HTTP/3.0 200 OK", "HTTP/11 200 OK", "http/1.1 200 OK", "HTTP/1.x 200 OK", "RTSP/1.0 200 OK", "ICE/1.0 200 OK", "\r\nHTTP/1.1 200 OK", "\r\n\r\nHTTP/1.1 200 OK", "\nHTTP/1.1 200 OK", " HTTP/1.1 200 OK", "HTTP/1.1\t200 OK", "HTTP/1.1 200\tOK"]) {
  await both(`line ${JSON.stringify(line)}`, [raw(`${line}\r\ncontent-length: 2\r\n\r\nok`)], at());
}
const heads: Array<[string, string]> = [
  ["bare lf", "HTTP/1.1 200 OK\ncontent-length: 2\n\nok"],
  ["bare cr", "HTTP/1.1 200 OK\r\nx: a\rb\r\ncontent-length: 2\r\n\r\nok"],
  ["lf in head", "HTTP/1.1 200 OK\r\nx: a\ncontent-length: 2\r\n\r\nok"],
  ["folded", "HTTP/1.1 200 OK\r\nx: a\r\n  b\r\ncontent-length: 2\r\n\r\nok"],
  ["blank name", "HTTP/1.1 200 OK\r\n: a\r\ncontent-length: 2\r\n\r\nok"],
  ["space name", "HTTP/1.1 200 OK\r\nx : a\r\ncontent-length: 2\r\n\r\nok"],
  ["odd name", "HTTP/1.1 200 OK\r\nx(y: a\r\ncontent-length: 2\r\n\r\nok"],
  ["latin name", "HTTP/1.1 200 OK\r\nx\xe9: a\r\ncontent-length: 2\r\n\r\nok"],
  ["nul value", "HTTP/1.1 200 OK\r\nx: a\x00b\r\ncontent-length: 2\r\n\r\nok"],
  ["ctl value", "HTTP/1.1 200 OK\r\nx: a\x01b\x7f\r\ncontent-length: 2\r\n\r\nok"],
  ["empty value", "HTTP/1.1 200 OK\r\nx:\r\ny:   \r\nz: v \t \r\ncontent-length: 2\r\n\r\nok"],
  ["tab value", "HTTP/1.1 200 OK\r\nx:\ta\tb\r\ncontent-length: 2\r\n\r\nok"],
  ["padded length", "HTTP/1.1 200 OK\r\ncontent-length:   2  \r\n\r\nok"],
  ["plus length", "HTTP/1.1 200 OK\r\ncontent-length: +2\r\n\r\nok"],
  ["negative length", "HTTP/1.1 200 OK\r\ncontent-length: -2\r\n\r\nok"],
  ["empty length", "HTTP/1.1 200 OK\r\ncontent-length: \r\n\r\nok"],
  ["zeros length", "HTTP/1.1 200 OK\r\ncontent-length: 002\r\n\r\nok"],
  ["huge length", "HTTP/1.1 200 OK\r\ncontent-length: 99999999999999999999999\r\n\r\nok"],
  ["list length", "HTTP/1.1 200 OK\r\ncontent-length: 2, 2\r\n\r\nok"],
  ["same lengths", "HTTP/1.1 200 OK\r\ncontent-length: 2\r\ncontent-length: 2\r\n\r\nok"],
  ["spaced length", "HTTP/1.1 200 OK\r\ncontent-length: 1 2\r\n\r\nok"],
  ["length and chunked", "HTTP/1.1 200 OK\r\ncontent-length: 2\r\ntransfer-encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["chunked and length", "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncontent-length: 2\r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["te gzip chunked", "HTTP/1.1 200 OK\r\ntransfer-encoding: gzip, chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["te chunked gzip", "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked, gzip\r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["te identity", "HTTP/1.1 200 OK\r\ntransfer-encoding: identity\r\n\r\nok"],
  ["te identity length", "HTTP/1.1 200 OK\r\ntransfer-encoding: identity\r\ncontent-length: 2\r\n\r\nok"],
  ["te twice", "HTTP/1.1 200 OK\r\ntransfer-encoding: gzip\r\ntransfer-encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["te empty", "HTTP/1.1 200 OK\r\ntransfer-encoding:\r\ncontent-length: 2\r\n\r\nok"],
  ["te upper", "HTTP/1.1 200 OK\r\nTransfer-Encoding: CHUNKED\r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["te padded", "HTTP/1.1 200 OK\r\ntransfer-encoding:  chunked \r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["trailing junk", "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nokjunk"],
  ["1.0 length", "HTTP/1.0 200 OK\r\ncontent-length: 2\r\n\r\nok"],
  ["1.0 chunked", "HTTP/1.0 200 OK\r\ntransfer-encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["upgrade header", "HTTP/1.1 200 OK\r\nconnection: upgrade\r\nupgrade: x\r\ncontent-length: 2\r\n\r\nok"],
  ["upgrade only", "HTTP/1.1 200 OK\r\nupgrade: x\r\ncontent-length: 2\r\n\r\nok"],
  ["204 length", "HTTP/1.1 204 N\r\ncontent-length: 2\r\n\r\nok"],
  ["204 chunked", "HTTP/1.1 204 N\r\ntransfer-encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n"],
  ["205 length", "HTTP/1.1 205 N\r\ncontent-length: 2\r\n\r\nok"],
  ["205 close", "HTTP/1.1 205 N\r\n\r\nok"],
  ["304 body", "HTTP/1.1 304 N\r\n\r\nok"],
  ["102 then", "HTTP/1.1 102 P\r\n\r\nHTTP/1.1 103 E\r\nx: 1\r\n\r\nHTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok"],
  ["head almost", `HTTP/1.1 200 OK\r\nx: ${"y".repeat(16320)}\r\n\r\n`],
  ["head just", `HTTP/1.1 200 OK\r\nx: ${"y".repeat(16370)}\r\n\r\n`],
  ["head many", `HTTP/1.1 200 OK\r\n${"x: y\r\n".repeat(3000)}\r\n`],
  ["head few", `HTTP/1.1 200 OK\r\n${"x: y\r\n".repeat(50)}content-length: 0\r\n\r\n`],
  ["proto header", "HTTP/1.1 200 OK\r\n__proto__: a\r\nconstructor: b\r\ncontent-length: 2\r\n\r\nok"],
  ["latin value", "HTTP/1.1 200 OK\r\nx: caf\xc3\xa9\r\ncontent-length: 2\r\n\r\nok"],
];
for (const [label, send] of heads) await both(label, [raw(send)], at(), true);
const chunkings: Array<[string, string]> = [
  ["upper", "A\r\n0123456789\r\n0\r\n\r\n"], ["leading zero", "0002\r\nok\r\n0000\r\n\r\n"], ["space size", "2 \r\nok\r\n0\r\n\r\n"], ["lead space", " 2\r\nok\r\n0\r\n\r\n"],
  ["ext", "2;a=b;c\r\nok\r\n0;z\r\n\r\n"], ["ext quoted", "2;a=\"b;c\"\r\nok\r\n0\r\n\r\n"], ["ext bad", "2;\r\nok\r\n0\r\n\r\n"], ["ext space", "2 ;a\r\nok\r\n0\r\n\r\n"], ["lf only", "2\nok\n0\n\n"],
  ["empty size", "\r\n\r\n"], ["huge size", "fffffffffffffffff\r\nok"], ["overflow size", "ffffffffffffffff\r\nok"], ["hex prefix", "0x2\r\nok\r\n0\r\n\r\n"], ["trailer bad", "2\r\nok\r\n0\r\nbad trailer\r\n\r\n"],
  ["trailer many", "2\r\nok\r\n0\r\na: 1\r\nb: 2\r\n\r\n"], ["cut after size", "2\r\n"], ["cut after data", "2\r\nok"], ["cut before last", "2\r\nok\r\n"], ["cut in last", "2\r\nok\r\n0\r\n"], ["no data lf", "2\r\nok\n0\r\n\r\n"],
  ["then junk", "2\r\nok\r\n0\r\n\r\njunk"], ["minus", "-2\r\nok\r\n0\r\n\r\n"],
];
for (const [label, send] of chunkings) await both(`chunk ${label}`, [raw(`HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n${send}`)], at());
const zstdParts = Buffer.concat([zstdCompressSync("a"), zstdCompressSync("b")]);
const edges: Array<[string, Buffer]> = [
  ["gzip", Buffer.concat([gzipSync("a"), Buffer.from("garbage")])], ["gzip", Buffer.concat([gzipSync("a"), Buffer.alloc(9)])], ["gzip", Buffer.concat([gzipSync("a"), Buffer.from([0x1f])])],
  ["gzip", Buffer.concat([gzipSync("a"), Buffer.from([0x1f, 0x8b, 9, 9])])], ["gzip", gzipSync(text).subarray(0, 5)], ["gzip", gzipSync(text).subarray(0, -4)], ["gzip", Buffer.concat([gzipSync(text).subarray(0, -8), Buffer.alloc(8, 1)])],
  ["gzip", Buffer.from([0x1f])], ["gzip", Buffer.from([0x1f, 0x8b, 9, 0])], ["gzip", Buffer.from([0x1f, 0x8c, 8, 0])], ["gzip", Buffer.concat([gzipSync(text).subarray(0, 20), Buffer.alloc(40, 0xff)])],
  ["deflate", Buffer.concat([deflateSync("a"), Buffer.from("junk")])], ["deflate", Buffer.concat([deflateRawSync("a"), Buffer.from("junk")])], ["deflate", deflateSync(text).subarray(0, 9)], ["deflate", deflateRawSync(text).subarray(0, 9)],
  ["deflate", Buffer.from("not deflate")], ["deflate", Buffer.alloc(0)], ["deflate", Buffer.from([0x78])], ["deflate", Buffer.concat([deflateSync(text).subarray(0, -4), Buffer.alloc(4)])],
  ["br", Buffer.concat([brotliCompressSync("a"), Buffer.from("junk")])], ["br", brotliCompressSync(text).subarray(0, 6)], ["br", Buffer.from("definitely not brotli")], ["br", Buffer.alloc(0)],
  ["zstd", zstdParts], ["zstd", Buffer.concat([zstdCompressSync("a"), Buffer.from("junk")])], ["zstd", zstdCompressSync(text).subarray(0, 12)], ["zstd", Buffer.from("not zstd at all")], ["zstd", Buffer.alloc(0)],
  ["gzip,gzip,gzip,gzip,gzip", gzipSync(gzipSync(gzipSync(gzipSync(gzipSync("deep")))))], ["gzip,gzip,gzip,gzip,gzip,gzip", Buffer.from("x")], ["a,b,c,d,e,f", Buffer.from("plain")], ["gzip, unknown", Buffer.from("plain")],
  ["unknown, gzip", Buffer.from("plain")], ["gzip,", Buffer.from("plain")], ["", Buffer.from("plain")], ["gzip, identity", Buffer.from("plain")], ["\tgzip ", gzipSync("tab")], [" , ", Buffer.from("plain")], ["br, gzip", gzipSync(brotliCompressSync("two"))],
];
for (const [coding, body] of edges) await both(`edge ${coding}`, [answer("200 OK", [`content-encoding: ${coding}`], bytes(body))], at(), true);
await both("coding 404", [answer("404 N", ["content-encoding: gzip"], bytes(gzipSync("gone")))], at(), true);
await both("two codings", [answer("200 OK", ["content-encoding: deflate", "content-encoding: gzip"], bytes(gzipSync(deflateSync("two"))))], at());
await both("coding split", [answer("200 OK", ["content-encoding: gzip", "transfer-encoding: chunked"], "")], at());
for (const [label, location] of [["same userinfo", "http://u:p@{H}:{A}/n"], ["same user", "http://u@{H}:{A}/n"], ["userinfo ftp", "ftp://u:p@x/"], ["hash", "/n#two"], ["query", "?q"], ["dot", "../../z"], ["scheme rel", "//{H}:{A}/r"], ["space", " /pad "], ["inner space", "/a b"], ["tab", "/a\tb"], ["javascript", "javascript:1"], ["data", "data:,x"], ["https bad port", "https://{H}:25/"], ["upper", "HTTP://{H}:{A}/U"], ["bad port num", "http://{H}:99999/"], ["mailto", "mailto:x"], ["file", "file:///x"], ["back", "\\x"], ["bad utf8", "/\xff\xc3\xbc"], ["ctl", "/a\x01"], ["pct", "/%zz"]] as const) {
  await both(`to ${label}`, [answer("302 Found", [`location: ${location.replaceAll("{H}", "127.0.0.1")}`]), answer("200 OK")], at("/from#one"), true);
}
await both("two locations", [answer("302 Found", ["location: /a", "location: /b"]), answer("200 OK")], at());
await both("relocated none", [raw(`HTTP/1.1 302 Found\r\ncontent-length: 70000\r\n\r\n${"x".repeat(70000)}`)], at(), true);
await both("302 chunked none", [raw("HTTP/1.1 302 Found\r\ntransfer-encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n")], at(), true);
await both("300 located", [answer("300 M", ["location: /b"])], at());
for (const last of ["http://[", "ftp://x/", "http://u:p@z.test/", "http://127.0.0.1:25/"]) {
  await both(`last ${last}`, [...Array.from({ length: 20 }, () => answer("302 Found", ["location: /again"])), answer("302 Found", [`location: ${last}`])], at());
}
await both("twenty", [...Array.from({ length: 20 }, () => answer("302 Found", ["location: /again"])), answer("200 OK")], at());
for (const method of ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH", "OPTIONS", "patch", "Get", "QUERY"]) {
  for (const status of ["301", "303", "307"]) {
    const extra: Partial<Step> = { method, headers: [["Content-Encoding", "x"], ["Content-Language", "y"], ["Content-Location", "z"], ["Content-Type", "a/b"]] };
    if (!["GET", "HEAD", "Get"].includes(method)) extra.body = "payload";
    await both(`${method} ${status}`, [answer(`${status} R`, ["location: /to"], method === "HEAD" ? "" : "moved"), answer("200 OK", [], method === "HEAD" ? "" : "ok")], at("/", extra));
  }
}
const requestHeaders: Array<Array<[string, string]>> = [
  [["connection", "upgrade"]], [["connection", "keep-alive, close"]], [["connection", "Keep-Alive"]], [["connection", " close "]], [["connection", ""]], [["connection", "a b"]], [["Connection", "CLOSE"]],
  [["content-length", "5x"]], [["content-length", "x"]], [["content-length", "3"]], [["content-length", "03"]], [["content-length", ""]], [["content-length", "4"]], [["content-length", "-3"]], [["content-length", "0"]],
  [["x", "é"]], [["x", "日"]], [["x", "a\tb"]], [["x", "\u0001"]], [["x", " \t v \n"]], [["Accept", ""]], [["User-Agent", ""]], [["Accept-Encoding", ""]], [["__proto__", "1"]], [["1", "a"], ["b", "2"], ["0", "z"]],
  [["Accept", "a"], ["accept", "b"]], [["cookie", "a=1"], ["Cookie", "b=2"]], [["If-Match", "x"], ["Cache-Control", "max-age=1"]], [["If-Range", "x"], ["Range", "bytes=1-"]], [["range", "x"], ["accept-encoding", "br"]],
  [["Sec-Fetch-Site", "a"], ["Sec-X", "b"]], [["set-cookie", "a"], ["set-cookie", "b"]], [["proxy-authorization", "x"]], [["trailer", "x"]], [["host", "a"], ["Host", "b"]], [["", "x"]], [["x:", "y"]], [["é", "y"]], [["date", "x"], ["via", "y"], ["origin", ""]],
  [["priority", "u=1"]], [["http2-settings", "x"]], [["content-type", ""]], [["Content-Type", "a"], ["content-type", "b"]], [["keep-alive", ""]], [["accept-charset", "utf-8"]],
];
for (const headers of requestHeaders) {
  await both("request", [answer("200 OK")], at("/", { headers }));
  await both("request body", [answer("200 OK")], at("/", { headers, method: "POST", body: "abc", timeout: 1000 }));
}
for (const url of ["http://SINK.test:{A}/", "http://127.1:{A}/", "http://0x7f000001:{A}/", "http://sink.test:{A}?", "http://sink.test:{A}/?#", "http://sink.test:{A}/#?", "http://sink.test:{A}/a?b?c#d?e", " http://sink.test:{A}/ ", "http://sink.test:{A}/a\tb", "http:sink.test:{A}/", "http://sink.test:{A}/%2e%2e/x", "http://@sink.test:{A}/", "http://:@sink.test:{A}/", "http://sink.test:0/", "http://sink.test:6000/", "http://sink.test:10080/", "about:blank", "file:///x", "javascript:1", "mailto:x", "", "http://"]) {
  await add("url", one([answer("200 OK")], [{ url }]));
  await add("pinned url", one([answer("200 OK")], [{ url }], { client: "pinned" }));
}
for (const method of ["", "G ET", "track", "Trace", "connect", "delete", "Head", "options", "pUt", "PATCH", "Patch", "é", "M-SEARCH", "BREW"]) {
  await both(`method ${method}`, [answer("200 OK", [], /^head$/iu.test(method) ? "" : "ok")], at("/", { method }));
  await both(`method body ${method}`, [answer("200 OK", [], /^head$/iu.test(method) ? "" : "ok")], at("/", { method, body: "b" }));
  await both(`method no body ${method}`, [answer("200 OK", [], /^head$/iu.test(method) ? "" : "ok")], at("/", { method, body: "" }));
}
// Reuse.
const twice = (o: string): Step[] => [{ url: `${o}/1` }, { url: `${o}/2` }];
for (const [label, first] of [["keep-alive 1", ["keep-alive: timeout=1"]], ["keep-alive 2", ["keep-alive: timeout=2"]], ["keep-alive 0", ["keep-alive: timeout=0"]], ["keep-alive x", ["keep-alive: max=3"]], ["Close", ["connection: Close"]], ["close list", ["connection: keep-alive, close"]], ["keep list", ["connection: keep-alive"]], ["conn other", ["connection: x"]]] as Array<[string, string[]]>) {
  await both(`reuse ${label}`, [answer("200 OK", first), answer("200 OK")], twice);
}
await both("reuse 1.0", [raw("HTTP/1.0 200 OK\r\ncontent-length: 2\r\n\r\nok", false), answer("200 OK")], twice);
await both("reuse 1.0 kept", [raw("HTTP/1.0 200 OK\r\nconnection: keep-alive\r\ncontent-length: 2\r\n\r\nok", false), answer("200 OK")], twice);
await both("reuse chunked", [raw("HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n", false), answer("200 OK")], twice);
await both("reuse 204", [raw("HTTP/1.1 204 N\r\n\r\n", false), answer("200 OK")], twice);
await both("reuse 304", [raw("HTTP/1.1 304 N\r\n\r\n", false), answer("200 OK")], twice);
await both("reuse 404", [answer("404 N"), answer("200 OK")], twice);
await both("reuse junk", [raw("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nokjunk", false), answer("200 OK")], twice);
await both("reuse hang up", [{ ...answer("200 OK"), close: true }, answer("200 OK")], twice);
await both("reuse silent", [answer("200 OK"), raw(""), answer("200 OK")], (o) => [...twice(o), { url: `${o}/3` }]);
await both("reuse post", [answer("200 OK"), answer("200 OK")], (o) => [{ url: o, method: "POST", body: "a" }, { url: o, method: "PUT", body: "b" }]);
await both("reuse delete", [answer("200 OK"), answer("200 OK")], (o) => [{ url: o, method: "DELETE", body: "a" }, { url: o }]);
await both("reuse options", [answer("200 OK"), answer("200 OK")], (o) => [{ url: o, method: "OPTIONS" }, { url: o }]);
await both("reuse head", [answer("200 OK", [], ""), answer("200 OK")], (o) => [{ url: o, method: "HEAD" }, { url: o }]);
// Proxies.
const via = (env: Record<string, string>, extra: Partial<Spec> = {}): Spec => ({ client: "global", env, servers: { A: sink(), P: { kind: "connect", replies: [answer("200 OK", [], "via")] } }, steps: [get("http://sink.test:{A}/n")], ...extra });
for (const noProxy of ["*.sink.test", "..test", ".sink.test", "sink.test.", "*sink.test", "*test", "sink.test:0", "sink.test:x", "[sink.test]", "[sink.test]:{A}", "a sink.test", "sink.test:{A}:1", "*:{A}", "*:1", "*.:{A}", "sink.test:00{A}", ":{A}", "[]", ".", "*.", "**"]) {
  await add("edge no_proxy", via({ HTTP_PROXY: "http://127.0.0.1:{P}", NO_PROXY: noProxy }));
  await add("edge no_proxy agent", { client: "agent", env: { HTTPS_PROXY: "http://127.0.0.1:{P}", NO_PROXY: noProxy }, servers: { A: sink("https"), P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/")] });
}
await add("both proxies", { client: "global", env: { HTTP_PROXY: "http://127.0.0.1:{Q}", HTTPS_PROXY: "http://127.0.0.1:{P}" }, servers: { A: sink("https"), P: { kind: "connect" }, Q: { kind: "connect", replies: [answer("200 OK", [], "q")] } }, steps: [get("https://sink.test:{A}/n"), get("http://sink.test:81/n")] });
await add("http for https", { client: "global", env: { HTTP_PROXY: "http://127.0.0.1:{P}" }, servers: { A: sink("https"), P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/n")] });
await add("https only", via({ HTTPS_PROXY: "http://127.0.0.1:{P}" }));
await add("tunnel twice", { client: "global", env: { HTTPS_PROXY: "http://127.0.0.1:{P}" }, servers: { A: { kind: "https", replies: [answer("200 OK"), answer("200 OK")] }, P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/1"), get("https://sink.test:{A}/2")] });
await add("tunnel wrong name", { client: "global", env: { HTTPS_PROXY: "http://127.0.0.1:{P}" }, servers: { A: { kind: "wrong-name", replies: [answer("200 OK")] }, P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/1")] });
for (const client of ["global", "pinned"] as const) for (const size of [0, 1, 16_000, 16_500]) {
  const short = { url: "https://sink.test:{A}/s", method: "POST", headers: [["content-length", "99999"]] as Array<[string, string]>, body: "a".repeat(size) };
  const serve = (): Record<string, Server> => ({ A: { kind: "https", replies: [answer("200 OK"), answer("200 OK")] } });
  await add(`short tls ${size}`, { client, servers: serve(), steps: [short] });
  await add(`short tls again ${size}`, { client, servers: serve(), steps: [get("https://sink.test:{A}/1"), short] });
}
await add("agent wrong name", { client: "agent", env: { HTTPS_PROXY: "http://127.0.0.1:{P}" }, servers: { A: { kind: "wrong-name", replies: [answer("200 OK")] }, P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/1")] });
await add("tunnel by address", { client: "global", env: { HTTPS_PROXY: "http://127.0.0.1:{P}", NO_PROXY: "" }, servers: { A: sink("https"), P: { kind: "connect" } }, steps: [get("https://127.0.0.1:{A}/1")] });
await add("forward default port", { client: "global", env: { HTTP_PROXY: "http://127.0.0.1:{P}" }, servers: { P: { kind: "connect", replies: [answer("302 F", ["location: http://other.test/z?#q"]), answer("200 OK")] } }, steps: [{ url: "http://sink.test:80/a?#b", headers: [["proxy-authorization", "mine"], ["host", "x"]] }] });
await add("forward credentials twice", { client: "global", env: { HTTP_PROXY: "http://u:p@127.0.0.1:{P}" }, servers: { P: { kind: "connect", replies: [answer("200 OK")] } }, steps: [{ url: "http://sink.test/", headers: [["proxy-authorization", "mine"]] }] });
await add("tunnel own proxy-authorization", { client: "global", env: { HTTPS_PROXY: "http://u:p@127.0.0.1:{P}" }, servers: { A: sink("https"), P: { kind: "connect" } }, steps: [{ url: "https://sink.test:{A}/", headers: [["proxy-authorization", "mine"]] }] });
for (const status of ["407 P", "421 M", "200 OK", "500 E"]) await add(`forwarded ${status}`, { client: "global", env: { HTTP_PROXY: "http://127.0.0.1:{P}" }, servers: { P: { kind: "connect", replies: [answer(status), answer("200 OK", [], "again")] } }, steps: [get("http://sink.test/")] });
await add("tunnel 407 origin", { client: "global", env: { HTTPS_PROXY: "http://127.0.0.1:{P}" }, servers: { A: { kind: "https", replies: [answer("407 P")] }, P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/")] });
await add("tunnel 421 origin", { client: "global", env: { HTTPS_PROXY: "http://127.0.0.1:{P}" }, servers: { A: { kind: "https", replies: [answer("421 P"), answer("200 OK")] }, P: { kind: "connect" } }, steps: [get("https://sink.test:{A}/")] });
for (const [label, reply] of [["with body", raw("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")], ["hang up", raw("")], ["garbage", raw("garbage\r\n\r\n")], ["1.0", raw("HTTP/1.0 502 Bad\r\n\r\n")], ["early", raw("HTTP/1.1 103 E\r\n\r\nHTTP/1.1 403 No\r\n\r\n")], ["continue", raw("HTTP/1.1 100 C\r\n\r\nHTTP/1.1 403 No\r\n\r\n")], ["cut", raw("HTTP/1.1 200")], ["redirect", raw("HTTP/1.1 302 F\r\nlocation: /x\r\n\r\n")], ["204", raw("HTTP/1.1 204 N\r\n\r\n")]] as Array<[string, Reply]>) {
  await add(`connect ${label}`, { client: "global", env: { HTTPS_PROXY: "http://127.0.0.1:{P}" }, servers: { P: { kind: "connect", replies: [reply] } }, steps: [get("https://sink.test:4443/")] });
  // Which words Node has for it hangs on when the end of the socket is seen.
  if (label !== "with body") await add(`agent connect ${label}`, { client: "agent", env: { HTTPS_PROXY: "http://127.0.0.1:{P}" }, servers: { P: { kind: "connect", replies: [structuredClone(reply)] } }, steps: [get("https://sink.test:4443/")] });
}
for (const noProxy of ["", "sink.test:443", "sink.test:0"]) {
  await add("agent port 0", { client: "agent", env: { HTTPS_PROXY: "http://127.0.0.1:{P}", NO_PROXY: noProxy }, servers: { P: { kind: "connect", replies: [answer("403 No", [], "")] } }, steps: [get("https://sink.test:0/")] });
}
await add("proxy port 0", via({ HTTP_PROXY: "http://127.0.0.1:0" }));
for (const [label, send] of [["short", "\x05"], ["password unasked", "\x05\x02"], ["gssapi", "\x05\x01"]] as const) {
  await add(`socks ${label}`, { client: "global", env: { HTTP_PROXY: "socks5://127.0.0.1:{P}" }, servers: { P: { kind: "socks", replies: [{ send }] } }, steps: [get("http://sink.test:80/")] });
}
await add("socks auth version", { client: "global", env: { HTTP_PROXY: "socks5://u:p@127.0.0.1:{P}" }, servers: { P: { kind: "socks", replies: [{}, { send: "\x02\x00" }] } }, steps: [get("http://sink.test:80/")] });
for (const [label, send] of [["reply version", "\x04\x00\x00\x01\x00\x00\x00\x00\x00\x00"], ["reply type", "\x05\x00\x00\x09\x00\x00\x00\x00\x00\x00"], ["refused type", "\x05\x05\x00\x09\x00\x00\x00\x00\x00\x00"], ["refused domain", "\x05\x05\x00\x03\x01a\x00\x00"]] as const) {
  await add(`socks ${label}`, { client: "global", env: { HTTP_PROXY: "socks5://127.0.0.1:{P}" }, servers: { P: { kind: "socks", replies: [{}, {}, { send }] } }, steps: [get("http://sink.test:80/")] });
}
// A length the caller states, for each kind of method and body.
for (const method of ["GET", "POST", "DELETE"]) {
  for (const body of method === "GET" ? [undefined] : [undefined, "", "abc"]) {
    for (const length of ["0", "2", "3", "4", "03", "5x"]) {
      const step: Partial<Step> = { method, headers: [["content-length", length]], timeout: 1000 };
      if (body !== undefined) step.body = body;
      // The second request leaves the first one's bytes time to arrive.
      const steps = (o: string): Step[] => [{ url: o, ...step }, { url: o }];
      await add(`states ${length}`, one([answer("200 OK"), answer("200 OK")], steps("http://127.0.0.1:{A}")));
      // The pinned client that refuses a body it has written opens one more connection and sends
      // nothing on it: only what is not refused there is compared.
      const written = body?.length ?? 0;
      const stated = parseInt(length, 10);
      if (body === undefined || stated === 0 || stated < written || stated === written) {
        await add(`pinned states ${length}`, one([answer("200 OK")], [{ url: "http://sink.test:{A}", ...step }], { client: "pinned" }));
      }
    }
  }
}
await both("states after a redirect", [answer("302 F", ["location: /x"]), answer("200 OK")], at("/", { method: "POST", body: "abc", headers: [["content-length", "3"]] }));
await both("reuse empty delete", [answer("200 OK"), answer("200 OK")], (o) => [{ url: o, method: "DELETE", body: "" }, { url: o }]);
for (const header of ["Keep-Alive: Timeout=9", "keep-alive: xtimeout=1", "keep-alive: max=1, timeout=2", "keep-alive: timeout=9x", "connection: keep-alive, x", "connection: x,close"]) {
  await both(`reuse ${header}`, [answer("200 OK", [header]), answer("200 OK")], twice);
}
for (const kept of ["204 N", "304 N"]) await both(`reuse ${kept} length`, [raw(`HTTP/1.1 ${kept}\r\ncontent-length: 5\r\n\r\n`, false), answer("200 OK")], twice);
for (const interim of ["101 S\r\nconnection: upgrade\r\nupgrade: x", "101 S\r\nconnection: upgrade", "102 P\r\nx: 1", "100 C"]) {
  await both(`interim ${JSON.stringify(interim)}`, [raw(`HTTP/1.1 ${interim}\r\n\r\nHTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok`)], at());
}
for (const cut of ["content-length: 5\r\n\r\nab", "content-length: 5\r\n\r\n", "transfer-encoding: chunked\r\n\r\n5\r\nab", "transfer-encoding: chunked\r\n\r\n", "transfer-encoding: chunked\r\n\r\n0\r\na", "x: "]) {
  await both(`cut ${JSON.stringify(cut)}`, [raw(`HTTP/1.1 200 OK\r\n${cut}`)], at());
  await both(`cut closing ${JSON.stringify(cut)}`, [raw(`HTTP/1.1 200 OK\r\nconnection: close\r\n${cut}`)], at());
}
for (const [label, body] of [
  ["window", zstdCompressSync("abc", { params: { [constants.ZSTD_c_windowLog]: 24, [constants.ZSTD_c_contentSizeFlag]: 0 } })],
  ["checksum", flipped(zstdCompressSync("hello hello hello", { params: { [constants.ZSTD_c_checksumFlag]: 1 } }), -1)],
  ["skippable", Buffer.concat([Buffer.from([0x50, 0x2a, 0x4d, 0x18, 1, 0, 0, 0, 9]), zstdCompressSync("a")])],
  ["cut second", Buffer.concat([zstdCompressSync("a"), zstdCompressSync("b").subarray(0, 7)])],
] as const) await both(`zstd ${label}`, [answer("200 OK", ["content-encoding: zstd"], bytes(body))], at());
await both("gzip data check", [answer("200 OK", ["content-encoding: gzip"], bytes(flipped(gzipSync("abc"), -8)))], at());
await both("gzip length check", [answer("200 OK", ["content-encoding: gzip"], bytes(flipped(gzipSync("abc"), -4)))], at());

// Drawn: a head, a chunk line and a trailer with characters put in, taken out or replaced.
const ODD = ["\r", "\n", "\r\n", " ", "\t", ":", ";", ",", "=", "\"", "\\", "0", "1", "a", "\x00", "\x01", "\x7f", "\x80", "\xff", "/", ".", "-", "HTTP/1.1 "];
const bend = (whole: string): string => {
  let bent = whole;
  for (let i = 1 + int(2); i > 0; i--) {
    const where = int(bent.length + 1);
    bent = bent.slice(0, where) + (chance(0.7) ? pick(ODD) : "") + bent.slice(where + (chance(0.5) ? 1 : 0));
  }
  return bent;
};
const BENT = [
  (): string => `${bend("HTTP/1.1 200 OK\r\n")}content-length: 2\r\n\r\nok`,
  (): string => `HTTP/1.1 200 OK\r\n${bend("x: a b\r\nconnection: close\r\ncontent-length: 2\r\n\r\n")}ok`,
  (): string => `HTTP/1.1 200 OK\r\n${bend("transfer-encoding: chunked\r\n\r\n")}2\r\nok\r\n0\r\n\r\n`,
  (): string => `HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n${bend("2;a=b;c=\"d;\\\"\";e\r\n")}ok\r\n0\r\n\r\n`,
  (): string => `HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n${bend("2\r\nok\r\n0\r\na: b\r\n\r\n")}`,
];
for (let i = 0; i < Number(process.env.SB_BENT ?? 80); i++) await both("bent", [raw(BENT[i % BENT.length]!())], at());
}
