// Plays the scenarios of `scenarios.json` (the one in the folder the fixture is written to, else the
// one next to this script) on the original chat command handler, and records per step the replies,
// every call on every service, the log lines and the result. `sb-tasks/tests/command_handler_replay.rs`
// plays the same steps on the port.
//
// Every scenario starts at the same time of a fixed date. The clock stands still at the start of a scenario and only `advance` moves it. A task's `ago` is
// counted back from that start, its `at` is absolute.
import { mkdtempSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { CommandHandler, chatInstanceAuthority } from "../../../../src/tasks/command-handler.js";
import { chatWorkStore } from "../../../../src/tasks/chat-work-store.js";
import { DMPolicy } from "../../../../src/security/dm-policy.js";
import { existsFixture, readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const outDir = dirname(process.env.SB_REPLAY_OUT!);

// ---- clock ----
const realImmediate = setImmediate;
/** Where every scenario starts, on both sides: the age of a task with an absolute time is in the replies. */
const START = 1_990_000_000_000;
let now = START;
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
    try {
      next[1].cb();
    } catch (error) {
      trace.push(["uncaught", String(error)]);
    }
  }
  now = target;
  await drain();
}

// ---- logs and trace ----
let trace: any[] = [];
createLogger("debug", join(mkdtempSync(join(tmpdir(), "w8log-")), "log"));
const sortKeys = (value: any): any =>
  Array.isArray(value)
    ? value.map(sortKeys)
    : value && typeof value === "object"
      ? Object.fromEntries(Object.keys(value).sort().map((k) => [k, sortKeys(value[k])]))
      : value;
const clean = (value: any): any => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
for (const level of ["error", "warn", "info", "debug"] as const) {
  (getLogger() as any)[level] = (message: string, meta?: object) => {
    trace.push(["log", level, message, meta ? sortKeys(clean(meta)) : null]);
  };
}
process.on("unhandledRejection", (reason: any) => void trace.push(["unhandled", String(reason?.message ?? reason)]));

const call = (name: string, ...args: any[]) => void trace.push(["call", name, ...args.map(clean)]);
// `plain:` stands for a thrown value that is no `Error`: the text itself.
const fail = (message: string | undefined) => {
  if (message?.startsWith("plain:")) throw message.slice(6);
  if (message !== undefined) throw new Error(message);
};

// ---- services ----
function makeTasks(world: any, start: number) {
  const tm = world.tm ?? {};
  const rows: any[] = (world.tasks ?? []).map((t: any) => {
    const created = t.at ?? start - (t.ago ?? 0);
    return {
      chatId: "c1", channelType: "web", title: `title of ${t.id}`, status: "executing", prompt: `prompt of ${t.id}`,
      ...t,
      createdAt: created,
      updatedAt: t.updatedAt ?? created,
      progress: (t.progress ?? []).map((p: any) => ({ timestamp: p.timestamp ?? created, message: p.message })),
    };
  });
  const find = (id: string) => rows.find((r) => r.id === id) ?? null;
  const copy = (row: any) => (row ? { ...row } : row);
  let submitted = 0;
  const throws = tm.throws ?? {};
  return {
    getStatus(id: string) {
      call("tm.getStatus", id);
      fail(throws.getStatus);
      return copy(find(id));
    },
    listTasks(chatId: string, limit?: number) {
      call("tm.listTasks", chatId, limit);
      fail(throws.listTasks);
      return rows.filter((r) => r.chatId === chatId).map(copy);
    },
    submit(chatId: string, channelType: string, prompt: string, options: any) {
      call("tm.submit", chatId, channelType, prompt, options);
      fail(throws.submit);
      const row = {
        id: `${world.submitId ?? "task_new"}_${submitted++}`, chatId, channelType, title: prompt.slice(0, 40), status: "pending",
        prompt, userId: options.userId, createdAt: now, updatedAt: now, progress: [],
      };
      rows.push(row);
      return copy(row);
    },
    cancel(id: string, options: any) {
      call("tm.cancel", id, options);
      fail(throws.cancel);
      return tm.cancel ?? true;
    },
    pauseTask(id: string) {
      call("tm.pauseTask", id);
      fail(throws.pauseTask);
      return tm.pause ?? true;
    },
    resumeTask(id: string) {
      call("tm.resumeTask", id);
      fail(throws.resumeTask);
      const patch = tm.after?.[id];
      const row = find(id);
      if (row && patch) Object.assign(row, patch);
      if (patch === null) rows.splice(rows.indexOf(row), 1);
      return (tm.resume ?? true) && row ? copy(row) : null;
    },
    findLineageRootId(id: string) {
      call("tm.findLineageRootId", id);
      fail(throws.findLineageRootId);
      return tm.roots?.[id] ?? null;
    },
    findLatestLineageTask(id: string) {
      call("tm.findLatestLineageTask", id);
      fail(throws.findLatestLineageTask);
      return copy(find(tm.latest?.[id] ?? id));
    },
    setAsideBlocked(id: string) {
      call("tm.setAsideBlocked", id);
      fail(throws.setAsideBlocked);
    },
  };
}

