// The hand-written cases.
import { DEAD, type Step } from "./world.js";
import type { Exchange, Stop } from "./calls.js";

const lock = (pid: string, more = "") => `{"pid":${pid},"startedAtIso":"2026-01-01T00:00:00Z","channel":"telegram"${more}}`;
const mine = (pid: string, more = "") => lock(pid, `,"host":"$HOST","pidNamespace":"$NS"${more}`);
const STALE = lock("$DEAD");

export const scenarios: Array<[string, Step[]]> = [
  ["empty install", [["acquire", "web"], ["list"], ["holder"], ["release", 0], ["list"], ["release", 0]]],
  ["a second starter in this process", [["acquire", "web"], ["acquire", "cli"], ["release", 0], ["acquire", "discord"], ["release", 0], ["list"]]],
  ["a live holder without host", [["write", "primary", lock("$LIVE")], ["acquire", "web"], ["holder"], ["list"]]],
  ["a live legacy holder", [["write", "legacy", lock("$LIVE")], ["acquire", "web"], ["holder"], ["list"]]],
  ["a dead holder", [["write", "primary", STALE], ["holder"], ["acquire", "web"], ["list"]]],
  ["a dead legacy holder", [["write", "legacy", STALE], ["acquire", "web"], ["list"]]],
  ["own pid without host is stale", [["write", "primary", lock("$PID")], ["acquire", "web"]]],
  ["own pid in own namespace with another token", [["write", "primary", mine("$PID", ',"token":"earlier"')], ["acquire", "web"], ["list"]]],
  ["own pid in own namespace with no token", [["write", "primary", mine("$PID")], ["acquire", "web"]]],
  ["live pid in own namespace", [["write", "primary", mine("$LIVE")], ["acquire", "web"], ["holder"]]],
  ["another namespace, fresh", [["write", "primary", lock("$PID", ',"host":"$HOST","pidNamespace":"other","token":"a"')], ["acquire", "web"], ["holder"], ["list"]]],
  ["another host, fresh", [["write", "primary", lock("$DEAD", ',"host":"another-host","token":"b"'), 30], ["acquire", "web"], ["holder"]]],
  ["another host, stale", [["write", "primary", lock("$DEAD", ',"host":"another-host"'), 90], ["holder"], ["acquire", "web"]]],
  ["another host at the legacy path", [["write", "legacy", lock("$LIVE", ',"host":"another-host"')], ["acquire", "web"], ["list"]]],
  ["corrupt lock", [["write", "primary", "{not json"], ["holder"], ["acquire", "slack"]]],
  ["lock that is null", [["write", "primary", "null"], ["acquire", "slack"]]],
  ["lock without a numeric pid", [["write", "primary", '{"pid":"$LIVE"}'], ["acquire", "slack"]]],
  ["lock with fields of other types", [["write", "primary", '{"pid":$LIVE,"startedAtIso":5,"channel":null,"host":7,"token":[],"processStartedAtMs":"1"}'], ["holder"], ["acquire", "web"]]],
  ["a byte order mark", [["write", "primary", "\ufeff" + lock("$LIVE")], ["acquire", "web"]]],
  ["a recovery left unfinished", [["write", "primary", STALE], ["write", "recovery", lock("$DEAD", ',"host":"$HOST"')], ["acquire", "web"], ["list"]]],
  ["a recovery file that is empty", [["write", "primary", STALE], ["write", "recovery", ""], ["acquire", "web"]]],
  ["a recovery beside no lock", [["write", "recovery", STALE], ["acquire", "web"], ["list"]]],
  ["a legacy recovery left unfinished", [["write", "legacy", STALE], ["write", "legacyRecovery", STALE], ["acquire", "web"], ["list"]]],
  ["taken over while judging", [["write", "primary", STALE], ["acquire", "web", { afterJudging: [["acquire", "discord"]] }], ["list"]]],
  ["a claim lands before publishing", [["acquire", "web", { beforePublish: [["list"], ["acquire", "discord"]] }], ["list"]]],
  ["a claim lands while judging nothing", [["acquire", "web", { afterJudging: [["write", "primary", lock("$LIVE")]] }]]],
  ["a dead claim lands while judging nothing", [["acquire", "web", { afterJudging: [["write", "primary", STALE]] }], ["list"]]],
  ["the lock changes while judging", [["write", "primary", STALE], ["acquire", "web", { afterJudging: [["write", "primary", mine("$LIVE")]] }]]],
  ["the lock vanishes to another stale one", [["write", "primary", STALE], ["acquire", "web", { afterJudging: [["write", "primary", lock("$DEAD", ',"x":1')]] }]]],
  ["the legacy lock appears after the check", [["acquire", "web", { beforePublish: [["write", "legacy", lock("$LIVE")]] }], ["list"]]],
  ["the install state is a file", [["write", "install/.strada", "x"], ["acquire", "web"], ["list"], ["release", 0], ["list"]]],
  ["the legacy lock is a directory", [["mkdir", "legacy"], ["acquire", "web"], ["list"]]],
  ["the lock is a directory", [["mkdir", "primary"], ["acquire", "web"], ["holder"]]],
  ["the config state is a file", [["write", "config/.strada", "x"], ["acquire", "web"], ["list"]]],
  ["a successor keeps its lock", [["acquire", "web"], ["write", "primary", lock("$LIVE")], ["release", 0], ["list"]]],
  ["credential round trip", [["read"], ["publish", "http://127.0.0.1:3100", 4242, "t".repeat(43)], ["read"], ["list"], ["withdraw", "t".repeat(43)], ["read"], ["withdraw", "t".repeat(43)]]],
  ["credential replaced by another run", [["publish", "http://a", 1, "a".repeat(32)], ["publish", "http://b", 2, "b".repeat(32)], ["withdraw", "a".repeat(32)], ["list"]]],
  ["credential is a directory", [["mkdir", "credential"], ["read"]]],
  ["credential under a file", [["write", "f", "x"], ["read", "f/k"]]],
];

