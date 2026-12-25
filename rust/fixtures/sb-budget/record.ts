// Records unit W2-BUD at its public surface: every call into a collaborator, every event, log line,
// result and thrown message, in order.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-budget/record.ts \
//     rust/fixtures/sb-budget/cases.json
//
// `SB_SEED` draws other scenarios; `heldout.json` was made with one after the port.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { billedChat, billedStreamOrChatText, installProviderUsageLedger, reportFailedCallUsage, reportServedUsage } from "../../../src/agents/providers/billed-call.js";
import { forgetBilledUsage, LostUsage, mergeTokenUsage } from "../../../src/agents/providers/lost-usage.js";
import { BudgetConfigStore } from "../../../src/budget/budget-config-store.js";
import { toBudgetUsage } from "../../../src/budget/budget-types.js";
import { UnifiedBudgetManager } from "../../../src/budget/unified-budget-manager.js";
import * as campaign from "../../../src/campaign/campaign-billing.js";
import { BudgetTracker } from "../../../src/daemon/budget/budget-tracker.js";
import { createLogger } from "../../../src/utils/logger.js";

const seed = Number(process.env.SB_SEED ?? 20260101);
const next = random(seed);
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const out = recorder("sb-budget");

const T0 = 1_800_000_000_000;
let now = T0;
Date.now = () => now;
const HOUR = 3_600_000;
const PPID = process.ppid;

let trace: unknown[] = [];
// The original's log calls, seen at the logger: its ring buffer fills only once the process is
// idle. An error is written as its name and message; stacks are each runtime's own.
const logger = createLogger("debug", join(tmpdir(), "record.log"));
for (const level of ["error", "warn", "info", "debug"] as const) {
  (logger as any)[level] = (message: string, meta?: object) => {
    const plain = (v: unknown): unknown => (v instanceof Error ? { name: v.name, message: v.message } : v);
    const kept = meta === undefined ? undefined : Object.fromEntries(Object.entries(meta).filter(([, v]) => v !== undefined).map(([k, v]) => [k, plain(v)]));
    trace.push(["log", level, message, kept === undefined ? undefined : (JSON.parse(JSON.stringify(kept)) as unknown)]);
  };
}
function call(name: string, ...args: unknown[]): void {
  trace.push([name, ...args]);
}
const rel = (t: unknown): unknown => (typeof t === "number" ? t - T0 : t);
const attempt = (work: () => unknown): unknown => {
  try {
    return { ok: work() };
  } catch (error) {
    return { err: (error as Error).message };
  }
};

// ─── the storage mock ────────────────────────────────────────────────────────

const OPTIONAL = [
  "budgetTransaction", "insertBudgetEntryWithSource", "upsertBudgetReservation", "chargeBudgetReservation",
  "deleteBudgetReservation", "listBudgetReservations", "reconcileBudgetReservation", "touchBudgetOwner",
  "listBudgetOwners", "pruneBudgetOwners",
] as const;

