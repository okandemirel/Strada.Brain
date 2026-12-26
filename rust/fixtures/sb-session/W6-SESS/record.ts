// Records the pure surface of the session modules on generated conversations. `SB_SEED` draws
// other inputs than the fixture holds. Outputs are JSON text, so key order is compared too.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { normalizeConversation } from "../../../../src/agents/conversation-normalizer.js";
import {
  appendToLastUserTurn,
  composeTurnContext,
  withTurnContext,
} from "../../../../src/agents/turn-context.js";
import { RecallLedger, keepRecalls, withoutRecalledMemory } from "../../../../src/agents/recall-ledger.js";
import { conversationTranscript, messageTextPreview } from "../../../../src/agents/session-memory-transcript.js";
import { isSystemToolResultTurn, personsContent } from "../../../../src/agents/orchestrator-session-manager-last-user.js";
import { isSystemTurn, lastTaskTurnIndex } from "../../../../src/agents/orchestrator-session-manager-task-turn.js";
import { trimSessionMessages } from "../../../../src/agents/orchestrator-session-manager-trim.js";
import {
  capRollingSummary,
  compactForRetry,
  compactSession,
  decideCompaction,
  dropOrphanToolMessages,
  estimateTokens,
  groupMessages,
  toolSchemaTokens,
} from "../../../../src/agents/session-compaction.js";
import {
  SessionManager,
  buildProviderFailureNotice,
  replaceProviderFailureNotice,
} from "../../../../src/agents/orchestrator-session-manager.js";

// Far in the future: what is fresh here is fresh under the replay's real clock too.
const NOW = 4_000_000_000_000;
pin({ now: NOW, seed: 1 });
const record = recorder("sb-session/pure");
const rnd = random(Number(process.env.SB_SEED ?? 20261226));
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => rnd() < p;

const WORDS = [
  "fix", "the", "player", "jump", "done", "ok", "build", "Error:", "file.ts", "src/a/b.cs", "42",
  "çğ", "漢字テキスト", "😀", "\ud83d", "\n", "\n\n", "  ", "Exit code: 0", "<!-- strada:recall ",
  "- item", "```", "TODO:", "decided to", "because", "warning", "http://x.test/a?b=1",
];
const words = (max: number) => Array.from({ length: int(max) + 1 }, () => pick(WORDS)).join(" ");
const long = () => words(12).repeat(1 + int(25));
const text = () => (chance(0.02) ? "" : chance(0.15) ? long() : words(14));

let ids = 0;
const image = () => ({ type: "image", source: { type: "base64", media_type: "image/png", data: "QUJD".repeat(1 + int(40)) } });
const toolInput = () => pick([{}, { path: words(3) }, { command: words(6) }, { path: "a.ts", content: long() }, { n: int(9) }]);
const TOOLS = ["file_read", "file_write", "shell_exec", "grep_search", "file_edit"];

/** A conversation in the shapes a run makes, with some broken ones. */
function conversation(size: number, system = false): any[] {
  const out: any[] = [];
  let open: string[] = [];
  const answer = () => {
    const results = open
      .filter(() => !chance(0.08))
      .map((id) => ({ type: "tool_result", tool_use_id: id, content: text(), ...(chance(0.2) ? { is_error: true } : {}) }));
    open = [];
    const extra = chance(0.2) ? [{ type: "text", text: text() }] : chance(0.05) ? [image()] : [];
    if (results.length + extra.length > 0) out.push({ role: "user", content: [...results, ...extra] });
  };
  while (out.length < size) {
    if (open.length > 0 && !chance(0.07)) {
      answer();
      continue;
    }
    const kind = int(system ? 9 : 8);
    if (kind === 0) out.push({ role: "user", content: text(), ...(chance(0.5) ? { taskTurn: true } : {}) });
    else if (kind === 1) out.push({ role: "user", content: [{ type: "text", text: text() }, ...(chance(0.4) ? [image()] : [])], ...(chance(0.3) ? { taskTurn: true } : {}) });
    else if (kind === 2) out.push({ role: "user", content: `[System: ${words(8)}]`, systemTurn: true });
    else if (kind === 3 || kind === 4) out.push({ role: "assistant", content: text() });
    else if (kind === 5 || kind === 6) {
      const calls = Array.from({ length: 1 + int(3) }, () => ({ id: `call_${++ids}`, name: pick(TOOLS), input: toolInput() }));
      open = calls.map((c) => c.id);
      out.push({ role: "assistant", content: chance(0.6) ? "" : text(), tool_calls: calls });
    } else if (kind === 7) {
      if (chance(0.3)) out.push({ role: "user", content: [{ type: "tool_result", tool_use_id: `gone_${++ids}`, content: text() }] });
      else out.push({ role: "assistant", content: [{ type: "text", text: text() }] });
    } else out.push({ role: "system", content: text() });
  }
  return out;
}