const token = "k".repeat(43);
const credential = (baseUrl: string, pid: string, tok: string) => `{"baseUrl":${baseUrl},"pid":${pid},"token":${tok}}`;
const good = { u: '"http://h:1"', p: "1", t: JSON.stringify(token) };
export const credentials: string[] = [
  ...['"http://h:1"', '"https://h"', '"HTTP://H"', '"  http://h  "', '"http:h"', '"ftp://h"', '"file:///etc/x"', '"h:1"', '""', '"http://"', '"http://[::1"', "1", "null"]
    .map((u) => credential(u, good.p, good.t)),
  ...["1", "1.5", "0", "-1", "1e400", "9007199254740991", "9007199254740992", '"1"', "null", "1.0", "-0"].map((p) => credential(good.u, p, good.t)),
  ...[31, 32, 256, 257].map((n) => credential(good.u, good.p, JSON.stringify("x".repeat(n)))),
  credential(good.u, good.p, JSON.stringify("😀".repeat(16))),
  credential(good.u, good.p, JSON.stringify("😀".repeat(15) + "x")),
  credential(good.u, good.p, JSON.stringify("\ud800".repeat(32))),
  credential(good.u, good.p, "5"),
  `{"baseUrl":"http://h","pid":3,"token":${good.t},"extra":1}`,
  `{"baseUrl":"http://h","pid":3}`,
  `[]`, `null`, `"x"`, `7`, ``, `{`, "\ufeff" + credential(good.u, good.p, good.t),
];

const ok = (text: string, status = 200) => ({ ok: status < 300, status, text });
const reader = (over: Partial<Exchange>): Exchange => ({ kind: "reader", baseUrl: "http://h:1", path: "/api/daemon", script: ok('{"running":true}'), ...over });
const operator = (over: Partial<Exchange>): Exchange => reader({ kind: "operator", operatorToken: "op", path: "/api/daemon/reset", ...over });
const failures = [
  { name: "TimeoutError", message: "The operation was aborted due to timeout" },
  { name: "AbortError", message: "aborted" },
  { name: "TypeError", message: "fetch failed", cause: "ECONNREFUSED" },
  { name: "TypeError", message: "fetch failed", cause: "UND_ERR_HEADERS_TIMEOUT" },
  { name: "TypeError", message: "fetch failed", cause: "UND_ERR_BODY_TIMEOUT" },
  { name: "TypeError", message: "fetch failed", cause: "" },
  { name: "TypeError", message: "Invalid URL" },
  { value: "a plain string" },
];