function makeStorage(config: Record<string, string>) {
  const entries: any[] = [];
  const reservations: any[] = [];
  const owners: any[] = [];
  const faults = new Map<string, string>();
  let seq = 10;
  const enter = (name: string, ...args: unknown[]): void => {
    call(name, ...args);
    const fault = faults.get(name);
    if (fault !== undefined) {
      faults.delete(name);
      throw new Error(fault);
    }
  };
  const sum = (from: number, keep: (e: any) => boolean = () => true): number =>
    entries.filter((e) => e.timestamp >= from && keep(e)).reduce((s, e) => s + e.costUsd, 0);
  const storage: any = {
    budgetTransaction<T>(work: () => T): T {
      enter("budgetTransaction");
      const saved = JSON.stringify([entries, reservations]);
      try {
        const done = work();
        enter("commit");
        return done;
      } catch (error) {
        const [e, r] = JSON.parse(saved);
        entries.splice(0, entries.length, ...e);
        reservations.splice(0, reservations.length, ...r);
        call("rollback");
        throw error;
      }
    },
    insertBudgetEntry(entry: any) {
      enter("insertBudgetEntry", { ...entry, timestamp: rel(entry.timestamp) });
      entries.push({ ...entry });
    },
    insertBudgetEntryWithAgent() {
      throw new Error("never called by the manager");
    },
    insertBudgetEntryWithSource(entry: any) {
      enter("insertBudgetEntryWithSource", { ...entry, timestamp: rel(entry.timestamp) });
      entries.push({ ...entry });
    },
    sumBudgetSince(from: number) {
      enter("sumBudgetSince", rel(from));
      return sum(from);
    },
    sumBudgetBySource(from: number) {
      enter("sumBudgetBySource", rel(from));
      const bySource: Record<string, number> = {};
      for (const e of entries.filter((e) => e.timestamp >= from)) bySource[e.source ?? "daemon"] = (bySource[e.source ?? "daemon"] ?? 0) + e.costUsd;
      return bySource;
    },
    sumBudgetForSource(source: string, from: number) {
      enter("sumBudgetForSource", source, rel(from));
      return sum(from, (e) => (e.source ?? "daemon") === source);
    },
    sumBudgetSinceForAgent(from: number, agentId: string) {
      enter("sumBudgetSinceForAgent", rel(from), agentId);
      return sum(from, (e) => e.agentId === agentId);
    },
    getDailyHistory(from: number) {
      enter("getDailyHistory", rel(from));
      return entries.filter((e) => e.timestamp >= from).map((e, i) => ({ day: `day-${i % 3}`, source: i % 5 === 4 ? "other" : (e.source ?? null), total: e.costUsd }));
    },
    getBudgetConfig: (key: string) => config[key],
    setBudgetConfig(key: string, value: string) {
      enter("setBudgetConfig", key, value);
      config[key] = value;
    },
    getAllBudgetConfig() {
      enter("getAllBudgetConfig");
      return { ...config };
    },
    upsertBudgetReservation(row: any) {
      enter("upsertBudgetReservation", { ...row, createdAt: rel(row.createdAt) });
      reservations.push({ ...row, claimSeq: ++seq, lastActivityAt: row.lastActivityAt ?? null, reconciledAt: null });
    },
    chargeBudgetReservation(id: string, chargedUsd: number, at: number) {
      enter("chargeBudgetReservation", id, chargedUsd, rel(at));
      const row = reservations.find((r) => r.id === id);
      if (row) Object.assign(row, { chargedUsd, lastActivityAt: at });
    },
    deleteBudgetReservation(id: string) {
      enter("deleteBudgetReservation", id);
      const at = reservations.findIndex((r) => r.id === id);
      if (at >= 0) reservations.splice(at, 1);
    },
    listBudgetReservations() {
      enter("listBudgetReservations");
      return reservations.map((r) => ({ ...r }));
    },
    reconcileBudgetReservation(id: string, at: number) {
      enter("reconcileBudgetReservation", id, rel(at));
      const row = reservations.find((r) => r.id === id);
      if (!row || row.reconciledAt != null) return false;
      row.reconciledAt = at;
      return true;
    },
    touchBudgetOwner(pid: number, generation: string, at: number, host: string) {
      enter("touchBudgetOwner", pid, generation, rel(at), host);
      const known = owners.find((o) => o.ownerPid === pid && (o.ownerHost ?? "") === host);
      if (!known) owners.push({ ownerPid: pid, ownerGeneration: generation, heartbeatAt: at, registeredAt: at, registeredSeq: ++seq, ownerHost: host });
      else {
        if (known.ownerGeneration !== generation) Object.assign(known, { ownerGeneration: generation, registeredAt: at, registeredSeq: ++seq });
        known.heartbeatAt = at;
      }
    },
    listBudgetOwners() {
      enter("listBudgetOwners");
      return owners.map((o) => ({ ...o }));
    },
    pruneBudgetOwners(before: number) {
      enter("pruneBudgetOwners", rel(before));
    },
  };
  return { storage, faults, reservations, owners, entries };
}

