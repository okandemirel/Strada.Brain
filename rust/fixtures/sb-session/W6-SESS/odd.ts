// Records the session modules on what a session file can bring back: turns whose members are of
// any JSON type, reused and odd ids, nested tool results, recalls cut inside a list of blocks,
// and surrogate pairs at the places texts are cut. `SB_SEED` draws other
// inputs.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { normalizeConversation } from "../../../../src/agents/conversation-normalizer.js";
import { appendToLastUserTurn, composeTurnContext, withTurnContext } from "../../../../src/agents/turn-context.js";
import { keepRecalls, withoutRecalledMemory } from "../../../../src/agents/recall-ledger.js";
import { conversationTranscript, messageTextPreview } from "../../../../src/agents/session-memory-transcript.js";
import { isSystemToolResultTurn, personsContent } from "../../../../src/agents/orchestrator-session-manager-last-user.js";
import { isSystemTurn, lastTaskTurnIndex } from "../../../../src/agents/orchestrator-session-manager-task-turn.js";
import { trimSessionMessages } from "../../../../src/agents/orchestrator-session-manager-trim.js";
import { compactForRetry, compactSession, dropOrphanToolMessages, estimateTokens, groupMessages } from "../../../../src/agents/session-compaction.js";
import { SessionManager } from "../../../../src/agents/orchestrator-session-manager.js";

pin({ now: 4_000_000_000_000, seed: 1 });
createLogger("error", `${process.env.TMPDIR}/strada.log`);
const record = recorder("sb-session/odd");
const rnd = random(Number(process.env.SB_SEED ?? 4242));
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => rnd() < p;
// The fixture holds a few of each kind; another seed draws more.
const more = process.env.SB_SEED === undefined ? 1 : 5;
let oddness = 0;

const recall = (key: string, body: string) => `<!-- strada:recall ${key} -->\n${body}\n<!-- /strada:recall ${key} -->`;
const cutRecall = (key: string, body: string) => `<!-- strada:recall ${key} -->\n${body}`;
/** A pair of surrogates that straddles the unit `at`. */
const straddling = (at: number) => `${"a".repeat(at - 1)}😀${"b".repeat(int(4) * 100)}`;
const TEXTS: (() => string)[] = [
  () => "",
  () => " \u00a0\ufeff\n",
  () => "\u0085",
  () => "\ud800",
  () => "\udc00tail",
  () => pick(["fix the jump", "漢字かな交じり文", "가나다 라마", "ok"]),
  () => straddling(pick([100, 200, 300, 500, 800])),
  () => "漢".repeat(int(900)),
  () => recall(pick(["r#1", "r#2"]), pick(["wall height 3", "", "two\n\nlines"])),
  () => `before\n\n${recall("r#1", "kept")}\n\nafter`,
  () => `x\n\n\n${cutRecall(pick(["r#1", "r#3"]), "cut here")}`,
  () => `${recall("r#1", "a")}${cutRecall("r#2", "b")}`,
  () => "<!-- strada:recall  -->nothing",
  () => `<!-- strada:recall r#4 -->a<!-- /strada:recall other -->b`,
  () => "[no result was recorded for this tool call — it was interrupted before it answered]",
  () => "[image 1 of 2 removed to fit the context window]",
  () => "[System: The AI provider (x) failed",
];
const text = () => pick(TEXTS)();
const ODD = (): unknown =>
  pick<() => unknown>([
    () => null, () => 0, () => 5, () => -0.5, () => true, () => false, () => "", () => "s", () => [], () => {}, () => [null], () => ["x", ["y", null]],
    () => ({}), () => ({ length: 2 }), () => ({ length: 0 }), () => ({ type: "text", text: "in" }),
  ])();
const maybe = (value: unknown) => (chance(oddness) ? ODD() : value);
const id = () => pick(["c1", "c2", "c3", "c4", ""]);
const input = (): unknown =>
  pick<() => unknown>([
    () => ({}),
    () => ({ path: text() }),
    () => ({ z: 1, "10": "ten", "2": text() + "p".repeat(int(3) * 200), a: { deep: "d".repeat(int(300)) }, b: ["l".repeat(int(300))] }),
    () => JSON.parse(`{"__proto__":${pick(['"text"', '{"x":1}', "5"])},"k":"${"k".repeat(int(2) * 400)}"}`),
    () => ({ toJSON: "t", quote: "\ud83d\"\\\u2028".repeat(int(90)) }),
    () => ({ n: 1e21, m: -0, long: "漢".repeat(int(400)) }),
  ])();