function makeChannel(world: any) {
  const setup = world.channel ?? {};
  const failing = new Set<string>(setup.fail ?? []);
  const send = async (kind: string, chat: string, text: string) => {
    trace.push([kind, chat, text]);
    if (failing.has(kind)) throw new Error(`${kind} failed`);
  };
  const channel: any = {
    name: "stub",
    sendText: (chat: string, text: string) => send("text", chat, text),
    sendMarkdown: (chat: string, text: string) => send("markdown", chat, text),
  };
  if (setup.confirm !== undefined) {
    channel.requestConfirmation = async (request: any) => {
      trace.push(["confirm", clean(request)]);
      if (failing.has("confirm")) throw new Error("confirm failed");
      return setup.confirm;
    };
  }
  return channel;
}

function makeProviders(setup: any) {
  const active = { ...setup.active };
  const pool = setup.pool ?? [];
  const throws = setup.throws ?? {};
  const manager: any = {
    getActiveInfo(key: string) {
      call("pm.getActiveInfo", key);
      fail(throws.getActiveInfo);
      return { ...active };
    },
    listExecutionCandidates(key: string) {
      call("pm.listExecutionCandidates", key);
      fail(throws.listExecutionCandidates);
      return pool;
    },
    listAvailable() {
      call("pm.listAvailable");
      fail(throws.listAvailable);
      return setup.available ?? [];
    },
    clearPreference(key: string) {
      call("pm.clearPreference", key);
      fail(throws.clearPreference);
      Object.assign(active, setup.afterClear ?? { isDefault: true, selectionMode: "strada-preference-bias" });
    },
    setPreference(key: string, name: string, model: string | undefined, mode: string) {
      call("pm.setPreference", key, name, model, mode);
      fail(throws.setPreference);
      Object.assign(active, { providerName: name, model: model ?? `${name}-default`, selectionMode: mode, isDefault: false });
    },
    isAvailable(name: string) {
      call("pm.isAvailable", name);
      fail(throws.isAvailable);
      return (setup.isAvailable ?? []).includes(name);
    },
  };
  if (setup.describe) {
    manager.describeAvailable = () => {
      call("pm.describeAvailable");
      fail(throws.describeAvailable);
      return setup.describe;
    };
  }
  if (setup.capabilities !== undefined) {
    manager.getProviderCapabilities = (name: string, model?: string) => {
      call("pm.getProviderCapabilities", name, model);
      return setup.capabilities;
    };
  }
  return manager;
}

function makeRouter(setup: any) {
  let preset = setup.preset ?? "balanced";
  const router: any = {
    getPreset() {
      call("router.getPreset");
      fail(setup.throws?.getPreset);
      return preset;
    },
    setPreset(p: string) {
      call("router.setPreset", p);
      fail(setup.throws?.setPreset);
      preset = p;
    },
    getRecentDecisions(n: number, key: string) {
      call("router.getRecentDecisions", n, key);
      fail(setup.throws?.getRecentDecisions);
      return setup.decisions ?? [];
    },
  };
  for (const [field, method] of [["traces", "getRecentExecutionTraces"], ["outcomes", "getRecentPhaseOutcomes"], ["scores", "getPhaseScoreboard"]]) {
    if (setup[field!] !== undefined) {
      router[method!] = (n: number, key: string) => {
        call(`router.${method}`, n, key);
        return setup[field!];
      };
    }
  }
  return router;
}

function makeSoul(setup: any) {
  let profiles: string[] = [...setup.profiles];
  let active: string = setup.active;
  return {
    getActiveProfile() {
      call("soul.getActiveProfile");
      return active;
    },
    getProfiles() {
      call("soul.getProfiles");
      fail(setup.throws?.getProfiles);
      return [...profiles];
    },
    isCustomProfile(name: string) {
      call("soul.isCustomProfile", name);
      return (setup.custom ?? []).includes(name);
    },
    async deleteProfile(name: string) {
      call("soul.deleteProfile", name);
      fail(setup.throws?.deleteProfile);
      if (!setup.delete) return false;
      profiles = profiles.filter((p) => p !== name);
      if (active === name) active = "default";
      return true;
    },
  };
}

