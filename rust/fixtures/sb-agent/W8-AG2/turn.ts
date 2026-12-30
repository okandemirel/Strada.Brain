// Whole turns of the orchestrator: handleMessage with a scripted provider, tools and channel.
// A case records what reaches the channel, what each provider call was sent, which tools ran,
// what memory was given and the session file.
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";
import { selectAgentRunner } from "../../../../src/agent-core/runner/runner-factory.js";
import Database from "better-sqlite3";
import { MetricsRecorder } from "../../../../src/metrics/metrics-recorder.js";
import { MetricsStorage } from "../../../../src/metrics/metrics-storage.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { LearningPipeline } from "../../../../src/learning/pipeline/learning-pipeline.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";

createLogger("debug", join(tmpdir(), "ag2-turn.log"));
pin({ now: 1_800_000_000_000, seed: 8 });
const rec = recorder("W8-AG2-turn");

const fnv = (text: string) => {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193) >>> 0;
  return h;
};

const capabilities = () => ({ maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true });
const usage = { inputTokens: 12, outputTokens: 5, totalTokens: 17 };

let last: unknown;
/** The log lines since the last call. */
function logs(): string[] {
  const all = getLogRingBuffer();
  const from = last === undefined ? 0 : all.lastIndexOf(last as any) + 1;
  if (last !== undefined && from === 0) throw new Error("the log ring lost the last line read");
  const fresh = all.slice(from);
  if (all.length > 0) last = all[all.length - 1];
  return fresh.map((e) => `${e.level}|${e.message}|${JSON.stringify(e.meta ?? {})}`);
}