const image = () => ({ type: "image", source: { type: "base64", media_type: "image/png", data: "QUJD" } });
function block(kinds: readonly string[]): any {
  const kind = pick(kinds);
  if (kind === "text") return { type: "text", text: maybe(text()), ...(chance(0.1) ? { cache: 1 } : {}) };
  if (kind === "image") return image();
  if (kind === "tool_use") return { type: "tool_use", id: maybe(id()), name: maybe("file_read"), input: maybe(input()) };
  if (kind === "tool_result") {
    const nested = chance(0.25) ? Array.from({ length: int(4) }, () => block(["text", "image", "text", "tool_result"])) : text();
    return { type: "tool_result", tool_use_id: maybe(id()), content: maybe(nested), ...(chance(0.2) ? { is_error: maybe(true) } : {}) };
  }
  return { type: "document", source: 1 };
}
const blocks = (kinds: readonly string[], max: number) => Array.from({ length: int(max + 1) }, () => block(kinds));
const USER = ["text", "text", "tool_result", "tool_result", "image"];
function message(system: boolean): any {
  const kind = int(system ? 11 : 10);
  const marks = chance(0.3) ? { taskTurn: maybe(true) } : chance(0.15) ? { systemTurn: maybe(true) } : {};
  if (kind < 2) return { role: "user", content: chance(oddness) ? null : text(), ...marks };
  if (kind < 5) return { role: "user", content: blocks(chance(0.1) ? [...USER, "document"] : USER, 4), ...marks };
  if (kind < 7) {
    const calls = Array.from({ length: int(4) }, () => maybe({ id: maybe(id()), name: maybe("file_write"), input: maybe(input()), ...(chance(0.2) ? { providerMetadata: { s: 1 } } : {}) }));
    return { role: "assistant", content: chance(oddness) ? null : chance(0.5) ? "" : text(), tool_calls: maybe(calls), ...(chance(0.2) ? { stop_reason: "tool_use" } : {}) };
  }
  if (kind < 8) return { extra: { b: 1, "1": 2 }, content: text(), role: "assistant" };
  if (kind < 9) return { role: "assistant", content: blocks(["text", "tool_use", "tool_use"], 3) };
  if (kind < 10) return { role: "assistant", content: chance(oddness) ? null : text() };
  return { role: "system", content: text() };
}
const conversation = (max: number, system = false) => {
  const out = Array.from({ length: int(max + 1) }, () => message(system));
  // As a session file gives them back: a block is an object with a string type.
  return JSON.parse(JSON.stringify(out));
};

const json = (value: unknown) => (value === undefined ? "undefined" : JSON.stringify(value));
function run(name: string, op: string, given: unknown, call: (copy: any) => unknown): void {
  const copy = JSON.stringify(given);
  record.case(name, op, JSON.parse(copy), () => json(call(JSON.parse(copy))));
}

