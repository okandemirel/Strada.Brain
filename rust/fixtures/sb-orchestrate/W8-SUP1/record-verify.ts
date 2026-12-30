// Records the original verifier: which reviewer it asked, the exact request it sent, and the
// verdict it made of the reply; and the verdict parser on drawn replies. Run through record.mjs.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { installProviderUsageLedger } from "../../../../src/agents/providers/billed-call.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import {
  createSupervisorNodeVerifier,
  parseSupervisorVerificationVerdict,
} from "../../../../src/supervisor/supervisor-verification.js";

const NOW = 1_790_000_000_000;
pin({ now: NOW });
const rand = random(Number(process.env.SB_SEED ?? 41));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (n: number) => int(n) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));
const record = recorder("W8-SUP1 verification");

const REPLIES = [
  '{"verdict":"approve"}',
  '{"verdict":"approve","issues":[]}',
  '{"verdict":"reject","issues":["the file is missing","no test ran"]}',
  '{"verdict":"flag_issues","issues":["naming"]}',
  '```json\n{"verdict":"reject","issues":["report does not say which files"]}\n```',
  'Sure! {"verdict":"approve"} and then {"verdict":"reject"}',
  '{"verdict":"APPROVE"}', '{"verdict":"maybe"}', '{"issues":["x"]}', '{"verdict":"reject","issues":"one"}',
  '{"verdict":"reject","issues":[1,null,{"a":2}," ",""]}', "not json", "", "   ", "{", '{"verdict":"reject"', "[]", "null",
  '<think>{"verdict":"reject"}</think>{"verdict":"approve"}', 'x'.repeat(30) + ' {"verdict":"approve","note":"}"}',
  '{"verdict":"reject","issues":["' + "y".repeat(400) + '"]}',
];
const OUTPUTS = [
  "Wrote Assets/Scripts/Item.cs and ran the tests: 4 passed.", "", "   ", "z".repeat(11_990) + "😀 and more text after the cut",
  "a".repeat(13_000), "All done", "I could not finish: the compiler reported CS0103.", "Güncelleme tamamlandı — testler geçti.",
];

for (let i = 0; i < 60; i++) {
  const text = i < REPLIES.length ? REPLIES[i]! : `${pick(["", "Result: "])}${pick(REPLIES)}${pick(["", " done", "}"])}`;
  const provider = pick(["claude", "deepseek"]);
  record.case(`parse ${i}`, "parse", { text, provider }, () => parseSupervisorVerificationVerdict(text, provider));
}
record.case("parse none", "parse", { text: null, provider: "p" }, () => parseSupervisorVerificationVerdict(undefined, "p"));

const NAMES = ["claude", "anthropic", "deepseek", "kimi", "openai", "Gemini", ""];
for (let i = 0; i < 90; i++) {
  ProviderHealthRegistry.resetInstance();
  const node = {
    nodeId: `n${i}`, status: "ok", output: pick(OUTPUTS), provider: pick(["claude", "anthropic", "deepseek", "kimi", "unknown"]),
    model: pick(["m1", ""]), cost: 0.1, duration: 5,
    artifacts: many(3, (k) => ({ path: pick([`src/f${k}.ts`, "Assets/x.cs", ""]), action: pick(["create", "modify", "delete"]) })),
    toolResults: many(3, (k) => ({ toolCallId: `t${k}`, content: pick(["ok", "error: boom", "w".repeat(700), "  "]), isError: chance(2) })),
  };
  const available = many(4, () => ({ name: pick(NAMES), defaultModel: pick(["m-a", "m-b", ""]) }));
  const executionCandidates = chance(3) ? many(2, () => ({ name: pick(NAMES), defaultModel: "m-x" })) : null;
  const refused = chance(3) ? [pick(NAMES)] : [];
  const unbuildable = chance(3) ? [pick(["claude", "deepseek", "kimi", "openai", "gemini"])] : [];
  const primary = !chance(4);
  const reply = pick(REPLIES);
  const fails = chance(8) ? pick(["429 rate limited", "socket hang up", "boom"]) : null;
  const streaming = false;
  const dead = chance(5) ? [pick(["claude", "deepseek", "kimi", "openai"])] : [];
  for (const name of dead) ProviderHealthRegistry.getInstance().recordFailure(name, "quota exhausted: 429 insufficient balance");
  for (const name of dead) ProviderHealthRegistry.getInstance().recordFailure(name, "quota exhausted: 429 insufficient balance");
  const trace: unknown[] = [];
  const build = (kind: string) => (name: string, model?: string) => {
    trace.push({ kind, name, model: model ?? null });
    if (unbuildable.includes(name)) return null;
    return {
      name, capabilities: { streaming: false },
      chat: async (system: string, messages: { role: string; content: string }[]) => {
        trace.push({ system, messages: messages.map((m) => ({ role: m.role, content: m.content })) });
        if (fails) throw new Error(fails);
        return { text: reply, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 3, outputTokens: 2, totalTokens: 5 } };
      },
    };
  };
  const manager = {
    ...(executionCandidates === null ? {} : { listExecutionCandidates: () => executionCandidates }),
    listAvailable: () => available,
    getProviderByName: build("chain"),
    ...(primary ? { getPrimaryProviderByName: build("primary") } : {}),
    allowsProvider: (name: string) => !refused.includes(name),
  };
  const verify = createSupervisorNodeVerifier(manager as never, { streamingEnabled: streaming });
  const usage: unknown[] = [];
  installProviderUsageLedger({ record: (served, billing) => { usage.push({ purpose: billing.purpose, served }); } });
  const input = { node, available, executionCandidates, refused, unbuildable, primary, reply, fails, dead };
  await record.caseAsync(`verify ${i}`, "verify", input, async () => {
    const verdict = await verify(node as never, { chatId: "chat", onUsage: (u: unknown) => usage.push(u) } as never);
    return { verdict, trace, usage };
  });
}
record.write();