// ─── the manager ─────────────────────────────────────────────────────────────

const AMOUNTS = [0, 0.1, 0.2, 0.25, 0.3, 0.5, 0.7, 1, 1.000000001, 2.5, -1, NaN];
const SOURCES = ["daemon", "agent", "chat", "verification"] as const;
const IDS = ["alice", "bob", "", "7", "constructor", "__proto__", undefined];
const LIMITS = ["-1", "0", "0.3", "1", "2", "10"];
const FAULTABLE = [
  "sumBudgetSince", "listBudgetReservations", "upsertBudgetReservation", "chargeBudgetReservation", "commit",
  "insertBudgetEntryWithSource", "touchBudgetOwner", "deleteBudgetReservation", "pruneBudgetOwners",
  "reconcileBudgetReservation", "getAllBudgetConfig", "setBudgetConfig", "listBudgetOwners",
];

function scenario(index: number): void {
  const config: Record<string, string> = {};
  if (chance(0.8)) config["dailyLimitUsd"] = pick(LIMITS);
  if (chance(0.4)) config["monthlyLimitUsd"] = pick(LIMITS);
  if (chance(0.4)) config["subLimits.daemonDailyUsd"] = pick(["0", "0.5", "1"]);
  if (chance(0.4)) config["subLimits.agentDefaultUsd"] = pick(["0", "0.5", "1"]);
  if (chance(0.3)) config["warnPct"] = pick(["0.5", "0.8", "0.99"]);
  if (chance(0.3)) config["taskReservationUsd"] = pick(["0", "0.4", "-1"]);
  const env: Record<string, string> = chance(0.3) ? { STRADA_BUDGET_TASK_RESERVATION_USD: pick(["0.5", "0x2", "x", ""]) } : {};
  const absent = chance(0.25) ? OPTIONAL.filter(() => chance(0.2)) : [];
  const foreign = Array.from({ length: int(4) }, (_, i) => ({
    id: `foreign-${i}`,
    source: pick([...SOURCES, "other"]),
    sourceId: pick(["alice", "bob", "", null]),
    estimateUsd: pick([0.1, 0.5, 1]),
    chargedUsd: pick([0, 0.05, 2]),
    ownerPid: pick([99999999, 88888888, PPID, 0, 1.5]),
    ownerGeneration: pick(["g1", "g2", "", null]),
    ownerHost: pick(["here", "there", "", null]),
    createdAt: pick([-50 * HOUR, -HOUR, 0, -T0]),
    claimSeq: pick([1, 100, null]),
    lastActivityAt: pick([null, -26 * HOUR, -HOUR]),
    reconciledAt: pick([null, null, -HOUR]),
  }));
  const owners = Array.from({ length: int(3) }, () => ({
    ownerPid: pick([99999999, 88888888, PPID]),
    ownerGeneration: pick(["g1", "g2", "g3"]),
    heartbeatAt: pick([0, -10 * 60_000, -60_000]),
    registeredAt: pick([undefined, -100 * HOUR, 0]),
    registeredSeq: pick([undefined, 1, 100]),
    ownerHost: pick(["here", "there", undefined]),
  }));
  const steps = Array.from({ length: 4 + int(14) }, () => {
    const kind = pick([
      "reserve", "reserveIfAffordable", "reserveIfAffordable", "release", "recordCost", "recordCost", "canSpend",
      "isGlobalExceeded", "isSourceExceeded", "outstandingUsd", "reconcile", "getSnapshot", "getDailyHistory",
      "updateConfig", "checkAndEmitEvents", "getTaskReservationUsd", "getConfig", "advance", "fault", "heartbeat",
    ]);
    return {
      kind,
      amount: pick(AMOUNTS),
      source: pick(SOURCES),
      sourceId: pick(IDS),
      ref: int(4),
      withRef: chance(0.5),
      ignore: chance(0.3),
      since: chance(0.3) ? -pick([1, 25, 800]) * HOUR : undefined,
      agentId: pick(["alice", "bob", undefined]),
      advance: pick([1, 60_000, 4 * 60_000, 6 * 60_000, 25 * HOUR, 31 * 24 * HOUR]),
      fault: pick(FAULTABLE),
      update: {
        ...(chance(0.5) ? { dailyLimitUsd: pick([-1, 0, 0.3, 5, -2, Infinity]) } : {}),
        ...(chance(0.3) ? { monthlyLimitUsd: pick([-1, 0, 2, NaN]) } : {}),
        ...(chance(0.3) ? { warnPct: pick([0.05, 0.5, 0.99, 1.5, NaN]) } : {}),
        ...(chance(0.2) ? { subLimits: { daemonDailyUsd: pick([0, 1, -1]), verificationPct: pick([0.2, 2]) } } : {}),
        ...(chance(0.2) ? { interactiveTokenBudget: pick([-1, -2, 5000]) } : {}),
        ...(chance(0.2) ? { taskReservationUsd: pick([0, 0.75, -1]) } : {}),
      },
    };
  });
  const input = { config, env, absent, foreign, owners, steps };

  now = T0;
  trace = [];
  const { storage, faults, reservations, owners: registry } = makeStorage({ ...config });
  for (const name of absent) storage[name] = undefined;
  for (const row of foreign) {
    const at = (v: number | null) => (v === null ? null : v + T0);
    reservations.push({ ...row, createdAt: row.createdAt + T0, lastActivityAt: at(row.lastActivityAt), reconciledAt: at(row.reconciledAt) });
  }
  for (const row of owners) {
    registry.push({ ...row, heartbeatAt: row.heartbeatAt + T0, registeredAt: row.registeredAt === undefined ? undefined : row.registeredAt + T0 });
  }
  const bus = { emit: (event: string, payload: unknown) => call("emit", event, payload) };
  const manager = new UnifiedBudgetManager(storage, bus, env, { identity: { pid: 1_000_000_000, generation: "gen-self", host: "here" } });
  let unsubscribe: (() => void) | undefined;
  manager.onConfigUpdated((c) => call("listener", c.dailyLimitUsd));
  unsubscribe = manager.onConfigUpdated(() => {
    call("second listener");
    unsubscribe?.();
    throw new Error("listener");
  });
  const ids: string[] = [];
  for (const step of steps) {
    const ref = step.withRef ? (ids[step.ref] ?? (step.ref === 3 ? "foreign-0" : undefined)) : undefined;
    const opts = step.ignore && ref !== undefined ? { ignoreReservationId: ref } : undefined;
    const source = step.source;
    const result = attempt(() => {
      switch (step.kind) {
        case "reserve":
          return ids[ids.push(manager.reserve(step.amount, source, step.sourceId)) - 1];
        case "reserveIfAffordable": {
          const id = manager.reserveIfAffordable(step.amount, source, step.sourceId);
          if (id !== undefined) ids.push(id);
          return id;
        }
        case "release":
          return manager.release(ref ?? "nothing");
        case "recordCost":
          return manager.recordCost(step.amount, source, { model: "m", tokensIn: 3, agentId: step.agentId, reservationId: ref, taskId: step.withRef ? "task-1" : undefined });
        case "canSpend":
          return manager.canSpend(step.amount, source, step.sourceId, opts);
        case "isGlobalExceeded":
          return manager.isGlobalExceeded(opts);
        case "isSourceExceeded":
          return manager.isSourceExceeded(source, step.sourceId, opts);
        case "outstandingUsd":
          return manager.outstandingUsd({
            source: step.withRef ? source : undefined, sourceId: step.sourceId, ignoreReservationId: opts?.ignoreReservationId,
            since: step.since === undefined ? undefined : now + step.since,
          });
        case "reconcile":
          return manager.reconcileOrphanedReservations();
        case "getSnapshot":
          return manager.getSnapshot();
        case "getDailyHistory":
          return manager.getDailyHistory(step.ref + 1);
        case "updateConfig":
          return manager.updateConfig(step.update);
        case "checkAndEmitEvents":
          return manager.checkAndEmitEvents();
        case "getTaskReservationUsd":
          return manager.getTaskReservationUsd();
        case "getConfig":
          return manager.getConfig();
        case "advance":
          return void (now += step.advance);
        case "fault":
          return void faults.set(step.fault, `${step.fault} failed`);
        default:
          return manager.heartbeat();
      }
    });
    trace.push(["=", step.kind, result, manager.reservationCount()]);
  }
  // Ids are random: each is named by the order it first appears in.
  let text = JSON.stringify(encodeSpecials(trace));
  const found = new Map<string, string>();
  text = text.replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g, (id) => {
    if (!found.has(id)) found.set(id, `id-${found.size}`);
    return found.get(id)!;
  });
  out.case(`manager ${index}`, "manager", encodeSpecials(input), () => JSON.parse(text) as unknown);
}

