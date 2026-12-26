// `strada status` over files and health answers of odd shapes.
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";

const NOW = 1_800_000_000_000;
pin({ now: NOW });

interface Health { url?: string; status?: number; body?: string; refuse?: string }
interface Case { name: string; files: Record<string, string>; dirs?: string[]; health: Health }

const PROVIDERS = "provider-health.json";
const url = "http://127.0.0.1:1/health";
const files = (name: string, texts: string[]): Case[] =>
  texts.map((text) => ({ name: `${name} ${text.slice(0, 90)}`, files: { [name]: text }, health: {} }));
const health = (bodies: string[], status = 200): Case[] =>
  bodies.map((body) => ({ name: `health ${status} ${body.slice(0, 90)}`, files: {}, health: { url, status, body } }));
const until = (over: number) => `{"status":"down","cooldownUntil":${NOW + over}}`;
const bench = (record: string) => `{"entries":[["a",${record}]]}`;

const cases: Case[] = [
  ...files(PROVIDERS, [
    "[]", '[["a",{}]]', "null", "7", "true", '"text"', "", "\ufeff{}", "{} x",
    '{"entries":null}', '{"entries":false}', '{"entries":0}', '{"entries":""}', '{"entries":"ab"}', '{"entries":{}}', '{"entries":{"length":1}}',
    '{"entries":[null]}', '{"entries":[7]}', '{"entries":[{}]}', '{"entries":[[]]}', '{"entries":[["a"]]}', '{"entries":[["a",null]]}',
    '{"entries":["ab"]}', '{"entries":["a"]}', '{"entries":[""]}', '{"entries":["\ud83d\ude00b"]}',
    bench("7"), bench('"text"'), bench("[]"), bench("false"),
    `{"entries":[[7,${until(1)}],[null,${until(2)}],[true,${until(3)}],[["x",["y",null]],${until(4)}],[{},${until(5)}],["",${until(6)}],["n",${until(0)}]]}`,
    `{"entries":[["a",${until(60_000)}],["b",${until(60_000)}],["c",${until(120_000)}]]}`,
    `{"entries":[[{"toString":1,"valueOf":2},${until(1)}]]}`,
    bench('{"cooldownUntil":1e999}'), `{"entries":[["a",{"cooldownUntil":1e999}],["b",{"cooldownUntil":1e999}],["c",${until(9)}]]}`,
    bench('{"cooldownUntil":8.64e15}'), bench('{"cooldownUntil":8.7e15}'), bench(`{"cooldownUntil":"${NOW + 5}"}`),
    bench(`{"cooldownUntil":${NOW + 0.5},"consecutiveFailures":-1.5,"status":"","lastError":"  \\u00a0 \\ufeff x \\n\\n y"}`),
    bench(`{"cooldownUntil":${NOW + 59_999},"consecutiveFailures":1e21,"status":"healthy","lastError":" "}`),
    bench(`{"cooldownUntil":${NOW + 3_599_999},"consecutiveFailures":1.0,"status":"\\ud800","lastError":"${"e\\t".repeat(80)}"}`),
    bench(`{"cooldownUntil":${NOW + 86_400_000 * 400}}`),
    `{"entries":[],"entries":[["a",${until(5)}]]}`, `{"__proto__":{"entries":[["a",${until(5)}]]}}`,
    `{"entries":[["a",${until(5)},"more"],["b",{"__proto__":${until(5)}}]]}`,
  ]),
  { name: "folders in the place of the files", files: {}, dirs: [PROVIDERS, "context-ceilings.json", "campaigns.db", "auto-update.json", "auto-update-hold.json"], health: {} },
  ...files("context-ceilings.json", [
    "null", "[]", '[{"ceiling":1}]', "7", '"x"', '{"a":null}', '{"a":7}', '{"a":{"ceiling":1}}', '{"a":{"ceiling":0}}', '{"a":{"ceiling":-1,"observedTokens":2}}',
    '{"a":{"ceiling":1e999}}', '{"a":{"ceiling":5,"observedTokens":null,"learnedAt":null}}', '{"a":{"ceiling":5,"observedTokens":"9","learnedAt":"9"}}',
    '{"a":{"ceiling":5,"observedTokens":[1,[2]],"learnedAt":[3]}}', '{"a":{"ceiling":5,"observedTokens":{},"learnedAt":{}}}', '{"a":{"ceiling":5,"learnedAt":true}}',
    `{"b":{"ceiling":1,"learnedAt":${NOW}},"10":{"ceiling":2,"learnedAt":${NOW - 1}},"2":{"ceiling":3,"learnedAt":${NOW - 86_400_000}},"":{"ceiling":4},"__proto__":{"ceiling":5}}`,
    '{"a":{"ceiling":5,"observedTokens":{"toString":1,"valueOf":2}}}', '{"a":{"ceiling":5,"learnedAt":{"toString":1,"valueOf":2}}}',
  ]),
  ...files("auto-update.json", [
    "null", "7", '"x"', "[]", "[null]", "[7]", "[[]]", "[{}]", '[{"kind":"installed"}]', '[{"kind":"installed","at":1},null]',
    `[{"at":${NOW - 1000},"kind":"rolled_back","from":"1","to":"2"}]`, `[{"at":${NOW - 1000},"kind":"failed","from":null,"to":{},"detail":7}]`,
    `[{"at":${NOW - 1000},"kind":"held","from":"1","to":"2","detail":"${"d".repeat(400)}"}]`, `[{"at":"x","kind":"installed","from":"1","to":"2"}]`,
    `[{"at":${NOW + 1000},"kind":"nonsense","from":"1","to":"2","detail":""}]`, '{"length":1,"0":{"kind":"installed"}}',
  ]),
  ...files("auto-update-hold.json", [
    "null", "7", '"x"', "[]", "{}", '{"version":"1"}', '{"version":7,"reason":8,"at":9,"until":10}', `{"version":"1","reason":"r","at":${NOW},"until":${NOW - 1}}`,
    `{"version":"1","reason":"r","at":${NOW},"until":${NOW + 1}}`, `{"version":"1","reason":"${"r".repeat(400)}","at":${NOW},"until":1e999}`, `{"version":"1","reason":null,"at":null,"until":${NOW + 1}}`,
  ]),
  ...health([
    "null", "7", "[]", '"x"', "", "\ufeff{\"status\":\"ok\"}", '{"status":null,"uptime":null}', '{"status":"","uptime":0}', '{"status":0,"uptime":"5"}', '{"status":false,"uptime":-5}',
    '{"status":["a",null,[1]],"uptime":1e999}', '{"status":{},"uptime":59.999}', '{"status":{"toString":1,"valueOf":2}}', '{"status":"ok","uptime":3599.9995}', '{"status":"ok","uptime":86400}',
    '{"status":"a\\nb","uptime":1e12}', '{"status":"ok"} x', `{"status":"${"s".repeat(300)}"}`,
  ]),
  ...health(["{}"], 204 + 95), ...health(["{}"], 404),
  { name: "an address of nothing", files: {}, health: { url: "", status: 200, body: "{}" } },
  { name: "refused without a word", files: {}, health: { url, refuse: "" } },
  { name: "refused on a cut pair", files: {}, health: { url, refuse: "x".repeat(119) + "\u{1F600}" } },
];

async function main() {
  const { gatherStatusReport, renderStatusReport } = await import("../../../../src/core/status-report.js");
  const out = [];
  for (const c of cases) {
    const dir = mkdtempSync(join(tmpdir(), "status-"));
    for (const name of c.dirs ?? []) mkdirSync(join(dir, name));
    for (const [name, text] of Object.entries(c.files)) writeFileSync(join(dir, name), text);
    const fetchImpl = (async () => {
      if (c.health.refuse !== undefined) throw new Error(c.health.refuse);
      return new Response(c.health.body, { status: c.health.status });
    }) as typeof fetch;
    let lines: string[] | undefined;
    let error: string | undefined;
    try {
      const report = await gatherStatusReport({ memoryDbPath: dir, installRoot: dir, now: NOW, healthUrl: c.health.url, fetchImpl });
      lines = renderStatusReport(report).map((line) => line.split(dir).join("<DIR>"));
    } catch (thrown) {
      error = (thrown as Error).message.split(dir).join("<DIR>");
    }
    out.push({ ...c, lines, error });
  }
  writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify({ now: NOW, cases: out }, null, 1) + "\n");
}

void main();