const json = (value: unknown) => (value === undefined ? "undefined" : JSON.stringify(value));
function run(name: string, op: string, input: unknown, call: (copy: any) => unknown): void {
  record.case(name, op, JSON.parse(JSON.stringify(input)), () => json(call(JSON.parse(JSON.stringify(input)))));
}

for (let i = 0; i < 90; i += 1) {
  const messages = conversation(int(14));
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
}

// Before any logger exists the hard cap throws; afterwards it warns.
run("trim without a logger", "trimUnlogged", { messages: Array.from({ length: 9 }, () => ({ role: "assistant", content: "a" })), visible: [], max: 2 }, (c) => {
  const session = { messages: c.messages, visibleMessages: [] };
  return trimSessionMessages(session, c.max);
});
createLogger("error", `${process.env.TMPDIR}/strada.log`);

for (let i = 0; i < 80; i += 1) {
  const messages = conversation(int(30), chance(0.2));
  const max = pick([1, 2, 3, 5, 8, 12, 20]);
  const visible = messages.map((_, n) => n).filter(() => chance(0.5));
  run(`trim ${i}`, "trim", { messages, visible, max }, (c) => {
    const session = { messages: c.messages, visibleMessages: c.visible.map((n: number) => c.messages[n]) };
    const removed = trimSessionMessages(session, c.max);
    return { removed, messages: session.messages, visible: session.visibleMessages };
  });
}

for (let i = 0; i < 160; i += 1) {
  const messages = conversation(int(26), chance(0.3));
  const options: any = { maxTokens: pick([1, 200, 600, 1000, 1500, 2000, 2500, 3000, 4000, 6000, 20000]), maxGroups: 20 };
  if (chance(0.7)) options.preserveRecent = pick([2, 4]);
  if (chance(0.3)) options.previousSummary = chance(0.2) ? long().repeat(20) : words(40);
  run(`compact ${i}`, "compact", { messages, options }, (c) => compactSession(c.messages, c.options));
  if (i % 4 === 0) {
    const chars = pick([0, 10, 4001]);
    run(`estimate ${i}`, "estimate", { messages, chars }, (c) => estimateTokens(c.messages, c.chars));
    run(`groups ${i}`, "groups", { messages }, (c) => groupMessages(c.messages));
  }
}
for (let i = 0; i < 10; i += 1) {
  const messages = conversation(4 + int(40)).map((m) => (typeof m.content === "string" && chance(0.5) ? { ...m, content: m.content + long().repeat(8) } : m));
  const previous = chance(0.4) ? words(30) : undefined;
  run(`retry ${i}`, "retry", { messages, previous: previous ?? null }, (c) => compactForRetry(c.messages, c.previous ?? undefined));
}
for (let i = 0; i < 100; i += 1) {
  const input: any = { estimatedTokens: int(200_000), contextWindow: pick([0, 8_000, 64_000, 128_000, 200_000]) };
  if (chance(0.7)) input.toolTokens = int(60_000) - 1000;
  if (chance(0.5)) input.observedInputTokens = int(220_000) - 1000;
  run(`decide ${i}`, "decide", input, (c) => ({ ...decideCompaction(c), schema: toolSchemaTokens(c.estimatedTokens - 100_000) }));
}
for (const [i, summary] of ["", "short", "x".repeat(12000), "x".repeat(12001), "😀".repeat(8000), "a\n".repeat(9000), `${"y".repeat(5)}\n\n`.repeat(3000)].entries()) {
  run(`cap ${i}`, "cap", { summary }, (c) => capRollingSummary(c.summary));
}

for (let i = 0; i < 50; i += 1) {
  const messages = conversation(int(8));
  const sections = Array.from({ length: int(4) }, () => (chance(0.3) ? null : chance(0.2) ? "  " : words(8)));
  run(`turnContext ${i}`, "turnContext", { messages, sections }, (c) => {
    const context = composeTurnContext(c.sections.map((s: string | null) => s ?? undefined));
    const out = withTurnContext(c.messages, context);
    const appended = appendToLastUserTurn(c.messages, "tail note");
    return { context, out: out === c.messages ? null : out, appended, after: c.messages };
  });
}

