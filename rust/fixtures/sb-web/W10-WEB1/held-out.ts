// More scripts for both sides, written after the port: request lines, heads, connections and bodies
// as raw bytes, frames cut across writes, and identifiers that are not well-formed text. The
// server closes every raw exchange but one, an accepted upgrade. All data is invented. record.ts
// takes this file as its second argument, after held-out.json.
type Step = Record<string, any>;
const send = (name: string, json: unknown): Step => ({ send: name, json, wait: 40 });
const join = (name: string): Step[] => [{ open: name }, { send: name, json: { type: "session_init" } }];
const H = "Host: 127.0.0.1:{{port}}\r\n";
const C = "Connection: close\r\n";
const raw = (r: string | string[], x: Step = {}): Step => ({ raw: r, wait: 5, ...x });
const line = (l: string, h = "") => raw(`${l}\r\n${H}${h}${C}\r\n`);
const same = "Origin: http://127.0.0.1:{{port}}\r\n";
const W = "GET /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n" + H;
/** A short client frame with a mask of zeros. */
const frame = (first: number, body: string) => `${String.fromCharCode(first, 0x80 | body.length)}\0\0\0\0${body}`;
const parts = (...sent: string[]) => raw([`${W}\r\n`, ...sent], { hold: 2000 });
export const scenarios = [
  { name: "h targets", setup: { files: { "static/index.html": "<i>" } }, steps: [
    line("GET health HTTP/1.1"), line("GET * HTTP/1.1"), line("OPTIONS * HTTP/1.1"), line("GET http://127.0.0.1/health HTTP/1.1"),
    line("GET https://x/index.html HTTP/1.1"), line("GET /a\"b<c>|{}^` HTTP/1.1"), line("GET /caf\u00e9 HTTP/1.1"), line("GET /\u00c3\u00a9 HTTP/1.1"),
    line("GET /a#b HTTP/1.1"), line("GET /health#x HTTP/1.1"), line("GET /health? HTTP/1.1"), line("GET ?x HTTP/1.1"), line("GET /a\\b HTTP/1.1"), line("GET /..\\x HTTP/1.1"),
    line("GET  /health HTTP/1.1"), line("GET /health  HTTP/1.1"), line("GET /health HTTP/1.1 "), line("GET /health\tHTTP/1.1"), line("GET /health HTTP/1.2"), line("GET /health HTTP/2.0"), line("GET /health HTTP/0.9"), line("GET /health http/1.1"), line("GET /health"), line("get /health HTTP/1.1"), line("FOO /health HTTP/1.1"), line("QUERY /health HTTP/1.1"), line("M-SEARCH / HTTP/1.1"), line("PURGE /api/tools HTTP/1.1"), line("CONNECT x:1 HTTP/1.1"), line("PRI * HTTP/2.0"), line("GET /\u0001 HTTP/1.1"), line("GET /\u007f HTTP/1.1"), line("GET /health ICE/1.0"), line("GET /health RTSP/1.0"), line("DESCRIBE /health RTSP/1.0"), line("SOURCE /health ICE/1.0"), line("SOURCE /health HTTP/1.1"), line("GET /health HTTPS/1.1"),
    line("GET /?strada-setup=1&%zz=\u00e9&a=%C3%A9&b=+ HTTP/1.1"), line("GET /a/../b/?strada-setup=1&strada-setup=2&t=1&t=2&x HTTP/1.1"), line("GET ///x//y?strada-setup=1#h?a HTTP/1.1"), line("GET /?strada-setup=%31#%20 HTTP/1.1"), line("GET /\\\\other?strada-setup=1 HTTP/1.1"), line("GET /a%2Fb%zz?a=b?strada-setup=1&strada-setup=1&' HTTP/1.1"), line("GET http://other.invalid/?strada-setup=1 HTTP/1.1"),
    raw("\r\n\r\nGET /health HTTP/1.1\r\n" + H + C + "\r\n"), raw("\nGET /health HTTP/1.1\r\n" + H + C + "\r\n"), raw(" GET /health HTTP/1.1\r\n" + H + C + "\r\n"),
  ] },
  { name: "h heads", steps: [
    raw("GET /health HTTP/1.1\nHost: 127.0.0.1\nConnection: close\n\n"), raw("GET /health HTTP/1.1\r\nHost: 127.0.0.1\nConnection: close\r\n\r\n"), raw("GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\n"),
    line("GET /health HTTP/1.1", "X : y\r\n"), line("GET /health HTTP/1.1", ": y\r\n"), line("GET /health HTTP/1.1", "novalue\r\n"), line("GET /health HTTP/1.1", "X:\r\n"), line("GET /health HTTP/1.1", "X\u00e9: y\r\n"), line("GET /health HTTP/1.1", "X: \u00e9\t\r\n"), line("GET /health HTTP/1.1", "X: a\u0001b\r\n"), line("GET /health HTTP/1.1", "X: a\u0000b\r\n"), line("GET /health HTTP/1.1", "X: a\u007fb\r\n"), line("GET /health HTTP/1.1", "X: a\rb\r\n"), line("GET /health HTTP/1.1", "X(y): a\r\n"), line("GET /health HTTP/1.1", "X: a\r\n b\r\n"), line("GET /health HTTP/1.1", " folded: b\r\n"),
    raw("GET /health HTTP/1.1\r\n folded: b\r\n" + H + C + "\r\n"),
    raw("GET /api/campaign HTTP/1.1\r\n" + H + "Origin: http://127.0.0.1:\r\n {{port}}\r\n" + C + "\r\n"),
    line("GET /health HTTP/1.1", "Content-Length: 5\r\nContent-Length: 5\r\n"), line("GET /health HTTP/1.1", "Content-Length: 0\r\nContent-Length: 0\r\n"), line("GET /health HTTP/1.1", "Content-Length: +0\r\n"), line("GET /health HTTP/1.1", "Content-Length: 0 \r\n"), line("GET /health HTTP/1.1", "Content-Length: 0 0\r\n"), line("GET /health HTTP/1.1", "Content-Length: \r\n"), line("GET /health HTTP/1.1", "Content-Length: 0x0\r\n"), line("GET /health HTTP/1.1", "Content-Length: -1\r\n"), line("GET /health HTTP/1.1", "Content-Length: 18446744073709551615\r\n"), line("GET /health HTTP/1.1", "Content-Length: 18446744073709551616\r\n"), line("GET /health HTTP/1.1", "Content-Length: 000\r\n"),
    line("GET /health HTTP/1.1", "Transfer-Encoding: chunked\r\nContent-Length: 0\r\n"), line("GET /health HTTP/1.1", "Transfer-Encoding: gzip\r\n"), line("GET /health HTTP/1.1", "Transfer-Encoding: chunked, gzip\r\n"), line("GET /health HTTP/1.1", "Transfer-Encoding: gzip, chunked\r\n"), line("GET /health HTTP/1.1", "Transfer-Encoding: identity\r\n"), line("GET /health HTTP/1.1", "Transfer-Encoding: \r\n"), line("GET /health HTTP/1.1", "Transfer-Encoding: xchunked\r\n"), line("GET /health HTTP/1.1", "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n"), line("POST /health HTTP/1.1", "Transfer-Encoding: gzip\r\n"),
    raw("GET /health HTTP/1.1\r\n" + H + H + C + "\r\n"), raw("GET /health HTTP/1.1\r\nHost:\r\n" + C + "\r\n"), raw("GET /health HTTP/1.1\r\nHOST: localhost\r\nhost: other.invalid\r\n" + C + "\r\n"), raw("GET /health HTTP/1.1\r\nHost: other.invalid\r\nHost: localhost\r\n" + C + "\r\n"), raw("GET /health HTTP/1.1\r\nHost: a b\r\n" + C + "\r\n"), raw("GET /health HTTP/1.1\r\nHost: user@127.0.0.1\r\n" + C + "\r\n"), raw("GET /health HTTP/1.1\r\nHost: LOCALHOST.:x\r\n" + C + "\r\n"), raw("GET /health HTTP/1.0\r\nHost: other.invalid\r\n\r\n"),
    line("GET /health HTTP/1.1", "Expect: 100-continue\r\n"), line("GET /health HTTP/1.1", "Expect: 100-Continue, x\r\n"), line("GET /health HTTP/1.1", "Expect: x-100-continue\r\n"), line("GET /health HTTP/1.1", "Expect: nope\r\n"), line("GET /health HTTP/1.1", "Expect:\r\n"), raw("GET /health HTTP/1.0\r\nExpect: nope\r\n\r\n"), raw("GET /health HTTP/1.0\r\nExpect: 100-continue\r\n\r\n"),
    line("GET /health HTTP/1.1", "X: {{rep:a:16000}}\r\n"), line("GET /health HTTP/1.1", "X: {{rep:a:16250}}\r\n"), line("GET /health HTTP/1.1", "X: {{rep:a:16330}}\r\n"), line("GET /health HTTP/1.1", "X: {{rep:a:17000}}\r\n"), line("GET /{{rep:a:16300}} HTTP/1.1"), line("GET /{{rep:a:17000}} HTTP/1.1"), raw("GET /{{rep:a:20000}}"), raw("GET /health HTTP/1.1\r\n" + H + C + "{{rep:A;\r\n:1}}\r\n"),
    raw("GET /health HTTP/1.1\r\n" + H + C + "Y: 1\r\n".repeat(2100) + "\r\n"), raw("GET /health HTTP/1.1\r\n" + C + "Y:\r\n".repeat(1998) + H + "\r\n"), raw("GET /health HTTP/1.1\r\n" + C + "Y:\r\n".repeat(1999) + H + "\r\n"), raw("GET /health HTTP/1.1\r\n" + C + "Y:\r\n".repeat(2500) + H + "\r\n"),
  ] },
  { name: "h connections", setup: { files: { "static/index.html": "<i>", "static/b.bin": "0123456789" } }, steps: [
    raw("GET /health HTTP/1.0\r\n" + H + "\r\n"), raw("GET /health HTTP/1.1\r\nConnection: x, close\r\n" + H + "\r\n"), raw("GET /health HTTP/1.1\r\nConnection: keep-alive, close\r\n" + H + "\r\n"), raw("GET /health HTTP/1.1\r\nConnection: keep-alive\r\nConnection: close\r\n" + H + "\r\n"),     raw("GET /health HTTP/1.1\r\n" + H + "\r\nGET /b.bin HTTP/1.1\r\n" + H + C + "\r\n"), raw("GET /b.bin HTTP/1.1\r\n" + H + "\r\nGET /health HTTP/1.1\r\n" + H + C + "\r\n"), raw("GET /b.bin HTTP/1.1\r\n" + H + "\r\nBAD\r\n\r\n"), raw("GET /health HTTP/1.1\r\n" + H + "\r\nBAD\r\n\r\n"), raw("GET /health HTTP/1.1\r\n" + H + C + "\r\nGET /b.bin HTTP/1.1\r\n" + H + "\r\n"),
    raw(["GET /hea", "lth HTTP/1.1\r\nHo", "st: 127.0.0.1\r", "\n" + C + "\r", "\n"]),
    raw("GET /health HTTP/1.1\r\n" + H + "\r\n", { end: true }), raw("GET /health HTTP/1.1\r\n" + H, { end: true }), raw("GET /hea", { end: true }), raw("GET /b.bin HTTP/1.1\r\n" + H + "\r\n", { end: true }), raw("", { end: true }), raw("\r\n", { end: true }), raw("POST /x HTTP/1.1\r\nContent-Length: 9\r\n" + H + "\r\nabc", { end: true }),
    raw("POST /x HTTP/1.1\r\nContent-Length: 3\r\n" + H + "\r\nabcGET /health HTTP/1.1\r\n" + H + C + "\r\n"), raw("GET /health HTTP/1.1\r\nContent-Length: 3\r\n" + H + "\r\nabcGET /health HTTP/1.1\r\n" + H + C + "\r\n"), raw(["POST /x HTTP/1.1\r\nContent-Length: 3\r\n" + H + "\r\na", "bc", "GET /health HTTP/1.1\r\n" + H + C + "\r\n"]),
    raw("GET /health HTTP/1.1\r\nProxy-Connection: close\r\n" + H + "\r\n"), raw("GET /health HTTP/1.1\r\n" + H + "Connection: close ,x\r\n\r\n"), raw("GET /health HTTP/1.1\r\nUpgrade: \r\nConnection: Upgrade, close\r\n" + H + "\r\n"), raw("GET /b.bin HTTP/1.0\r\n" + H + "\r\n"), raw("GET /b.bin HTTP/1.0\r\nTE: trailers, chunked\r\n" + H + "\r\n"),
    raw("GET /b.bin HTTP/1.1\r\n" + H + "\r\nGET /health HTTP/1.1\r\n" + H + "\r\nHEAD /x HTTP/1.1\r\n" + H + C + "\r\n"), raw("GET /health HTTP/1.1\r\n" + H + "\r\n" + W + "\r\n" + frame(0x88, "\x03\xe8")),
    raw("HEAD /health HTTP/1.1\r\n" + H + C + "\r\n"),     raw("GET /x HTTP/1.1\r\nUpgrade: websocket\r\n" + H + C + "\r\n"), raw("GET /health HTTP/1.1\r\nUpgrade: h2c\r\nConnection: upgrade\r\n" + H + "\r\n"), raw("POST /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nContent-Length: 2\r\n" + H + "\r\nhi"), raw("GET /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 7\r\n" + H + "\r\n"), raw("GET /ws HTTP/1.1\r\nUpgrade: WebSocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 8\r\nSec-WebSocket-Protocol: a,,b\r\n" + H + "\r\n"), raw("GET /ws HTTP/1.0\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13, 8\r\n" + H + "\r\n"), raw("GET /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"), raw("GET /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nExpect: 100-continue\r\nContent-Length: 0\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: a \t,  b\r\n" + "Host: other.invalid\r\n\r\n"),
  ] },
  { name: "h bodies", setup: { files: {}, steps: [] }, steps: [
    ...["4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n", "2;x=y\r\n{}\r\n0;z\r\nT: 1\r\n\r\n", "2 \r\n{}\r\n0\r\n\r\n", "02\r\n{}\r\n0\r\n\r\n", "2\n{}\r\n0\r\n\r\n", "zz\r\n", "2\r\n{}x", "2\r\n{}\r\n0\r\nbad trailer\r\n\r\n", "\r\n", "2\r\n{}\r\n0\r\nT: a\u0001\r\n\r\n", "0\r\n\r\n", "fffffffffffffffff\r\n", "2;" + "x".repeat(17000) + "\r\n{}\r\n0\r\n\r\n", "2;a=\"q;\\\"\"\r\n{}\r\n0\r\n\r\n", "2;a=\u0001\r\n{}\r\n0\r\n\r\n", "2\r\n{}\r\n0\r\nT: " + "x".repeat(17000) + "\r\n\r\n"].map((b) => raw("POST /api/canvas/s1 HTTP/1.1\r\nTransfer-Encoding: chunked\r\n" + H + same + C + "\r\n" + b)),
    raw("POST /api/canvas/s1 HTTP/1.1\r\nTransfer-Encoding: chunked\r\n" + H + same + C + "\r\n2\r\n{}", { end: true }), raw("POST /api/canvas/s1 HTTP/1.1\r\nContent-Length: 4\r\n" + H + same + C + "\r\n{}", { end: true }),
    raw("POST /api/canvas/s1 HTTP/1.1\r\nContent-Length: 4\r\nExpect: 100-continue\r\n" + H + same + C + "\r\n{ }}"),
    raw("POST /api/canvas/s1 HTTP/1.1\r\nContent-Length: 6\r\n" + H + same + C + "\r\n\u00ff\u00c3\u00a9\u00e2\u0082x"), raw("POST /api/canvas/s1 HTTP/1.1\r\nContent-Length: 5\r\n" + H + same + C + "\r\n\u00ef\u00bb\u00bf{}"),
    raw("POST /api/canvas/s1 HTTP/1.0\r\nTransfer-Encoding: chunked\r\n" + H + same + "\r\n2\r\n{}\r\n0\r\n\r\n"), raw("POST /api/canvas/s1 HTTP/1.1\r\n" + H + same + C + "\r\n"), raw("DELETE /api/canvas/s1 HTTP/1.1\r\n" + H + same + C + "\r\n"),
    ...[65535, 65536, 65537].map((n) => raw(`PUT /api/canvas HTTP/1.1\r\nContent-Length: ${n}\r\n` + H + same + C + `\r\n{{rep:c:${n}}}`)),
    raw("PUT /api/canvas HTTP/1.1\r\nTransfer-Encoding: chunked\r\n" + H + same + C + "\r\n10001\r\n{{rep:c:65537}}\r\n0\r\n\r\n"), raw("PUT /api/canvas HTTP/1.1\r\nTransfer-Encoding: chunked\r\n" + H + same + C + "\r\n10001\r\n{{rep:c:65537}}\r\nzz\r\n"), raw("PUT /api/canvas HTTP/1.1\r\nContent-Length: 70000\r\n" + H + same + "\r\n{{rep:c:70000}}GET /health HTTP/1.1\r\n" + H + C + "\r\n"),
    raw("POST /health HTTP/1.1\r\nTransfer-Encoding: chunked\r\n" + H + "\r\nzz\r\n"), raw(["POST /health HTTP/1.1\r\nTransfer-Encoding: chunked\r\n" + H + "\r\n", "zz\r\n"]),
  ] },
  { name: "h sizes", steps: [
    ...[998, 999].map((n) => raw("GET /health HTTP/1.1\r\n" + C + "Y:\r\n".repeat(n) + H + "\r\n")),
    ...[16323, 16324, 16325, 16326].map((n) => raw(`GET /health HTTP/1.1\r\nHost: localhost\r\n${C}X: {{rep:a:${n}}}\r\n\r\n`)),
  ] },
  { name: "h frames in parts", steps: [
    parts(frame(1, "{").slice(0, 4), frame(1, "{").slice(4) + frame(0x80, "}"), frame(0x88, "\x03\xe8")),
    parts(frame(2, "{").slice(0, 2), frame(2, "{").slice(2, 6), "{" + frame(0x89, "hi") + frame(0x80, "}").slice(0, 1), frame(0x80, "}").slice(1), frame(0x88, "\x03\xe8")),
    ...[16382, 16383].map((n) => parts(frame(1, "") + `{{rep:${frame(0, "")}:${n}}}` + frame(0x80, "") + frame(0x88, "\x03\xe8"))),
  ] },
  { name: "h identifiers", setup: { bus: "subscribed" }, steps: [
    ...join("a"),
    ...["monitor:retry_task", "monitor:cancel_task", "monitor:approve_gate"].map((type) => send("a", { type, taskId: "\ud800" })),
    send("a", { type: "verify:gate_decision", taskId: "t", verdict: "\ud800" }),
    send("a", { type: "verify:check_criterion", taskId: "t", criterionId: "\ud800", checkType: "\udc00" }),
  ] },
];