/** What `JSON.stringify` would lose; the parent pid is the runner's own. */
function encodeSpecials(value: unknown): unknown {
  if (typeof value === "number") {
    if (Number.isNaN(value)) return { $js: "NaN" };
    if (!Number.isFinite(value)) return { $js: value > 0 ? "Infinity" : "-Infinity" };
    return value === PPID ? "PPID" : value;
  }
  if (Array.isArray(value)) return value.map(encodeSpecials);
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).filter(([, v]) => v !== undefined).map(([k, v]) => [k, encodeSpecials(v)]));
  }
  return value;
}

// ─── config store, tracker, small values ─────────────────────────────────────

const TEXTS = ["-1", "-2", "0", "0.5", "1e3", " 5px", "Infinity", "NaN", "", "abc", "15", "150", "100", "0x10", ".5", "-0", "+2"];
const KEYS = ["dailyLimitUsd", "monthlyLimitUsd", "warnPct", "subLimits.daemonDailyUsd", "subLimits.agentDefaultUsd", "subLimits.verificationPct", "interactiveTokenBudget", "taskReservationUsd"];
const VARS = ["STRADA_BUDGET_DAILY_USD", "STRADA_BUDGET_MONTHLY_USD", "STRADA_BUDGET_WARN_PCT", "STRADA_DAEMON_DAILY_BUDGET", "AGENT_DEFAULT_BUDGET_USD", "SUPERVISOR_VERIFICATION_BUDGET_PCT", "STRADA_INTERACTIVE_TOKEN_BUDGET", "STRADA_BUDGET_TASK_RESERVATION_USD"];
const some = (names: string[]): Record<string, string> => Object.fromEntries(names.filter(() => chance(0.4)).map((n) => [n, pick(TEXTS)]));
const NUMBERS = [-2, -1, -0, 0, 0.05, 0.1, 0.5, 0.99, 1, 2, 1e21, 1e-7, NaN, Infinity];
const maybe = <T>(key: string, value: () => T): Record<string, T> => (chance(0.3) ? { [key]: value() } : {});

