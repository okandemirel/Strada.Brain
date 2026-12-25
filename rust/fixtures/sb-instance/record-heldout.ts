// Inputs drawn at random after the port was written, answered by the original. Another draw:
// `SB_SEED=n node rust/crates/sb-replay/node/record.mjs <this> <out.json>`.
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { exchange, pure, stop, type Exchange, type Stop } from "./calls.js";
import { world, type Step } from "./world.js";

const next = random(Number(process.env.SB_SEED ?? 7001));
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], max: number): T[] => Array.from({ length: int(max + 1) }, () => pick(list));
const record = recorder("sb-instance/heldout");

const json = (parts: Array<[string, string]>) => `{${parts.map(([k, v]) => `"${k}":${v}`).join(",")}}`;
const lockBody = (): string => {
  if (int(10) === 0) return pick(["", "{", "[]", "null", "3", '"x"', "{}", '{"pid":1e999}', "\ufeff{}", "{\"pid\":$LIVE}x"]);
  const parts: Array<[string, string]> = [];
  const add = (key: string, values: string[], chance = 0.7) => next() < chance && parts.push([key, pick(values)]);
  add("pid", ["$PID", "$LIVE", "$DEAD", "0.5", "-7.5", '"$LIVE"', "4294967296", "$LIVE.0", "true"], 0.95);
  add("startedAtIso", ['"2026-01-01T00:00:00Z"', '""', "1", '"\\ud800"']);
  add("channel", ['"web"', '"web,telegram"', '""', "null", '"é"', '"\\udc00x"']);
  add("host", ['"$HOST"', '"other"', '""', "5", "null"], 0.6);
  add("pidNamespace", ['"$NS"', '"other"', '""', "1"], 0.5);
  add("processStartedAtMs", ["0", "1", "1e13", '"x"', "-1"], 0.3);
  // Not a text: only Linux compares a text here, and these fixtures replay on macOS too.
  add("processBootStart", ["7", "null"], 0.2);
  add("token", ['"t"', '""', "3"], 0.5);
  add("pid", ["$LIVE", "$DEAD"], 0.05);
  return json(parts);
};

const where = ["primary", "legacy", "recovery", "legacyRecovery"];
const write = (): Step => ["write", pick(where), lockBody(), pick([0, 0, 30, 59, 61, 600])];
function steps(): Step[] {
  const out: Step[] = some([0, 1, 2], 3).map(write);
  let acquires = 0;
  for (let i = 0, n = 1 + int(5); i < n; i++) {
    const kind = int(6);
    if (kind <= 1) {
      const inner = () => (next() < 0.7 ? [write()] : [["acquire", "inner"] as Step]);
      const pauses = next() < 0.3 ? { [pick(["afterJudging", "beforePublish"])]: inner() } : undefined;
      out.push(pauses ? ["acquire", pick(["a", "b"]), pauses] : ["acquire", pick(["web", "é,x", ""])]);
      acquires++;
    } else if (kind === 2 && acquires > 0) out.push(["release", 0]);
    else if (kind === 3) out.push(["holder"]);
    else if (kind === 4) out.push(write());
    else out.push(["list"]);
  }
  out.push(["holder"], ["list"]);
  return out;
}

for (let i = 0; i < 160; i++) {
  const drawn = steps();
  await record.caseAsync(`scenario ${i}`, "scenario", drawn, async () => {
    const w = world();
    try {
      return await w.run(drawn);
    } finally {
      await w.end();
    }
  });
}

const text = () => some(["a", "A", "-", " ", "\t", "\n", "/", ":", ".", "é", "İ", "ſ", "K", "\u00a0", "\ufeff", "web", "cli", ",", "+", "telegram", "--channel ", "--CHANNEL", "=", "_", "0", "[", "]"], 9).join("");
for (let i = 0; i < 90; i++) {
  const command = `${text()}${pick(["", "--channel ", " --channel\u2028", " cli "])}${text()}`;
  record.case(`infer ${i}`, "infer", { command, fallback: "d" }, () => pure.infer({ command, fallback: "d" }));
  const spec = text();
  record.case(`webPorts ${i}`, "webPorts", { spec }, () => pure.webPorts({ spec }));
  const url = { host: text(), port: pick([0, 80, 3100, 65535, 1e-7, 123456789012345680000]) };
  record.case(`baseUrl ${i}`, "baseUrl", url, () => pure.baseUrl(url));
}

