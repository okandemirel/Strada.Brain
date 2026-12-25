// The independent check's inputs, answered by the original: links where files are expected,
// roots spelled otherwise, odd bytes and depths, pids at the edges, and starts inside starts.
// Another draw of the last part: `SB_SEED=n`.
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { exchange, pure, type Exchange } from "./calls.js";
import { world, type Step } from "./world.js";

const record = recorder("sb-instance/check");
const next = random(Number(process.env.SB_SEED ?? 90210));
const pick = <T>(list: readonly T[]): T => list[Math.floor(next() * list.length)]!;

async function scenario(name: string, steps: Step[]): Promise<void> {
  await record.caseAsync(name, "scenario", steps, async () => {
    const w = world();
    try {
      return await w.run(steps);
    } finally {
      await w.end();
    }
  });
}

const lock = (pid: string, more = "") => `{"pid":${pid},"channel":"web"${more}}`;
const LIVE = lock("$LIVE");
const STALE = lock("$DEAD");
const start: Step[] = [["holder"], ["acquire", "web"], ["list"], ["release", 0], ["list"]];

// Links.
for (const at of ["primary", "legacy", "recovery", "legacyRecovery"]) {
  for (const [what, before, target] of [
    ["a live lock", [["write", "x/l", LIVE]], "$T/x/l"],
    ["a stale lock", [["write", "x/l", STALE]], "$T/x/l"],
    ["nothing", [], "$T/gone"],
    ["itself", [], "$T/loop"],
    ["a folder", [["mkdir", "x"]], "$T/x"],
  ] as Array<[string, Step[], string]>) {
    const loop: Step[] = target.endsWith("loop") ? [["symlink", "loop", "loop"]] : [];
    const under: Step[] = at.endsWith("ecovery") ? [["write", at === "recovery" ? "primary" : "legacy", STALE]] : [];
    await scenario(`${at} links to ${what}`, [...before, ...loop, ...under, ["symlink", at, target], ...start]);
  }
}
for (const root of ["install", "config"]) {
  await scenario(`${root} state links to a folder`, [["mkdir", "x"], ["symlink", `${root}/.strada`, "../x"], ...start]);
  await scenario(`${root} state links to nothing`, [["symlink", `${root}/.strada`, "gone"], ...start]);
  await scenario(`${root} state links to itself`, [["symlink", `${root}/.strada`, ".strada"], ...start]);
  await scenario(`${root} state links to a file`, [["write", "x", "y"], ["symlink", `${root}/.strada`, "$T/x"], ...start]);
}
await scenario("the locks folder is a file", [["write", "config/.strada/locks", "x"], ...start, ["publish", "http://h", 1, "t".repeat(32)], ["read"]]);
await scenario("the locks folder links to nothing", [["symlink", "config/.strada/locks", "gone"], ...start, ["publish", "http://h", 1, "t".repeat(32)]]);
await scenario("both state folders are one", [["symlink", "config/.strada", "$T/install/.strada"], ["mkdir", "install/.strada"], ...start]);

// Spellings of the two roots.
const long = "n".repeat(300);
const spelled: Array<[string, string]> = [
  ["$T/install/", "$T/config/"], ["$T/install/../install", "$T/config/./"], ["$T//install//", "$T//config/x/.."],
  ["$REL/install", "$REL/config"], ["$REL/install/", "./$REL/config/"], ["$T/install", "$T/install"], ["$T/install", "$T"],
  ["$T/new/deeper", "$T/also/new"], ["$T/é ü", "$T/😀"], ["$T/INSTALL-x", "$T/config"], ["$T/f", "$T/config"], ["$T/install", "$T/f"],
  ["$T/f/below", "$T/config"], [`$T/${long}`, "$T/config"], ["$T/install", `$T/${long}`], ["$T/to-install", "$T/to-config"],
  ["$T/to-nothing", "$T/config"], ["$T/to-nothing/x", "$T/config"], ["$T/install", "$T/to-nothing"], ["$T/install", "$T/to-nothing/x/y"],
  ["$T/to-itself", "$T/config"], ["$T/install", "$T/to-itself/x"], ["$T/install", "$T/f/a/b"], ["$T/install", "$T/to-f"], ["$T/to-f", "$T/config"],
];
for (const [install, config] of spelled) {
  const links = [["to-install", "install"], ["to-config", "config"], ["to-nothing", "gone"], ["to-itself", "to-itself"], ["to-f", "f"]]
    .filter(([link]) => `${install}/${config}/`.includes(`/${link}/`)).map(([link, to]): Step => ["symlink", link!, to!]);
  await scenario(`roots ${install} ${config}`, [
    ["write", "f", "x"], ...links, ["roots", install, config], ...start,
    ["publish", "http://h", 1, "t".repeat(32)], ["read"], ["withdraw", "t".repeat(32)],
    // What one spelling holds, the plain one sees where the original says it does.
    ["acquire", "a"], ["roots", "$T/install", "$T/config"], ["holder"], ["acquire", "b"],
  ]);
}

