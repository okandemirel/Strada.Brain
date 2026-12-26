// Records more of the original digest formatter, quiet hours, notification router and digest
// reporter: numbers, addresses and zones of other shapes, chats that answer late or reject
// late, calls that overlap and their order within one turn, digests scheduled off the whole
// second and across a change of the clocks, and restarts over the same daemon.db.
//
// Recorded with `--tz America/New_York` and `--tz Australia/Lord_Howe` it leaves the digests of a
// process whose own clocks change (digest-new-york.json, digest-lord-howe.json).
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Transport from "winston-transport";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { TypedEventBus } from "../../../../src/core/event-bus.js";
import { DaemonStorage } from "../../../../src/daemon/daemon-storage.js";
import { formatDigest, truncateForChannel } from "../../../../src/daemon/reporting/digest-formatter.js";
import { DigestReporter } from "../../../../src/daemon/reporting/digest-reporter.js";
import { NotificationRouter } from "../../../../src/daemon/reporting/notification-router.js";
import { QuietHoursManager } from "../../../../src/daemon/reporting/quiet-hours.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { advance, flush, install, now, pick, plain, seed } from "./clock.js";

type Json = Record<string, any>;
const rec = recorder("W9-DMN2");
const HOME = process.env.TZ;
const abroad = HOME !== "UTC";
const scale = Number(process.env.SB_SEED ?? 0) ? 6 : 1;
const folder = mkdtempSync(join(tmpdir(), "sb-dmn2-"));
let lines: Json[] = [];
class Collect extends Transport {
  log(info: any, next: () => void) {
    const line = JSON.parse(info[Symbol.for("message")]);
    delete line.timestamp;
    delete line.service;
    if (line.error) delete line.error.stack;
    lines.push(line);
    next();
  }
}
const logger: any = createLogger("debug", join(folder, "daemon.log"));
for (const transport of logger.transports) transport.silent = true;
logger.add(new Collect());

const rnd = random(seed(9302));
const chance = (p: number) => rnd() < p;
const n = (max: number) => Math.floor(rnd() * max);
const BITS = ["a", "Σ", "İ", "ß", "\ud83d", "\ude00", "😀", "\n", " ", "\u0000", "\u2028", "%s", "%o", "`", "\"", "\\", "é", "\u00a0"];
const phrase = () => Array.from({ length: n(9) }, () => pick(rnd, BITS)).join("");

// ---- formatter
const URLS = ["http://localhost:3100", "HTTP://EXAMPLE.test:80/a/../b?q=é#ü", "https://user:pw@example.test:443", " https://example.test/\t x ", "https://bücher.example/ß", "http://[::1]:8080", "http://1.2.3", "http:example.test", "https://", "file:///x", "data:,x", "", "http://exa mple", "http://localhost:0", "http://localhost:70000", "http://localhost:", "https:\\\\example.test\\a", "http://example.test/" + "é".repeat(700)];
const NUMBERS = [0, 1, 2, 0.5, 0.004, 1.005, 1e21, 1.5e21, 5e-7, 123456789.125, -1, -0.004, 2 ** 53, 1e300, 99.995];
for (let i = 0; i < (abroad ? 0 : 80 * scale); i++) {
  const s = {
    errors: chance(0.3) ? Array.from({ length: 1 + n(2) }, () => ({ message: phrase(), timestamp: 0 })) : [],
    triggers: chance(0.3) ? [{ name: phrase(), fireCount: pick(rnd, NUMBERS), lastResult: "" }] : [],
    tasksCompleted: pick(rnd, NUMBERS), tasksFailed: pick(rnd, NUMBERS), instinctsLearned: pick(rnd, NUMBERS),
    instinctsPromoted: pick(rnd, NUMBERS), totalActiveInstincts: pick(rnd, NUMBERS),
    budgetUsed: chance(0.7) ? pick(rnd, NUMBERS) : null, budgetLimit: chance(0.7) ? pick(rnd, NUMBERS) : null,
    goalProgress: chance(0.3) ? { active: pick(rnd, NUMBERS), completed: 0, failed: 1 } : null,
    dashboardUrl: pick(rnd, URLS),
  };
  const d: Json = {};
  for (const key of ["taskDelta", "instinctDelta", "budgetDelta"]) if (chance(0.6)) d[key] = pick(rnd, NUMBERS);
  rec.case(`format ${i}`, "format", { snapshot: s, deltas: d }, () => formatDigest(s as any, d as any));
}
for (let i = 0; i < (abroad ? 0 : 80 * scale); i++) {
  const channel = pick(rnd, ["discord", "discord", "telegram", "slack", "Discord", "teams", "", "__proto__", "valueOf"]);
  const url = pick(rnd, URLS);
  const size = pick(rnd, [1_999, 2_000, 2_001, 4_096, 4_097, 40_001]);
  const at = chance(0.6) ? n(size) : pick(rnd, [0, 1, 1_900, 1_917, 1_918, 1_919]);
  const markdown = "😀".repeat(size / 2 + 1).slice(chance(0.5) ? 1 : 0).slice(0, at) + (chance(0.7) ? "\n" : "") + "é".repeat(Math.max(0, size - at));
  rec.case(`truncate ${i}`, "truncate", { markdown, channel, url }, () => truncateForChannel(markdown, channel, url));
}

