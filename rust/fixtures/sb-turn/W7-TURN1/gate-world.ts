// A world around the chat write gate: a temporary project, a real chat work store on its own
// database, a scripted channel, policy and profile store, pinned run ids and a virtual clock for
// the long timers. A world is data, its trace is every call into a collaborator in order; the
// Rust driver (`tests/common/world.rs`) reads the same data.
import { execFileSync } from "node:child_process";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import Database from "better-sqlite3";
import { logs } from "./logs.js";

const require = createRequire(import.meta.url);
const crypto = require("node:crypto");
let uuids = 0;
crypto.randomUUID = () => `uuid-${++uuids}`;
syncBuiltinESMExports();

// Timers of a minute and more run on a clock the world moves; `Date.now` is that clock.
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
const START = 1_800_000_000_000;
let now = START;
const held = new Set<{ due: number; run: () => void }>();
(globalThis as any).setTimeout = (run: any, ms?: number, ...rest: any[]) => {
  if (!(ms! >= 60_000)) return realSetTimeout(run, ms, ...rest);
  const timer = { due: now + ms!, run: () => run(...rest), unref() {} };
  held.add(timer);
  return timer;
};
(globalThis as any).clearTimeout = (timer: any) => (held.delete(timer) ? undefined : realClearTimeout(timer));
Date.now = () => now;
const sleep = (ms: number) => new Promise((resolve) => realSetTimeout(resolve, ms));
/** How long a step waits for the state it asks for. */
const PATIENCE = 60_000;
// The streams of this process, made now so that they are not taken for a child's pipes later.
void process.stdout, process.stderr;
const pipes = () => process.getActiveResourcesInfo().filter((r) => r === "PipeWrap").length;
const PIPES = pipes();
/** Whether a child process or a file request of the gate is still under way. */
const working = () => pipes() > PIPES || process.getActiveResourcesInfo().some((r) => /^(ProcessWrap|FSReq|FileHandle)/.test(r));

const gate = await import("../../../../src/agents/orchestrator-write-gate.js");
const { ChatWorkStore, keepChatWorkIn, releaseChatWork } = await import("../../../../src/tasks/chat-work-store.js");
const { startDeadline } = await import("../../../../src/common/asking-a-person.js");