for (let i = 0; i < 12 * more; i += 1) {
  oddness = pick([0, 0, 0.05, 0.25]);
  const messages = conversation(9);
  run(`normalize ${i}`, "normalize", { messages }, (c) => {
    const out = normalizeConversation(c.messages);
    return out === c.messages ? null : out;
  });
  run(`orphans ${i}`, "orphans", { messages }, (c) => dropOrphanToolMessages(c.messages));
  run(`transcript ${i}`, "transcript", { messages }, (c) => ({
    text: conversationTranscript(c.messages),
    previews: c.messages.map((m: any) => messageTextPreview(m) ?? null),
  }));
  run(`lastUser ${i}`, "lastUser", { messages }, (c) => ({
    system: c.messages.map((m: any) => isSystemToolResultTurn(m)),
    persons: c.messages.map((m: any) => (m.role === "user" ? personsContent(m) : null)),
    systemTurn: c.messages.map((m: any) => isSystemTurn(m)),
    lastTask: lastTaskTurnIndex(c.messages),
  }));
  run(`keep ${i}`, "keep", { messages, compacted: conversation(3) }, (c) => ({ kept: keepRecalls(c.messages, c.compacted), compacted: c.compacted }));
  run(`without ${i}`, "without", { messages }, (c) => withoutRecalledMemory(c.messages));
  const sections = Array.from({ length: int(4) }, () => (chance(0.3) ? null : text()));
  run(`turnContext ${i}`, "turnContext", { messages, sections }, (c) => {
    const context = composeTurnContext(c.sections.map((s: string | null) => s ?? undefined));
    const out = withTurnContext(c.messages, context);
    const appended = appendToLastUserTurn(c.messages, "tail note");
    return { context, out: out === c.messages ? null : out, appended, after: c.messages };
  });
  const all = conversation(16, chance(0.3));
  const max = int(8);
  run(`trim ${i}`, "trim", { messages: all, visible: all.map((_: unknown, n: number) => n).filter(() => chance(0.5)), max }, (c) => {
    const session = { messages: c.messages, visibleMessages: c.visible.map((n: number) => c.messages[n]) };
    const removed = trimSessionMessages(session, c.max);
    return { removed, messages: session.messages, visible: session.visibleMessages };
  });
  const file = JSON.stringify({ messages: chance(0.1) ? [...messages, null, [], { role: "user" }] : messages, lastActivity: maybe("2096-10-02T07:06:40.000Z"), compactionSummary: maybe(chance(0.3) ? straddling(6000).repeat(3) : text()), consumedWriteRejections: maybe(["a", "\ud83d"]), reflectionOverrideCount: maybe(2), profileKey: maybe("p"), conversationScope: maybe("s") });
  run(`file ${i}`, "file", { file }, (c) => {
    const restored = SessionManager.deserializeSession(c.file);
    return restored === null ? null : { ...restored, lastActivity: String(restored.lastActivity.getTime()) };
  });
  // Restored and written again. Left out: a call id that is an object or a list, which the original
  // knows again by identity and the port cannot (see the port record).
  const compoundId = messages.some((m: any) => Array.isArray(m?.tool_calls) && m.tool_calls.some((c: any) => typeof c?.id === "object" && c.id !== null));
  if (!compoundId) run(`file again ${i}`, "again", { file }, (c) => {
    const restored = SessionManager.deserializeSession(c.file);
    return restored === null ? null : SessionManager.serializeSession(restored);
  });
}
for (let i = 0; i < 32 * more; i += 1) {
  oddness = pick([0, 0, 0, 0.04, 0.2]);
  const messages = conversation(pick([3, 8, 16, 30]), chance(0.2));
  const options: any = { maxTokens: pick([1, 60, 150, 300, 700, 1500, 1601, 3300, 5000, 9000]) + int(20), maxGroups: 20 };
  if (chance(0.7)) options.preserveRecent = pick([2, 4]);
  if (chance(0.4)) options.previousSummary = pick([text(), straddling(4751) + straddling(7201) + "t".repeat(int(900))]);
  run(`compact ${i}`, "compact", { messages, options }, (c) => compactSession(c.messages, c.options));
  run(`estimate ${i}`, "estimate", { messages, chars: 3 }, (c) => estimateTokens(c.messages, c.chars));
  run(`groups ${i}`, "groups", { messages }, (c) => groupMessages(c.messages));
  if (i % 8 === 0) {
    const heavy = messages.map((m: any) => (typeof m.content === "string" ? { ...m, content: m.content + "漢 a".repeat(int(9000)) } : m));
    run(`retry ${i}`, "retry", { messages: heavy, previous: chance(0.5) ? text() : null }, (c) => compactForRetry(c.messages, c.previous ?? undefined));
  }
}

// A recall cut inside one block does not run on into the next.
const history = [{ role: "user", content: [{ type: "text", text: `a\n\n${cutRecall("r#1", "half")}` }, { type: "text", text: `the person's words\n${recall("r#2", "whole")}` }] }];
run("keep across blocks", "keep", { messages: history, compacted: [] }, (c) => ({ kept: keepRecalls(c.messages, c.compacted), compacted: c.compacted }));