function makeProfileStore(setup: any) {
  const stored = new Map<string, any>();
  return {
    setActivePersona(key: string, persona: string) {
      call("profiles.setActivePersona", key, persona);
      fail(setup.throws?.setActivePersona);
    },
    getProfile(key: string) {
      return stored.get(key) ?? null;
    },
    async setAutonomousMode(key: string, enabled: boolean, expiresAt?: number) {
      call("profiles.setAutonomousMode", key, enabled, expiresAt);
      fail(setup.throws?.setAutonomousMode);
      stored.set(key, { enabled, expiresAt });
    },
    async isAutonomousMode(key: string) {
      call("profiles.isAutonomousMode", key);
      const row = stored.get(key) ?? setup.stored?.[key];
      if (!row?.enabled) return { enabled: false };
      return {
        enabled: true,
        ...(row.expiresAt !== undefined ? { expiresAt: row.expiresAt, remainingMs: Math.max(0, row.expiresAt - now) } : {}),
        ...(row.in !== undefined ? { expiresAt: now + row.in, remainingMs: Math.max(0, row.in) } : {}),
      };
    },
  };
}

function makeCheckpoints(setup: any) {
  const rows = [...(setup.rows ?? [])];
  return {
    async loadLatest(chatId: string, userId?: string) {
      call("cp.loadLatest", chatId, userId);
      fail(setup.throws);
      return rows.find((r) => r.chatId === chatId && (r.userId === undefined || userId === undefined || r.userId === userId)) ?? null;
    },
    async clear(taskId: string) {
      call("cp.clear", taskId);
      fail(setup.clearThrows);
      const at = rows.findIndex((r) => r.taskId === taskId);
      if (at >= 0) rows.splice(at, 1);
    },
  };
}

function makeOrchestrator(setup: any) {
  let calls = 0;
  return {
    async continueFromCheckpoint(chatId: string, options: any) {
      call("orchestrator.continueFromCheckpoint", chatId, options);
      const list = Array.isArray(setup.continue) ? setup.continue : [setup.continue ?? { status: "resumed" }];
      const answer = list[Math.min(calls++, list.length - 1)];
      fail(answer.throws);
      if (answer.status !== "resumed") return { status: answer.status, ...(answer.reason !== undefined ? { reason: answer.reason } : {}) };
      const carried = answer.carriedThrows ? Promise.reject(new Error(answer.carriedThrows)) : Promise.resolve(answer.carried ?? false);
      return { status: "resumed", carried };
    },
    async resubmitBlockedTask(taskId: string, options: any) {
      call("orchestrator.resubmitBlockedTask", taskId, options);
      fail(setup.resubmit?.throws);
      return setup.resubmit ?? { status: "submitted" };
    },
  };
}

function makeVaults(setup: any) {
  const make = (v: any) => {
    const vault: any = {
      id: v.id,
      async stats() {
        call("vault.stats", v.id);
        fail(v.statsThrows);
        return v.stats ?? { fileCount: 1, chunkCount: 2, dbBytes: 3 };
      },
      async sync() {
        call("vault.sync", v.id);
        fail(v.syncThrows);
        return v.sync ?? { changed: 1, failed: 0, durationMs: 5 };
      },
      async init() {
        call("vault.init", v.id);
        fail(v.initThrows);
      },
    };
    if (v.watch !== false) {
      vault.startWatch = async () => {
        call("vault.startWatch", v.id);
        fail(v.watchThrows);
      };
    }
    return vault;
  };
  const vaults = (setup.list ?? []).map(make);
  return {
    get(id: string) {
      call("vaults.get", id);
      return vaults.find((v: any) => v.id === id);
    },
    list() {
      call("vaults.list");
      return [...vaults];
    },
    async createAndRegister(path: string) {
      call("vaults.createAndRegister", path);
      fail(setup.createThrows);
      const vault = make(setup.created ?? { id: "vault_new" });
      vaults.push(vault);
      return vault;
    },
    trackInit(vault: any, init: Promise<unknown>) {
      call("vaults.trackInit", vault.id);
      void init.catch(() => {});
    },
  };
}

