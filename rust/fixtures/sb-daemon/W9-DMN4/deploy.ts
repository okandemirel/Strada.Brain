// Records the original's deployment classes over the worlds of worlds.ts: what each step
// returned, every process it started with its whole environment, what was logged and emitted.
import childProcess from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { edgeWorlds } from "./edges.js";
import { BASE_CONFIG as baseConfig, BASE_ENV, systemWorlds, worlds } from "./worlds.js";

type Json = Record<string, any>;

// record.mjs hands the seed through: `SB_SEED=system` records the system's own worlds,
// `SB_SEED=edges` those of edges.ts.
const SYSTEM = process.env.SB_SEED === "system";
const EDGES = process.env.SB_SEED === "edges";
const recorded = SYSTEM ? systemWorlds : EDGES ? edgeWorlds : worlds;

let trace: Json = { spawns: [], logs: [], events: [] };

/** Microtask turns since the last call or the last child that closed, for the edge worlds. */
let tick: number | "later" = "later";
let counting = 0;
function restart(): void {
  tick = 0;
  const mine = ++counting;
  void (async () => {
    for (let i = 1; i <= 60; i++) {
      await null;
      if (mine !== counting) return;
      tick = i;
    }
    tick = "later";
  })();
}
for (const event of ["unhandledRejection", "uncaughtException"]) {
  process.on(event, (error: any) => {
    if (!EDGES) throw error;
    trace.events.push({ event, message: error.message });
  });
}
const realSpawn = childProcess.spawn;
(childProcess as any).spawn = (file: string, args: string[], options: Json) => {
  // A spawn Node refuses reaches no system call, so it is not one.
  const child = realSpawn(file, args, options as any);
  // The `close` of one that never started has no fixed place among the turns.
  if (EDGES) child.on("close", (code) => { if (code === null || code >= 0) restart(); });
  trace.spawns.push({
    file, args, cwd: options.cwd,
    env: Object.fromEntries(Object.entries(options.env ?? process.env).filter(([, v]) => v !== undefined).sort(([a], [b]) => (a < b ? -1 : 1))),
    detached: options.detached ?? false,
    windowsHide: options.windowsHide ?? false,
    stdio: options.stdio,
  });
  return child;
};
syncBuiltinESMExports();

const { ReadinessChecker } = await import("../../../../src/daemon/deployment/readiness-checker.js");
const { DeploymentExecutor } = await import("../../../../src/daemon/deployment/deployment-executor.js");
const { validateScriptPath } = await import("../../../../src/daemon/deployment/validate-script-path.js");
const { DeployTrigger } = await import("../../../../src/daemon/triggers/deploy-trigger.js");
const { registerDeployApprovalBridge } = await import("../../../../src/daemon/triggers/deploy-approval-bridge.js");
const { proposeDeployment } = await import("../../../../src/daemon/daemon-cli.js");
const { CircuitBreaker } = await import("../../../../src/daemon/resilience/circuit-breaker.js");
const { ApprovalQueue } = await import("../../../../src/daemon/security/approval-queue.js");
const { DaemonSecurityPolicy } = await import("../../../../src/daemon/security/daemon-security-policy.js");
const { HeartbeatLoop } = await import("../../../../src/daemon/heartbeat-loop.js");
const { BudgetTracker } = await import("../../../../src/daemon/budget/budget-tracker.js");
const { DaemonStorage } = await import("../../../../src/daemon/daemon-storage.js");
const { TriggerRegistry } = await import("../../../../src/daemon/trigger-registry.js");
const { TypedEventBus } = await import("../../../../src/core/event-bus.js");