// ---- quiet hours, around changes of the clocks
const ZONES = ["America/New_York", "Europe/London", "Australia/Lord_Howe", "America/St_Johns", "Asia/Kathmandu", "Pacific/Apia", "America/Sao_Paulo", "Africa/Casablanca", "Asia/Tehran", "Pacific/Chatham", "Antarctica/Troll", "utc", "GMT", "Etc/GMT+5", "Etc/gmt-14", "US/Pacific", "Asia/Calcutta", "CET", "PST8PDT", "+14:00", "-0930", "+05", "-00:00", "+24:00", "5", "UTC+3", "Etc/Unknown", " UTC", "Europe/İstanbul", "America/New York", "Zulu"];
const CHANGES = [Date.UTC(2026, 2, 8, 7), Date.UTC(2026, 10, 1, 6), Date.UTC(2026, 2, 29, 1), Date.UTC(2026, 9, 25, 1), Date.UTC(2026, 3, 4, 15), Date.UTC(2026, 9, 3, 15, 30), Date.UTC(2011, 11, 30, 10), Date.UTC(1945, 7, 14, 23), Date.UTC(1883, 10, 18, 17), Date.UTC(2091, 10, 4, 6), -8.64e15, 8.64e15];
for (let i = 0; i < (abroad ? 0 : 160 * scale); i++) {
  const config = { enabled: true, startHour: pick(rnd, [0, 1, 2, 3, 9, 10.5, 22, 23]), endHour: pick(rnd, [0, 1, 2, 3, 5, 9, 10, 24]), timezone: pick(rnd, ZONES), bufferMax: 1 };
  const at = pick(rnd, CHANGES) + pick(rnd, [-3_600_000, -1_800_000, -1, 0, 1, 0.5, 1_800_000, 3_599_999, 3_600_000, n(86_400_000)]);
  rec.case(`quiet ${i}`, "quiet", { config, at }, () => new QuietHoursManager({ config, storage: null as any }).isQuietHours(new Date(at)));
}

// ---- lives
let databases = 0;
const database = () => {
  const storage = new DaemonStorage(join(folder, `daemon-${databases++}.db`));
  storage.initialize();
  return storage;
};
const DELAYS = [0, 0, -1, -2, -4, 1_013, 7_019, 45_007, 400_009];
async function wait(delay: number) {
  if (delay < 0) for (let i = 0; i < -delay; i++) await null;
  else if (delay > 0) await new Promise<void>((resolve) => { setTimeout(resolve, delay); });
}
let trace: unknown[] = [];
let fails = false;
let delay = 0;
function sender(spec: Json | null): any {
  if (!spec) return undefined;
  return {
    ...(spec.name === undefined ? {} : { name: spec.name }),
    ...(spec.bindOwner === undefined ? {} : { bindOwner: (chatId: string, channelType: string) => { trace.push({ bind: [chatId, channelType] }); return spec.bindOwner === "undefined" ? undefined : spec.bindOwner === "true"; } }),
    sendText: async () => {},
    sendMarkdown: async (chatId: string, markdown: string) => {
      trace.push({ send: [chatId, markdown] });
      const bad = fails;
      await wait(delay);
      if (bad) throw new Error("403: blocked");
    },
  };
}
const turns = () => { void (async () => { for (let k = 0; k < 16; k++) { await null; trace.push({ turn: k }); } })(); };
const watch = (k: number, work: Promise<unknown>) => { void work.then((value) => { trace.push({ settled: k, value: plain(value) }); }, (e) => { trace.push({ settled: k, error: e.message }); }); };

