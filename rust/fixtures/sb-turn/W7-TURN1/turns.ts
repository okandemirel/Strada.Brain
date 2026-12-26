// Scripted turns over this unit's surface: the chosen provider answers from a script, each tool
// call is ruled on by the chat write gate, the results are tracked into the autonomy bundle and
// fed back, and the last answer goes to consensus verification. The trace is the request
// sequence, the gate's questions and every collaborator call.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-turn/W7-TURN1/turns.ts \
//     rust/fixtures/sb-turn/W7-TURN1/turns.json
//
// `SB_SEED` draws other scripts.
import { createRequire, syncBuiltinESMExports } from "node:module";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import Database from "better-sqlite3";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, int, maybe, pick, seed, some, soup } from "./common.js";
import { logs } from "./logs.js";

const require = createRequire(import.meta.url);
const crypto = require("node:crypto");
let uuids = 0;
crypto.randomUUID = () => `uuid-${++uuids}`;
syncBuiltinESMExports();

pin({ now: 1_800_000_000_000, seed });
const { createLogger } = await import("../../../../src/utils/logger.js");
createLogger("debug", join(tmpdir(), "turn1-turns.log"));
const gate = await import("../../../../src/agents/orchestrator-write-gate.js");
const { ChatWorkStore, keepChatWorkIn, releaseChatWork } = await import("../../../../src/tasks/chat-work-store.js");
const { chosenProvider } = await import("../../../../src/agents/providers/selection/chosen-provider.js");
const { installModelSelector, ModelSelector } = await import("../../../../src/agents/providers/selection/model-selector.js");
const { trackAndRecordToolResults } = await import("../../../../src/agents/orchestrator-tool-execution.js");
const { runConsensusVerification } = await import("../../../../src/agents/orchestrator-consensus.js");
const { createAutonomyBundle } = await import("../../../../src/agents/orchestrator-autonomy-tracker.js");
const loop = await import("../../../../src/agents/orchestrator-loop-utils.js");
const { createInitialState } = await import("../../../../src/agents/agent-state.js");

const rec = recorder("W7-TURN1-turns");
const J = (v: any) => JSON.stringify(v) ?? "undefined";
const turn = () => new Promise((resolve) => setImmediate(resolve));
const WRITES = ["file_write", "file_edit", "file_delete", "shell_exec", "git_push", "dotnet_build"];
const PATHS = ["a.txt", "Assets/A.cs", "Assets/B.cs", "new/c.txt", "kept.txt"];

function toolCall(k: string) {
  const name = pick(["file_read", "file_write", "file_write", "file_edit", "file_delete", "shell_exec", "git_push", "dotnet_build"]);
  const input =
    name === "shell_exec" ? { command: pick(["ls -la", "rm -rf new", "dotnet build", "echo hi > a.txt"]) }
    : name === "git_push" ? {}
    : name === "dotnet_build" ? {}
    : name === "file_write" ? { path: pick(PATHS), content: soup(3) }
    : name === "file_edit" ? { path: pick(PATHS), old_string: pick(["one", "missing"]), new_string: soup(2) }
    : { path: pick(PATHS) };
  return { id: `c${k}`, name, input };
}
const specOf = () => ({
  prompt: pick(["Fix the build", "Add a health bar 😀", soup(6)]),
  files: [["a.txt", "one\ntwo\n"], ["Assets/A.cs", "class A {}\n"], ["kept.txt", "keep\n"]],
  requireConfirmation: chance(0.85),
  interactive: chance(0.9),
  answers: some(8, () => pick(["Yes", "Yes", "No", "Yes, and don't ask again in this chat", "", "maybe"])),
  script: [
    ...some(1 + int(3), (t) => ({ text: maybe(0.6, () => soup(5)) ?? "", calls: [toolCall(`${t}a`), ...some(int(3), (k) => toolCall(`${t}${k}b`))] })),
    { text: pick(["done", "I changed the files. **DONE**", soup(8), ""]), calls: [] },
  ],
  outputs: some(6, () => ({ content: pick(["ok", "Assets/A.cs(12,5): error CS0103: The name 'x' does not exist", "Command failed with exit code 1", soup(5), ""]), isError: chance(0.3) })),
  picked: maybe(0.5, () => ({ seat: "claude", model: "m2", why: "better on this work" })),
  strategy: pick(["skip", "review", "review"]), agreed: chance(0.6), reasoning: soup(5),
});