const rec = recorder("W9-DMN4");
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function until(state: () => boolean) {
  for (let i = 0; i < 3000 && !state(); i++) await sleep(20);
  if (!state()) throw new Error("the state never came");
}
/** Times differ on every run: a number stays a number. */
const TIMES = new Set(["proposedAt", "approvedAt", "duration", "durationMs", "timestamp", "readinessTimestamp", "createdAt", "expiresAt", "decidedAt", "expiredAt"]);
const blank = (value: any): any => {
  if (Array.isArray(value)) return value.map(blank);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).filter(([, v]) => v !== undefined)
    .map(([k, v]) => [k, TIMES.has(k) && typeof v === "number" && (v !== 0 || k.startsWith("duration")) ? "<time>" : blank(v)]));
};

const ownEnv = { ...process.env };
const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g;

async function run(name: string): Promise<unknown[]> {
  const world = recorded[name]!;
  const base = realpathSync(mkdtempSync(join(tmpdir(), "sb-deploy-")));
  const root = join(base, "project");
  mkdirSync(join(root, "home"), { recursive: true });
  const place = (text: string) => text.split("$ROOT").join(root);
  for (const file of world.files ?? []) {
    const at = resolve(root, file.path);
    mkdirSync(dirname(at), { recursive: true });
    writeFileSync(at, file.body);
    chmodSync(at, file.mode ?? 0o644);
    utimesSync(at, 1_700_000_000, 1_700_000_000);
  }
  for (const link of world.links ?? []) symlinkSync(place(link.target), resolve(root, link.path));

  const env = Object.fromEntries(Object.entries(world.env ?? BASE_ENV).map(([k, v]) => [k, place(v as string)]));
  for (const key of Object.keys(process.env)) delete process.env[key];
  Object.assign(process.env, env);

  const config: any = { ...baseConfig, ...(world.config ?? {}) };
  const projectRoot = world.root ? place(world.root) : root;
  const logger: any = {};
  for (const level of ["debug", "info", "warn", "error"]) {
    logger[level] = (message: string, meta?: Json) => { trace.logs.push({ level, message, ...(meta === undefined ? {} : { meta: blank(meta) }), ...(EDGES ? { tick } : {}) });
      if (world.refuses?.some((part) => message.includes(part))) throw new Error("the log is full");
    };
  }

  const storage = new DaemonStorage(join(base, "daemon.db"));
  storage.initialize();
  const bus = new TypedEventBus<any>();
  for (const event of ["daemon:approval_requested", "daemon:approval_decided", "daemon:trigger_fired", "daemon:trigger_failed", "daemon:trigger_deduplicated"]) {
    bus.on(event, (payload: Json) => { trace.events.push({ event, ...blank(payload) }); });
  }
  const queue = new ApprovalQueue(storage, 30, bus);
  if (world.eager) bus.on("daemon:approval_requested", (payload: Json) => { queue.approve(payload.approvalId, "at once"); });
  const breaker = new CircuitBreaker(2, 3_600_000, 3_600_000);
  const checker = new ReadinessChecker(config, projectRoot, logger);
  let executor: InstanceType<typeof DeploymentExecutor>;
  const open = () => new DeploymentExecutor(config, projectRoot, logger, storage.getDatabase(), { circuitState: () => breaker.getState() });
  let trigger: InstanceType<typeof DeployTrigger>;
  let loop: InstanceType<typeof HeartbeatLoop>;
  const registry = new TriggerRegistry();
  const needsExecutor = () => {
    if (executor) return;
    executor = open();
    trigger = new DeployTrigger(checker, queue, breaker, executor, config, logger);
    registry.register(trigger);
    registerDeployApprovalBridge(bus, queue, trigger, logger);
    const loopConfig: any = {
      heartbeat: { intervalMs: 2_000_000_000, idlePause: false },
      security: { approvalTimeoutMin: 30, autoApproveTools: [] },
      budget: { dailyBudgetUsd: 10, warnPct: 0.8 },
      backoff: { baseCooldownMs: 300_000, maxCooldownMs: 3_600_000, failureThreshold: 2 },
      triggerFireRetentionDays: 30,
    };
    const tasks: any = { on() {}, off() {}, getStatus: () => null, hasActiveForegroundTasks: () => false, submit: () => { throw new Error("no task here"); } };
    const policy = new DaemonSecurityPolicy(() => ({ readOnly: false }), queue, new Set(), false);
    loop = new HeartbeatLoop(registry, tasks, new BudgetTracker(storage, loopConfig.budget), policy, queue, storage, undefined, bus, loopConfig, { debug() {}, info() {}, warn() {}, error() {} } as any);
  };

  const ids: string[] = [];
  const id = (ref: number | string) => (typeof ref === "number" ? ids[ref]! : ref);
  const pending = () => queue.getPending()[0];
  const settled = async () => { await until(() => !executor.isInProgress()); await sleep(100); };
  const attempt = async (call: () => unknown): Promise<Json> => {
    try {
      const value = await call();
      return value === undefined ? {} : { ok: blank(value) };
    } catch (error: any) {
      return { err: { name: error.name, message: error.message } };
    }
  };
  /** The same for an async call, with the turn its promise was heard in. */
  const timed = async (call: () => Promise<unknown>): Promise<Json> => {
    if (!EDGES) return attempt(call);
    restart();
    let heard;
    const found = await attempt(async () => { try { return await call(); } finally { heard = tick; } });
    return { ...found, tick: heard };
  };

  async function step(op: string, a: any, b: any, c: any, d: any): Promise<Json> {
    if (!["check", "invalidate", "validate"].includes(op)) needsExecutor();
    switch (op) {
      case "check": return timed(() => checker.checkReadiness(a));
      case "invalidate": return attempt(() => checker.invalidateCache());
      case "validate": return attempt(() => validateScriptPath(place(a), projectRoot));
      case "propose": return attempt(async () => { await sleep(5); const made = executor.logProposal(a); ids.push(made); return made; });
      case "execute": return timed(() => executor.execute({ id: id(a), approvedBy: b }));
      case "history": return attempt(() => executor.getHistory(a));
      case "stats": return attempt(() => executor.getStats(a));
      case "inProgress": return attempt(() => executor.isInProgress());
      case "cancel": return attempt(() => executor.cancel());
      case "cancelDuring": {
        const running = attempt(() => executor.execute({ id: id(a) }));
        // A deploy that ended wrote no marker: Windows starts no `sh` script.
        let ended = false;
        void running.then(() => { ended = true; });
        await until(() => ended || existsSync(join(root, b)));
        const cancelled = await attempt(() => executor.cancel());
        return { cancelled, result: await running };
      }
      case "while": {
        const running = attempt(() => executor.execute({ id: id(a) }));
        let ended = false;
        void running.then(() => { ended = true; });
        await until(() => ended || existsSync(join(root, b)));
        const inner = [];
        for (const [o, ...rest] of d) inner.push(await step(o, rest[0], rest[1], rest[2], rest[3]));
        writeFileSync(join(root, c), "");
        return { inner, result: await running };
      }
      case "interrupt":
        return attempt(() => { storage.getDatabase().prepare("UPDATE deployment_log SET status = 'executing' WHERE id = ?").run(id(a)); });
      case "reopen": return attempt(() => { open(); });
      case "ready": return timed(() => trigger.triggerReadinessCheck());
      case "shouldFire": return attempt(() => trigger.shouldFire(new Date(Date.now() + (a ?? 0))));
      case "fire": return attempt(async () => { await sleep(5); trigger.onFired(new Date()); const made = pending()?.params.proposalId; if (made) ids.push(made as string); });
      case "state": return attempt(() => trigger.getState());
      case "approve": return attempt(async () => { queue.approve(pending()!.id, a); await sleep(50); await settled(); });
      case "deny": return attempt(async () => { queue.deny(pending()!.id, a); await sleep(50); });
      case "expire": return attempt(() => { storage.getDatabase().prepare("UPDATE approval_queue SET expires_at = 1").run(); queue.expireStale(); });
      case "enqueue": return attempt(() => { queue.enqueue(a, c, b); });
      case "audit": return attempt(() => queue.getAuditLog().map(({ id: _, ...rest }: any) => rest));
      case "start": return attempt(() => { loop.start(); });
      case "unregistered": return attempt(() => { registry.unregister("deploy-readiness"); });
      case "proposeNow": return attempt(async () => {
        const readiness = await checker.checkReadiness(true);
        await sleep(5);
        const outcome = proposeDeployment({ heartbeatLoop: loop, deployTrigger: trigger } as any, readiness);
        const made = pending()?.params.proposalId as string | undefined;
        if (made && !ids.includes(made)) ids.push(made);
        return outcome;
      });
      case "proposeWithout": return attempt(async () => proposeDeployment({ heartbeatLoop: loop } as any, await checker.checkReadiness()));
      // The steps below are taken in edge worlds only.
      case "release": return attempt(async () => { writeFileSync(join(root, "release"), ""); await settled(); });
      case "query": return attempt(() => storage.getDatabase().prepare(a).all());
      case "sql": return attempt(() => { storage.getDatabase().exec(a); });
      case "close": return attempt(() => { storage.getDatabase().close(); });
      case "decide": return attempt(async () => { restart(); queue[a as "approve" | "deny"](pending()!.id, b); await sleep(50); });
      case "decideAll": return attempt(async () => {
        const all = queue.getPending();
        restart();
        for (const entry of all) queue[a as "approve" | "deny"](entry.id, b);
        await sleep(50);
        await settled();
      });
      case "together": return { inner: await Promise.all((a as any[]).map(([o, ...rest]) => step(o, rest[0], rest[1], rest[2], rest[3]))) };
      case "checkFor": return attempt(async () => {
        restart();
        const check = checker.checkReadiness().then(() => "settled", () => "refused");
        return Promise.race([check, sleep(a).then(() => "waiting")]);
      });
      default: throw new Error(op);
    }
  }

  const steps: unknown[] = [];
  for (const [op, a, b, c, d] of world.steps as any[]) {
    trace = { spawns: [], logs: [], events: [] };
    counting++;
    tick = "later";
    const result = await step(op, a, b, c, d);
    // What the step set off in this turn of the loop belongs to it.
    if (EDGES) for (let i = 0; i < 20; i++) await null;
    steps.push({ op, ...result, ...trace });
  }
  // A deploy still running has its say in this world, not in the next.
  if (EDGES && executor!) {
    trace = { spawns: [], logs: [], events: [] };
    await settled();
    steps.push({ op: "end", ...trace });
  }
  if (loop!) await attempt(() => loop.stop());
  storage.close();
  for (const key of Object.keys(process.env)) delete process.env[key];
  Object.assign(process.env, ownEnv);
  rmSync(base, { recursive: true, force: true });

  // Ids in the order they appear, the project folder as $ROOT. In the JSON text a `\` of Windows is
  // written twice, or four times in JSON held by a string.
  const seen: string[] = [];
  const escaped = (folder: string) => JSON.stringify(folder).slice(1, -1);
  let masked = JSON.stringify(steps).replace(/(readinessTimestamp\\":)[1-9]\d*/g, "$1\\\"T\\\"");
  for (const [folder, mark] of [[root, "$ROOT"], [base, "$BASE"]] as const) {
    for (const spelled of [escaped(escaped(folder)), escaped(folder), folder]) masked = masked.split(spelled).join(mark);
  }
  // The drive of `path.resolve("/")`.
  if (process.platform === "win32") masked = masked.split(`${process.cwd().slice(0, 2)}\\`).join("$DRIVE\\");
  const text = masked
    .replace(UUID, (found) => `<id${(seen.includes(found) ? seen.indexOf(found) : seen.push(found) - 1) + 1}>`);
  return JSON.parse(text);
}

for (const [name, world] of Object.entries(recorded)) {
  await rec.caseAsync(name, "world", world, () => run(name));
}
rec.write();
process.exit(0);