const LEVELS = ["silent", "low", "medium", "high", "critical"];
const START = Date.UTC(2091, 10, 4, 3, 0, 0);
function payload(): Json {
  return {
    level: pick(rnd, ["silent", "low", "medium", "high", "high", "critical", "critical"]),
    title: pick(rnd, ["Build", "Deploy", phrase()]),
    message: phrase(),
    ...(chance(0.3) ? { actionHint: phrase() } : {}),
    ...(chance(0.6) ? { sourceEvent: pick(rnd, ["a:b", "c:d"]) } : {}),
    ...(chance(0.4) ? { chatId: pick(rnd, ["chat-a", "çhat-😀"]) } : {}),
    ...(chance(0.4) ? { channelType: pick(rnd, ["cli", "CLİ", "\u00a0cli\ufeff", "web"]) } : {}),
    offset: pick(rnd, [0, 0, 0, 0, -61_000, 61_000]),
  };
}
function common(roll: number): Json {
  if (roll < 0.5) return { op: "sendDelay", value: pick(rnd, DELAYS) };
  if (roll < 0.7) return { op: "senderFails", value: chance(0.5) };
  if (roll < 0.8) return { op: "setChatId", id: pick(rnd, ["first", "second"]) };
  return { op: pick(rnd, ["start", "stop", "restart"]) };
}
function routerWorld(): Json {
  const hours = pick(rnd, [[23, 1], [1, 2], [0, 1], [2, 9], [22, 0]]);
  const routing: Json = {};
  for (const level of LEVELS) routing[level] = pick(rnd, [["chat"], ["chat", "chat"], ["chat", "dashboard"], ["dashboard", "chat"]]);
  const options = {
    config: { minLevel: "silent", routing, groupingWindowMs: pick(rnd, [0, 500, 60_000, 60_000]) },
    quiet: { enabled: chance(0.6), startHour: hours[0], endHour: hours[1], timezone: pick(rnd, ["America/New_York", "UTC", "America/St_Johns"]), bufferMax: pick(rnd, [2, 50]) },
    sender: { ...(chance(0.8) ? { name: pick(rnd, ["cli", "CLI ", "cli̇", "web"]) } : {}), ...(chance(0.2) ? { bindOwner: pick(rnd, ["true", "false", "undefined"]) } : {}) },
    ...(chance(0.7) ? { chatId: "admin" } : {}),
  };
  const steps: Json[] = chance(0.9) ? [{ op: "start" }] : [];
  const length = 25 + n(30);
  for (let i = 0; i < length; i++) {
    const roll = rnd();
    if (roll < 0.45) {
      const first = payload();
      steps.push({
        op: "overlap",
        calls: Array.from({ length: 1 + n(4) }, () => {
          const kind = rnd();
          if (kind < 0.75) return { notify: chance(0.6) ? first : payload() };
          return { [kind < 0.85 ? "maintenance" : kind < 0.93 ? "flush" : "drain"]: pick(rnd, [0, 61_000]) };
        }),
      });
    } else if (roll < 0.75) steps.push({ op: "advance", ms: pick(rnd, [500, 1_009, 8_009, 30_011, 61_001, 1_800_007, 3_600_013]) });
    else steps.push(common(rnd()));
  }
  return { late: true, base: START + pick(rnd, [0, 0, 400]), options, steps };
}
async function runRouter(spec: Json): Promise<Json> {
  install(spec.base);
  fails = false;
  delay = 0;
  const storage = database();
  const bus = new TypedEventBus<any>();
  bus.on("daemon:notification_routed", (e: unknown) => trace.push({ routed: plain(e) }));
  trace = [];
  lines = [];
  const { config, quiet, chatId } = spec.options;
  const make = () => new NotificationRouter({ config, quietHoursConfig: quiet, eventBus: bus as any, storage, channelSender: sender(spec.options.sender), ...(chatId === undefined ? {} : { chatId }) });
  let router = make();
  const out: Json[] = [];
  for (const step of spec.steps) {
    trace = [];
    lines = [];
    if (step.op === "start") router.start();
    else if (step.op === "stop") router.stop();
    else if (step.op === "restart") { router.stop(); router = make(); router.start(); }
    else if (step.op === "overlap") {
      turns();
      for (const [k, call] of step.calls.entries()) {
        if (call.notify) { const { offset, ...rest } = call.notify; watch(k, router.notify({ ...rest, timestamp: now() + offset } as any)); }
        else if (call.maintenance !== undefined) watch(k, router.runMaintenance(now() + call.maintenance));
        else if (call.flush !== undefined) watch(k, router.flushExpiredGroups(now() + call.flush));
        else watch(k, router.drainBufferedNotifications(now() + call.drain));
      }
    } else if (step.op === "advance") await advance(step.ms);
    else if (step.op === "setChatId") router.setChatId(step.id);
    else if (step.op === "senderFails") fails = step.value;
    else if (step.op === "sendDelay") delay = step.value;
    await flush();
    out.push(plain({ trace, logs: lines.filter((l) => l.level !== "debug") }));
  }
  router.stop();
  const end = {
    history: storage.getNotificationHistory(10_000).map(({ id, ...row }) => row),
    buffer: storage.getBufferedNotifications().map(({ id, ...row }) => row),
  };
  await advance(500_000);
  storage.close();
  return { steps: out, end: plain(end) };
}
for (let i = 0; i < (abroad ? 0 : 25 * scale); i++) {
  const spec = routerWorld();
  await rec.caseAsync(`late router ${i}`, "router", spec, () => runRouter(spec));
}

