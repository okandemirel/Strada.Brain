// The world a recorded turn runs in: a scripted provider, tools and channel around handleMessage.
// A case records what reaches the channel, what each provider call was sent, which tools ran,
// what memory was given and the session file.
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";
import { selectAgentRunner } from "../../../../src/agent-core/runner/runner-factory.js";
import Database from "better-sqlite3";
import { MetricsRecorder } from "../../../../src/metrics/metrics-recorder.js";
import { MetricsStorage } from "../../../../src/metrics/metrics-storage.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { LearningPipeline } from "../../../../src/learning/pipeline/learning-pipeline.js";
import { RateLimiter } from "../../../../src/security/rate-limiter.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";

createLogger("debug", join(tmpdir(), "ag2-turn.log"));
pin({ now: 1_800_000_000_000, seed: 8 });

const fnv = (text: string) => {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193) >>> 0;
  return h;
};

const capabilities = () => ({ maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true });
const MISSING = {
  coreInstalled: false, corePath: null, modulesInstalled: false, modulesPath: null,
  mcpInstalled: false, mcpPath: null, mcpVersion: null, warnings: [],
};

/** Counts microtasks from now on; it stops after 500, so that the event loop goes on. */
export function ticker(): () => number {
  let ticks = 0;
  void (async () => { while (ticks < 500) { await null; ticks++; } })();
  return () => ticks;
}

const usage = { inputTokens: 12, outputTokens: 5, totalTokens: 17 };

let last: unknown;
/** The log lines since the last call. */
export function logs(): string[] {
  const all = getLogRingBuffer();
  const from = last === undefined ? 0 : all.lastIndexOf(last as any) + 1;
  if (last !== undefined && from === 0) throw new Error("the log ring lost the last line read");
  const fresh = all.slice(from);
  if (all.length > 0) last = all[all.length - 1];
  return fresh.map((e) => `${e.level}|${e.message}|${JSON.stringify(e.meta ?? {})}`);
}

/** As it stands in a text, in JSON and in JSON inside JSON: Windows' separator is escaped there. */
const spellings = (path: string): string[] => {
  const escaped = (s: string) => JSON.stringify(s).slice(1, -1);
  return [escaped(escaped(path)), escaped(path), path];
};
export const named = (text: string, project: string): string =>
  spellings(project).reduce((out, spelling) => out.split(spelling).join("<project>"), text);

/** Ids, instants and the run's folder differ from run to run. */
export const mask = (value: unknown, project: string): unknown =>
  JSON.parse(
    named(JSON.stringify(value), project)
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g, "<date>")
      .replace(/(?<![\d.])1[6-9]\d{11}(?![\d.])/g, "0")
      // A count of characters follows the length of the run's folder.
      .replace(/(?<=Chars\\":)\d+/g, "0")
      .replace(/(?<=contextLayerHeads\\":\[)[^\]]*/g, "")
      // Where a failed tool's output is kept: the machine's own folder and clock.
      .replace(/(?<=archived\\":\\")(?:(?:<project>|[A-Za-z]:)\\+[^"]*?(?=\\*")|[^\\]*)/g, "<file>"),
  );

export async function turns(input: any) {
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
  // The first message sent stays under way until this call; the next one tells the ticks since.
  let release = () => {};
  const held = new Promise<void>((resolve) => { release = resolve; });
  let since: (() => number) | undefined;
  let sends = 0;
  const point = () => {
    drain();
    if (++calls === input.cancelAt) { trace.push(["cancel"]); abort.abort(); }
    if (calls === input.holdSendUntil) { since = ticker(); release(); }
  };
  const answer = (kind: string, system: string, messages: any[], tools: any[]) => {
      point();
      const sent = JSON.parse(JSON.stringify(messages));
      const names = tools.map((t) => t.name);
      const prompt = fnv(named(system, project));
      // A background run makes a hundred calls and more: their messages are kept as a hash.
      if (input.worker || input.compact) {
        for (const message of sent) { delete message.taskTurn; delete message.systemTurn; }
        const json = named(JSON.stringify(sent), project);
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
    ...(t.readOnly ? { metadata: { isReadOnly: true } } : {}),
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
    sendMarkdown: async (chatId: string, markdown: string) => {
      trace.push(["markdown", chatId, markdown]);
      if (!input.holdSendUntil) return;
      sends++;
      if (sends === 1) await held;
      if (sends === 2) trace.push(["ticks", since?.() ?? null]);
    },
  };
  const answers: string[] = Array.isArray(input.confirm) ? [...input.confirm] : [];
  if (input.confirm !== undefined) {
    channel.requestConfirmation = async (request: any) => {
      trace.push(["confirm", request.question, request.options, request.details ?? null]);
      return answers.shift() ?? (Array.isArray(input.confirm) ? "No" : input.confirm);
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
    ...(input.depsMissing ? { stradaDeps: MISSING } : {}),
    ...(input.messagesPerMinute ? { rateLimiter: new RateLimiter({ messagesPerMinute: input.messagesPerMinute }) } : {}),
    eventEmitter: { emit: (name: string, p: any) => { drain(); trace.push(["emit", name, p.toolName, p.success, p.output, p.taskRunId ?? null, p.appliedInstinctIds ?? null]); } },
    ...(input.streaming ? { streamInitialTimeoutMs: 400, streamStallTimeoutMs: 400 } : {}),
  } as never);
  orchestrator.setWorkspaceBus({ emit: (name: string, payload: unknown) => { trace.push(["ws", name, JSON.parse(JSON.stringify(payload))]); }, on: () => {}, off: () => {} });
  // The question about the modules is open, as a finished install of the core leaves it.
  if (input.modulesAsked) (orchestrator as any).pendingModulesPrompt.add(`${input.chat}\u0000user-1`);
  // A message is its text, or its text with the chat and the person it comes from.
  const send = async (i: number, message: any) => {
    const { text, chat = input.chat, user = "user-1" } = typeof message === "string" ? { text: message } : message;
    const ticks = ticker();
    try {
      await orchestrator.handleMessage({ channelType: "cli", chatId: chat, userId: user, text, timestamp: new Date() });
      trace.push(input.ticks ? ["handled", i, ticks()] : ["handled", i]);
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
  else if (input.concurrent) await Promise.all(input.messages.map((message: any, i: number) => send(i, message)));
  else for (const [i, message] of input.messages.entries()) await send(i, message);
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

export const call = (id: string, name: string, input: object = {}) => ({ id, name, input });
export const TOOLS = [{ name: "file_read", content: "class Tower {}", readOnly: true }, { name: "file_write" }, { name: "shell_exec", content: "ok" }, { name: "batch_execute" }, { name: "file_delete" }, { name: "ask_user" }, { name: "show_plan" }];

/** The first call reads: a write is refused while the run is still planning. */
export const look = { text: "Looking.", calls: [call("r0", "file_read", { path: "Tower.cs" })] };
