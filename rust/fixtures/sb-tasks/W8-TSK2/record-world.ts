// Plays the scenarios of `scenarios.json` (the one in the folder the fixture is written to, else the
// one next to this script) on the original background executor behind its real task manager and
// stores, and records per operation what it did: task events, calls on the runner, the admission,
// the leases, the wallet and the monitor, bus events and log lines, and at the end the database
// rows. `sb-tasks/tests/executor_replay.rs` plays the same operations on the port.
//
// The engine is replaced at the runner seam (`selectAgentRunner`): a scripted runner answers each
// run. The clock is a fake, timers and intervals included.
import { writeFileSync, mkdtempSync, rmSync, mkdirSync } from "node:fs";
import { resolve, dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath, pathToFileURL } from "node:url";
import { registerHooks } from "node:module";
import { execFileSync } from "node:child_process";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { existsFixture, readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const outDir = dirname(process.env.SB_REPLAY_OUT!);
const stub = pathToFileURL(join(here, "runner-stub.ts")).href;
registerHooks({
  resolve(specifier, context, next) {
    if (specifier.endsWith("agent-core/runner/index.js") && context.parentURL?.endsWith("background-executor.ts")) {
      return { url: stub, shortCircuit: true };
    }
    return next(specifier, context);
  },
});

const { createLogger, getLogger } = await import("../../../../src/utils/logger.js");
const { TaskStorage } = await import("../../../../src/tasks/task-storage.js");
const { TaskManager } = await import("../../../../src/tasks/task-manager.js");
const { BackgroundExecutor } = await import("../../../../src/tasks/background-executor.js");
const { GoalStorage } = await import("../../../../src/goals/goal-storage.js");
const { GoalDecomposer } = await import("../../../../src/goals/goal-decomposer.js");
const { ProviderHealthRegistry } = await import("../../../../src/agents/providers/provider-health.js");
const { DaemonStorage } = await import("../../../../src/daemon/daemon-storage.js");
const { BudgetTracker } = await import("../../../../src/daemon/budget/budget-tracker.js");
const { UnifiedBudgetManager } = await import("../../../../src/budget/unified-budget-manager.js");
const { notifyTaskLiveness } = await import("../../../../src/agents/liveness-hub.js");
const { replayByHand } = await import("../../../../src/tasks/checkpoint-replay.js");
const { acquireProjectWriteLock } = await import("../../../../src/common/project-write-lock.js");
const { runProvenance } = await import("../../../../src/learning/run-provenance.js");
const { currentRunDesignDoc } = await import("../../../../src/agents/autonomy/run-design-doc.js");
const { runBudget } = await import("../../../../src/agent-core/control/budget-scope.js");

// ---- clock ----
const realImmediate = setImmediate;
const realTimeout = setTimeout;
const realNow = Date.now;
let now = realNow();
let seq = 0;
type Timer = { due: number; cb: () => void; seq: number; every?: number };
const timers = new Map<any, Timer>();
const arm = (cb: () => void, ms: number | undefined, every: boolean) => {
  const delay = Math.max(1, Math.trunc(ms ?? 1) || 1);
  const handle = { unref: () => handle, ref: () => handle };
  timers.set(handle, { due: now + delay, cb, seq: seq++, ...(every ? { every: delay } : {}) });
  return handle;
};
globalThis.setTimeout = ((cb: () => void, ms?: number) => arm(cb, ms, false)) as any;
globalThis.setInterval = ((cb: () => void, ms?: number) => arm(cb, ms, true)) as any;
globalThis.clearTimeout = ((handle: any) => void timers.delete(handle)) as any;
globalThis.clearInterval = globalThis.clearTimeout as any;
Date.now = () => now;
const drain = async () => {
  for (let i = 0; i < 8; i++) await new Promise<void>((done) => realImmediate(done));
};
async function advance(ms: number) {
  const target = now + ms;
  for (;;) {
    await drain();
    let next: [any, Timer] | undefined;
    for (const entry of timers) {
      if (entry[1].due > target) continue;
      if (!next || entry[1].due < next[1].due || (entry[1].due === next[1].due && entry[1].seq < next[1].seq)) next = entry;
    }
    if (!next) break;
    const [handle, timer] = next;
    now = timer.due;
    if (timer.every) {
      timer.due += timer.every;
      timer.seq = seq++;
    } else timers.delete(handle);
    try {
      timer.cb();
    } catch (error: any) {
      trace.push(["uncaught", error.message]);
    }
  }
  now = target;
  await drain();
}
const later = (ms: number) => new Promise<void>((done) => void setTimeout(done, ms));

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
const clean = (value: any): any => (value === undefined ? null : sortKeys(JSON.parse(JSON.stringify(value))));

let trace: any[] = [];
process.on("unhandledRejection", (reason) => void trace.push(["unhandled", String((reason as any)?.message ?? reason)]));
process.on("uncaughtException", (error) => void trace.push(["uncaught", error.message]));
const ticker = async (ticks: number) => {
  for (let i = 1; i <= ticks; i++) {
    await Promise.resolve();
    trace.push(["tick", i, logs.length, trace.length]);
  }
};

const git = (cwd: string, ...args: string[]) =>
  execFileSync("git", ["-c", "user.email=a@example.invalid", "-c", "user.name=a", "-c", "commit.gpgsign=false", ...args], {
    cwd,
    stdio: ["ignore", "pipe", "pipe"],
  }).toString();

/** Writes `files` and commits them (or nothing) under this message. */
const commitFiles = (root: string, files: Record<string, string> | undefined, message: string) => {
  for (const [name, text] of Object.entries(files ?? {})) writeFileSync(join(root, name), text);
  if (files) git(root, "add", "--", ...Object.keys(files));
  git(root, "commit", "-q", "--allow-empty", "-m", message);
};
const branchOff = (root: string, name: string, files?: Record<string, string>, from = "main") => {
  git(root, "checkout", "-q", "-b", name, from);
  commitFiles(root, files, name);
  git(root, "checkout", "-q", "main");
};
const sizes = (attachments: any) =>
  attachments?.map((a: any) => ({ ...a, ...(a.data ? { data: a.data.length } : {}) }));

async function play(scenario: any): Promise<any> {
  const setup = scenario.setup ?? {};
  const dir = mkdtempSync(join(tmpdir(), "w8x-"));
  now = Math.max(realNow(), now) + 1000;
  const start = now;
  timers.clear();
  trace = [];
  logs = [];
  (ProviderHealthRegistry as any).instance = undefined;
  const storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  const goals = setup.goals === false ? undefined : new GoalStorage(join(dir, "goals.db"));
  goals?.initialize();

  let root: string | undefined;
  if (setup.git) {
    // A folder of one length on every machine: a message is cut after it named the folder.
    root = mkdtempSync("/tmp/w8g-");
    git(root, "init", "-q", "-b", "main");
    for (const [key, value] of [["user.email", "a@example.invalid"], ["user.name", "a"], ["commit.gpgsign", "false"]]) {
      git(root, "config", key!, value!);
    }
    git(root, "commit", "-q", "--allow-empty", "-m", "base");
  }

  // Scripts by the token the prompt carries: each use takes the next one, the last one stays.
  const scripts = new Map<string, any[]>(Object.entries(setup.runs ?? {}).map(([k, v]) => [k, [...(v as any[])]]));
  const admissions = new Map<string, any[]>(Object.entries(setup.admission ?? {}).map(([k, v]) => [k, [...(v as any[])]]));
  const take = (map: Map<string, any[]>, prompt: string) => {
    for (const [token, list] of map) {
      if (prompt.includes(token)) return list.length > 1 ? list.shift() : list[0];
    }
    return undefined;
  };

  const under = (path?: string) => (path?.startsWith(dir) ? path.slice(dir.length) : path);

  const runner = (mode: string) => ({
    run: async (request: any, io: any) => {
      const script = take(scripts, request.prompt) ?? {};
      trace.push(["run", mode, clean({
        prompt: request.prompt, workerMode: request.workerMode, taskRunId: request.taskRunId, chatId: request.chatId,
        supervisorMode: request.supervisorMode, workspacePolicy: request.workspacePolicy,
        lease: under(request.workspaceLease?.path), retained: request.workspaceLeaseRetained,
        conversationId: request.conversationId, userId: request.userId, attachments: sizes(request.attachments),
        userContent: request.userContent, assignedProvider: request.assignedProvider,
        assignedModel: request.assignedModel, goalContext: request.goalContext, monitorScope: request.monitorScope,
      })]);
      if (script.scopes) trace.push(["scopes", clean(runProvenance()), clean(currentRunDesignDoc()), runBudget() !== undefined]);
      const signal: AbortSignal = io.externalSignal;
      const stopped = new Promise<never>((_, reject) => {
        const stop = () => reject(new Error("This operation was aborted"));
        if (signal.aborted) stop();
        else signal.addEventListener("abort", stop, { once: true });
      });
      stopped.catch(() => {});
      const work = (async () => {
        let at = 0;
        for (const step of script.progress ?? []) {
          await later(step.at - at);
          at = step.at;
          io.onEvent(step.update);
        }
        for (const usage of script.usage ?? []) request.onUsage?.(usage);
        if (script.wait) await later(script.wait);
        if (script.branch) branchOff(root!, script.branch, script.files);
        if (script.hang) await new Promise<never>(() => {});
      })();
      if (script.ignoreAbort) await work;
      else await Promise.race([work, stopped]);
      if (script.throws) throw new Error(script.throws);
      return {
        status: script.status ?? "completed", finalText: script.text ?? "done", finalSummary: script.text ?? "done",
        reason: script.reason, provider: "mock", model: script.model, catalogVersion: "v", assignmentVersion: 0,
        touchedFiles: script.touched ?? [], toolTrace: script.trace ?? [], verificationResults: [], reviewFindings: [],
        artifacts: [],
      };
    },
  });

  const tree = (spec: any) => ({
    rootId: spec.root,
    sessionId: "session",
    taskDescription: spec.task ?? "a goal",
    createdAt: start,
    nodes: new Map(spec.nodes.map((n: any) => [
      n.id,
      { depth: 0, dependsOn: [], status: "pending", createdAt: start, updatedAt: start, ...n },
    ])),
  });

  let toolRan: () => void = () => {};
  // A task's own orchestrator, which has no supervisor.
  const plain: any = { __runner: runner };
  const orchestrator: any = {
    __runner: runner,
    setLivenessCallback: (callback: () => void) => void (toolRan = callback),
  };
  if (setup.admission !== undefined) {
    orchestrator.evaluateSupervisorAdmission = async (params: any) => {
      const script = take(admissions, params.prompt) ?? { direct: "low_complexity" };
      trace.push(["admission", clean({
        prompt: params.prompt, chatId: params.chatId, taskRunId: params.taskRunId, goalTree: params.goalTree?.rootId,
        workspacePolicy: params.workspacePolicy, nodeWorkspaces: params.nodeWorkspaces,
        lease: under(params.workspaceLease?.path), channelType: setup.wide ? params.channelType : undefined,
        conversationId: params.conversationId, userId: params.userId, attachments: sizes(params.attachments),
        userContent: params.userContent,
      })]);
      if (script.throws) throw new Error(script.throws);
      if (script.direct) return { path: "direct_worker", reason: script.direct };
      const s = script.supervisor;
      if (s.activated) await params.onActivated?.({ markdown: s.activated });
      if (s.tree) params.onGoalDecomposed?.(tree(s.tree));
      if (s.secondTree) params.onGoalDecomposed?.(tree(s.secondTree));
      for (const at of s.alive ?? []) {
        await later(at);
        params.onLiveness?.();
      }
      for (const markdown of s.updates ?? []) await params.reportUpdate?.(markdown);
      for (const usage of s.usage ?? []) params.onUsage?.(usage);
      if (s.wait) await later(s.wait);
      if (s.branch) branchOff(root!, s.branch, s.files, s.from);
      const nodes = (s.nodes ?? []).map((n: any) => ({
        nodeId: n.id, status: n.status ?? "ok", output: n.output ?? "out", artifacts: n.artifacts ?? [],
        toolResults: (n.toolResults ?? []).map((t: any) => ({
          toolCallId: "c", content: t.content, isError: t.isError, metadata: t.toolName ? { toolName: t.toolName } : undefined,
        })),
        ...(n.terminalKey ? { terminalKey: n.terminalKey } : {}),
        ...(n.infrastructureFault ? { infrastructureFault: true } : {}),
        provider: "mock", model: n.model ?? "m1", cost: 0, duration: 0,
        ...(n.blockedReason ? { blockedReason: n.blockedReason } : {}),
      }));
      return {
        path: "supervisor", reason: "eligible",
        result: {
          success: s.success ?? false, partial: s.partial ?? false, output: s.output ?? "",
          totalNodes: nodes.length, succeeded: s.succeeded ?? 0, failed: s.failed ?? 0, blocked: s.blocked ?? 0,
          skipped: s.skipped ?? 0, totalCost: 0, totalDuration: 0, nodeResults: nodes,
          ...(s.notVerified === undefined ? {} : { verification: { notVerified: s.notVerified } }),
        },
      };
    };
  }

  let leases = 0;
  const leaseSetup = setup.leases;
  const leaseManager: any = leaseSetup && {
    acquireLease: async (request: any) => {
      const n = leases++;
      const script = (leaseSetup.commits ?? [])[n] ?? {};
      // A missing workspace has a path of one length on every machine: a result quotes it.
      const path = script.missing ? `/nonexistent-w8/lease-${n}` : join(dir, `lease-${n}`);
      if (!script.missing) mkdirSync(path);
      trace.push(["acquire", clean(request)]);
      if (script.acquireThrows) throw new Error(script.acquireThrows);
      return {
        id: `l${n}`, path, leaseRoot: dir, kind: "temp-copy", sourceRoot: dir, createdAt: now,
        commit: async () => {
          trace.push(["commit", n]);
          if (script.commitThrows) throw new Error(script.commitThrows);
          if (script.wait) await later(script.wait);
          return {
            written: [], conflicts: [], removed: [], deleted: [], failed: [], quarantined: 0,
            ...script.result,
          };
        },
        release: async () => {
          trace.push(["release", n]);
          if (script.releaseThrows) throw new Error(script.releaseThrows);
        },
      };
    },
    dispose: async () => void trace.push(["dispose"]),
  };

  let reservations = 0;
  const walletState = { exceeded: false, refuse: 0, canSpend: true, ...(setup.wallet ?? {}) };
  const daemon = setup.tracker || setup.realWallet ? new DaemonStorage(join(dir, "daemon.db")) : undefined;
  daemon?.initialize();
  daemon?.migrateAgentBudget();
  daemon?.migrateBudgetSource();
  const realWallet: any = setup.realWallet && new UnifiedBudgetManager(
    daemon as any, { emit: (name: string) => void trace.push(["budget", name]) }, setup.realWallet,
  );
  const wallet: any = realWallet ?? (setup.wallet && {
    reserveIfAffordable: (estimate: number, source: string, sourceId?: string) => {
      trace.push(["reserve", estimate, source, sourceId ?? null]);
      if (walletState.reserveThrows) throw new Error("wallet unreadable");
      if (walletState.refuse > 0) {
        walletState.refuse--;
        return undefined;
      }
      return `res${reservations++}`;
    },
    release: (id: string) => void trace.push(["releaseReservation", id]),
    getTaskReservationUsd: () => {
      if (walletState.estimateThrows) throw new Error("estimate unreadable");
      return 1.5;
    },
    isGlobalExceeded: (options?: any) => {
      trace.push(["isGlobalExceeded", options?.ignoreReservationId ?? null]);
      if (walletState.throws) throw new Error("wallet unreadable");
      return walletState.exceeded;
    },
    canSpend: (estimate: number, source: string, sourceId?: string) => {
      trace.push(["canSpend", estimate, source, sourceId ?? null]);
      return walletState.canSpend;
    },
    recordCost: (cost: number, source: string, metadata: any) =>
      {
      trace.push(["recordCost", cost, source, clean(metadata)]);
      if (walletState.recordThrows) throw new Error("database is locked");
    },
  });

  const monitor: any = setup.monitor && {
    ...Object.fromEntries(
      ["requestStart", "joinEpisode", "requestEnd", "joinEpisodeEnd"].map((name) => [
        name, (...args: any[]) => void trace.push([name, ...args.map(clean)]),
      ]),
    ),
    // The tree itself goes by its root.
    goalDecomposed: (scope: string, goalTree: any, monitorScope?: string) =>
      void trace.push(["goalDecomposed", scope, goalTree.rootId, clean(monitorScope)]),
  };
  const bus: any = { emit: (name: string, payload: any) => void trace.push(["bus", name, clean(payload)]) };

  const decomposer = setup.decomposer ? new GoalDecomposer({ chat: async () => ({ text: "" }) } as any) : undefined;
  let executor: any;
  let manager: any;
  const controllers = new Map<string, AbortController>();
  const created: string[] = [];
  const boot = () => {
    executor = new BackgroundExecutor({
      orchestrator,
      concurrencyLimit: setup.concurrency,
      taskInactivityTimeoutMs: setup.inactivity,
      streamInitialTimeoutMs: setup.stream,
      projectPath: root,
      decomposer,
      goalStorage: goals,
      daemonEventBus: setup.bus ? bus : undefined,
      workspaceLeaseManager: leaseManager,
    });
    // No submit option names a parent episode; the task that reaches the queue does.
    if (setup.monitorScope !== undefined) {
      const enqueue = executor.enqueue.bind(executor);
      executor.enqueue = (task: any, ...rest: any[]) => enqueue({ ...task, monitorScope: setup.monitorScope }, ...rest);
    }
    // No product code gives a task an estimate of its own: set it on the task that reaches the queue.
    if (setup.estimates !== undefined) {
      const enqueue = executor.enqueue.bind(executor);
      executor.enqueue = (task: any, ...rest: any[]) => {
        const own = Object.entries(setup.estimates).find(([tag]) => task.prompt.startsWith(tag));
        return enqueue(own ? { ...task, estimatedCostUsd: Number(own[1]) } : task, ...rest);
      };
    }
    manager = new TaskManager(storage, executor, goals);
    for (const name of ["created", "progress", "completed", "failed", "blocked", "cancelled", "paused", "status"]) {
      manager.on(`task:${name}`, (...args: any[]) => {
        if (name === "created") {
          created.push(args[0].id);
          trace.push(["event", name, args[0].id, args[0].prompt]);
        } else trace.push(["event", name, ...args.map(clean)]);
      });
    }
    // The first calls of a method that a scenario makes throw, as its script says call by call.
    const faults = new Map<string, number[]>(Object.entries(setup.faults ?? {}).map(([k, v]) => [k, [...(v as number[])]]));
    executor.setTaskManager(setup.faults === undefined ? manager : new Proxy(manager, {
      get: (target: any, name: any) => {
        const found = target[name];
        if (typeof found !== "function") return found;
        return (...args: any[]) => {
          if (faults.get(name)?.shift()) throw new Error(`${name} broke`);
          return found.apply(target, args);
        };
      },
    }));
    if (setup.ledgerRefuses) {
      daemon!.getDatabase()!.exec("CREATE TRIGGER ledger_refuses BEFORE INSERT ON budget_entries BEGIN SELECT RAISE(ABORT, 'database is locked'); END");
    }
    if (setup.tracker) {
      executor.setDaemonBudgetTracker(new BudgetTracker(daemon as any, { dailyBudgetUsd: 1, warnPct: 0.8 } as any));
    }
    if (wallet) executor.setUnifiedBudgetManager(wallet);
    if (monitor && setup.monitor !== "late") executor.setMonitorLifecycle(monitor);
    if (setup.bus) executor.setWorkspaceBus(bus);
    executor.setWorkspaceCommittedListener((info: any) => {
      trace.push(["committed", clean(info)]);
      if (setup.listenerThrows) throw new Error("listener broke");
    });
    if (setup.hook) {
      executor.setDevKnowledgeCompletionHook((note: any) => {
        trace.push(["note", clean(note)]);
        if (setup.hook === "throws") throw new Error("hook broke");
      });
    }
    if (setup.campaignDoc) {
      executor.setCampaignDesignDocs(() => {
        if (setup.campaignDoc === "throws") throw new Error("no such campaign");
        return { text: "doc", path: "docs/gdd.md" };
      });
    }
  };
  boot();
  const ref = (n: any) => (typeof n === "string" ? n : (created[n] ?? "task_missing"));

  const envelopes = new Map<string, AbortController>();
  let endReplay: (carried: boolean) => void = () => {};
  let lock: any;
  const steps: any[] = [];
  for (const op of scenario.ops) {
    trace = [];
    logs = [];
    if (op.ticks) void ticker(op.ticks);
    try {
      switch (op.op) {
        case "submit": {
          const options = { ...(op.options ?? {}) };
          if (options.parentId !== undefined) options.parentId = ref(options.parentId);
          if (options.goalTree) options.goalTree = tree(options.goalTree);
          if (options.orchestrator) options.orchestrator = plain;
          if (options.attachments) {
            options.attachments = options.attachments.map((a: any) => ({ ...a, ...(a.data ? { data: Buffer.from(a.data) } : {}) }));
          }
          manager.submit(op.chat ?? "c1", op.channel ?? "web", op.prompt, options);
          break;
        }
        case "submitMany": {
          let threw: any = null;
          for (let i = 0; i < op.count; i++) {
            try {
              manager.submit(`m${i}`, "web", `${op.prompt} ${i}`, {});
            } catch (error: any) {
              threw = [i, error.message];
            }
          }
          trace = [["submittedMany", threw, trace.filter((t) => t[0] === "run").length]];
          logs = logs.filter((l) => l.level === "error");
          break;
        }
        case "cancel": manager.cancel(ref(op.t), op.reason ? { reason: op.reason } : undefined); break;
        case "advance": await advance(op.ms); break;
        case "pause": executor.pauseConversation(op.key); break;
        case "resume": executor.resumeConversation(op.key); break;
        case "running": trace.push(["running", executor.hasRunningTasks()]); break;
        case "shutdown": {
          let done = false;
          void executor.shutdown().then(() => (done = true));
          await advance(op.ms ?? 1);
          trace.push(["shutdownDone", done]);
          break;
        }
        case "restart": {
          // The process ends: its timers go with it.
          timers.clear();
          boot();
          break;
        }
        case "providerDown": {
          const health = ProviderHealthRegistry.getInstance();
          health[op.how as "recordOverloaded"](op.name, op.error ?? "overloaded");
          break;
        }
        case "providerUp": ProviderHealthRegistry.getInstance().recordSuccess(op.name); break;
        case "wallet": Object.assign(walletState, op.set); break;
        case "status": trace.push(["status", clean(manager.getStatus(ref(op.t))?.status)]); break;
        // A stop that meets the run where the last operation left it.
        case "yield": for (let i = 0; i < op.n; i++) await Promise.resolve(); break;
        case "sleep": await advance(op.ms); break;
        case "envelope": {
          const controller = new AbortController();
          envelopes.set(op.run, controller);
          void (async () => {
            const lease = op.callerLease ? await leaseManager.acquireLease({ label: "caller" }) : undefined;
            const done = await executor.runWorkerEnvelope(orchestrator, {
              mode: op.mode ?? "delegated", prompt: op.prompt, signal: controller.signal, chatId: "c1", taskRunId: op.run,
              channelType: "web", onProgress: (update: any) => void trace.push(["envelopeProgress", clean(update)]),
              ...(op.params ?? {}), ...(lease ? { workspaceLease: lease } : {}),
              ...(op.sourceRoot ? { workspaceSourceRoot: dir } : {}),
            });
            trace.push(["envelope", op.run, done.output, done.workerResult.status, clean(done.workerResult.reason)]);
          })().catch((error: any) => void trace.push(["envelopeThrew", op.run, error.message]));
          break;
        }
        case "abortEnvelope": envelopes.get(op.run)!.abort(); break;
        case "tool": toolRan(); break;
        case "liveness": notifyTaskLiveness(op.chat); break;
        case "attachMonitor": executor.setMonitorLifecycle(monitor); break;
        case "replay":
          void replayByHand(manager, ref(op.t), async () => ({
            status: "resumed", carried: new Promise<boolean>((done) => (endReplay = done)),
          }));
          break;
        case "replayed": endReplay(op.carried); break;
        case "repo":
          for (const step of op.steps) {
            if (step.commit) commitFiles(root!, step.files, step.commit);
            else if (step.branch) branchOff(root!, step.branch, step.files);
            else if (step.git) git(root!, ...step.git);
            else for (const [name, text] of Object.entries(step.write)) writeFileSync(join(root!, name), text as string);
          }
          break;
        case "lock": lock = await acquireProjectWriteLock(root!, {}); break;
        case "unlock": lock.release(); break;
        case "vanish":
          rmSync(join(dir, `lease-${op.lease ?? 0}`), { recursive: true, force: true });
          executor.reapLostWorkspaces();
          executor.reapStuckTasks();
          break;
        default: throw new Error(`unknown op ${op.op}`);
      }
    } catch (error: any) {
      trace.push(["threw", error.message]);
    }
    // Real subprocesses (git) finish in real time, before anything is read.
    if (op.io) await new Promise<void>((done) => void realTimeout(done, op.io));
    // `still`: the next operation meets the run where this one left it.
    if (!op.still) await advance(1);
    // The length of a text that names this machine's folder; the text itself is in the trace.
    if (scenario.ops.some((o: any) => o.op === "vanish")) for (const line of logs) delete line.resultLength;
    steps.push({ op: op.op, trace, logs: logs.map(sortKeys) });
  }

  const rows = (file: string, sql: string) => {
    const db = new (Database as any)(join(dir, file));
    const found = db.prepare(sql).all();
    db.close();
    return found.map(sortKeys);
  };
  const result = {
    steps,
    tasks: rows("tasks.db", "SELECT * FROM tasks ORDER BY rowid"),
    progress: rows("tasks.db", "SELECT task_id, message, timestamp FROM task_progress ORDER BY id"),
    goals: goals ? rows("goals.db", "SELECT root_id, status FROM goal_trees ORDER BY rowid") : [],
    branches: root ? git(root, "log", "--all", "--format=%s", "--topo-order").split("\n").filter(Boolean).sort() : [],
    merged: root ? git(root, "log", "main", "--format=%s").split("\n").filter((s) => s && !s.startsWith("Merge")).sort() : [],
    ...(daemon ? {
      spent: rows("daemon.db", "SELECT cost_usd, model, tokens_in, tokens_out, trigger_name, agent_id, source, task_id, campaign_id FROM budget_entries ORDER BY id"),
      reserved: rows("daemon.db", "SELECT source, source_id, estimate_usd, charged_usd FROM budget_reservations"),
    } : {}),
  };
  timers.clear();
  storage.close();
  goals?.close();
  daemon?.close();
  rmSync(dir, { recursive: true, force: true });
  if (root) rmSync(root, { recursive: true, force: true });
  return normalize(result, start, dir, root);
}

/** Task ids by first appearance, times counted from the start, folders masked. */
function normalize(value: any, start: number, dir: string, root = dir): any {
  const ids = new Map<string, string>();
  const text = JSON.stringify(value)
    // As the product resolves them (a drive, on Windows) and as JSON writes them; on Unix these
    // are the names themselves.
    .split(JSON.stringify(resolve(dir)).slice(1, -1)).join("<dir>").split(JSON.stringify(resolve(root)).slice(1, -1)).join("<root>")
    .split(dir).join("<dir>").split(root).join("<root>")
    // Commit ids follow the time of the commit.
    .replace(/(?<![0-9a-f])[0-9a-f]{40}(?![0-9a-f])/g, "<commit>")
    .replace(/task_[0-9a-f]{8}/g, (id) => ids.get(id) ?? (ids.set(id, `T${ids.size}`), ids.get(id)!))
    .replace(/(?<![0-9.])1[5-9][0-9]{11}(?![0-9])/g, (n) =>
      Math.abs(Number(n) - start) < 1e11 ? `${Number(n) - start}` : n);
  return JSON.parse(text);
}

const Database = (await import("better-sqlite3")).default;
const heldOut = join(outDir, "scenarios.json");
const scenarioFile = existsFixture(heldOut) ? heldOut : join(here, "scenarios.json");
const r = recorder("W8-TSK2");
for (const scenario of JSON.parse(readFixtureText(scenarioFile))) {
  await r.caseAsync(scenario.name, "world", scenario, () => play(scenario));
}
r.write();
process.exit(0);