export const exchanges: Exchange[] = [
  reader({}),
  reader({ token: "tok" }),
  reader({ token: "" }),
  reader({ baseUrl: "http://h:1///" }),
  reader({ script: ok("not json") }),
  reader({ script: ok("") }),
  reader({ script: ok("null") }),
  ...[401, 403, 404, 500].flatMap((status) => [
    reader({ script: ok('{"error":"no"}', status) }),
    operator({ script: ok('{"error":"no","jobId":"j"}', status) }),
  ]),
  reader({ script: ok('{"error":5}', 409) }),
  reader({ script: ok('["error"]', 409) }),
  reader({ script: ok("<html>", 502) }),
  reader({ script: ok("null", 502) }),
  reader({ script: ok('{"error":"\\ud800"}', 400) }),
  reader({ script: ok('{"error":""}', 400) }),
  operator({ script: ok('{"status":"reset"}') }),
  operator({ token: "b", body: { a: 1, b: "é\ud800", c: null } }),
  operator({ script: ok("x") }),
  ...failures.flatMap((throws) => [
    reader({ script: { throws } }),
    operator({ script: { throws } }),
    reader({ script: { ok: true, status: 200, textThrows: throws } }),
  ]),
  ...[-1, 1.5, Number.NaN, Infinity, 4294967296, 0].map((timeoutMs) => reader({ timeoutMs })),
  operator({ timeoutMs: -1 }),
  operator({ timeoutMs: -1, postTimeoutMs: 5 }),
  operator({ postTimeoutMs: -2 }),
  reader({ kind: "operatorGet", token: "b", operatorToken: "never" }),
  reader({ kind: "resolved", config: { bindHost: "0.0.0.0", enabled: true, port: 3100, authToken: "c" } }),
  reader({ kind: "resolved", config: { bindHost: " :: ", enabled: true, port: 3100, authToken: "" } }),
  reader({ kind: "resolved", config: { bindHost: "h", enabled: false, port: 3100 } }),
];

const many = (n: number, x: string | null) => Array<string | null>(n).fill(x);
export const stops: Stop[] = [
  { runtimes: [], signals: {} },
  { runtimes: [1], signals: { 1: ["ESRCH"] } },
  { runtimes: [1], signals: { 1: [null, null, "ESRCH"] } },
  { runtimes: [1], signals: { 1: [null, "ESRCH"] } },
  { runtimes: [1], signals: { 1: [null, "EPERM"] }, timeoutMs: 10, pollMs: 4 },
  { runtimes: [1], signals: { 1: ["EPERM", "EPERM"] } },
  { runtimes: [1], signals: { 1: [null, "ESRCH"] }, force: true },
  { runtimes: [1], signals: { 1: [null] }, force: true, timeoutMs: 7, pollMs: 3 },
  { runtimes: [1], signals: { 1: [null] }, timeoutMs: 5000, pollMs: 900 },
  { runtimes: [1], signals: { 1: [null] }, timeoutMs: 0 },
  { runtimes: [1], signals: { 1: [...many(3, null), "ESRCH"] }, timeoutMs: 2, pollMs: 1 },
  { runtimes: [1], signals: { 1: [...many(4, null), "ESRCH"] }, timeoutMs: 2, pollMs: 1 },
  { runtimes: [1], signals: { 1: [...many(3, null), "EPERM", null] }, timeoutMs: 1, pollMs: 1 },
  { runtimes: [1], signals: { 1: ["none", "none"] } },
  { runtimes: [1, 2, 3], signals: { 1: ["ESRCH"], 2: [null, "EINVAL"], 3: [null, null, "ESRCH"] } },
];