// Pids at the edges, with and without a host, and their starts.
const here = ',"host":"$HOST","pidNamespace":"$NS"';
for (const pid of ["0", "-0", "-1", "1", "0.9", "1e0", "2147483647", "2147483648", "-2147483649", "4294967297", "1e21", "1e400", "-1e400", "5e-324"]) {
  for (const host of ["", here, ',"host":"elsewhere"']) {
    await scenario(`pid ${pid} ${host}`, [["write", "primary", lock(pid, host)], ["holder"], ["acquire", "web"]]);
  }
}
for (const started of ["0", "1e400", "-1e400", "9e15", "null", '"0"']) {
  await scenario(`started ${started}`, [["write", "primary", lock("$LIVE", `,"processStartedAtMs":${started}`)], ["holder"]]);
}
for (const more of [',"host":"$HOST"', ',"host":"$HOST","pidNamespace":""', ',"host":""', ',"host":"elsewhere","pidNamespace":"$NS"', ',"host":"$HOST "']) {
  await scenario(`owner ${more}`, [["write", "primary", lock("$LIVE", more), 30], ["holder"], ["acquire", "web"]]);
}
for (const age of [-3600, 58, 62, 1e6]) {
  await scenario(`another host ${age} s ago`, [["write", "legacy", lock("1", ',"host":"elsewhere"'), age], ["holder"], ["acquire", "web"]]);
}

// What a lock file can hold.
const odd: string[] = [
  "\0", " \n" + LIVE + "\r\n", "\u00a0" + LIVE, LIVE + ",", `[${LIVE}]`, `{"__proto__":${LIVE}}`, `{"PID":$LIVE}`, `{"p\\u0069d":$LIVE}`,
  '{"pid":$DEAD,"pid":$LIVE}', '{"pid":$LIVE,"pid":null}', '{"pid":+1}', '{"pid":01}', "{'pid':1}", '{"pid":$LIVE,"channel":"\t"}', '{"pid":$LIVE,"channel":"\\u0000\\u2028"}',
  '{"pid":$LIVE,"startedAtIso":"not a time"}',
];
for (const [i, text] of odd.entries()) await scenario(`odd lock ${i}`, [["write", "primary", text], ["holder"], ["acquire", "web"]]);
for (const [i, bytes] of ["\xff", "\xe2\x82", "\xf0\x9f\x98", "\xed\xa0\x80", "\xc0\x80", "\xf4\x90\x80\x80", "\xef\xbb\xbf", "\xe2\x28\xa1", "\xc3\xa9"].entries()) {
  for (const pid of ["$LIVE", "$DEAD"]) {
    await scenario(`bytes ${i} ${pid}`, [["bytes", "legacy", `{"pid":${pid},"channel":"a${bytes}b"}`], ["holder"], ["acquire", "web"], ["list"]]);
  }
}
await scenario("a deep live lock", [["deep", "primary", lock("$LIVE", ',"x":$DEEP'), 100000], ["holder"], ["acquire", "web"]]);
await scenario("a deep unfinished lock", [["deep", "primary", "$DEEP]", 100000], ["holder"], ["acquire", "web"], ["list"]]);