const holder = () => ({
  holder: { pid: pick([1, 2, 3]), startedAtIso: "", channel: pick(["", "web", "x y"]), ...(next() < 0.5 ? { host: pick(["", "box"]) } : {}) },
  local: next() < 0.7,
  identified: next() < 0.5,
  ...(next() < 0.5 ? { unidentifiedBecause: pick(["no-start-recorded", "start-unreadable", "started-at-another-time"]) } : {}),
  lockFile: pick(["/l", "é/x.lock"]),
});
for (let i = 0; i < 60; i++) {
  const describe = { holder: next() < 0.1 ? null : holder(), currentPid: pick([1, 2, 3]) };
  record.case(`describe ${i}`, "describe", describe, () => pure.describe(describe as never));
  const runtimes = some([1, 2, 3, 4], 4).map((pid) => ({ pid, cwd: pick([null, "/r", "/r/", "/r/x/..", "//r", "/o", ""]), command: "c" }));
  const matching = { installRoot: pick(["/r", "/r/", "//r/.", "/o"]), runtimes, currentPid: pick([1, 2, 3]), holder: next() < 0.2 ? null : holder() };
  record.case(`matching ${i}`, "matching", matching, () => pure.matching(matching as never));
}

const body = () => pick(['{"error":"e"}', '{"error":"é\\ud800"}', '{"error":null}', '{"error":{}}', "{}", "[1]", "null", "", "x", "1", '"error"', "\ufeff{}", '{"a":{"error":"in"}}', '{"error":"a","error":2}', '{"__proto__":1,"error":"p"}', "1e999", "-0"]);
const failure = () => ({
  ...(next() < 0.2 ? { value: pick(["", "boom"]) } : {
    name: pick(["Error", "TypeError", "TimeoutError", "AbortError", ""]),
    message: pick(["", "fetch failed", "é"]),
    ...(next() < 0.5 ? { cause: pick(["", "ECONNRESET", "UND_ERR_HEADERS_TIMEOUT", "0"]) } : {}),
  }),
});
for (let i = 0; i < 120; i++) {
  const status = pick([200, 201, 204, 299, 301, 400, 401, 403, 404, 409, 500]);
  const script = next() < 0.2 ? { throws: failure() } : next() < 0.1
    ? { ok: status < 300, status, textThrows: failure() }
    : { ok: status < 300, status, text: body() };
  const x: Exchange = {
    kind: pick(["reader", "operator", "operatorGet", "resolved"] as const),
    baseUrl: pick(["http://h:1", "http://h:1/", "https://[::1]:2//", "/", ""]),
    path: pick(["/api/x", "", "/a?b=é"]),
    ...(next() < 0.5 ? { token: pick(["", "t", "é"]) } : {}),
    operatorToken: "op",
    ...(next() < 0.2 ? { timeoutMs: pick([1, 0, -5, 2.5, 1e12]) } : {}),
    ...(next() < 0.2 ? { postTimeoutMs: pick([1, -1]) } : {}),
    ...(next() < 0.4 ? { body: pick([{}, { a: 1.5 }, { b: [null, "é\ud800"], c: { d: 1e21 } }]) } : {}),
    config: { bindHost: pick(["", "0.0.0.0", "::", "h", " x "]), enabled: next() < 0.8, port: pick([1, 3100]), ...(next() < 0.5 ? { authToken: pick(["", "a"]) } : {}) },
    script,
  };
  await record.caseAsync(`exchange ${i}`, "exchange", x, () => exchange(x));
}

for (let i = 0; i < 90; i++) {
  const runtimes = [1, 2, 3].slice(0, 1 + int(3));
  const answer = () => pick([null, null, null, "ESRCH", "EPERM", "EINVAL", "none"]);
  const s: Stop = {
    runtimes,
    ...(next() < 0.3 ? { force: next() < 0.5 } : {}),
    ...(next() < 0.8 ? { timeoutMs: pick([0, 1, 5, 2500, 70000]) } : {}),
    ...(next() < 0.8 ? { pollMs: pick([1, 3, 200, 5000]) } : {}),
    signals: Object.fromEntries(runtimes.map((pid) => [pid, Array.from({ length: 1 + int(6) }, answer)])),
  };
  // A runtime that never leaves is asked once per poll: keep the record short.
  if ((s.timeoutMs ?? 65000) / (s.pollMs ?? 200) > 60) s.pollMs = Math.ceil((s.timeoutMs ?? 65000) / 40);
  await record.caseAsync(`stop ${i}`, "stop", s, () => stop(s));
}

const word = () => pick(['"http://a"', '"https://a:1/x"', '"http:/a"', '"HtTp:a"', '"ws://a"', '" http://a"', '"http://%"', '"http://a b"', '"http://[::]"', '"http://é"', "1", "null", "[]", '""']);
for (let i = 0; i < 80; i++) {
  const parts: Array<[string, string]> = [];
  if (next() < 0.95) parts.push(["baseUrl", word()]);
  if (next() < 0.95) parts.push(["pid", pick(["1", "2", "0", "-2", "2.5", "1e3", "1e16", '"2"', "null", "9007199254740993"])]);
  if (next() < 0.95) parts.push(["token", JSON.stringify(pick(["a", "é", "😀", "\ud800"]).repeat(pick([15, 16, 31, 32, 128, 129, 256, 257])))]);
  const drawn: Step[] = [["write", "credential", json(parts)], ["read"]];
  await record.caseAsync(`credential ${i}`, "scenario", drawn, async () => {
    const w = world();
    try {
      return await w.run(drawn);
    } finally {
      await w.end();
    }
  });
}
record.write();