function makeCampaign(setup: any, gate: { current?: any }) {
  const source: any = {
    describeStatus(chatId: string) {
      call("campaign.describeStatus", chatId);
      fail(setup.throws?.describe);
      return setup.snapshot ?? undefined;
    },
    async reviveByCommand(chatId: string, userId: string) {
      call("campaign.reviveByCommand", chatId, userId);
      fail(setup.throws?.revive);
      return setup.revive ?? false;
    },
  };
  if (setup.cancel !== undefined) {
    source.cancelByCommand = async (chatId: string, userId: string) => {
      call("campaign.cancelByCommand", chatId, userId);
      fail(setup.throws?.cancel);
      return setup.cancel;
    };
  }
  if (setup.gate) {
    source.setCommandGate = (g: any) => {
      call("campaign.setCommandGate");
      gate.current = g;
    };
  }
  if (setup.rows !== undefined) {
    source.describeRows = (chatId: string, milestone?: string) => {
      call("campaign.describeRows", chatId, milestone);
      fail(setup.throws?.rows);
      return setup.rows ?? undefined;
    };
  }
  if (setup.waive !== undefined) {
    source.waiveByCommand = async (chatId: string, userId: string, target: string, reason: string) => {
      call("campaign.waiveByCommand", chatId, userId, target, reason);
      fail(setup.throws?.waive);
      return setup.waive;
    };
  }
  if (setup.rejudge !== undefined) {
    source.rejudgeByCommand = (chatId: string, id?: string) => {
      call("campaign.rejudgeByCommand", chatId, id);
      fail(setup.throws?.rejudge);
      return setup.rejudge ?? undefined;
    };
  }
  return source;
}

/** A key ending in `Ago` is that long before the start, under the key without it. */
function placed(value: any, start: number): any {
  if (Array.isArray(value)) return value.map((item) => placed(item, start));
  if (!value || typeof value !== "object") return value;
  return Object.fromEntries(
    Object.entries(value).map(([key, item]) =>
      key.endsWith("Ago") ? [key.slice(0, -3), start - (item as number)] : [key, placed(item, start)]),
  );
}

/** Starts every call of `calls` at once and counts `ticks` turns of the queue beside them. */
async function together(handler: CommandHandler, step: any): Promise<void> {
  const settled = step.calls.map((c: any, at: number) => {
    const chat = c.chat ?? "c1";
    const call: Promise<unknown> = c.op === "recover"
      ? handler.tryHandleImplicitRecovery(chat, c.text, c.user, c.channel)
      : handler.handle(chat, c.command, c.args ?? [], c.user, c.channel);
    return call.then(
      (value) => void trace.push(["done", at, value ?? null]),
      (error: any) => void trace.push(["threw", at, error.name ?? "Error", error.message ?? String(error)]),
    );
  });
  for (let tick = 1; tick <= step.ticks; tick++) {
    await null;
    trace.push(["tick", tick]);
  }
  await Promise.all(settled);
}

