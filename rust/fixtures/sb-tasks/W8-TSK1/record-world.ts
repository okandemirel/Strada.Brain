// Plays the scenarios of `scenarios.json` (the one in the folder the fixture is written to, else the
// one next to this script) on the original task front, and records per operation what it did: events,
// calls on the executor, channel and command handler, return values, log lines, and at the end the
// database rows. `sb-tasks/tests/replay_world.rs` plays the same operations on the port.
//
// The clock is a fake: `advance` moves it and runs the timers that fall due, and every operation is
// followed by one millisecond. An operation with `ticks` runs beside a chain of that many microtasks,
// each recorded with the number of log lines so far, so that the recording shows on which microtask
// everything else happened.
import { mkdtempSync, rmSync, copyFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import Database from "better-sqlite3";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";
import { TaskManager } from "../../../../src/tasks/task-manager.js";
import { TaskCheckpointStore } from "../../../../src/tasks/task-checkpoint-store.js";
import { MessageRouter } from "../../../../src/tasks/message-router.js";
import { ProgressReporter } from "../../../../src/tasks/progress-reporter.js";
import { runAutonomousCommand } from "../../../../src/tasks/autonomous-command.js";
import { announceCredentialBench } from "../../../../src/tasks/provider-bench-notice.js";
import { staleWakeReason } from "../../../../src/tasks/mission-wake.js";
import { lineageCancelled } from "../../../../src/tasks/lineage-state.js";
import { continuationFor } from "../../../../src/tasks/pending-question.js";
import { GoalStorage } from "../../../../src/goals/goal-storage.js";
import { chatWorkStore } from "../../../../src/tasks/chat-work-store.js";
import { DMPolicy } from "../../../../src/security/dm-policy.js";
import { UserProfileStore } from "../../../../src/memory/unified/user-profile-store.js";
import { existsFixture, readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const outDir = dirname(process.env.SB_REPLAY_OUT!);

// ---- clock ----
const realImmediate = setImmediate;
const realNow = Date.now;
let now = realNow();
let seq = 0;
const timers = new Map<any, { due: number; cb: () => void; seq: number }>();
globalThis.setTimeout = ((cb: () => void, ms?: number) => {
  const handle = { unref: () => handle, ref: () => handle };
  timers.set(handle, { due: now + Math.max(1, Math.trunc(ms ?? 1) || 1), cb, seq: seq++ });
  return handle;
}) as any;
globalThis.clearTimeout = ((handle: any) => void timers.delete(handle)) as any;
Date.now = () => now;
const drain = async () => {
  for (let i = 0; i < 8; i++) await new Promise<void>((done) => realImmediate(done));
};
async function advance(ms: number) {
  const target = now + ms;
  for (;;) {
    await drain();
    let next: [any, { due: number; cb: () => void; seq: number }] | undefined;
    for (const entry of timers) {
      if (entry[1].due > target) continue;
      if (!next || entry[1].due < next[1].due || (entry[1].due === next[1].due && entry[1].seq < next[1].seq)) next = entry;
    }
    if (!next) break;
    timers.delete(next[0]);
    now = next[1].due;
    next[1].cb();
  }
  now = target;
  await drain();
}

// ---- logs ----
let logs: any[] = [];
createLogger("debug", join(mkdtempSync(join(tmpdir(), "w8log-")), "log"));
for (const level of ["error", "warn", "info", "debug"] as const) {
  (getLogger() as any)[level] = (message: string, meta?: object) => {
    logs.push({ level, message, ...(meta ? JSON.parse(JSON.stringify(meta)) : {}) });
  };
}

const sortKeys = (value: any): any =>
  Array.isArray(value)
    ? value.map(sortKeys)
    : value && typeof value === "object"
      ? Object.fromEntries(Object.keys(value).sort().map((k) => [k, sortKeys(value[k])]))
      : value;
const clean = (value: any): any => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

const FIELDS = [
  "id", "chatId", "channelType", "conversationId", "userId", "goalRootId", "agentId", "campaignId", "title", "status",
  "prompt", "result", "error", "createdAt", "updatedAt", "cancelReason", "completedAt", "parentId", "origin",
  "triggerName", "workspacePolicy", "supervisorMode", "forceSharedPlanning", "userContent",
] as const;
function summary(task: any): any {
  if (task === null || task === undefined) return null;
  if (typeof task !== "object") return task;
  const out: any = {};
  for (const field of FIELDS) if (task[field] !== undefined && task[field] !== null) out[field] = task[field];
  if (task.progress?.length) out.progress = task.progress.map((p: any) => p.message);
  if (task.attachments) out.attachments = task.attachments.map((a: any) => a.name);
  if (task.goalTree) out.goalTree = [task.goalTree.rootId, [...task.goalTree.nodes.values()].map((n: any) => [n.id, n.status])];
  if (task.orchestrator) out.orchestrator = true;
  return out;
}

let trace: any[] = [];
process.on("unhandledRejection", (reason) => void trace.push(["unhandled", String(reason)]));
const ticker = async (ticks: number) => {
  for (let i = 1; i <= ticks; i++) {
    await Promise.resolve();
    trace.push(["tick", i, logs.length]);
  }
};

async function play(scenario: any): Promise<any> {
  const setup = scenario.setup ?? {};
  const dir = mkdtempSync(join(tmpdir(), "w8-"));
  now = Math.max(realNow(), now) + 1000;
  const start = now;
  timers.clear();
  chatWorkStore().resetTrust("ann");
  trace = [];
  logs = [];
  const tasksPath = join(dir, "tasks.db");
  if (setup.database) {
    copyFileSync(join(here, setup.database), tasksPath);
    const db = new Database(tasksPath);
    const latest = (db.prepare("SELECT MAX(updated_at) AS t FROM tasks").get() as any).t;
    const shift = start - latest - 1000;
    db.prepare("UPDATE tasks SET created_at = created_at + ?, updated_at = updated_at + ?, completed_at = completed_at + ?").run(shift, shift, shift);
    db.prepare("UPDATE task_progress SET timestamp = timestamp + ?").run(shift);
    db.close();
  }
  const storage = new TaskStorage(tasksPath);
  storage.initialize();
  const goals = setup.goalStorage === false ? undefined : new GoalStorage(join(dir, "goals.db"));
  goals?.initialize();
  const checkpoints = new TaskCheckpointStore(join(dir, "checkpoints.db"));
  checkpoints.initialize();

  const created: string[] = [];
  const known = () => (created.length === 0 ? storage.loadIncomplete().map((t: any) => t.id) : created);
  const ref = (n: any) => (typeof n === "string" ? n : (known()[n] ?? "task_missing"));
  const sinks = new Map<string, (m: any) => void>();
  const signals = new Map<string, AbortSignal>();
  let enqueueThrows = 0;
  let manager: TaskManager;
  let router: MessageRouter | undefined;
  let reporter: ProgressReporter | undefined;
  // What a listener or a stub does by itself, `times` times, when `on` comes by.
  const reactions = (setup.react ?? []).map((r: any) => ({ times: 1, ...r }));
  const react = (on: string, about?: string) => {
    for (const reaction of reactions) {
      if (reaction.on !== on || reaction.times <= 0) continue;
      reaction.times--;
      const id: any = about ?? known()[0] ?? "task_missing";
      trace.push(["react", reaction.do]);
      switch (reaction.do) {
        case "cancel": manager.cancel(id); break;
        case "stop": manager.cancel(id, { reason: "user" }); break;
        case "pause": manager.pauseTask(id); break;
        case "resume": manager.resumeTask(id); break;
        case "retry": manager.retryTask(id); break;
        case "complete": manager.complete(id, "reacted"); break;
        case "fail": manager.fail(id, "reacted"); break;
        case "block": manager.block(id, "reacted"); break;
        case "notice": manager.appendTaskNotice(id, "reacted"); break;
        case "progress": manager.addProgress(id, "reacted"); break;
        case "executing": manager.updateStatus(id, "executing" as any); break;
        case "setAside": manager.setAsideBlocked(id); break;
        case "submit": manager.submit("c1", "web", "reacted"); break;
        case "shutdown": manager.failActiveTasksOnShutdown(); break;
        case "disposeRouter": router!.dispose(); break;
        case "disposeReporter": reporter!.dispose(); break;
        default: throw new Error(`unknown reaction ${reaction.do}`);
      }
    }
  };
  const executorThrows = new Set<string>(setup.executorThrows ?? []);
  const executor = {
    enqueue(task: any, signal: AbortSignal, onProgress: (m: any) => void) {
      trace.push(["enqueue", summary(task)]);
      sinks.set(task.id, onProgress);
      signals.set(task.id, signal);
      signal.addEventListener("abort", () => {
        trace.push(["abort", task.id]);
        try {
          react("abort", task.id);
        } catch (error: any) {
          trace.push(["reaction threw", error.message]);
        }
      });
      react("enqueue", task.id);
      if (enqueueThrows > 0) {
        enqueueThrows--;
        manager.fail(task.id, "Task queue is full");
        throw new Error("Task queue is full");
      }
    },
    pauseConversation: (key: string) => {
      trace.push(["pauseConversation", key]);
      if (executorThrows.has("pause")) throw new Error("no pause");
    },
    resumeConversation: (key: string) => {
      trace.push(["resumeConversation", key]);
      if (executorThrows.has("resume")) throw new Error("no resume");
    },
    isConversationPaused: () => false,
  };

  const listen = () => {
    for (const name of ["created", "progress", "completed", "failed", "blocked", "cancelled", "paused", "status"]) {
      manager.on(`task:${name}`, (...args: any[]) => {
        if (name === "created") created.push(args[0].id);
        trace.push(["event", name, ...(name === "created" ? [summary(args[0])] : args.map(clean))]);
        react(name, name === "created" ? args[0].id : args[0]);
      });
    }
    for (const name of setup.throwingListeners ?? []) {
      manager.on(`task:${name}`, () => {
        trace.push(["listener throws", name]);
        throw new Error(`listener of ${name}`);
      });
    }
    for (const name of setup.lateListeners ?? []) {
      manager.on(`task:${name}`, () => void trace.push(["late listener", name]));
    }
    manager.once("task:completed", () => void trace.push(["once completed"]));
  };
  const makeManager = () => {
    manager = new TaskManager(storage, executor as any, goals);
    listen();
    if (setup.checkpoints !== false) manager.setCheckpointStore(checkpoints);
  };
  makeManager();

  const channelSetup = setup.channel ?? {};
  const failing = new Set<string>(channelSetup.fail ?? []);
  /** How long a call on the channel takes: microtasks, then milliseconds. */
  const pace = { ticks: 0, ms: 0, ...channelSetup.pace };
  const call = async (method: string, ...args: any[]) => {
    trace.push([method, ...args.map(clean)]);
    react(method);
    for (let i = 0; i < pace.ticks; i++) await Promise.resolve();
    if (pace.ms > 0) await new Promise<void>((done) => void setTimeout(done, pace.ms));
    if (failing.has(method)) throw new Error(`${method} failed`);
  };
  const channel: any = {
    name: "stub",
    sendText: (chat: string, text: string) => call("sendText", chat, text),
    sendMarkdown: (chat: string, text: string, options?: any) =>
      call("sendMarkdown", chat, text, ...(options ? [options] : [])),
  };
  if (channelSetup.system) channel.sendSystemMessage = (chat: string, text: string) => call("sendSystemMessage", chat, text);
  if (channelSetup.rich) {
    channel.sendTypingIndicator = (chat: string) => call("typing", chat);
    channel.sendAttachment = () => call("attachment");
  }
  if (channelSetup.stream) {
    let streams = 0;
    channel.startStreamingMessage = async (chat: string) => {
      await call("startStream", chat);
      return channelSetup.noStreamId ? undefined : `s${++streams}`;
    };
    channel.updateStreamingMessage = (chat: string, id: string, text: string) => call("updateStream", chat, id, text);
    channel.finalizeStreamingMessage = (chat: string, id: string, text: string) => call("finalizeStream", chat, id, text);
  }

  const command = { handled: false, throws: false, handleThrows: false };
  const commandHandler: any = {
    handle: async (chatId: string, name: string, args: string[], userId?: string, channelType?: string) => {
      const member = typeof name === "function" ? "constructor" : typeof name === "object" ? "__proto__" : name;
      trace.push(["command", chatId, member, args, clean(userId), clean(channelType)]);
      react("command");
      if (command.handleThrows) throw new Error("command failed");
    },
    tryHandleImplicitRecovery: async (chatId: string, text: string, userId?: string, channelType?: string) => {
      trace.push(["recovery probe", chatId, text, clean(userId), clean(channelType)]);
      react("probe");
      if (command.throws) throw new Error("probe failed");
      return command.handled;
    },
  };
  const campaign = { handled: false, throws: false, followThrows: false };
  const campaignManager: any = {
    followRequester: (msg: any) => {
      trace.push(["followRequester", msg.chatId]);
      if (campaign.followThrows) throw new Error("follow failed");
    },
    tryHandleIncoming: async (msg: any) => {
      trace.push(["campaign intake", msg.text]);
      if (campaign.throws) throw new Error("intake failed");
      return campaign.handled;
    },
  };
  let recorded = 0;
  const counted: any = { recordMessage: () => void recorded++ };
  if (setup.router) {
    router = new MessageRouter(manager!, commandHandler, setup.router.noChannel ? undefined : channel, setup.router.notices, {
      burstWindowMs: setup.router.burstWindowMs ?? 100,
      maxBurstMessages: setup.router.maxBurstMessages ?? 3,
      metrics: counted,
    });
    if (setup.router.campaign) router.setCampaignManager(campaignManager);
  }
  if (setup.reporter) {
    const staged = setup.reporter.runResponses;
    reporter = new ProgressReporter(
      channel,
      manager!,
      setup.reporter.interaction,
      setup.reporter.language,
      staged && {
        takeForRun: (runId: string) => {
          trace.push(["takeForRun", runId]);
          const footer = staged[String(created.indexOf(runId))];
          return footer === undefined
            ? undefined
            : { attribution: { instinctIds: ["i1"], warnedRules: [], runId }, footer };
        },
      },
    );
  }

  // Autonomous mode: the real policy and profile store.
  const profileDb = new Database(":memory:");
  const profiles = new UserProfileStore(profileDb);
  const dmPolicy = new DMPolicy(undefined);
  const heartbeat: any = {
    start() {},
    stop() {},
    isRunning: () => true,
    getDaemonStatus: () => ({}),
    getSecurityPolicy: () => ({
      setAutonomousOverride: (on: boolean, expiresAt?: number) =>
        void trace.push(["override", on, ...(expiresAt === undefined ? [] : [expiresAt])]),
    }),
  };

  const tree = (op: any) => ({
    rootId: op.root,
    sessionId: "session",
    taskDescription: "a goal",
    createdAt: start,
    nodes: new Map(
      op.nodes.map((n: any) => [
        n.id,
        { depth: 0, dependsOn: [], status: "pending", createdAt: start, updatedAt: start, ...n },
      ]),
    ),
  });

  /** The operations that are one async call, not awaited. */
  const begin = (op: any): Promise<any> => {
    switch (op.op) {
      case "say": {
        const msg: any = {
          channelType: op.channel ?? "web", chatId: op.chat ?? "c1", userId: op.user ?? "ann", text: op.text,
          timestamp: new Date(0),
          ...(op.conversation !== undefined ? { conversationId: op.conversation } : {}),
          ...(op.attachments ? { attachments: op.attachments.map((name: string) => ({ type: "file", name })) } : {}),
        };
        return op.pre ? router!.preRoute(msg) : router!.route(msg);
      }
      case "autonomous":
        return runAutonomousCommand({
          channel, dmPolicy: op.noStore ? undefined : dmPolicy, userProfileStore: op.noStore ? undefined : profiles,
          identityKey: "identity", defaultEnabled: op.defaultEnabled ?? false, defaultHours: op.defaultHours ?? 24,
          heartbeatLoop: op.noHeartbeat ? undefined : heartbeat,
        }, op.chat ?? "c1", op.args, op.user);
      case "bench": return announceCredentialBench(channel, manager!, op.event);
      default: throw new Error(`unknown op ${op.op}`);
    }
  };

  const steps: any[] = [];
  for (const op of scenario.ops) {
    trace = [];
    logs = [];
    const m = manager!;
    if (op.ticks) void ticker(op.ticks);
    let ret: any;
    let has = true;
    try {
      switch (op.op) {
        case "submit": {
          const o = { ...(op.options ?? {}) };
          if (o.parentId !== undefined) o.parentId = ref(o.parentId);
          if (o.attachments) o.attachments = o.attachments.map((name: string) => ({ type: "file", name }));
          if (o.orchestrator) o.orchestrator = {};
          if (o.goalTree) o.goalTree = tree(o.goalTree);
          ret = summary(m.submit(op.chat ?? "c1", op.channel ?? "web", op.prompt, o));
          break;
        }
        case "complete": m.complete(ref(op.t), op.text); has = false; break;
        case "fail": m.fail(ref(op.t), op.text); has = false; break;
        case "block": m.block(ref(op.t), op.text); has = false; break;
        case "notice": m.appendTaskNotice(ref(op.t), op.text); has = false; break;
        case "setAside": m.setAsideBlocked(ref(op.t)); has = false; break;
        case "announceOnce":
          ret = m.announceBlockedOnce(ref(op.t), () => {
            for (const text of op.notices) m.appendTaskNotice(ref(op.t), text);
            if (op.throws) throw new Error("inside the hold");
            return "held";
          });
          break;
        case "status": m.updateStatus(ref(op.t), op.status); has = false; break;
        case "verification": m.setVerification(ref(op.t), op.verdict); has = false; break;
        case "progress": m.addProgress(ref(op.t), op.message); has = false; break;
        case "sink": sinks.get(ref(op.t))?.(op.message); has = false; break;
        case "touch": m.touch(ref(op.t)); has = false; break;
        case "attachGoalRoot": m.attachGoalRoot(ref(op.t), op.goal); has = false; break;
        case "cancel": ret = m.cancel(ref(op.t), op.reason ? { reason: op.reason } : {}); break;
        case "cancelGoal": ret = m.cancelGoalRoot(op.goal, op.reason ? { reason: op.reason } : {}); break;
        case "pause": ret = m.pauseTask(ref(op.t)); break;
        case "resume": ret = summary(m.resumeTask(ref(op.t))); break;
        case "retry": ret = summary(m.retryTask(ref(op.t))); break;
        case "retryGoal": ret = summary(m.retryGoalRoot(op.goal, op.node)); break;
        case "replan": ret = summary(m.replanGoalRoot(op.goal, op.reasons)); break;
        case "resumeGoal": ret = summary(m.resumeGoalRoot(op.goal)); break;
        case "recover": m.recoverOnStartup(); has = false; break;
        case "shutdown": m.failActiveTasksOnShutdown(op.reason); has = false; break;
        case "restart": makeManager(); has = false; break;
        case "enqueueThrows": enqueueThrows = op.times ?? 1; has = false; break;
        case "goalTree": goals!.upsertTree(tree(op) as any, op.status); has = false; break;
        case "checkpoint":
          await checkpoints.save({
            taskId: ref(op.t), chatId: op.chat ?? "c1", timestamp: now, stage: op.stage ?? "budget_exceeded",
            lastUserMessage: "m", touchedFiles: op.touchedFiles ?? [],
          } as any);
          has = false;
          break;
        case "age": {
          const db = new Database(tasksPath);
          const ms = op.days * 86_400_000;
          db.prepare("UPDATE tasks SET created_at = created_at - ?, updated_at = updated_at - ?, completed_at = completed_at - ? WHERE id = ?").run(ms, ms, ms, ref(op.t));
          db.close();
          has = false;
          break;
        }
        case "snapshot": {
          const out = join(outDir, op.file);
          rmSync(out, { force: true });
          const db = new Database(tasksPath);
          db.prepare("VACUUM INTO ?").run(out);
          db.close();
          has = false;
          break;
        }
        case "get": ret = summary(m.getStatus(ref(op.t))); break;
        case "latest": ret = summary(m.findLatestLineageTask(ref(op.t))); break;
        case "inLineage": ret = m.isInLineage(ref(op.root), ref(op.t)); break;
        case "rootId": ret = m.findLineageRootId(ref(op.t)); break;
        case "deliberateStop": ret = m.lineageHasDeliberateStop(ref(op.t)); break;
        case "liveInLineage": ret = m.listLiveInLineage(ref(op.t)).map(summary); break;
        case "latestUserChat": ret = m.findLatestUserChat(); break;
        case "priorProgress": ret = m.priorProgressSummary(ref(op.t)); break;
        case "list": ret = m.listTasks(op.chat ?? "c1", op.limit).map(summary); break;
        case "stuck": ret = m.listStuckExecuting(op.ms).map(summary); break;
        case "active": ret = m.listActiveTasks(op.chat ?? "c1").map(summary); break;
        case "allActive": ret = m.listAllActiveTasks().map(summary); break;
        case "pausedByRestart": ret = m.listPausedByRestart(op.limit).map(summary); break;
        case "recoverable": ret = m.listRecoverableTasks(op.limit).map(summary); break;
        case "foreground": ret = [m.countActiveForegroundTasks(op.excluded), m.hasActiveForegroundTasks(op.excluded)]; break;
        case "continuation":
          ret = continuationFor(m, op.from, op.reply) ?? null;
          break;
        case "staleWake": ret = staleWakeReason(m, { id: ref(op.t) }, op.tip === undefined ? null : (m.getStatus(ref(op.tip)) as any)); break;
        case "lineageCancelled": {
          const row = m.getStatus(ref(op.t));
          ret = row ? lineageCancelled(m, row as any, (id: string) => m.findLatestLineageTask(id as any) as any) : null;
          break;
        }
        case "say": ret = await begin(op); has = op.pre === true; break;
        case "together":
          op.ops.forEach((inner: any, i: number) => {
            begin(inner).then(
              (value) => void trace.push(["settled", i, clean(value)]),
              (error) => void trace.push(["rejected", i, error.message]),
            );
          });
          has = false;
          break;
        case "pace": Object.assign(pace, op.set); has = false; break;
        case "drop": router = undefined; has = false; break;
        case "closeTasks": storage.close(); has = false; break;
        case "sql": {
          const sql = op.sql.replace(/\$(\d)/g, (_: string, n: string) => ref(Number(n)));
          if (op.db === "profiles") profileDb.exec(sql);
          else {
            const db = new Database(join(dir, `${op.db ?? "tasks"}.db`));
            db.exec(sql);
            db.close();
          }
          has = false;
          break;
        }
        case "command": Object.assign(command, op.set); has = false; break;
        case "campaign": Object.assign(campaign, op.set); has = false; break;
        case "channelFail": failing.clear(); for (const f of op.methods) failing.add(f); has = false; break;
        case "advance": await advance(op.ms); has = false; break;
        case "dispose": if (op.what === "router") router!.dispose(); else reporter!.dispose(); has = false; break;
        case "trust": chatWorkStore().use(ref(op.t ?? 0), op.project, "ann", op.kind, true, []); has = false; break;
        case "autonomous":
        case "bench": await begin(op); has = false; break;
        default: throw new Error(`unknown op ${op.op}`);
      }
    } catch (error: any) {
      has = false;
      trace.push(["threw", error.message]);
    }
    if (has) trace.push(["ret", clean(ret)]);
    else if (op.ticks) trace.push(["done"]);
    await advance(1);
    if (recorded > 0) trace.push(["recorded", recorded]);
    recorded = 0;
    steps.push({ op: op.op, trace, logs: logs.map(sortKeys) });
  }

  const rows = (path: string, sql: string) => {
    const db = new Database(path);
    try { return db.prepare(sql).all(); } catch { return []; } finally { db.close(); }
  };
  const result: any = {
    steps,
    tasks: rows(tasksPath, "SELECT * FROM tasks ORDER BY rowid").map((r: any) => ({ ...r, attachments: r.attachments == null ? r.attachments : "present" })),
    progress: rows(tasksPath, "SELECT task_id, message, timestamp FROM task_progress ORDER BY id"),
    goals: goals ? rows(join(dir, "goals.db"), "SELECT root_id, status FROM goal_trees ORDER BY rowid") : [],
    checkpoints: rows(join(dir, "checkpoints.db"), "SELECT * FROM task_checkpoints ORDER BY rowid"),
  };
  router?.dispose();
  reporter?.dispose();
  await drain();
  storage.close();
  goals?.close();
  checkpoints.close();
  rmSync(dir, { recursive: true, force: true });
  return normalize(result, start);
}

/** Task ids by first appearance, times counted from the start of the scenario. */
function normalize(value: any, start: number): any {
  const ids = new Map<string, string>();
  const text = JSON.stringify(value)
    .replace(/task_[0-9a-f]{8}/g, (id) => ids.get(id) ?? (ids.set(id, `T${ids.size}`), ids.get(id)!))
    .replace(/(?<![0-9.])1[5-9][0-9]{11}(?![0-9])/g, (n) =>
      Math.abs(Number(n) - start) < 1e11 ? `${Number(n) - start}` : n);
  return JSON.parse(text);
}

const heldOut = join(outDir, "scenarios.json");
const scenarioFile = existsFixture(heldOut) ? heldOut : join(here, "scenarios.json");
if (existsFixture(scenarioFile)) {
  const r = recorder("W8-TSK1");
  for (const scenario of JSON.parse(readFixtureText(scenarioFile))) {
    await r.caseAsync(scenario.name, "world", scenario, () => play(scenario));
  }
  r.write();
}
process.exit(0);