// An old tool call whose input or shape is not what a provider sends.
const exchange = (call: unknown, n: number) => [
  { role: "assistant", content: "", tool_calls: [call, { id: `k${n}`, name: "file_read", input: {} }] },
  { role: "user", content: [{ type: "tool_result", tool_use_id: `k${n}`, content: "r".repeat(400) }] },
];
const wide = "w".repeat(400);
const CALLS = [
  JSON.parse(`{"id":"p","name":"a","input":{"__proto__":{"x":"${wide}"},"k":"${wide}"}}`),
  "ab\ud83d\ude00", ["x", { y: 1 }], 5, true, { length: 3 }, { id: "q", input: null }, { id: "q", name: ["n"], input: [wide] },
];
for (const [i, call] of CALLS.entries()) {
  const messages = [call, 1, 2, 3].flatMap((c, n) => exchange(n === 0 ? c : { id: `o${n}`, name: "ls", input: {} }, n));
  for (const maxTokens of [420, 330, 60, 1]) {
    run(`call ${i} within ${maxTokens}`, "compact", { messages, options: { maxTokens, maxGroups: 20 } }, (c) => compactSession(c.messages, c.options));
  }
}

// The same calls where shortening old tool results is enough: they come out copied.
for (const [i, call] of CALLS.entries()) {
  const messages = [call, 1, 2, 3].flatMap((c, n) => exchange(n === 0 ? c : { id: `o${n}`, name: "ls", input: {} }, n));
  (messages[1] as any).content[0].content = "r".repeat(8000);
  // A result without an id answers a call without one.
  (messages[1] as any).content.push({ type: "tool_result", content: "r" });
  run(`call ${i} copied`, "compact", { messages, options: { maxTokens: 900, maxGroups: 20 } }, (c) => compactSession(c.messages, c.options));
}

// Calls, texts and contents of another type than a run writes, one at a time.
const VALUES = [null, 5, true, "", "ab\ud83d\ude00", [], [null], ["x"], ["<!-- strada:recall "], {}, { length: 0 }, { length: 2 }];
for (const [i, value] of VALUES.entries()) {
  const calls = [{ role: "user", content: "go" }, { role: "assistant", content: "a", tool_calls: value }];
  run(`estimate calls ${i}`, "estimate", { messages: calls, chars: 3 }, (c) => estimateTokens(c.messages, c.chars));
  run(`groups calls ${i}`, "groups", { messages: calls }, (c) => groupMessages(c.messages));
  run(`orphans calls ${i}`, "orphans", { messages: calls }, (c) => dropOrphanToolMessages(c.messages));
  run(`compact calls ${i}`, "compact", { messages: calls, options: { maxTokens: 1, maxGroups: 20 } }, (c) => compactSession(c.messages, c.options));
  const onto = { messages: [{ role: "user", content: recall("r#1", "whole") }], compacted: calls };
  run(`keep onto calls ${i}`, "keep", onto, (c) => ({ kept: keepRecalls(c.messages, c.compacted), compacted: c.compacted }));
  const texts = [{ role: "user", content: [{ type: "text", text: recall("r#1", "whole") }, { type: "text", text: value }] }];
  run(`estimate text ${i}`, "estimate", { messages: texts, chars: 3 }, (c) => estimateTokens(c.messages, c.chars));
  run(`without text ${i}`, "without", { messages: texts }, (c) => withoutRecalledMemory(c.messages));
  run(`turnContext content ${i}`, "turnContext", { messages: [{ role: "user", content: value }], sections: ["now"] }, (c) => {
    const context = composeTurnContext(c.sections);
    const out = withTurnContext(c.messages, context);
    const appended = appendToLastUserTurn(c.messages, "tail note");
    return { context, out: out === c.messages ? null : out, appended, after: c.messages };
  });
  run(`keep text ${i}`, "keep", { messages: texts, compacted: [] }, (c) => ({ kept: keepRecalls(c.messages, c.compacted), compacted: c.compacted }));
}

record.write();