export async function runWorld(world: any): Promise<string[]> {
  const trace: string[] = [];
  const base = realpathSync.native(mkdtempSync(join(tmpdir(), "gate-")));
  const root = join(base, "project");
  mkdirSync(root);
  const alias = join(base, "link");
  symlinkSync(root, alias);
  const mask = (line: string) => line.split(alias).join("<link>").split(root).join("<root>").split(base).join("<base>");
  const push = (line: string) => {
    for (const entry of logs()) trace.push(mask(`log ${entry}`));
    trace.push(mask(line));
  };
  const at = (value: any): any => JSON.parse(JSON.stringify(value).split("<root>").join(root).split("<link>").join(alias).split("<base>").join(base));
  now = START;
  uuids = 0;
  held.clear();
  logs();

  const write = (path: string, content: string) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), content);
  };
  for (const [path, content] of world.files ?? []) write(path, content);
  if (world.git) {
    const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")));
    const git = (...args: string[]) =>
      execFileSync("git", ["-c", "user.email=t@example.invalid", "-c", "user.name=t", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", ...args], { cwd: root, env, stdio: "ignore" });
    git("init", "-q");
    if (world.git.length > 0) {
      git("add", "--", ...world.git);
      git("commit", "-qm", "seed");
    }
  }

  const db = new Database(":memory:");
  db.exec("CREATE TABLE tasks (id TEXT PRIMARY KEY, status TEXT)");
  for (const [id, status] of world.tasks ?? []) db.prepare("INSERT INTO tasks VALUES (?, ?)").run(id, status);
  const store = new ChatWorkStore(db);
  keepChatWorkIn(store);

  const questions: { resolve: (v: string) => void; reject: (e: Error) => void; open: boolean }[] = [];
  const spec = world.host ?? {};
  const channel: any = { sendText: async () => {}, sendMarkdown: async () => {} };
  if (spec.interactive !== false) {
    channel.requestConfirmation = async (req: any) => {
      push(`ask ${questions.length} ${JSON.stringify({ chatId: req.chatId, userId: req.userId ?? null, question: req.question, options: req.options, details: req.details })}`);
      return await new Promise<string>((resolve, reject) => questions.push({ resolve, reject, open: true }));
    };
  }
  if (spec.canRequest) {
    channel.canRequestConfirmation = (chatId: string) => {
      push(`canAsk ${chatId}`);
      return spec.canRequest[chatId];
    };
  }
  const dmPolicy = {
    isAutonomousActive: (chatId: string, userId?: string) => {
      push(`policy ${chatId} ${userId ?? "-"}`);
      return (spec.autonomous ?? []).includes(`${chatId}|${userId ?? "-"}`);
    },
  };
  const profiles: any = spec.profiles && {
    ...(spec.profiles.noGetProfile
      ? {}
      : {
          getProfile: (key: string) => {
            push(`getProfile ${key}`);
            if (spec.profiles.getThrows) throw new Error(spec.profiles.getThrows);
            const preferences = spec.profiles.preferences?.[key];
            return preferences ? { chatId: key, preferences } : null;
          },
        }),
    setAutonomousMode: async (key: string, enabled: boolean, expiresAt?: number) => {
      push(`setAutonomous ${key} ${enabled} ${((expiresAt! - now) / 3_600_000).toFixed(2)}`);
      (spec.profiles.stored ??= {})[key] = enabled;
    },
    isAutonomousMode: async (key: string) => {
      push(`isAutonomous ${key}`);
      if (spec.profiles.isThrows?.[key]) throw new Error(spec.profiles.isThrows[key]);
      return { enabled: spec.profiles.stored?.[key] === true };
    },
  };
  const hostOf = (override: any = {}) => ({
    channel,
    dmPolicy,
    profiles,
    autonomousDefault: { enabled: spec.defaultEnabled === true, hours: spec.hours ?? 24 },
    requireConfirmation: override.requireConfirmation ?? spec.requireConfirmation ?? true,
    sourceProjectPath: override.source ?? (spec.linked ? alias : root),
  });

  const aborts = new Map<string, AbortController>();
  const abortOf = (name: string) => aborts.get(name) ?? aborts.set(name, new AbortController()).get(name)!;
  const calls = new Map<string, { done: boolean; ruling?: any; deadline?: any }>();
  let finished = 0;

  /** Runs `leaf` inside the wrappers, the first outermost. */
  const wrapped = (wrappers: any[], leaf: () => Promise<any>): Promise<any> => {
    const [first, ...rest] = wrappers;
    if (first === undefined) return leaf();
    const inner = () => wrapped(rest, leaf);
    if (first.lineage !== undefined) return gate.inChatLineage(first.lineage, inner);
    const { host: override, ...context } = first.chat;
    return gate.withChatWork(hostOf(override) as any, context, inner);
  };

  const launch = (name: string, c: any) => {
    const state: { done: boolean; ruling?: any; deadline?: any } = { done: false };
    calls.set(name, state);
    const call = () =>
      gate.ruleOnChatWrite({
        mode: c.mode ?? "background",
        chatId: c.chatId ?? "chat-1",
        ...(c.userId === undefined ? {} : { userId: c.userId }),
        ...(c.runId === undefined ? {} : { runId: c.runId }),
        tool: c.category === undefined ? {} : { metadata: { category: c.category } },
        toolName: c.tool,
        input: at(c.input ?? {}),
        dispatched: c.steps ? { kind: "ok", operations: at(c.steps) } : c.unreviewable ? { kind: "unreviewable", reason: c.unreviewable } : null,
        isWrite: (tool: string) => {
          push(`isWrite ${tool}`);
          return !(c.reads ?? []).includes(tool);
        },
        ...(c.signal === undefined ? {} : { signal: abortOf(c.signal).signal }),
        projectPath: c.lease ? join(base, c.lease) : spec.linked ? alias : root,
        host: hostOf() as any,
      });
    const run = async () => {
      try {
        const ruling: any = await wrapped(c.wrap ?? [], call);
        state.ruling = ruling;
        state.done = true;
        finished++;
        push(`done ${name} ${ruling === undefined ? "none" : ruling.refusal !== undefined ? `refused ${ruling.refusal}` : "go"}`);
      } catch (error: any) {
        state.done = true;
        finished++;
        push(`done ${name} threw ${error.name}: ${error.message}`);
      }
      state.deadline?.clear();
    };
    if (c.budget !== undefined) {
      state.deadline = startDeadline(c.budget, () => push(`budget of ${name} expired`));
      state.deadline.run(() => void run());
    } else void run();
  };

  const settleQuestion = async (index: number, how: () => void) => {
    await rest();
    const before = finished;
    questions[index]!.open = false;
    how();
    // Where each step after the answer falls, a microtask at a time.
    for (let i = 0; i < 40 && finished === before; i++) {
      trace.push("t");
      await null;
    }
    await rest();
  };
  const until = async (what: string, ready: () => boolean) => {
    const since = performance.now();
    while (!ready()) {
      if (performance.now() - since > PATIENCE) throw new Error(`world ${world.name}: never ${what}`);
      await sleep(3);
    }
  };
  /**
   * Waits until nothing moves without the script: no child process, no file request and no new
   * line of the trace, three looks in a row. What is left waits for an answer or for another call.
   */
  const rest = async () => {
    let quiet = 0;
    let seen = -1;
    await until("at rest", () => {
      quiet = working() || trace.length !== seen ? 0 : quiet + 1;
      seen = trace.length;
      return quiet > 3;
    });
  };

  for (const step of world.steps) {
    const [op, ...a] = step;
    switch (op) {
      case "call":
        launch(a[0], a[1]);
        break;
      case "wait":
        await until(`done ${a[0]}`, () => calls.get(a[0])!.done);
        await rest();
        break;
      case "asked":
        await until(`asked ${a[0]}`, () => questions.length >= a[0]);
        await rest();
        break;
      case "answer":
        await settleQuestion(a[0], () => questions[a[0]]!.resolve(a[1]));
        break;
      case "reject":
        await settleQuestion(a[0], () => questions[a[0]]!.reject(new Error(a[1])));
        break;
      case "drive": {
        // Waits for the calls, answering each question as it comes.
        const [names, answers] = a;
        let used = 0;
        for (;;) {
          await rest();
          if (names.every((n: string) => calls.get(n)!.done)) break;
          const open = questions.findIndex((q) => q.open);
          if (open < 0) {
            await until("a call moved", () => questions.some((q) => q.open) || names.every((n: string) => calls.get(n)!.done));
            continue;
          }
          const answer = answers[used++] ?? "Yes";
          await settleQuestion(open, () => questions[open]!.resolve(answer));
        }
        break;
      }
      case "rest":
        await rest();
        break;
      case "abort":
        await rest();
        push(`abort ${a[0]}`);
        abortOf(a[0]).abort();
        break;
      case "advance": {
        push(`advance ${a[0]}`);
        now += a[0];
        for (const timer of [...held].filter((t) => t.due <= now).sort((x, y) => x.due - y.due)) {
          if (held.delete(timer)) timer.run();
        }
        await rest();
        break;
      }
      case "ran": {
        const ran = calls.get(a[0])!.ruling?.ran;
        push(`ran ${a[0]} ${a[1]} ${ran === undefined ? "-" : "booked"}`);
        await ran?.(a[1]);
        await rest();
        break;
      }
      case "put":
        write(a[0], a[1]);
        break;
      case "rm":
        rmSync(join(root, a[0]), { recursive: true, force: true });
        break;
      case "status":
        db.prepare("UPDATE tasks SET status = ? WHERE id = ?").run(a[1], a[0]);
        break;
      case "settle":
        push(`settle ${a[0]} ${a[1]} -> ${store.settle(a[0], a[1]) ?? "-"}`);
        break;
      case "undo":
        store.forgetUndone(realpathSync.native(root), a[0]);
        push(`undo ${a[0].join(",")}`);
        break;
      case "note": {
        const [id, origin, campaignId, userId] = a;
        gate.noteWaitingPerson({ id, ...(origin === null ? {} : { origin }), ...(campaignId === null ? {} : { campaignId }) }, userId === null ? {} : { userId });
        push(`note ${id}`);
        break;
      }
      case "waiting":
        push(`waiting ${a[0]} -> ${JSON.stringify(gate.waitingPersonOf(a[0] ?? undefined) ?? null)}`);
        break;
      case "inherit": {
        const [from, to, wrap] = a;
        await wrapped(wrap ?? [], async () => gate.inheritWriteHold(from ?? undefined, to));
        push(`inherit ${from} ${to}`);
        await rest();
        break;
      }
      case "dump":
        for (const table of ["chat_task", "chat_lineage", "chat_trust", "chat_task_use", "chat_trust_path"]) {
          for (const row of db.prepare(`SELECT * FROM ${table} ORDER BY rowid`).all()) push(`${table} ${JSON.stringify(row)}`);
        }
        break;
      default:
        throw new Error(`unknown step ${op}`);
    }
  }
  push("end");
  // Nothing may stay in the gate's queue for the next world.
  const traced = trace.length;
  await until("the end of every call", () => {
    for (const q of questions) if (q.open) (q.open = false), q.resolve("No");
    return [...calls.values()].every((c) => c.done);
  });
  trace.length = traced;
  releaseChatWork(store);
  db.close();
  rmSync(base, { recursive: true, force: true });
  return trace;
}