const KEYS = ["digest_last_timestamp", "digest_last_tasks_completed", "digest_last_active_instincts", "digest_last_budget_used"];
// While the digest's zone shows an hour twice and the process's does not, the job is due at
// every millisecond: such a life is recorded on its own, below, and kept short.
const STARTS: Record<string, [number, string][]> = {
  UTC: [
    [Date.UTC(2091, 2, 11, 6, 40), "America/New_York"], [Date.UTC(2091, 2, 25, 0, 30), "Europe/Berlin"], [Date.UTC(2091, 9, 6, 15, 0), "Australia/Lord_Howe"],
    [Date.UTC(2091, 4, 1, 23, 40), "Asia/Kathmandu"], [Date.UTC(2091, 4, 1, 23, 40), ""],
  ],
  "America/New_York": [5, 6, 7].flatMap((hour) => ["America/New_York", "America/New_York", "", "UTC", "Asia/Kathmandu"].map((zone): [number, string] => [Date.UTC(2091, 10, 4, hour, hour === 7 ? 40 : 10), zone])),
  "Australia/Lord_Howe": [Date.UTC(2091, 2, 31, 14, 10), Date.UTC(2091, 2, 31, 15, 10), Date.UTC(2091, 9, 6, 15, 0)].flatMap((at) => ["Australia/Lord_Howe", "", "UTC"].map((zone): [number, string] => [at, zone])),
};
function reporterWorld(): Json {
  const [base, zone] = pick(rnd, STARTS[HOME ?? ""]!);
  const inner = chance(0.5);
  const options = {
    config: { enabled: true, schedule: pick(rnd, ["*/20 * * * *", "30 * * * *", "0 2 * * *", "30 1 * * *", "15 30 1,2 * * *", "2091-11-04T01:30:00", "2091-05-01T23:50:00Z", "@hourly"]), timezone: inner ? zone : "", dashboardHistoryDepth: 10 },
    daemonTimezone: inner ? pick(rnd, ["UTC", ""]) : zone,
    sender: true,
    chatId: "chat-1",
    ...(chance(0.5) ? { channelType: "discord" } : {}),
    metrics: true, learning: true, budget: true,
  };
  const data = () => ({ op: "data", metrics: { successCount: pick(rnd, [n(20), 0.1]), failureCount: n(5) }, learning: { instinctCount: n(9), activeInstinctCount: n(9) }, budget: { usedUsd: pick(rnd, [1.005, 1e21, n(100) / 3]), limitUsd: 10 } });
  const steps: Json[] = [data(), { op: "advance", ms: pick(rnd, [1, 250, 999, 1_000, 59_999]) }, { op: "start" }];
  const length = 10 + n(12);
  for (let i = 0; i < length; i++) {
    const roll = rnd();
    if (roll < 0.5) steps.push({ op: "advance", ms: pick(rnd, [29_999, 61_001, 600_000, 1_200_000, 1_800_001, 3_600_000]) });
    else if (roll < 0.65) steps.push(data());
    else if (roll < 0.8) steps.push({ op: "overlap", calls: Array.from({ length: 1 + n(3) }, () => ({})) });
    else steps.push(common(rnd()));
  }
  return { late: true, base, options, steps };
}
async function runReporter(spec: Json): Promise<Json> {
  install(spec.base);
  fails = false;
  delay = 0;
  const storage = database();
  const bus = new TypedEventBus<any>();
  bus.on("daemon:digest_sent", (e: unknown) => trace.push({ sent: plain(e) }));
  const data: Json = {};
  const o = spec.options;
  const make = () => new DigestReporter({
    config: o.config, daemonConfig: { timezone: o.daemonTimezone }, storage, eventBus: bus as any, logger,
    channelSender: sender({}), chatId: o.chatId, channelType: o.channelType,
    metricsStorage: { getAggregation: () => data.metrics } as any, learningStorage: { getStats: () => data.learning } as any, budgetTracker: { getUsage: () => data.budget } as any,
  });
  let reporter = make();
  const out: Json[] = [];
  for (const step of spec.steps) {
    trace = [];
    lines = [];
    const got: Json = {};
    try {
      if (step.op === "data") Object.assign(data, step);
      else if (step.op === "overlap") { turns(); for (const k of step.calls.keys()) watch(k, reporter.sendDigest()); }
      else if (step.op === "setChatId") reporter.setChatId(step.id);
      else if (step.op === "senderFails") fails = step.value;
      else if (step.op === "sendDelay") delay = step.value;
      else if (step.op === "start") reporter.start();
      else if (step.op === "stop") reporter.stop();
      else if (step.op === "restart") { reporter.stop(); reporter = make(); reporter.start(); }
      else if (step.op === "advance") await advance(step.ms);
    } catch (error) {
      got.error = (error as Error).message;
    }
    await flush();
    out.push(plain({ ...got, trace, logs: lines.filter((l) => l.level !== "debug"), state: KEYS.map((k) => storage.getDaemonState(k) ?? null) }));
  }
  reporter.stop();
  await advance(500_000);
  storage.close();
  return { steps: out };
}
for (let i = 0; i < 40 * scale; i++) {
  const spec = reporterWorld();
  await rec.caseAsync(`late reporter ${i}`, "reporter", spec, () => runReporter(spec));
}
if (!abroad) {
  const spec = reporterWorld();
  spec.base = Date.UTC(2091, 10, 4, 6, 10);
  spec.options.config.schedule = "*/20 * * * *";
  spec.options.config.timezone = "America/New_York";
  spec.steps = [spec.steps[0], { op: "advance", ms: 250 }, { op: "start" }, { op: "advance", ms: 5 }, { op: "stop" }, { op: "advance", ms: 61_001 }];
  await rec.caseAsync("an hour shown twice elsewhere", "reporter", spec, () => runReporter(spec));
}
rmSync(folder, { recursive: true, force: true });
rec.write();