function store(index: number): void {
  const config = some(KEYS);
  const env = some(VARS);
  const updates = Array.from({ length: int(3) }, () => ({
    ...maybe("dailyLimitUsd", () => pick(NUMBERS)), ...maybe("monthlyLimitUsd", () => pick(NUMBERS)),
    ...maybe("warnPct", () => pick(NUMBERS)),
    ...maybe("subLimits", () => ({ ...maybe("daemonDailyUsd", () => pick(NUMBERS)), ...maybe("agentDefaultUsd", () => pick(NUMBERS)), ...maybe("verificationPct", () => pick(NUMBERS)) })),
    ...maybe("interactiveTokenBudget", () => pick(NUMBERS)), ...maybe("taskReservationUsd", () => pick(NUMBERS)),
  }));
  out.case(`store ${index}`, "store", encodeSpecials({ config, env, updates }), () => {
    trace = [];
    const { storage } = makeStorage({ ...config });
    const configStore = new BudgetConfigStore(storage, env);
    trace.push(configStore.getConfig());
    for (const update of updates) trace.push(attempt(() => configStore.updateConfig(update)), configStore.getConfig());
    return encodeSpecials(trace);
  });
}

function tracker(index: number): void {
  const config = { dailyBudgetUsd: pick([undefined, 0, 1, 5]), warnPct: 0.8, limitScope: pick([undefined, "daemon", "system"] as const) };
  const stored = pick([undefined, "0", "abc", "", "-5", "Infinity", String(T0 - HOUR)]);
  const steps = Array.from({ length: 3 + int(8) }, () => ({
    kind: pick(["record", "record", "usage", "usage", "reset", "advance"]),
    amount: pick([0, 0.5, 1, 3]),
    options: chance(0.4) ? { model: "m", tokensIn: 5, triggerName: "t" } : undefined,
    advance: pick([0, 1, HOUR, 25 * HOUR]),
    source: pick(SOURCES),
  }));
  out.case(`tracker ${index}`, "tracker", encodeSpecials({ config, stored, steps }), () => {
    now = T0;
    trace = [];
    const entries: any[] = [];
    let state = stored;
    let other: string = "daemon";
    const storage = {
      insertBudgetEntry: (e: any) => { call("insert", { ...e, timestamp: rel(e.timestamp) }); entries.push({ ...e, source: other }); },
      sumBudgetSince: (from: number) => { call("since", rel(from)); return entries.filter((e) => e.timestamp >= from).reduce((s, e) => s + e.costUsd, 0); },
      sumBudgetForSource: (source: string, from: number) => { call("forSource", source, rel(from)); return entries.filter((e) => e.timestamp >= from && e.source === source).reduce((s, e) => s + e.costUsd, 0); },
      setDaemonState: (k: string, v: string) => { call("set", k, Number(v) - T0); state = v; },
      getDaemonState: (k: string) => { call("get", k); return state; },
    };
    const t = new BudgetTracker(storage as never, config as never);
    for (const step of steps) {
      other = step.source;
      if (step.kind === "record") t.recordCost(step.amount, step.options);
      else if (step.kind === "usage") trace.push(t.getUsage());
      else if (step.kind === "reset") t.resetBudget();
      else now += step.advance;
    }
    return encodeSpecials(trace);
  });
}

