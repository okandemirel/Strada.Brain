// Records what the other scenarios leave out: resume trees, goal trees and locks around eviction
// and cleanup, collaborators that throw, folders that cannot be written, retrieval with entries
// and a timeout, and how many microtasks each async call takes to settle.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { SessionManager } from "../../../../src/agents/orchestrator-session-manager.js";
import { MemoryRefresher } from "../../../../src/agents/memory-refresher.js";

const record = recorder("sb-session/life");
const rnd = random(Number(process.env.SB_SEED ?? 99));
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => rnd() < p;
const NOW = Date.now();
// `new Date()` reads the system clock without asking `Date.now`: both stand still.
const SystemDate = Date;
globalThis.Date = class extends SystemDate {
  constructor(...args: any[]) {
    super(...((args.length === 0 ? [NOW] : args) as [number]));
  }
  static override now(): number {
    return NOW;
  }
} as DateConstructor;

let log: unknown[] = [];
createLogger("debug", `${process.env.TMPDIR}/strada.log`);
const logger = getLogger() as any;
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta?: unknown) => log.push(["log", level, message, meta ?? null]);
}
async function settle(): Promise<void> {
  for (let i = 0; i < 30; i += 1) await new Promise((resolve) => setImmediate(resolve));
}
/** How many awaits of a settled promise pass before `promise` has run a reaction. */
async function ticks(promise: Promise<unknown>): Promise<number> {
  let done = false;
  const mark = () => void (done = true);
  promise.then(mark, mark);
  let count = 0;
  while (!done && count < 100) {
    await null;
    count += 1;
  }
  return count;
}
const failure = (name: string, message: string) => Object.assign(new Error(message), { name });

