// Records the calls checkpoint-replay makes and when: each call of the fake manager and store
// with the turn of the microtask queue it happened in. SB_SEED draws other scripts.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import * as replay from "../../../../src/tasks/checkpoint-replay.js";
import { getLoggerSafe } from "../../../../src/utils/logger.js";

const rand = random(Number(process.env.SB_SEED ?? 5));
const NOW = 1_790_000_000_000;
pin({ now: NOW });
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (n: number) => int(n) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));

const IDS = ["t1", "t2", "t3", "t4"];
const STATUS = ["pending", "planning", "executing", "waiting_for_input", "paused", "blocked", "completed", "failed", "cancelled"];
const RUNS = ["t1", "t2", "t3", "t1:node_1", "t9", ""];

const rows = () => Object.fromEntries(IDS.filter(() => !chance(4)).map((id) => [id, {
  id, status: pick(STATUS), parentId: chance(2) ? pick(IDS) : null, cancelReason: chance(3) ? pick(["superseded", "user"]) : null,
  root: chance(3) ? pick(IDS) : null, latest: chance(3) ? pick(IDS) : null,
}]));
const checkpoint = () => ({ taskId: pick(RUNS), chatId: "c1", ...(chance(2) ? { userId: pick(["u1", ""]) } : {}), timestamp: pick([1, NOW - 10, NOW, NOW + 10]), stage: "manual_pause", lastUserMessage: pick(["go", "stop"]), touchedFiles: [] });

function scripted() {
  const op = pick(["replayable", "forget", "byHand", "byHand", "observe", "restore", "running"]);
  const base = { op, rows: rows(), run: pick(RUNS), fail: chance(5) ? pick(["load", "clear", "clearRun", "save", "setAside"]) : null };
  switch (op) {
    case "replayable": return { ...base, chat: "c1", user: pick([null, "", "u1"]), stored: many(3, checkpoint) };
    case "forget": return { ...base, events: many(3, () => ({ event: pick(["task:completed", "task:cancelled"]), id: pick([...IDS, "t9", ""]) })) };
    case "byHand": return { ...base, outcome: pick(["resumed", "resumed", "resumed", "not_found", "error", "throws"]), carried: pick([true, false, "rejects"]), startAfter: int(4), carryAfter: int(4) };
    case "observe": return { ...base, notes: many(2, () => ({ after: int(3), completed: chance(2) })), throws: chance(5), outside: chance(3) };
    case "restore": return { ...base, stored: many(1, checkpoint), cp: checkpoint(), dispatchedAt: pick([0, NOW - 10, NOW + 100]) };
    default: return base;
  }
}

async function turns(n: number) { for (let i = 0; i < n; i++) await null; }

async function run(input: any) {
  let turn = 0;
  const events: unknown[] = [];
  const see = (...what: unknown[]) => { events.push([turn, ...what]); };
  const logger = getLoggerSafe() as any;
  logger.warn = (message: string, meta?: unknown) => see("warn", message, meta);
  const failing = (what: string) => { if (input.fail === what) throw new Error(`${what} failed`); };
  const task = (id: string) => { const row = input.rows[id]; return row ? { id: row.id, status: row.status, parentId: row.parentId ?? undefined, cancelReason: row.cancelReason ?? undefined } : null; };
  const listeners: Record<string, ((id: string) => void)[]> = {};
  const tasks: any = {
    getStatus: (id: string) => { see("getStatus", id); return task(id); },
    findLineageRootId: (id: string) => { see("root", id); return input.rows[id]?.root ?? null; },
    findLatestLineageTask: (id: string) => { see("latest", id); return input.rows[id]?.latest ? task(input.rows[id].latest) : null; },
    setAsideBlocked: (id: string) => { see("setAside", id); failing("setAside"); },
    on: (event: string, listener: (id: string) => void) => { (listeners[event] ??= []).push(listener); },
  };
  const stored = [...(input.stored ?? [])];
  const store: any = {
    loadLatest: async (chat: string, user?: string) => { see("load", chat, user ?? null); failing("load"); return stored.shift() ?? null; },
    clear: async (id: string) => { see("clear", id); failing("clear"); },
    clearRun: async (id: string) => { see("clearRun", id); failing("clearRun"); },
  };
  let going = true;
  void (async () => { while (going && turn < 80) { await null; turn++; } })();
  let result: unknown = null;
  try {
    switch (input.op) {
      case "replayable": result = await replay.replayableCheckpoint(store, tasks, input.chat, input.user ?? undefined); break;
      case "forget":
        replay.forgetFinishedCheckpoints(tasks, store);
        for (const e of input.events) for (const listener of listeners[e.event] ?? []) listener(e.id);
        break;
      case "byHand": {
        const probe = () => see("inFlight", IDS.filter((id) => replay.replayInFlight(tasks, id)), replay.runningAttempt(tasks, input.run)?.id ?? null);
        const started = await replay.replayByHand(tasks, input.run, async () => {
          see("start");
          await turns(input.startAfter);
          probe();
          if (input.outcome === "throws") throw new Error("start failed");
          if (input.outcome !== "resumed") return { status: input.outcome };
          const carried = (async () => { await turns(input.carryAfter); if (input.carried === "rejects") throw new TypeError("carried failed"); return input.carried as boolean; })();
          return { status: "resumed", carried };
        });
        see("answered", started.status);
        for (let i = 0; i < 12; i++) { probe(); await null; }
        break;
      }
      case "observe": {
        if (input.outside) replay.noteReplayedRun(true);
        result = await replay.observeReplay(async () => {
          see("run");
          for (const note of input.notes) { await turns(note.after); replay.noteReplayedRun(note.completed); see("note", note.completed); }
          if (input.throws) throw new Error("run failed");
        });
        break;
      }
      case "restore":
        await replay.restoreFailedReplay(store, async (cp: any) => { see("save", cp.taskId, cp.lastUserMessage, cp.timestamp === NOW ? "<now>" : cp.timestamp, cp.userId ?? null); failing("save"); }, input.cp, input.dispatchedAt);
        break;
      default: {
        const running = replay.runningAttempt(tasks, input.run);
        result = running ? replay.stillRunningNotice(running) : null;
      }
    }
    see("done", result);
  } catch (error: any) {
    see("threw", error.name, error.message);
  }
  await turns(30);
  going = false;
  return events;
}

const record = recorder("W6-GOAL checkpoint replay");
for (let i = 0; i < 600; i++) {
  const input = scripted();
  await record.caseAsync(`${input.op} ${i}`, input.op, input, () => run(input));
}
record.write();