// ─── billing ─────────────────────────────────────────────────────────────────

const COUNTS = [0, 0, 1, 10, 1000];
function usageValue(): any {
  return {
    inputTokens: pick(COUNTS), outputTokens: pick(COUNTS), totalTokens: pick(COUNTS),
    ...maybe("cacheCreationInputTokens", () => pick(COUNTS)), ...maybe("cacheReadInputTokens", () => pick(COUNTS)),
  };
}
const MEMBERS = [{ provider: "alpha" }, { provider: "beta", model: "b-1" }, { provider: "beta", model: "" }, { provider: "gamma", model: "g-2" }];

function billing(index: number): void {
  const reply = {
    // A reply reaching `billedChat` carries a usage here; one without is the "served" cases'.
    usage: usageValue(),
    ...maybe("servedBy", () => pick([{ provider: "delta", model: "d-1" }, { provider: "delta", model: "" }, { provider: "delta" }])),
    ...maybe("auxiliaryUsage", usageValue),
  };
  const input = {
    throws: chance(0.4),
    reply: reply,
    lost: Array.from({ length: int(4) }, () => ({ member: int(MEMBERS.length), usage: usageValue() })),
    forget: chance(0.15),
    streaming: chance(0.5),
    api: pick(["chat", "stream"]),
    ledger: pick(["ok", "ok", "none", "throwsFirst", "throwsSecond"]),
    billing: pick(["run", "ownerless", "campaign", "noCampaign"]),
    ...maybe("served", () => pick([{ provider: "seat", model: "exact" }, { provider: "seat", model: "" }, { provider: "seat" }])),
  };
  trace = [];
  const lost = new LostUsage((i) => MEMBERS[i]!);
  for (const part of input.lost) lost.add(part.member, part.usage);
  const respond = async (): Promise<any> => {
    if (input.throws) {
      let error: any = lost.onError(new Error("upstream failed"));
      if (input.forget) error = forgetBilledUsage(error);
      throw error;
    }
    return lost.onResponse({ text: "answer", toolCalls: [], stopReason: "end_turn", ...reply } as never);
  };
  const provider: any = { name: "outer", capabilities: { streaming: input.streaming }, chat: () => { call("chat"); return respond(); }, chatStream: () => { call("chatStream"); return respond(); } };
  let recorded = 0;
  installProviderUsageLedger(
    input.ledger === "none" ? undefined : {
      record(served, by) {
        recorded++;
        call("record", served, by.purpose, (by as any).campaignId);
        if ((input.ledger === "throwsFirst" && recorded === 1) || (input.ledger === "throwsSecond" && recorded === 2)) throw new Error("ledger failed");
      },
    },
  );
  const asked = input.served === undefined ? {} : { served: input.served };
  const base = { purpose: "planning", ownerless: "chat" as const, ...asked };
  const make = (): any =>
    input.billing === "run" ? { purpose: "verify", run: {}, ...asked }
    : input.billing === "ownerless" ? base
    : input.billing === "noCampaign" ? campaign.campaignBilling(base)
    : campaign.forCampaign("camp-1", () => campaign.forCampaign("camp-2", () => campaign.campaignBilling(base)));
  pending.push(async () => {
    const by = make();
    const run = input.api === "chat" ? billedChat(provider, by, "s", [], []) : billedStreamOrChatText(provider, by, "s", "u");
    call("called");
    let result: unknown;
    try {
      const r = await run;
      result = { ok: { auxiliaryUsage: r.auxiliaryUsage } };
    } catch (error) {
      result = { err: (error as Error).message, usage: (error as any).usage, usageBy: (error as any).usageBy };
    }
    trace.push(result);
  });
  cases.push({ name: `billing ${index}`, input: encodeSpecials(input) });
}