async function runTurn(s: any): Promise<string[]> {
  const trace: string[] = [];
  const base = realpathSync.native(mkdtempSync(join(tmpdir(), "turns-")));
  const root = join(base, "project");
  mkdirSync(root);
  const mask = (line: string) => line.split(root).join("<root>").split(base).join("<base>");
  const push = (line: string) => {
    for (const entry of logs()) trace.push(mask(`log ${entry}`));
    trace.push(mask(line));
  };
  uuids = 0;
  logs();
  const write = (path: string, content: string) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), content);
  };
  for (const [path, content] of s.files) write(path, content);
  const db = new Database(":memory:");
  db.exec("CREATE TABLE tasks (id TEXT PRIMARY KEY, status TEXT)");
  const store = new ChatWorkStore(db);
  keepChatWorkIn(store);

  let asked = 0;
  const channel: any = { sendText: async () => {}, sendMarkdown: async () => {} };
  if (s.interactive) {
    channel.requestConfirmation = async (req: any) => {
      push(`ask ${J([req.chatId, req.userId ?? null, req.question, req.options, req.details ?? null])}`);
      return s.answers[asked++ % s.answers.length] ?? "Yes";
    };
  }
  const host: any = {
    channel,
    dmPolicy: { isAutonomousActive: (chatId: string) => (push(`policy ${chatId}`), false) },
    autonomousDefault: { enabled: false, hours: 24 },
    requireConfirmation: s.requireConfirmation,
    sourceProjectPath: root,
  };

  const message = (m: any) =>
    m.role === "assistant"
      ? ["assistant", m.content, (m.tool_calls ?? []).map((c: any) => [c.id, c.name, c.input])]
      : typeof m.content === "string"
        ? ["user", m.content]
        : ["user", m.content.map((b: any) => (b.type === "text" ? ["text", b.text] : ["tool_result", b.tool_use_id, b.content, b.is_error ?? null]))];
  let answered = 0;
  const scripted = (id: string): any => ({
    name: id,
    capabilities: { maxTokens: 1, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true },
    chat: async (system: string, messages: any[]) => {
      push(`chat ${id} ${J(system)} ${J(messages.map(message))}`);
      const step = s.script[Math.min(answered++, s.script.length - 1)];
      return { text: step.text, toolCalls: step.calls, stopReason: step.calls.length ? "tool_use" : "end_turn" };
    },
  });
  const manager: any = {
    getProvider: (chat: string) => (push(`getProvider ${J(chat)}`), scripted("own")),
    getActiveInfo: (key: string) => (push(`getActiveInfo ${J(key)}`), { providerName: "openai", model: "m1" }),
    listAvailable: () => [{ name: "openai", defaultModel: "m1" }, { name: "claude", defaultModel: "m2" }],
    buildPickedProvider: (p: any) => (push(`build ${p.seat} ${p.model}`), scripted(`${p.seat}:${p.model}`)),
  };
  const remove = s.picked
    ? installModelSelector(new ModelSelector(
        { choose: () => ({ ...s.picked, newcomer: false, accountListedModel: false }), trial: () => undefined, standing: () => ({ label: "good", n: 3, price: "unknown" }), stands: () => true } as any,
        (d: any) => push(`decision ${J([d.provider, d.model ?? null, d.reason])}`),
        () => 1_800_000_000_000,
      ))
    : () => {};

  const dump = () => {
    for (const table of ["chat_task", "chat_lineage", "chat_trust", "chat_task_use", "chat_trust_path"]) {
      for (const row of db.prepare(`SELECT * FROM ${table} ORDER BY rowid`).all()) push(`${table} ${JSON.stringify(row)}`);
    }
  };
  const bundle = createAutonomyBundle({ prompt: s.prompt, iterationBudget: 20, projectPath: root } as any);
  let outputs = 0;
  /** What running an allowed tool gives back; a write really changes the temporary project. */
  const execute = (call: any): { content: string; isError: boolean } => {
    const out = s.outputs[outputs++ % s.outputs.length] ?? { content: "ok", isError: false };
    if (!out.isError) {
      if (call.name === "file_write") write(call.input.path, call.input.content);
      else if (call.name === "file_delete") rmSync(join(root, call.input.path), { force: true });
    }
    return out;
  };

  await gate.withChatWork(host, { chatId: "chat-1", taskRunId: "run-1", answering: true } as any, async () => {
    const provider = chosenProvider(manager, "implementation" as any);
    const messages: any[] = [{ role: "user", content: s.prompt }];
    let state: any = { ...createInitialState(s.prompt), phase: "executing" };
    for (let n = 0; n < 8; n++) {
      const response: any = await provider.chat(`turn ${n}`, messages, []);
      if (response.toolCalls.length === 0) {
        const verdict = await runConsensusVerification({
          consensusManager: {
            shouldConsult: (c: number, t: any, k: number) => (push(`shouldConsult ${c} ${t.type} ${k}`), s.strategy),
            verify: async (p: any) => (push(`verify ${p.originalProvider} ${J(p.prompt)} ${J(p.originalOutput.text)}`), { originalProvider: p.originalProvider, agreed: s.agreed, strategy: s.strategy, reasoning: s.reasoning }),
          } as any,
          availableProviderCount: 2, taskClass: { type: "code-generation", complexity: "moderate", criticality: "high" } as any, confidence: 0.5,
          originalOutput: { text: response.text }, originalProviderName: provider.name, prompt: s.prompt,
          reviewAssignment: { role: "reviewer", providerName: "rev", modelId: "rm", provider: { name: "rev" }, reason: "review" } as any,
          chatId: "chat-1", identityKey: "id-1",
          recordExecutionTrace: (p: any) => push(`trace ${p.phase} ${p.source} ${J(p.reason)}`),
          recordPhaseOutcome: (p: any) => push(`outcome ${p.phase} ${p.source} ${p.status} ${J(p.reason)}`),
        });
        push(`verdict ${J(verdict ? [verdict.agreed, verdict.reasoning ?? null] : null)}`);
        break;
      }
      const results: any[] = [];
      for (const call of response.toolCalls) {
        const ruling = await gate.ruleOnChatWrite({
          mode: "interactive", chatId: "chat-1", runId: "run-1", tool: {}, toolName: call.name, input: call.input, dispatched: null,
          isWrite: (name: string) => WRITES.includes(name), projectPath: root, host,
        } as any);
        if (ruling?.refusal !== undefined) {
          push(`refused ${call.id} ${ruling.refusal}`);
          results.push({ toolCallId: call.id, content: ruling.refusal, isError: true });
          continue;
        }
        const out = execute(call);
        push(`ran ${call.id} ${call.name} ${!out.isError} ${ruling?.ran ? "booked" : "-"}`);
        await ruling?.ran?.(!out.isError);
        results.push({ toolCallId: call.id, content: out.content, isError: out.isError });
      }
      trackAndRecordToolResults({
        chatId: "chat-1", toolCalls: response.toolCalls, toolResults: results,
        taskPlanner: bundle.taskPlanner, selfVerification: bundle.selfVerification, stradaConformance: bundle.stradaConformance,
        errorRecovery: bundle.errorRecovery, executionJournal: bundle.executionJournal,
        agentPhase: state.phase, providerName: provider.name, modelId: undefined,
        emitToolResult: (_chat: string, tc: any, tr: any) => push(`emit ${tc.name} ${J(tr.content)}`),
      } as any);
      state = loop.recordStepResultsAndCheckReflection({ agentState: state, toolCalls: response.toolCalls, toolResults: results, reflectInterval: 5 }).agentState;
      messages.push({ role: "assistant", content: response.text, tool_calls: response.toolCalls });
      messages.push({ role: "user", content: loop.buildToolResultContentBlocks(null, state, results) });
      await turn();
    }
    dump();
  });
  dump();
  push(`planner ${J(bundle.taskPlanner.getStateInjection())}`);
  push(`journal ${J(bundle.executionJournal.buildPromptSection("executing" as any))}`);
  push(`verification ${bundle.selfVerification.needsVerification()}`);
  for (const path of PATHS) {
    let text: string | null = null;
    try {
      text = readFileSync(join(root, path), "utf8");
    } catch {}
    push(`file ${path} ${J(text)}`);
  }
  remove();
  releaseChatWork(store);
  db.close();
  rmSync(base, { recursive: true, force: true });
  return trace;
}

for (let i = 0; i < 80; i++) {
  const spec = JSON.parse(J(specOf()));
  await turn();
  await rec.caseAsync(`turn ${i}`, "turn", spec, async () => runTurn(JSON.parse(J(spec))));
}
rec.write();