const holder = (pid: number, local: boolean, identified: boolean, more: Record<string, unknown> = {}, because?: string) => ({
  holder: { pid, startedAtIso: "", channel: "web,telegram", ...more },
  local,
  identified,
  ...(because ? { unidentifiedBecause: because } : {}),
  lockFile: "/h/k.runtime.lock",
});

export const pureCases: Array<[string, unknown]> = [
  ...[{}, { STRADA_DAEMON_ENABLED: "false" }, { STRADA_DAEMON_ENABLED: "FALSE" }, { STRADA_DAEMON_ENABLED: "" }]
    .flatMap((env): Array<[string, unknown]> => [["daemonMode", { flag: false, env }], ["daemonMode", { flag: true, env }]]),
  ...["uncaughtException", "unhandled-rejection-storm", "SIGTERM", ""]
    .flatMap((signal): Array<[string, unknown]> => [["exitCode", { signal, ok: true }], ["exitCode", { signal, ok: false }]]),
  ...["", "  ", "0.0.0.0", " 0.0.0.0\t", "::", "[::]", "::1", "[::1]", "127.0.0.1", "h", "a:b", "\ufeffh\u00a0"].map((host): [string, unknown] => ["baseUrl", { host, port: 3100 }]),
  ...[1.5, 0, -1, 1e21].map((port): [string, unknown] => ["baseUrl", { host: "h", port }]),
  ...[
    "node x start --channel web", "start --CHANNEL Web,Telegram", "start --channel\t\tweb+telegram", "start --channel web,whatsapp",
    "start --channel=web", "start --channel ,", "start --channel ++", "node index.js cli", "node CLI", "node clip", "a_cli", "é cli é",
    "start --channel web1", "start --channel telegram,web,web", "start --channel foobar --channel web", "--channel cli", "", "start\u00a0--channel\u2003discord",
  ].map((command): [string, unknown] => ["infer", { command, fallback: "dflt" }]),
  ...["web", "Web, telegram", "telegram+web", "telegram", "cli", "", "web,nope", "  ", "WEB"].map((spec): [string, unknown] => ["webPorts", { spec }]),
  ["describe", { holder: null, currentPid: 9 }],
  ["describe", { holder: holder(4, true, true), currentPid: 9 }],
  ["describe", { holder: holder(4, false, false, { host: "box" }), currentPid: 9 }],
  ["describe", { holder: holder(4, false, false), currentPid: 4 }],
  ["describe", { holder: holder(4, false, false, { host: "" }), currentPid: 9 }],
  ["describe", { holder: holder(4, true, false), currentPid: 4 }],
  ...["no-start-recorded", "start-unreadable", "started-at-another-time", undefined]
    .map((because): [string, unknown] => ["describe", { holder: holder(1.5, true, false, {}, because), currentPid: 9 }]),
  ...[
    { installRoot: "/r", runtimes: [{ pid: 1, cwd: "/r", command: "a" }, { pid: 2, cwd: "/r/", command: "b" }, { pid: 3, cwd: "/r/../r", command: "c" }, { pid: 4, cwd: "/o", command: "d" }, { pid: 9, cwd: "/r", command: "e" }, { pid: 5, cwd: null, command: "f" }], currentPid: 9, holder: null },
    { installRoot: "/r/.", runtimes: [{ pid: 5, cwd: null, command: "f" }], currentPid: 9, holder: holder(5, true, true) },
    { installRoot: "/r", runtimes: [], currentPid: 9, holder: holder(7, true, true) },
    { installRoot: "/r", runtimes: [], currentPid: 9, holder: holder(7, true, true, { channel: "" }) },
    { installRoot: "/r", runtimes: [], currentPid: 7, holder: holder(7, true, true) },
    { installRoot: "/r", runtimes: [], currentPid: 9, holder: holder(7, false, true) },
    { installRoot: "/r", runtimes: [], currentPid: 9, holder: holder(7, true, false) },
  ].map((i): [string, unknown] => ["matching", i]),
];
export { DEAD };