async function play(scenario: any, index: number): Promise<any> {
  now = START;
  const start = now;
  const world = placed(scenario.world ?? {}, start);
  timers.clear();
  trace = [];
  chatWorkStore().resetTrust("ann");
  for (const row of world.trust ?? []) {
    for (let i = 0; i < row.yes; i++) chatWorkStore().use(`trust_${index}_${i}`, row.project, row.person ?? "ann", row.kind, true, []);
  }

  const channel = makeChannel(world);
  const tasks = makeTasks(world, start);
  let authority: any;
  if (world.channels) {
    const source = world.source ? { instanceStandingOf: (caller: any) => world.source[caller.userId ?? ""] } : undefined;
    authority = chatInstanceAuthority(world.channels, source);
  }
  const profiles = world.profiles ? makeProfileStore(world.profiles) : undefined;
  const dmPolicy = world.dmPolicy === false ? undefined : new DMPolicy(channel);
  let heartbeat: any;
  if (world.heartbeat) {
    const setup = world.heartbeat;
    let running = setup.running ?? false;
    heartbeat = {
      start() {
        call("heartbeat.start");
        fail(setup.throws?.start);
        running = true;
      },
      stop() {
        call("heartbeat.stop");
        fail(setup.throws?.stop);
        running = false;
      },
      isRunning() {
        call("heartbeat.isRunning");
        return running;
      },
      getDaemonStatus() {
        call("heartbeat.getDaemonStatus");
        fail(setup.throws?.getDaemonStatus);
        return { running, intervalMs: setup.intervalMs ?? 0, triggerCount: setup.triggerCount ?? 0, lastTick: null };
      },
    };
    if (setup.policy) {
      heartbeat.getSecurityPolicy = () => ({
        setAutonomousOverride: (on: boolean, expiresAt?: number) => call("policy.setAutonomousOverride", on, expiresAt),
      });
    }
  }

  const handler = new CommandHandler(
    tasks as any,
    channel,
    world.providers ? makeProviders(world.providers) : undefined,
    dmPolicy,
    profiles as any,
    world.soul ? (makeSoul(world.soul) as any) : undefined,
    world.artifacts
      ? {
          getRecentArtifactsForIdentity(key: string, options: any) {
            call("artifacts.getRecentArtifactsForIdentity", key, options);
            return world.artifacts;
          },
        } as any
      : undefined,
    world.projectScope,
    heartbeat,
    {
      ...(world.options ?? {}),
      ...(authority ? { instanceAuthority: authority } : {}),
    },
  );
  const gate: { current?: any } = {};
  if (world.router) handler.setProviderRouter(makeRouter(world.router));
  if (world.budget) {
    handler.setUnifiedBudgetManager({
      updateConfig(update: any) {
        call("budget.updateConfig", update);
        fail(world.budget.throws);
      },
    } as any);
  }
  if (world.checkpoint) handler.setTaskCheckpointStore(makeCheckpoints(world.checkpoint) as any);
  if (world.orchestrator) handler.setOrchestrator(makeOrchestrator(world.orchestrator) as any);
  if (world.vaults) handler.setVaultRegistry(makeVaults(world.vaults) as any);
  if (world.projectPath !== undefined) handler.setProjectPath(world.projectPath);
  if (world.campaign) handler.setCampaignManager(makeCampaign(world.campaign, gate));
  if (world.guardian) {
    handler.setRealTreeGuardian({
      snapshot() {
        call("guardian.snapshot");
        fail(world.guardian.throws);
        return world.guardian.snapshot;
      },
    });
  }
  if (world.measurer) {
    handler.setDeliveryMeasurer((root: string) => {
      call("measure", root);
      fail(world.measurer.throws);
      return world.measurer.report;
    });
  }

  const steps: any[] = [{ op: "setup", trace }];
  for (const step of scenario.steps) {
    trace = [];
    const chat = step.chat ?? "c1";
    const caller = {
      chatId: chat,
      ...(step.user !== undefined ? { userId: step.user } : {}),
      ...(step.channel !== undefined ? { channelType: step.channel } : {}),
    };
    try {
      switch (step.op ?? "handle") {
        case "handle":
          await handler.handle(chat, step.command, step.args ?? [], step.user, step.channel);
          break;
        case "recover":
          trace.push(["ret", await handler.tryHandleImplicitRecovery(chat, step.text, step.user, step.channel)]);
          break;
        case "gate":
          trace.push(["ret", await handler.commandGate(caller, step.command, step.args ?? [])]);
          break;
        case "campaignGate":
          trace.push(["ret", await gate.current(caller, step.command, step.args ?? [])]);
          break;
        case "advance":
          await advance(step.ms);
          break;
        case "together":
          await together(handler, step);
          break;
        case "waiting":
          trace.push(["waiting", chatWorkStore().lineageOf(step.task)?.sender ?? null]);
          break;
        default:
          throw new Error(`unknown op ${step.op}`);
      }
    } catch (error: any) {
      trace.push(["threw", error.name ?? "Error", error.message ?? String(error)]);
    }
    await advance(1);
    steps.push({ op: step.op ?? "handle", trace });
  }
  return normalize(steps, start);
}

/** Times near the start of the scenario are counted from it, as numbers and as ISO text. */
function normalize(value: any, start: number): any {
  return JSON.parse(
    JSON.stringify(value).replace(/(?<![0-9.])1[5-9][0-9]{11}(?![0-9])/g, (n) =>
      Math.abs(Number(n) - start) < 1e9 ? `${Number(n) - start}` : n)
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, (iso) =>
        Math.abs(Date.parse(iso) - start) < 1e9 ? `<${Date.parse(iso) - start}>` : iso),
  );
}

// `held.json` is recorded from `held-scenarios.json`.
const scenarioName = basename(process.env.SB_REPLAY_OUT!) === "held.json" ? "held-scenarios.json" : "scenarios.json";
const heldOut = join(outDir, scenarioName);
const scenarioFile = existsFixture(heldOut) ? heldOut : join(here, scenarioName);
const r = recorder("W8-TSK3");
let index = 0;
for (const scenario of JSON.parse(readFixtureText(scenarioFile))) {
  const at = index++;
  await r.caseAsync(scenario.name, "world", scenario, () => play(scenario, at));
}
r.write();
process.exit(0);