const pending: Array<() => Promise<void>> = [];
const cases: Array<{ name: string; input: unknown }> = [];

async function main(): Promise<void> {
  for (let i = 0; i < 300; i++) scenario(i);
  for (let i = 0; i < 200; i++) store(i);
  for (let i = 0; i < 100; i++) tracker(i);
  for (let i = 0; i < 300; i++) {
    billing(i);
    // Each runs before the next installs its ledger.
    const { name, input } = cases.pop()!;
    await pending.pop()!();
    out.case(name, "billing", input, () => encodeSpecials(trace));
  }
  for (let i = 0; i < 100; i++) {
    const input = {
      reply: {
        ...maybe("usage", usageValue), ...maybe("servedBy", () => pick([{ provider: "delta", model: "d-1" }, { provider: "delta", model: "" }, { provider: "delta" }])),
        ...maybe("auxiliaryUsage", usageValue),
      },
      error: { ...maybe("usage", usageValue), ...maybe("usageBy", () => Array.from({ length: int(3) }, () => ({ ...pick(MEMBERS), usage: usageValue() }))) },
      ...maybe("served", () => pick([{ provider: "seat", model: "exact" }, { provider: "seat", model: "" }, { provider: "seat" }])),
    };
    out.case(`served ${i}`, "served", encodeSpecials(input), () => {
      const seen: unknown[] = [];
      const sink = (served: unknown): void => void seen.push(served);
      const unmeasured = reportServedUsage(sink, input.reply as never, "outer", input.served);
      const billed = reportFailedCallUsage(sink, Object.assign(new Error("x"), input.error), "outer", input.served);
      return encodeSpecials({ unmeasured: unmeasured ?? null, billed, seen });
    });
  }
  for (let i = 0; i < 100; i++) {
    const input = { used: pick(NUMBERS), limit: pick(NUMBERS), a: chance(0.3) ? undefined : usageValue(), b: usageValue() };
    out.case(`values ${i}`, "values", encodeSpecials(input), () => encodeSpecials({ usage: toBudgetUsage(input.used, input.limit), merged: mergeTokenUsage(input.a, input.b) }));
  }
  out.write();
}

await main();