// The credential.
const token = "t".repeat(40);
const cred = (url: string, more = "") => `{"baseUrl":${JSON.stringify(url)},"pid":7,"token":"${token}"${more}}`;
for (const url of [
  "http:///h", "http:\\\\h", "http://h:99999", "http://h:0", "http://h:", "http://:80", "http://u:p@h", "http://@", "http://1.2.3", "http://256.1.1.1",
  "http://0x7f.1", "http://[::1]:1", "http://[::1%25lo]", "http://[1::2::3]", "http://xn--", "http://a_b", "http://a..b", "http://a%41", "http://%00", "http://a\u00adb",
  "http://ß", "ht\ntp://h", "http://h\t:1", "http://h/\ud800", "http://\ud800", "http:?x", "http:#x", "https:/", "blob:http://h", "javascript:0", "//h", "HTTPS:h", "http://h|", "http://h^", "http://.", "http://999999999999",
]) await scenario(`credential url ${JSON.stringify(url)}`, [["write", "credential", cred(url)], ["read"]]);
await scenario("credential extras", [["write", "credential", cred("http://h", ',"__proto__":{"pid":1},"pid":8')], ["read"]]);
await scenario("credential deep", [["deep", "credential", cred("http://h", ',"x":$DEEP'), 100000], ["read"]]);
await scenario("credential bytes", [["bytes", "credential", cred("http://h", "").replace("tttt", "t\xff\xe2\x82t")], ["read"]]);
await scenario("credential links", [
  ["symlink", "credential", "$T/there"], ["read"], ["write", "there", cred("http://h")], ["read"],
  ["publish", "http://a", 2, token], ["list"], ["withdraw", token], ["list"],
]);
await scenario("credential links to itself", [["symlink", "loop", "loop"], ["read", "loop"], ["read", "loop/x"], ["read", long]]);
await scenario("credential published over a folder", [["mkdir", "credential"], ["publish", "http://a", 2, token], ["list"]]);
await scenario("credential published under a file", [["write", "config/.strada", "x"], ["publish", "http://a", 2, token], ["read"]]);
await scenario("credential odd values", [["publish", "", 1.5, "é\ud800\n\""], ["read"], ["publish", "http://a", 1e21, token], ["read"], ["withdraw", token], ["list"]]);

// The dashboard's answers.
const answers: string[] = [
  '{"error":"\\u0000\\n"}', '{"error":["x"]}', '{"error":true}', '{"Error":"x"}', '{"__proto__":{"error":"x"}}', '{"error":"x"} ', '{"error":"x"}}', " ", "\ufeff1", '{"a":1,"a":2}', "[]", "false", "0", "1e400", '"\\udfff"', '{"2":1,"1":2}',
];
for (const [i, text] of answers.entries()) {
  for (const status of [200, 401, 403, 402, 599, 0]) {
    const x: Exchange = { kind: pick(["reader", "operator"] as const), baseUrl: "http://h:1//x//", path: "api//x", operatorToken: "o", script: { ok: status === 200, status, text } };
    await record.caseAsync(`answer ${i} ${status}`, "exchange", x, () => exchange(x));
  }
}

// Channels in a command.
const parts = ["--channel", "--Channel", " ", "\n", "\u2003", "web", "WEB", "cli", "CLI", ",", "+", "telegram", "discord", "slack", "daemon", "all", "\"web\"", "ı", "\u212a", "ſ", "-", "node", "é"];
for (let i = 0; i < 120; i++) {
  const command = Array.from({ length: 2 + Math.floor(next() * 8) }, () => pick(parts)).join(pick(["", " "]));
  record.case(`infer ${i}`, "infer", { command, fallback: "d" }, () => pure.infer({ command, fallback: "d" }));
  const spec = Array.from({ length: 1 + Math.floor(next() * 5) }, () => pick(parts.slice(2))).join("");
  record.case(`webPorts ${i}`, "webPorts", { spec }, () => pure.webPorts({ spec }));
}

// Starts inside the pauses of starts, three deep.
const bodies = [LIVE, STALE, lock("$PID"), lock("$DEAD", ',"host":"elsewhere"'), "", lock("$DEAD", ',"y":1'), lock("$LIVE", here)];
const places = ["primary", "legacy", "recovery", "legacyRecovery"];
function drawn(depth: number): Step[] {
  const out: Step[] = [];
  for (let i = 0, n = 1 + Math.floor(next() * 3); i < n; i++) {
    const kind = next();
    if (kind < 0.35) out.push(["write", pick(places), pick(bodies), pick([0, 0, 90])]);
    else if (kind < 0.8) {
      const inner: Record<string, Step[]> = {};
      if (depth < 3 && next() < 0.6) inner.afterJudging = drawn(depth + 1);
      if (depth < 3 && next() < 0.6) inner.beforePublish = drawn(depth + 1);
      out.push(["acquire", pick(["a", "b", "c"]), inner]);
    } else out.push(pick([["release", 0], ["release", 1], ["holder"], ["list"]] as Step[]));
  }
  return out;
}
for (let i = 0; i < 40; i++) await scenario(`nested ${i}`, [...drawn(0), ["holder"], ["list"]]);
record.write();
