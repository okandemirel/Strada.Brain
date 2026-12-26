// Records the session manager and the memory refresher with every collaborator call, log line and
// session file in the order they happened. `$D` stands for the sessions folder, `$T` for a time.
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { SessionManager } from "../../../../src/agents/orchestrator-session-manager.js";
import { MemoryRefresher } from "../../../../src/agents/memory-refresher.js";

const record = recorder("sb-session/scenarios");
const rnd = random(Number(process.env.SB_SEED ?? 77));
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => rnd() < p;

// The clock starts at the recording's own time, as file times do, and moves only by `pass`.
const started = Date.now();
let now = started;
// `new Date()` reads the system clock without asking `Date.now`: both are moved.
const SystemDate = Date;
globalThis.Date = class extends SystemDate {
  constructor(...args: any[]) {
    super(...((args.length === 0 ? [now] : args) as [number]));
  }
  static override now(): number {
    return now;
  }
} as DateConstructor;

let log: unknown[] = [];
createLogger("debug", `${process.env.TMPDIR}/strada.log`);
const logger = getLogger() as any;
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta?: unknown) => log.push(["log", level, message, meta ?? null]);
}

const CHATS = ["chat-1", "Chat/../2", "😀x", "ü space", "t_3"];
const TEXTS = ["hello", "build the level", "done", "OK.", "漢字 😀", "", "line\n\nline", "x".repeat(300), "decided to use a pool"];

async function settle(): Promise<void> {
  for (let i = 0; i < 50; i += 1) await new Promise((resolve) => setImmediate(resolve));
}