// The run token is random: both sides write it as zeros.
const zeroed = (value: unknown) => JSON.parse(JSON.stringify(value).replace(/[0-9a-f]{8}#/g, "00000000#"));
for (let i = 0; i < 50; i += 1) {
  const max = pick([10, 200, 600, 24_000]);
  const history = conversation(1 + int(6));
  const recalls = Array.from({ length: 1 + int(4) }, () => text());
  const compacted = conversation(int(4));
  run(`recall ${i}`, "recall", { history, recalls, compacted, max }, (c) => {
    const ledger = new RecallLedger(c.max);
    for (const recall of c.recalls) ledger.add(c.history, recall);
    const after = JSON.parse(JSON.stringify(c.compacted));
    const restored = ledger.restore(after);
    // A cut through a marked block, as a compaction leaves it.
    const cut = c.history.map((m: any) => (typeof m.content === "string" ? { ...m, content: m.content.slice(0, Math.max(0, m.content.length - 20)) } : m));
    const kept = keepRecalls(cut, c.compacted);
    return zeroed({ history: c.history, restored, after, kept, compacted: c.compacted, without: withoutRecalledMemory(c.history), cut: withoutRecalledMemory(cut) });
  });
}

const ERRORS = ["429 Too Many Requests", "  spaced\n\t out \u00a0 text ", "key sk-" + "ant-api03-abcdefghijklmnopqrstuvwxyz0123456789 refused", "x".repeat(400), "😀".repeat(200), ""];
for (const [i, error] of ERRORS.entries()) {
  run(`notice ${i}`, "notice", { error }, (c) => {
    const session: any = { messages: [{ role: "user", content: "hi" }, { role: "user", content: buildProviderFailureNotice("old", "gone") }] };
    replaceProviderFailureNotice(session, "kimi", c.error);
    return session.messages;
  });
}

const sessionOf = () => {
  const session: any = { messages: conversation(int(chance(0.1) ? 70 : 10)), lastActivity: pick([NOW, 1_000_000_000_000, 0, NaN, NOW + 0.7]), visibleMessages: [] };
  if (chance(0.5)) session.conversationScope = pick(["chat-1", null, 7]);
  if (chance(0.5)) session.profileKey = pick(["user-1", ""]);
  if (chance(0.3)) session.lastJournalSnapshot = { learnedInsights: [words(4)], branchSummary: words(5) };
  if (chance(0.5)) session.reflectionOverrideCount = pick([0, 2, -1, 1.5, 1e21]);
  if (chance(0.3)) session.compactionSummary = pick(["", words(20), "s".repeat(13000)]);
  if (chance(0.3)) session.consumedWriteRejections = Array.from({ length: int(40) }, (_, n) => `id_${n}|${words(2)}`);
  return session;
};
for (let i = 0; i < 50; i += 1) {
  const session = sessionOf();
  const activity = Number.isNaN(session.lastActivity) ? null : session.lastActivity;
  const read = (file: string) => {
    const restored = SessionManager.deserializeSession(file);
    return restored === null ? null : { ...restored, lastActivity: String(restored.lastActivity.getTime()) };
  };
  record.case(`session ${i}`, "session", { ...JSON.parse(JSON.stringify(session)), lastActivity: activity }, () => {
    const written = SessionManager.serializeSession({ ...session, lastActivity: new Date(session.lastActivity) });
    return json({ written, read: read(written) });
  });
}
const FILES = [
  "null", "false", "0", '""', "[]", '"x"', "{}", "not json", '{"messages":5}',
  ...["\"5\"", "[5]", "true", "1e20", "null", "\"2026-05-28T21:00:00Z\"", "\"never\"", "{}", "[]", "1780000000000.9", "-1"].map((v) => `{"lastActivity":${v}}`),
  '{"messages":[null,1,"s",{"role":"system","content":"a"},{"role":"user"},{"role":"user","content":5},{"role":"user","content":null},{"role":"assistant","content":[null,{"type":1},{"type":"text","text":"k"},[]],"extra":1}]}',
  '{"reflectionOverrideCount":"3","compactionSummary":7,"consumedWriteRejections":"x"}',
  '{"reflectionOverrideCount":1e999,"compactionSummary":"","consumedWriteRejections":[1,"a",null]}',
  '{"conversationScope":null,"profileKey":{"a":1},"lastJournalSnapshot":[1],"lastActivity":1780000000000,"__proto__":{"a":1}}',
];
for (const [i, file] of FILES.entries()) {
  run(`file ${i}`, "file", { file }, (c) => {
    const restored = SessionManager.deserializeSession(c.file);
    return restored === null ? null : { ...restored, lastActivity: String(restored.lastActivity.getTime()) };
  });
}

// The refused-write boundary and the shell inference behind it.
const PROGRAMS = [
  "touch", "ls", "echo", "cat", "git", "sed", "find", "dotnet", "npm", "npx", "curl", "wget", "tar", "xargs", "tee", "mv", "python3", "node", "true", "false", "sh", "bash", "env", "sudo", "exec", "command", "time", "nohup", "/usr/bin/env", "make", "cargo", "FOO=1", "./gradlew", "unity", "bun", "yarn",
];
const ARGS = [
  "-i", "-c", "-e", "-x", "-o", "-O", "-n", "-I", "{}", "--", "-delete", "-exec", ";", "\\;", "+", "status", "commit", "push", "stash", "list", "show", "tag", "-l", "branch", "--list", "config", "--get", "-C", "dir", "run", "build", "lint", "install", "test", "add", "--spider", "-xzf", "-tzf", "--extract", "a.txt", "/dev/null", ">", ">>", "2>&1", ">/dev/null", "$OUT", "&&", "||", "|", ";", "&", "\n", "# note", "#x", "'touch y'", "\"rm -rf z\"", "'a;b'", "\"c > d\"", "$'x'", "`id`", "$(id)", "(", ")", "{", "}", "<<EOF", "if", "for", "eval", "!", "\\\n", "open('f','w')", "print(1)", "-S", "-u", "HOME", "-v", "-p", "-a", "name", "--no-create", "--max-args", "1", "POST", "-X", "-d", "@f", "x\\ y", "😀", "-lc", "-nc", "+o",
];
const commandLine = (): string => {
  const parts = [pick(PROGRAMS)];
  for (let n = int(6); n > 0; n -= 1) parts.push(chance(0.25) ? pick(PROGRAMS) : pick(ARGS));
  const line = parts.join(" ");
  if (chance(0.1)) return `sh -c '${line.replaceAll("'", "")}'`;
  if (chance(0.05)) return `bash -lc "${line.replaceAll('"', "")}"`;
  return line;
};
const channel = {} as any;
const manager = new SessionManager({ channel, interactionPolicy: {} as any, activeGoalTrees: new Map(), pendingResumeTrees: new Map() });
const REJECTION = "Self-managed write review rejected for 'shell_exec': it removes too much. Choose a safer bounded operation.";
const footer = (command: string) => pick([
  `$ ${command.trim()}\nExit code: 0 | Duration: 5ms\n--- stdout ---\nok`,
  `$ ${command.trim()}\nExit code: 1 | Duration: 5ms\n`,
  "Exit code: 0 | Duration: 5ms\n",
  "$ other\nExit code: 0 | Duration: 5ms\n",
  "note\nExit code: 0 | Duration: 5ms\n--- stderr ---\nExit code: 1 | Duration: 1ms",
  "no footer",
  "Error: failed",
]);
function rejectionCase(name: string, command: string, shape: number, result: string, draft: string, write: (command: string) => unknown): void {
  const messages = [
    { role: "assistant", content: "", tool_calls: [{ id: "a", name: "shell_exec", input: { command: "rm -rf /" } }] },
    { role: "user", content: [{ type: "tool_result", tool_use_id: "a", content: shape === 1 ? "Self-managed write review rejected\nno quotes" : REJECTION, is_error: true }] },
    { role: "assistant", content: "", tool_calls: write(command) },
    { role: "user", content: [{ type: "tool_result", tool_use_id: "b", content: result }] },
  ];
  run(name, "rejection", { messages, draft }, (c) => {
    const session: any = { messages: c.messages };
    const first = manager.getPendingSelfManagedWriteRejectionVisibleText(session, c.draft);
    const again = manager.getPendingSelfManagedWriteRejectionVisibleText(session, c.draft);
    return { first, again, consumed: session.consumedWriteRejections ?? null };
  });
}
const shell = (command: string) => [{ id: "b", name: "shell_exec", input: { command } }];
for (let i = 0; i < 1500; i += 1) {
  const command = commandLine();
  rejectionCase(`shell ${i}`, command, 0, chance(0.85) ? `$ ${command.trim()}\nExit code: 0 | Duration: 5ms\n` : footer(command), "OK.", shell);
}
for (const [i, draft] of ["", "DONE", "done", "Done.", "okay", "OK!", "ack", "acknowledged.", "  fixed  ", "Fixed it", "noted", "<done>", "DONE\nok"].entries()) {
  rejectionCase(`draft ${i}`, "ls", i % 2, "Exit code: 0 | Duration: 5ms\n", draft, shell);
}
const WRITES: unknown[] = [
  [{ id: "b", name: "file_write", input: { path: "a" } }], [{ id: "b", name: "file_read", input: {} }], [{ id: "b", name: "git_commit" }],
  [{ id: "b", name: "shell_exec", input: { command: 5 } }], [{ id: "b", name: "manage", input: { action: "list" } }], [{ id: "b", name: "manage", input: { action: "stop" } }],
  [{ id: "b", name: "file_write", input: "text" }], [{ id: "b" }, null, 5], null, "abc", 5, true, { a: 1 },
];
for (const [i, calls] of WRITES.entries()) {
  rejectionCase(`write ${i}`, "", 0, "fine", "OK", () => calls);
}
for (const [i, command] of ["xargs ".repeat(1000) + "touch x", "xargs ".repeat(4000) + "touch x"].entries()) {
  rejectionCase(`deep ${i}`, command, 0, "Exit code: 0 | Duration: 5ms\n", "OK", shell);
}

record.write();