async function life(given: any): Promise<unknown> {
  const dir = mkdtempSync(join(tmpdir(), "sb-session-"));
  log = [];
  const { options, steps } = given;
  // "file": the folder's name is taken by a file; "under": its parent is one.
  if (options.folder === "file" || options.folder === "under") writeFileSync(join(dir, "s"), "x");
  if (options.folder === "made") mkdirSync(join(dir, "s"));
  const sessionsDir = options.folder === "none" ? undefined : join(dir, "s", ...(options.folder === "under" ? ["t"] : []));
  const trees = new Map<string, any>();
  const pending = new Map<string, any[]>();
  let gate: any;
  let fail: string | null = null;
  let stored: any = null;
  const sent = async (...args: unknown[]) => {
    log.push(args);
    if (fail) throw new Error(fail);
  };
  const manager = new SessionManager({
    channel: {
      sendText: (chat: string, text: string) => sent("sendText", chat, text),
      sendMarkdown: (chat: string, text: string, o?: any) => sent("sendMarkdown", chat, text, o?.responseAttribution?.instinctIds ?? null),
      ...(options.pill ? { sendSystemMessage: (chat: string, text: string) => sent("sendSystemMessage", chat, text) } : {}),
    } as any,
    interactionPolicy: { get: () => gate } as any,
    activeGoalTrees: trees,
    pendingResumeTrees: pending,
    sessionsDir,
    memoryManager: options.memory
      ? ({
          storeConversation: async (chat: string, summary: string, o: any) => {
            log.push(["store", chat, summary, o.userMessage ?? null, o.assistantMessage ?? null, o.userId ?? null]);
            if (stored?.throws) throw failure(stored.throws[0], stored.throws[1]);
            return stored?.err ? { kind: "err", error: failure(stored.err[0], stored.err[1]) } : { kind: "ok", value: "id" };
          },
        } as any)
      : undefined,
    sessionSummarizer: options.summarizer
      ? ({
          summarizeAndUpdateProfile: async (id: string, messages: any[]) => {
            log.push(["summarize", id, messages.length]);
            if (fail) throw new Error(fail);
          },
        } as any)
      : undefined,
    taskExecutionStore: options.execution
      ? ({
          updateExecutionSnapshot: (scope: string) => {
            log.push(["snapshot", scope]);
            if (fail) throw new Error(fail);
          },
        } as any)
      : undefined,
  } as any);
  const thrown = (error: any) => ["threw", String(error?.name), String(error?.message)];
  const held = (chat: string) => manager.getOrCreateSession(chat);
  try {
    for (const step of steps) {
      const [op, a, b, c] = step;
      try {
        if (op === "session") {
          const session = held(a) as any;
          if ("messages" in b) session.messages = b.messages;
          if ("visible" in b) session.visibleMessages = b.visible ?? undefined;
          if ("scope" in b) session.conversationScope = b.scope;
          if ("profile" in b) session.profileKey = b.profile;
          if ("owner" in b) session.memoryOwnerId = b.owner ?? undefined;
          if ("idle" in b) session.lastActivity = new Date(b.idle === null ? NaN : NOW - b.idle);
        } else if (op === "fill") for (let i = 0; i < a; i += 1) held(`f-${i}`);
        else if (op === "lock") manager.sessionLocks.set(a, Promise.resolve());
        else if (op === "unlock") manager.sessionLocks.delete(a);
        else if (op === "goal") trees.set(a, { rootId: a });
        else if (op === "pend") pending.set(a, b.map(([rootId, sessionId]: string[]) => ({ rootId, sessionId })));
        else if (op === "restore") manager.restorePendingResumeTrees(a, b.map(([rootId, sessionId]: string[]) => ({ rootId, sessionId })));
        else if (op === "take") log.push(["took", manager.takePendingResumeTrees(a, b).map((t: any) => [t.rootId, t.sessionId])]);
        else if (op === "cleanup") log.push(["expired", manager.cleanupSessions(a ?? undefined)]);
        else if (op === "fail") fail = a;
        else if (op === "stored") stored = a;
        else if (op === "gate") {
          gate = a ?? undefined;
          log.push(["plan", manager.getPendingPlanReviewVisibleText("c")]);
        } else if (op === "boundary") log.push(["boundary", manager.formatBoundaryVisibleText({ kind: a, reason: "r", visibleText: b ?? undefined } as any) ?? null]);
        else if (op === "execution") manager.persistExecutionMemory(a, { snapshot: () => ({ learnedInsights: [] }) } as any);
        else if (op === "drop") void manager.persistSessionToMemory(a, held(a).messages, true).catch(() => undefined);
        else if (op === "last") log.push(["last", manager.extractLastUserContent(held(a)) ?? null, manager.extractLastUserMessage(held(a))]);
        else {
          let promise: Promise<unknown>;
          const session = held(a);
          if (op === "persist") promise = manager.persistSessionToMemory(a, session.messages, b, undefined, c === null ? undefined : { userId: c.userId ?? undefined });
          else if (op === "text") promise = manager.sendVisibleAssistantText(a, session, b);
          else if (op === "notice") promise = manager.sendVisibleAssistantNotice(a, session, b);
          else promise = manager.sendVisibleAssistantMarkdown(a, session, b, c === null ? undefined : { footer: c, responseAttribution: { instinctIds: ["i-1"], warnedRules: [] } });
          const outcome = promise.then(() => "ok", thrown);
          if (sessionsDir === undefined) log.push(["ticks", op, await ticks(promise), await outcome]);
          else {
            // What a file takes is the disk's affair: its log lines come first.
            const ended = await outcome;
            await manager.dispose();
            log.push(["ended", op, ended]);
          }
        }
      } catch (error) {
        log.push(["call", ...thrown(error)]);
      }
      const disposed = manager.dispose();
      // With files on the way the count follows the disk.
      if (sessionsDir === undefined) log.push(["disposed", await ticks(disposed)]);
      await disposed;
      await settle();
      const keys = [...manager.sessions.keys()];
      log.push(["state", keys.length > 6 ? [keys.length, keys[0], keys[1], keys.at(-1)] : keys, [...trees.keys()], [...pending].map(([k, v]) => [k, v.map((t) => [t.rootId, t.sessionId])]), [...manager.persistTimeMap.keys()]]);
    }
    return JSON.stringify(log).replaceAll(dir, "$D").replace(/\.json\.[^'"\\]*\.tmp/g, ".json.$R.tmp");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const TEXTS = ["hello", "", " \u00a0 ", "漢字 😀", "\ud83dhalf", "x".repeat(499) + "😀", "[System: The AI provider (k) failed", "<!-- strada:recall r#1 -->\nheld\n<!-- /strada:recall r#1 -->", "words\n\n<!-- strada:recall r#1 -->\ncut"];
const turn = (): any =>
  pick<() => any>([
    () => ({ role: "user", content: pick(TEXTS) }),
    () => ({ role: "assistant", content: pick(TEXTS) }),
    () => ({ role: "user", content: [{ type: "text", text: pick(TEXTS) }, { type: "text", text: pick(TEXTS) }] }),
    () => ({ role: "user", content: [{ type: "tool_result", tool_use_id: "t", content: "r" }, { type: "text", text: "gate" }] }),
    () => ({ role: "user", content: "gate", systemTurn: true }),
    () => ({ role: "user", content: null }),
    () => ({ role: "assistant", content: [{ type: "text", text: "" }, { type: "tool_use", id: "t", name: "n", input: {} }] }),
    () => ({ role: "user", content: [{ type: "text" }] }),
  ])();
const turns = () => Array.from({ length: int(14) }, turn);
const CHATS = ["c-1", "c-2", "c-3"];
const treeList = () => Array.from({ length: int(4) }, () => [pick(["r1", "r2", "r3"]), pick(["old", "new"])]);
const error = () => [pick(["Error", "TypeError", ""]), pick(["it broke", ""])];
const step = (): unknown[] => {
  const chat = pick(CHATS);
  const kind = int(22);
  if (kind > 19) return ["drop", chat];
  if (kind < 5) {
    const s: any = { messages: turns() };
    if (chance(0.8)) s.visible = chance(0.1) ? null : turns();
    if (chance(0.5)) s.scope = pick(["scope-1", "c-2", null, 5, ""]);
    if (chance(0.5)) s.profile = pick(["profile-1", null, ""]);
    if (chance(0.4)) s.owner = pick(["person-1", "", null]);
    if (chance(0.7)) s.idle = pick([0, 3_600_000, 3_600_001, 90_000_000, null, -5]);
    return ["session", chat, s];
  }
  if (kind === 5) return ["cleanup", pick([null, 0, 3_600_000, -10])];
  if (kind === 6) return [pick(["lock", "unlock"]), chat];
  if (kind === 7) return ["goal", pick([...CHATS, "scope-1", "5", ""])];
  if (kind === 8) return ["pend", pick(CHATS), treeList()];
  if (kind === 9) return ["restore", pick(CHATS), treeList()];
  if (kind === 10) return ["take", pick(CHATS), chat];
  if (kind === 11) return ["fail", pick([null, null, "refused"])];
  if (kind === 12) return ["stored", pick([null, { err: error() }, { throws: error() }])];
  if (kind === 13) return ["gate", pick([null, { kind: "other", planText: "p" }, { kind: "plan-review-required" }, { kind: "plan-review-required", planText: pick(TEXTS) }])];
  if (kind === 14) return ["boundary", pick(["plan_review", "final_answer", "blocked"]), pick([null, ...TEXTS])];
  if (kind === 15) return ["execution", "scope-1"];
  if (kind === 16) return ["last", chat];
  if (kind === 17) return ["persist", chat, chance(0.7), pick([null, {}, { userId: "person-2" }, { userId: "" }])];
  return pick([["text", chat, pick(TEXTS)], ["notice", chat, pick(TEXTS)], ["markdown", chat, pick(TEXTS), pick([null, "", "Learned: careful"])]]);
};
const more = process.env.SB_SEED === undefined ? 1 : 6;
for (let i = 0; i < 80 * more; i += 1) {
  const options = { folder: pick(["none", "none", "made", "file", "under", "new"]), pill: chance(0.5), memory: chance(0.8), summarizer: chance(0.5), execution: chance(0.8) };
  const steps = Array.from({ length: 3 + int(12) }, step);
  if (chance(0.15)) steps.splice(int(steps.length), 0, ["fill", 99 + int(3)], ["goal", "f-0"]);
  const input = JSON.stringify({ options, steps });
  await record.caseAsync(`life ${i}`, "life", JSON.parse(input), () => life(JSON.parse(input)));
}

// How an error without a name or a message is logged.
const said = { messages: [{ role: "user", content: "hello" }, { role: "assistant", content: "hi" }, { role: "user", content: "go on" }] };
const named = [["Error", "it broke"], ["Error", ""], ["", "it broke"], ["", ""]];
const errors = {
  options: { folder: "none", pill: false, memory: true, summarizer: false, execution: false },
  steps: [["session", "c-1", said], ...named.flatMap((one) => [{ err: one }, { throws: one }].flatMap((answer) => [["stored", answer], ["persist", "c-1", true, null]]))],
};
await record.caseAsync("life errors", "life", errors, () => life(errors));

// ── The refresher with something to find ─────────────────────────────────────
async function retrieval(script: any): Promise<unknown> {
  log = [];
  const spend = async (answer: any) => {
    for (let i = 0; i < (answer.ticks ?? 0); i += 1) await null;
    if (answer.wait) await new Promise((resolve) => setTimeout(resolve, answer.wait));
    if (answer.throws !== undefined) throw new Error(answer.throws);
  };
  let at = 0;
  const round = () => script.rounds[at];
  const rag: any = {
    search: async () => {
      const answer = round().rag;
      await spend(answer);
      return answer.found.map((content: string, n: number) => ({ chunk: { content, id: `${n}` }, finalScore: 1 }));
    },
    formatContext: (found: any[]) => {
      if (script.format === "throws") throw new Error("no format");
      return `ctx(${found.map((r) => r.chunk.content).join("|")})`;
    },
  };
  if (script.format === "spans") {
    // It shows the first two, the second cut.
    rag.formatContextWithSpans = (found: any[]) => {
      const included = found.slice(0, 2).map((r, n) => (n === 0 ? r : { ...r, chunk: { ...r.chunk, content: r.chunk.content.slice(0, 2) } }));
      return { text: `spans(${included.map((r) => r.chunk.content).join("|")})`, included: script.shows ? included : [], dropped: found.slice(2) };
    };
  }
  const refresher = new MemoryRefresher(script.config, {
    memoryManager: script.has.includes("memory")
      ? ({
          retrieve: async (o: any) => {
            log.push(["scope", o.scope ?? null]);
            const answer = round().memory;
            await spend(answer);
            if (answer.err) return { kind: "err", error: new Error("no") };
            return { kind: "ok", value: answer.found.map((content: string) => ({ entry: { content }, score: 1 })) };
          },
        } as any)
      : undefined,
    ragPipeline: script.has.includes("rag") ? rag : undefined,
    instinctRetriever: script.has.includes("insights")
      ? ({
          getInsightsForTask: async (_: string, __: unknown, user?: string) => {
            log.push(["user", user ?? null]);
            const answer = round().insights;
            await spend(answer);
            return { insights: answer.found, matchedInstinctIds: answer.ids };
          },
        } as any)
      : undefined,
    eventBus: { emit: (name: string, e: any) => void log.push([name, e.reason ?? null, e.newMemoryCount ?? null, e.newRagCount ?? null, e.newInsightCount ?? null, e.retrievalNumber ?? null, e.cosineDistance ?? null]) } as any,
    ...script.identity,
  });
  refresher.seedContentHashes(script.seeds);
  for (at = 0; at < script.rounds.length; at += 1) {
    const { call } = round();
    const promise = refresher.refresh("q", "s", call.reason, call.iteration, call.distance ?? undefined, call.chat ?? undefined);
    const count = await ticks(promise);
    const { durationMs: _, ...result } = await promise;
    log.push([count, result]);
    // What lost the race goes on, and must change nothing.
    await new Promise((resolve) => setTimeout(resolve, 60));
    log.push(["next", await refresher.shouldRefresh(call.iteration + 1, "c", "s")]);
  }
  return JSON.stringify(log);
}
const FOUND = ["wall", "door 漢字", "", "\ud83d", "\ufffd", "a\n---\nb", "wa"];
const found = () => Array.from({ length: int(5) }, () => pick(FOUND));
const answer = (extra: object = {}) => ({ found: found(), ...(chance(0.4) ? { ticks: int(6) } : {}), ...(chance(0.08) ? { throws: "down" } : {}), ...(chance(0.1) ? { wait: 40 } : {}), ...extra });
for (let i = 0; i < 40 * more; i += 1) {
  const script = {
    config: { enabled: true, interval: pick([2, 4]), topicShiftEnabled: false, topicShiftThreshold: 0.3, maxReRetrievals: pick([2, 9]), timeoutMs: 15, memoryLimit: 3, ragTopK: 6 },
    has: ["memory", "rag", "insights"].filter(() => chance(0.8)),
    identity: pick([{}, { userId: "person-1" }, { userId: "", chatId: "", projectId: "" }, { userId: "person-1", chatId: "c-9", projectId: "p" }]),
    format: pick(["plain", "spans", "spans", "throws"]),
    shows: chance(0.85),
    seeds: found(),
    rounds: Array.from({ length: 1 + int(3) }, (_, n) => ({
      call: { reason: pick(["periodic", "topic_shift"]), iteration: n * 2, distance: pick([null, 0.7]), chat: pick([null, "", "c-1"]) },
      memory: answer(chance(0.1) ? { err: true } : {}),
      rag: answer(),
      insights: answer({ ids: ["i-1", "i-2", "i-3"].slice(0, int(4)) }),
    })),
  };
  const input = JSON.stringify(script);
  await record.caseAsync(`retrieval ${i}`, "retrieval", JSON.parse(input), () => retrieval(JSON.parse(input)));
}

// ── The topic shift: what the embedding answers and how long it takes ───────
async function shift(script: any): Promise<unknown> {
  log = [];
  let at = 0;
  const refresher = new MemoryRefresher({ ...script.config }, {
    embeddingProvider: {
      embed: async (texts: string[]) => {
        log.push(["embed", texts]);
        const answer = script.answers[at];
        for (let i = 0; i < answer.ticks; i += 1) await null;
        if (answer.throws) throw new Error(answer.throws);
        return { embeddings: answer.embeddings };
      },
    } as any,
  });
  for (at = 0; at < script.answers.length; at += 1) {
    const promise = refresher.shouldRefresh(at, "words", "s");
    log.push([await ticks(promise), await promise]);
  }
  return JSON.stringify(log);
}
const VECTORS = [[1, 0, 0], [0, 1, 0], [0.9, 0.1, 0], [0, 0, 0], [1, 0], [-1, 0, 0], []];
for (let i = 0; i < 20 * more; i += 1) {
  const script = {
    config: { enabled: chance(0.95), interval: pick([4, 9]), topicShiftEnabled: chance(0.95), topicShiftThreshold: pick([0.4, 0, 1]), maxReRetrievals: pick([0, 5, 5, 5]), timeoutMs: 15, memoryLimit: 3, ragTopK: 6 },
    answers: Array.from({ length: 2 + int(5) }, () => ({ ticks: int(4), embeddings: chance(0.1) ? [] : [pick(VECTORS)], ...(chance(0.15) ? { throws: "down" } : {}) })),
  };
  const input = JSON.stringify(script);
  await record.caseAsync(`shift ${i}`, "shift", JSON.parse(input), () => shift(JSON.parse(input)));
}

record.write();