async function manage(steps: any[], options: { memory: boolean; summarizer: boolean }): Promise<unknown> {
  const dir = mkdtempSync(join(tmpdir(), "sb-session-"));
  log = [];
  now = started;
  const mask = (text: string) =>
    text.replaceAll(dir, "$D").replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "$T");
  let outcome = "ok";
  const manager = new SessionManager({
    channel: {
      sendText: async (chat: string, text: string) => void log.push(["sendText", chat, text]),
      sendMarkdown: async (chat: string, text: string) => void log.push(["sendMarkdown", chat, text]),
    } as any,
    interactionPolicy: { get: () => undefined } as any,
    activeGoalTrees: new Map(),
    pendingResumeTrees: new Map(),
    sessionsDir: join(dir, "sessions"),
    memoryManager: options.memory
      ? ({
          storeConversation: async (chat: string, summary: string, opts: any) => {
            log.push(["store", chat, summary, opts?.userMessage ?? null, opts?.assistantMessage ?? null, opts?.userId ?? null]);
            if (outcome === "throw") throw new Error("store exploded");
            return outcome === "err" ? { kind: "err", error: new RangeError("full") } : { kind: "ok", value: "id" };
          },
        } as any)
      : undefined,
    sessionSummarizer: options.summarizer
      ? ({ summarizeAndUpdateProfile: async (id: string, messages: unknown[]) => void log.push(["summarize", id, (messages as any[]).map((m) => m.role)]) } as any)
      : undefined,
  });
  const file = (name: string) => join(dir, "sessions", name);
  try {
    for (const step of steps) {
      const [op, chat] = step as [string, string];
      const session = () => manager.getOrCreateSession(chat);
      if (op === "user") manager.appendVisibleUserMessage(session(), step[2]);
      else if (op === "assistant") manager.appendVisibleAssistantMessage(session(), step[2]);
      else if (op === "text") await manager.sendVisibleAssistantText(chat, session(), step[2]);
      else if (op === "markdown") await manager.sendVisibleAssistantMarkdown(chat, session(), step[2]);
      else if (op === "notice") await manager.sendVisibleAssistantNotice(chat, session(), step[2]);
      else if (op === "persist") {
        const held = session();
        held.memoryOwnerId = step[4] ?? undefined;
        await manager.persistSessionToMemory(chat, held.messages, step[2]);
      } else if (op === "outcome") outcome = chat;
      else if (op === "pass") now += step[1] as unknown as number;
      else if (op === "cleanup") log.push(["expired", manager.cleanupSessions(step[1] as unknown as number)]);
      else if (op === "open") log.push(["opened", [...session().messages]]);
      else if (op === "put") {
        if (existsSync(join(dir, "sessions"))) writeFileSync(file(chat), step[2]);
      } else if (op === "age" && existsSync(file(chat))) {
        const then = new Date(Date.now() - (step[2] as number));
        utimesSync(file(chat), then, then);
      } else if (op === "sweep") manager.cleanupStaleSessions();
      else if (op === "reopen") {
        const held = (manager as any).sessions as Map<string, unknown>;
        held.delete(chat);
        log.push(["restored", [...manager.getOrCreateSession(chat).messages]]);
      }
      await manager.dispose();
      await settle();
    }
    await manager.dispose();
    await settle();
    const files = existsSync(join(dir, "sessions"))
      ? readdirSync(join(dir, "sessions")).sort().map((name) => [name, readFileSync(file(name), "utf8")])
      : null;
    return mask(JSON.stringify({ log, files }));
  } catch (error) {
    if (process.env.SB_DEBUG) console.error(error);
    throw error;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const step = (): unknown[] => {
  const chat = pick(CHATS.slice(0, 3 + int(3)));
  const kind = int(20);
  if (kind < 4) return ["user", chat, pick(TEXTS)];
  if (kind < 6) return ["assistant", chat, pick(TEXTS)];
  if (kind === 6) return [pick(["text", "markdown"]), chat, pick(TEXTS)];
  if (kind === 7) return ["notice", chat, pick(TEXTS)];
  if (kind < 11) return ["persist", chat, chance(0.5), null, pick([null, "", "person-1"])];
  if (kind === 11) return ["outcome", pick(["ok", "err", "throw"])];
  if (kind === 12) return ["pass", pick([1, 4999, 5000, 7_200_000, 90_000_000])];
  if (kind === 13) return ["cleanup", pick([0, 3_600_000])];
  if (kind === 14) return ["open", chat];
  if (kind === 15) return ["reopen", chat];
  if (kind === 16)
    return ["put", `${chat.replace(/[^a-zA-Z0-9_-]/g, "_")}.json`, pick(["not json", "{}", '{"lastActivity":1,"messages":[]}', '{"messages":[{"role":"user","content":"from disk"}]}', "x".repeat(530_000)])];
  if (kind === 17) return ["age", `${chat.replace(/[^a-zA-Z0-9_-]/g, "_")}.json`, pick([1000, 90_000_000])];
  return ["sweep"];
};

for (let i = 0; i < 120; i += 1) {
  const options = { memory: chance(0.85), summarizer: chance(0.5) };
  const steps = Array.from({ length: 3 + int(14) }, step);
  // Long files are written once: a case keeps their length only.
  const input = steps.map((s) => (typeof s[2] === "string" && s[2].length > 1000 ? [s[0], s[1], { repeat: s[2].length }] : s));
  await record.caseAsync(`manager ${i}`, "manager", { options, steps: input }, () => manage(steps, options));
}

// The refresher: what it asks of whom, in which order.
async function refresh(script: any): Promise<unknown> {
  log = [];
  let turn = 0;
  const next = () => script.answers[turn++ % script.answers.length];
  const failing = (answer: string, what: string) => {
    if (answer === "throw") throw new Error(`${what} failed`);
  };
  const refresher = new MemoryRefresher(script.config, {
    chatId: script.chatId ?? undefined,
    userId: script.userId ?? undefined,
    memoryManager: {
      retrieve: async (o: any) => {
        log.push(["retrieve", o.query, o.limit, o.minScore, o.scope?.userId ?? null, o.scope?.chatId ?? null, o.scope?.projectId ?? null]);
        failing(next(), "memory");
        return { kind: "ok", value: [] };
      },
    } as any,
    ragPipeline: {
      search: async (query: string, o: any) => {
        log.push(["search", query, o.topK, o.minScore]);
        failing(next(), "rag");
        return [];
      },
      formatContext: () => "",
    } as any,
    instinctRetriever: {
      getInsightsForTask: async (query: string, _: unknown, user: string) => {
        log.push(["insights", query, user ?? null]);
        const answer = next();
        failing(answer, "insights");
        return { insights: [answer, `${answer} too`], matchedInstinctIds: ["i-1"] };
      },
    } as any,
    embeddingProvider: {
      embed: async (texts: string[]) => {
        log.push(["embed", texts]);
        const answer = next();
        failing(answer, "embed");
        return { embeddings: [answer === "ok" ? [1, 0] : answer === "far" ? [0, 1] : answer === "long" ? [1, 0, 0] : []] };
      },
    } as any,
    eventBus: { emit: (name: string, payload: unknown) => void log.push(["emit", name, payload]) } as any,
  });
  for (const call of script.calls) {
    if (call[0] === "should") log.push(["answer", await refresher.shouldRefresh(call[1], call[2], call[3])]);
    else log.push(["answer", await refresher.refresh(call[1], call[2], call[3] ?? undefined, call[4] ?? undefined, call[5] ?? undefined, call[6] ?? undefined)]);
    await settle();
  }
  return JSON.stringify(log).replace(/(timestamp\\?":)\d+/g, "$10");
}
const word = () => pick(["jump", "pool", "漢字", "a\nb", "s1\r\u001b"]);
for (let i = 0; i < 120; i += 1) {
  const script = {
    config: { enabled: chance(0.95), interval: pick([1, 3, 5]), topicShiftEnabled: chance(0.8), topicShiftThreshold: pick([0, 0.4]), maxReRetrievals: pick([0, 1, 3, 10]), timeoutMs: 5000, memoryLimit: 3, ragTopK: 6 },
    chatId: pick([null, "", "chat-9"]),
    userId: pick([null, "person-1"]),
    answers: Array.from({ length: 8 }, () => pick(["ok", "ok", "far", "long", "empty", "throw"])),
    calls: Array.from({ length: 1 + int(8) }, (_, n) =>
      chance(0.5)
        ? ["should", n + int(4), word(), pick(["s-1", "s\n\u001b2", ""])]
        : ["refresh", word(), pick(["s-1", ""]), pick([null, "periodic", "topic_shift"]), pick([null, n, 7]), pick([null, 0.5]), pick([null, "", "chat-2"])]),
  };
  await record.caseAsync(`refresher ${i}`, "refresher", script, () => refresh(script));
}

record.write();