/** Ids, instants and the run's folder differ from run to run. */
const mask = (value: unknown, project: string): unknown =>
  JSON.parse(
    JSON.stringify(value)
      .split(project).join("<project>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g, "<date>")
      .replace(/(?<![\d.])1[6-9]\d{11}(?![\d.])/g, "0")
      // A count of characters follows the length of the run's folder.
      .replace(/(?<=Chars\\":)\d+/g, "0")
      .replace(/(?<=contextLayerHeads\\":\[)[^\]]*/g, "")
      // Where a failed tool's output is kept: the machine's own folder and clock.
      .replace(/(?<=archived\\":\\")[^\\]*/g, "<file>"),
  );

async function turns(input: any) {
  ProviderHealthRegistry.resetInstance();
  Date.now = () => 1_800_000_000_000;
  const project = mkdtempSync(join(tmpdir(), "ag2-"));
  const trace: unknown[] = [];
  for (const file of input.files ?? []) writeFileSync(join(project, file), `class ${file} {}\n`);
  const replies: any[] = [...input.replies];
  // A cancel arrives as the k-th call into a collaborator starts.
  const abort = new AbortController();
  let calls = 0;
  const lines: string[] = [];
  const drain = () => { lines.push(...logs()); };
  logs();
  const point = () => { drain(); if (++calls === input.cancelAt) { trace.push(["cancel"]); abort.abort(); } };
  const answer = (kind: string, system: string, messages: any[], tools: any[]) => {
      point();
      const sent = JSON.parse(JSON.stringify(messages));
      const names = tools.map((t) => t.name);
      const prompt = fnv(system.split(project).join("<project>"));
      // A background run makes a hundred calls and more: their messages are kept as a hash.
      if (input.worker || input.compact) {
        for (const message of sent) { delete message.taskTurn; delete message.systemTurn; }
        const json = JSON.stringify(sent).split(project).join("<project>");
        trace.push([kind, sent.length, fnv(json), names, prompt, json.length]);
      } else trace.push([kind, sent, names, prompt]);
      return replies.shift() ?? { text: "**DONE** nothing left." };
  };
  const respond = (reply: any) => {
      if (reply.throws) throw new Error(reply.throws);
      const toolCalls = reply.calls ?? [];
      return { text: reply.text ?? "", toolCalls, stopReason: toolCalls.length ? "tool_use" : "end_turn", usage };
  };
  const provider: any = {
    name: "mock",
    capabilities: { ...capabilities(), streaming: !!input.streaming },
    chat: async (system: string, messages: any[], tools: any[]) => respond(answer("chat", system, messages, tools)),
  };
  if (input.streaming) {
    provider.chatStream = async (system: string, messages: any[], tools: any[], onChunk: (chunk: string) => void) => {
      const reply = answer("stream", system, messages, tools);
      if (reply.hang) {
        // The pinned clock stands still; the ceiling's 400 ms pass on it as they do on a timer.
        Date.now = () => 1_800_000_000_400;
        return new Promise(() => {});
      }
      const response = respond(reply);
      if (response.text) onChunk(response.text);
      return response;
    };
  }
  // A tool held until another has run finishes out of call order.
  const ran: Record<string, { done: Promise<void>; settle: () => void }> = {};
  const signal = (name: string) => (ran[name] ??= (() => { let settle!: () => void; const done = new Promise<void>((r) => { settle = r; }); return { done, settle }; })());
  const tools = input.tools.map((t: any) => ({
    name: t.name,
    description: `the ${t.name} tool`,
    inputSchema: { type: "object", properties: {} },
    ...(t.readOnly ? { metadata: { readOnly: true } } : {}),
    execute: async (args: unknown) => {
      point();
      trace.push(["tool", t.name, args]);
      if (t.after) await signal(t.after).done;
      trace.push(["ran", t.name]);
      signal(t.name).settle();
      if (t.throws) throw new Error(t.throws);
      return { content: t.content ?? `${t.name} done`, isError: !!t.isError };
    },
  }));
  const channel: any = {
    name: "cli",
    sendText: async (chatId: string, text: string) => { trace.push(["text", chatId, text]); },
    sendMarkdown: async (chatId: string, markdown: string) => { trace.push(["markdown", chatId, markdown]); },
  };
  if (input.confirm !== undefined) {
    channel.requestConfirmation = async (request: any) => {
      trace.push(["confirm", request.question, request.options, request.details ?? null]);
      return input.confirm;
    };
    channel.onMessage = () => {};
  }
  if (input.cannotConfirm) channel.canRequestConfirmation = () => false;
  const stored: unknown[] = [];
  const memoryManager = {
    retrieve: async () => ({ kind: "ok", value: [] }),
    getCachedAnalysis: async () => ({ kind: "ok", value: null }),
    storeConversation: async (chatId: string, summary: string) => { stored.push([chatId, summary]); return { kind: "ok", value: "m" }; },
  };
  // The stores a turn leaves rows in.
  const metrics = new MetricsStorage(join(project, "metrics.db"));
  const learning = new LearningStorage(join(project, "learning.db"));
  if (input.records) {
    metrics.initialize();
    learning.initialize();
  }
  const orchestrator: any = new Orchestrator({
    ...(input.records ? {
      metricsRecorder: new MetricsRecorder(metrics),
      learningPipeline: new LearningPipeline(learning, { enabled: true, batchSize: 1 } as never),
    } : {}),
    providerManager: {
      getProvider: () => provider,
      getProviderByName: () => provider,
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      listAvailable: () => [{ name: "mock", label: "mock", defaultModel: "default" }],
      shutdown: () => {},
    } as never,
    tools,
    channel,
    projectPath: project,
    memoryDbPath: join(project, "memory"),
    memoryManager: memoryManager as never,
    readOnly: false,
    requireConfirmation: !!input.requireConfirmation,
    streamingEnabled: !!input.streaming,
    eventEmitter: { emit: (name: string, p: any) => { drain(); trace.push(["emit", name, p.toolName, p.success, p.output, p.taskRunId ?? null, p.appliedInstinctIds ?? null]); } },
    ...(input.streaming ? { streamInitialTimeoutMs: 400, streamStallTimeoutMs: 400 } : {}),
  } as never);
  orchestrator.setWorkspaceBus({ emit: (name: string, payload: unknown) => { trace.push(["ws", name, JSON.parse(JSON.stringify(payload))]); }, on: () => {}, off: () => {} });
  const send = async (i: number, text: string) => {
    try {
      await orchestrator.handleMessage({ channelType: "cli", chatId: input.chat, userId: "user-1", text, timestamp: new Date() });
      trace.push(["handled", i]);
      // The session file is written behind the turn: the next message waits for it, else
      // two writes of one file would race.
      await Promise.all([...orchestrator.sessionManager.pendingWrites]);
      // Files the turn touched are read and announced behind it too.
      await orchestrator.drainWorkspaceCodeEvents();
    } catch (error) {
      trace.push(["threw", i, String((error as Error).message)]);
    }
    drain();
  };
  if (input.worker) {
    await work(orchestrator, input, trace, abort.signal, point);
    await orchestrator.drainWorkspaceCodeEvents();
  }
  // Sent together, they are answered one after the other.
  else if (input.concurrent) await Promise.all(input.messages.map((text: string, i: number) => send(i, text)));
  else for (const [i, text] of input.messages.entries()) await send(i, text);
  await orchestrator.dispose();
  const sessions = join(project, "memory", "sessions");
  // Turns sent together write one session file twice over, and either write may land last.
  const files = !input.concurrent && existsSync(sessions)
    ? readdirSync(sessions).sort().map((name) => [name, JSON.parse(readFileSync(join(sessions, name), "utf8"))])
    : [];
  let rows: unknown[] = [];
  if (input.records) {
    learning.close();
    metrics.close();
    rows = [["learning.db", "trajectories"], ["metrics.db", "task_metrics"]].map(([file, table]) => {
      const db = new Database(join(project, file!));
      const all = db.prepare(`SELECT * FROM ${table} ORDER BY rowid`).all();
      db.close();
      return all;
    });
  }
  const result = mask({ trace, logs: (drain(), lines), stored, files, ...(input.records ? { rows } : {}) }, project);
  rmSync(project, { recursive: true, force: true });
  return result;
}

/** A background run through the runner, as a task's executor starts one. */
async function work(orchestrator: any, input: any, trace: unknown[], signal: AbortSignal, point: () => void) {
  const runner = selectAgentRunner(orchestrator, "worker");
  try {
    const r = await runner.run(
      { prompt: input.messages[0], chatId: input.chat, channelType: "cli", userId: "user-1", taskRunId: "run-1" } as never,
      { mode: "worker", onEvent: (e: any) => {
        // The port leaves out the acknowledgement race (W7-15): one heartbeat fewer, and the
        // acknowledgement on another turn.
        if (e.type === "heartbeat" || e.type === "intent.ack") return;
        point();
        trace.push(["event", e.type ?? "progress"]);
      }, externalSignal: signal, deliverFinal: () => {} } as never,
    );
    trace.push(["result", r.status, r.finalText, r.reason ?? null, r.touchedFiles, r.toolTrace.map((t: any) => t.toolName)]);
  } catch (error) {
    trace.push(["threw", String((error as Error).message)]);
  }
}

const call = (id: string, name: string, input: object = {}) => ({ id, name, input });
const TOOLS = [{ name: "file_read", content: "class Tower {}", readOnly: true }, { name: "file_write" }, { name: "shell_exec", content: "ok" }, { name: "batch_execute" }, { name: "file_delete" }, { name: "ask_user" }, { name: "show_plan" }];

/** The first call reads: a write is refused while the run is still planning. */
const look = { text: "Looking.", calls: [call("r0", "file_read", { path: "Tower.cs" })] };

const scenarios: Array<[string, any]> = [
  ["plain answer", { messages: ["How many towers are there?"], replies: [{ text: "**DONE** three towers." }] }],
  ["read then answer", {
    messages: ["Look at the tower class"],
    replies: [
      { text: "Reading it.", calls: [call("c1", "file_read", { path: "Tower.cs" })] },
      { text: "**DONE** it is an empty class." },
    ],
  }],
  ["read, write, shell and batch", {
    messages: ["Add a tower to the game"],
    replies: [
      { text: "Plan.", calls: [call("r1", "file_read", { path: "Tower.cs" }), call("r2", "file_read", { path: "Wall.cs" })] },
      { text: "Writing.", calls: [call("w1", "file_write", { path: "Tower.cs", content: "class Tower { int hp; }" })] },
      { text: "Building.", calls: [call("s1", "shell_exec", { command: "dotnet build" })] },
      { text: "Batch.", calls: [call("b1", "batch_execute", { operations: [{ tool: "file_write", input: { path: "Wall.cs", content: "class Wall {}" } }] })] },
      { text: "**DONE** added and built." },
    ],
  }],
  ["a destructive command is reviewed and refused", {
    messages: ["Clean the folder"],
    replies: [
      look,
      { text: "Cleaning.", calls: [call("d1", "shell_exec", { command: "rm -rf /" })] },
      { text: '{"decision":"reject","reason":"too broad"}' },
      { text: "**DONE** I left it." },
    ],
  }],
  ["a write the user refuses", {
    requireConfirmation: true,
    confirm: "No",
    files: ["Tower.cs", "Wall.cs"],
    messages: ["Change the tower"],
    replies: [
      look,
      { text: "Writing.", calls: [call("w1", "file_delete", { path: "Tower.cs" })] },
      { text: "**DONE** nothing changed." },
    ],
  }],
  ["a write the user allows", {
    requireConfirmation: true,
    confirm: "Yes",
    files: ["Tower.cs", "Wall.cs"],
    messages: ["Change the tower"],
    replies: [
      look,
      { text: "Writing.", calls: [call("w1", "file_delete", { path: "Tower.cs" })] },
      { text: "**DONE** changed." },
    ],
  }],
  ["a plan asked for is shown first", {
    messages: ["Show me your plan before you add a tower"],
    replies: [{ text: "1. read the class\n2. add the tower\n3. build" }],
  }],
  ["a plan is shown and approved", {
    confirm: "Approve",
    messages: ["Add a tower"],
    replies: [
      look,
      { text: "", calls: [call("p1", "show_plan", { summary: "Add a tower", steps: ["edit the class", "build"] })] },
      { text: "**DONE** added." },
    ],
  }],
  ["a question is asked", {
    confirm: "Stone",
    messages: ["Add a wall"],
    replies: [
      look,
      { text: "", calls: [call("q1", "ask_user", { question: "Which material?", options: ["Stone", "Wood"], context: "the wall" })] },
      { text: "**DONE** a stone wall." },
    ],
  }],
  ["a plan in self-managed mode is reviewed", {
    messages: ["Add a tower"],
    replies: [
      look,
      { text: "", calls: [call("p1", "show_plan", { summary: "Add a tower", steps: ["edit the class"] }), call("q1", "ask_user", { question: "Proceed?" })] },
      { text: "**DONE** added." },
    ],
  }],
  ["a switch of provider mid turn", {
    messages: ["Add a tower"],
    replies: [
      { text: "", calls: [call("x1", "file_read", { path: "Tower.cs" }), call("x2", "no_such_tool", {})] },
      { throws: "socket hang up" },
      { text: "**DONE** read." },
    ],
  }],
  ["the provider refuses", {
    messages: ["Add a tower"],
    replies: [{ throws: "400 content policy violation" }],
  }],
  ["two messages in one chat", {
    messages: ["How many towers?", "And walls?"],
    replies: [{ text: "**DONE** three." }, { text: "**DONE** three." }, { text: "**DONE** three." }, { text: "**DONE** two." }],
  }],
];

// A chat of its own per case: the log ring is the process's, and the verifier reads it by chat.
const job = {
  worker: true,
  messages: ["Add a tower to the game"],
  replies: [
    look,
    { text: "Writing.", calls: [call("w1", "file_write", { path: "Tower.cs", content: "class Tower {}" })] },
    { text: "**DONE** added." },
  ],
};
scenarios.push(["a background run", job]);
for (let k = 1; k <= 40; k += k < 8 ? 1 : 4) scenarios.push([`a background run cancelled at call ${k}`, { ...job, cancelAt: k }]);

const stream = (world: object) => ({ streaming: true, messages: ["Look at the tower class"], ...world });
scenarios.push(
  ["a stream answers", stream({ replies: [{ text: "**DONE** three towers." }] })],
  ["an empty streamed answer", stream({ replies: [{}, { text: "**DONE** three towers." }] })],
  ["a failing stream falls back", stream({ replies: [{ throws: "socket hang up" }, { text: "**DONE** three towers." }] })],
  ["a refused stream is not retried", stream({ replies: [{ throws: "429 rate limit" }, { text: "**DONE** unused." }] })],
  ["a hung stream ends", stream({ replies: [{ hang: true }, { text: "**DONE** three towers." }] })],
  ["a hard timeout compacts and falls back", stream({
    compact: true,
    tools: [{ name: "file_read", content: "class Tower {}\n".repeat(6000) }],
    replies: [
      { text: "", calls: [call("r1", "file_read", { path: "Tower.cs" })] },
      { text: "", calls: [call("r2", "file_read", { path: "Wall.cs" })] },
      { text: "", calls: [call("r3", "file_read", { path: "Gate.cs" })] },
      { throws: "stream hard-timeout after 600000ms with no output" },
      { text: "**DONE** read all three." },
    ],
  })],
);

scenarios.push(
  ["rows of a turn that used tools", { records: true, messages: ["Look at the tower class"], replies: [look, { text: "**DONE** it is an empty class." }] }],
  ["rows of a plain answer", { records: true, messages: ["How many towers are there?"], replies: [{ text: "**DONE** three." }] }],
  ["rows of a background run", { ...job, records: true }],
);

const reads = [
  { name: "slow_read", readOnly: true, after: "fast_read" },
  { name: "fast_read", readOnly: true },
  { name: "bad_read", readOnly: true, throws: "disk gone" },
];
scenarios.push(
  ["parallel reads finish out of order", { tools: reads, messages: ["Look around"], replies: [
    { text: "", calls: [call("s1", "slow_read"), call("f1", "fast_read")] }, { text: "**DONE** looked." }] }],
  ["one parallel read fails while another waits", { tools: reads, messages: ["Look around"], replies: [
    { text: "", calls: [call("s1", "slow_read"), call("b1", "bad_read"), call("f1", "fast_read")] }, { text: "**DONE** looked." }] }],
  ["a plan the user asked for is approved", { requireConfirmation: true, confirm: "Approve", messages: ["Show me your plan before you add a tower"], replies: [
    look, { text: "", calls: [call("p1", "show_plan", { summary: "Add a tower", steps: ["edit the class", "build"] })] }, { text: "**DONE** added." }] }],
  ["a plan the user asked for is rejected", { requireConfirmation: true, confirm: "Reject", messages: ["Show me your plan before you add a tower"], replies: [
    look, { text: "", calls: [call("p1", "show_plan", { summary: "Add a tower", steps: ["edit the class", "build"] })] }, { text: "**DONE** nothing." }] }],
  ["a background run shows a plan and asks", { ...job, replies: [
    look, { text: "", calls: [call("p1", "show_plan", { summary: "Add", steps: ["edit"] }), call("q1", "ask_user", { question: "Proceed?", options: ["Yes", "No"] })] }, { text: "**DONE** added." }] }],
  ["a delete the chat cannot be asked about", { requireConfirmation: true, confirm: "Yes", cannotConfirm: true, files: ["Tower.cs"], messages: ["Change the tower"], replies: [
    look, { text: "", calls: [call("w1", "file_delete", { path: "Tower.cs" })] }, { text: "**DONE** nothing changed." }] }],
  ["two messages sent together", { concurrent: true, messages: ["How many towers?", "And walls?"], replies: [
    { text: "**DONE** three." }, { text: "**DONE** three." }] }],
);

// A hung stream leaves nothing that would keep the process alive: the ceiling's timer does not.
setInterval(() => {}, 1000);

for (const [i, [name, world]] of scenarios.entries()) {
  const input = { chat: `chat-${i + 1}`, tools: TOOLS, ...world };
  await rec.caseAsync(name, "turns", input, () => turns(input));
}
rec.write();
process.exit(0);
