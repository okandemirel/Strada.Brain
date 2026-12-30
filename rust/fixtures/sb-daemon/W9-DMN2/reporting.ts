// Records the original digest formatter, quiet hours, notification router and digest reporter:
// rendered text, routing decisions, sends, events, log lines and daemon.db rows, under a clock
// the script sets.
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
import { BASE, advance, flush, install, now, pick, plain, seed } from "./clock.js";

type Json = Record<string, any>;
const rec = recorder("W9-DMN2");
const folder = mkdtempSync(join(tmpdir(), "sb-dmn2-"));
let lines: Json[] = [];
class Collect extends Transport {
  log(info: any, next: () => void) {
    const line = JSON.parse(info[Symbol.for("message")]);
    delete line.timestamp;
    delete line.service;
    // A V8 stack names the recording machine's folders, and the port has none.
    if (line.error) delete line.error.stack;
    lines.push(line);
    next();
  }
}
const logger: any = createLogger("debug", join(folder, "daemon.log"));
for (const transport of logger.transports) transport.silent = true;
logger.add(new Collect());

const rnd = random(seed(9202));
const chance = (p: number) => rnd() < p;
const n = (max: number) => Math.floor(rnd() * max);

const WORDS = ["build", "Goal", "İstanbul", "ΟΔΟΣ", "😀", "'q'", "**bold**", "", "a\nb", "$5", "\u0000x"];
const phrase = () => Array.from({ length: n(4) }, () => pick(rnd, WORDS)).join(" ");
const URLS = ["http://localhost:3100", "https://Example.invalid:443/a b?q=ü#f", "http://[::1]:80", "javascript:x", "ftp://h/x", "not a url", "", "http://localhost:70000", "  http://h.invalid/path  ", "HTTP://H.INVALID:0/"];
const CHANNELS = ["telegram", "discord", "slack", "cli", "web", "teams", "", "constructor", "__proto__", "toString"];

// ---- formatter
function snapshot(): Json {
  const some = (p: number, make: () => any, other: any) => (chance(p) ? make() : other);
  const count = () => some(0.5, () => n(30), 0);
  return {
    errors: some(0.3, () => Array.from({ length: 1 + n(3) }, () => ({ message: phrase(), timestamp: n(100) })), []),
    triggers: some(0.3, () => Array.from({ length: 1 + n(3) }, () => ({ name: phrase(), fireCount: pick(rnd, [0, 1, 2, 7]), lastResult: "success" })), []),
    tasksCompleted: count(),
    tasksFailed: count(),
    instinctsLearned: count(),
    instinctsPromoted: some(0.4, () => pick(rnd, [1, 2]), 0),
    totalActiveInstincts: count(),
    budgetUsed: some(0.6, () => pick(rnd, [0, 1.005, 2.675, 12.5, 1e21, 0.1 + 0.2, n(900) / 7]), null),
    budgetLimit: some(0.6, () => pick(rnd, [0, 10, 3, -1, 100.005]), null),
    goalProgress: some(0.3, () => ({ active: n(3), completed: n(3), failed: n(3) }), null),
    dashboardUrl: pick(rnd, URLS),
  };
}
function deltas(): Json {
  const out: Json = {};
  for (const key of ["triggerDelta", "taskDelta", "instinctDelta", "budgetDelta", "lastDigestTime"]) {
    if (chance(0.5)) out[key] = pick(rnd, [0, 1, 3, -2, 0.005, 17.45]);
  }
  return out;
}
for (let i = 0; i < 500; i++) {
  const s = snapshot(), d = deltas();
  rec.case(`format ${i}`, "format", { snapshot: s, deltas: d }, () => formatDigest(s as any, d as any));
}
for (let i = 0; i < 300; i++) {
  const channel = pick(rnd, CHANNELS);
  const url = pick(rnd, URLS);
  let markdown = "";
  const size = pick(rnd, [0, 10, 1900, 2000, 2001, 4096, 4097, 4300]);
  const gap = pick(rnd, [0, 1, 37, 500, 5000]);
  while (markdown.length < size) markdown += gap && markdown.length % gap === 0 ? "\n" : pick(rnd, ["a", "b", "😀", "é"]);
  if (chance(0.15)) markdown = "\n" + "z".repeat(size);
  if (chance(0.1)) markdown = pick(rnd, ["ab\ncd", "abcd", "\nabc"]);
  rec.case(`truncate ${i}`, "truncate", { markdown, channel, url }, () => truncateForChannel(markdown, channel, url));
}

// ---- quiet hours
const ZONES = ["UTC", "Europe/Istanbul", "europe/istanbul", "America/New_York", "Australia/Lord_Howe", "Asia/Kolkata", "+05:00", "-03:30", "EST5EDT", "Foo/Bar", ""];
const INSTANTS = [Date.UTC(2026, 2, 8, 6, 59), Date.UTC(2026, 2, 8, 7, 0), Date.UTC(2026, 10, 1, 5, 30), Date.UTC(2026, 10, 1, 6, 30), Date.UTC(2026, 0, 1, 0, 0), Date.UTC(2026, 0, 1, 21, 0), 8.7e15, -1];
for (let i = 0; i < 400; i++) {
  const config = { enabled: chance(0.9), startHour: pick(rnd, [0, 8, 14, 22, 23, 24, -1]), endHour: pick(rnd, [0, 8, 14, 18, 22, 24]), timezone: pick(rnd, ZONES), bufferMax: 100 };
  const at = chance(0.5) ? pick(rnd, INSTANTS) : BASE + n(200) * 900_000;
  rec.case(`quiet ${i}`, "quiet", { config, at }, () => new QuietHoursManager({ config, storage: null as any }).isQuietHours(new Date(at)));
}

// ---- router
const LEVELS = ["silent", "low", "medium", "high", "critical"];
function payload(): Json {
  return {
    level: pick(rnd, LEVELS),
    title: chance(0.5) ? pick(rnd, ["Build", "Deploy", ""]) : phrase(),
    message: phrase(),
    ...(chance(0.3) ? { actionHint: pick(rnd, ["Run: x", "", phrase()]) } : {}),
    ...(chance(0.5) ? { sourceEvent: pick(rnd, ["a:b", "c:d", ""]) } : {}),
    ...(chance(0.45) ? { chatId: pick(rnd, ["chat-a", "chat-b", ""]) } : {}),
    ...(chance(0.45) ? { channelType: pick(rnd, ["cli", "CLI", "telegram", " web ", "slack", ""]) } : {}),
    offset: chance(0.9) ? 0 : pick(rnd, [-90_000, -500, 700, 61_000]),
  };
}
function event(): Json {
  const t = (): number => (chance(0.02) ? 9e15 : now() + pick(rnd, [0, 0, -30_000]));
  const owner = () => ({ ...(chance(0.6) ? { chatId: pick(rnd, ["chat-a", "chat-b", ""]) } : {}), ...(chance(0.6) ? { channelType: pick(rnd, ["cli", "telegram", "web"]) } : {}) });
  const name = pick(rnd, ["daemon:tick", "daemon:trigger_fired", "daemon:trigger_failed", "daemon:budget_warning", "daemon:budget_exceeded", "daemon:approval_requested", "daemon:approval_decided", "goal:failed", "goal:complete", "daemon:file_change"]);
  const trigger = pick(rnd, ["nightly", "watch", ""]);
  const usd = () => ({ usedUsd: pick(rnd, [1.005, 8.5, 12]), limitUsd: 10 });
  const body: Record<string, () => Json> = {
    "daemon:tick": () => ({ triggerCount: n(4), timestamp: t() }),
    "daemon:trigger_fired": () => ({ triggerName: trigger, ...(chance(0.6) ? { taskId: pick(rnd, ["task_1", ""]) } : {}), timestamp: t() }),
    "daemon:trigger_failed": () => ({ triggerName: trigger, error: phrase(), circuitState: "OPEN", timestamp: t() }),
    "daemon:budget_warning": () => ({ ...usd(), pct: pick(rnd, [0.805, 0.8, 0.999, 1.5]), timestamp: t() }),
    "daemon:budget_exceeded": () => ({ ...usd(), timestamp: t() }),
    "daemon:approval_requested": () => ({ approvalId: "ap-1", toolName: "write_file", ...(chance(0.5) ? { urgency: pick(rnd, LEVELS) } : {}), timestamp: t() }),
    "daemon:approval_decided": () => ({ approvalId: "ap-1", decision: pick(rnd, ["approved", "denied", "expired"]), timestamp: t() }),
    "goal:failed": () => ({ rootId: "goal_1", error: phrase(), failureCount: n(5), timestamp: t(), ...owner() }),
    "goal:complete": () => ({ rootId: "goal_1", taskDescription: phrase(), durationMs: pick(rnd, [1499, 1500, 90_000, 0]), successCount: 1, failureCount: 0, timestamp: t(), ...owner() }),
    "daemon:file_change": () => ({ triggerName: trigger, paths: [], eventTypes: [], timestamp: t() }),
  };
  return { name, body: body[name]!() };
}
function senderSpec(): Json | null {
  if (chance(0.08)) return null;
  return {
    ...(chance(0.75) ? { name: pick(rnd, ["cli", "web", "telegram", " Telegram ", "", "  "]) } : {}),
    ...(chance(0.35) ? { bindOwner: pick(rnd, ["true", "false", "undefined"]) } : {}),
  };
}
function routing(): Json {
  const out: Json = {};
  for (const level of LEVELS) if (chance(0.92)) out[level] = pick(rnd, [["chat"], ["chat", "dashboard"], ["dashboard"], [], ["dashboard", "chat", "email", "chat"]]);
  return out;
}
function routerWorld(): Json {
  const hours = pick(rnd, [[22, 8], [8, 9], [9, 10], [0, 24], [8, 8], [12, 13], [23, 1]]);
  const options = {
    config: { minLevel: pick(rnd, ["silent", "silent", "silent", "low", "medium"]), routing: routing(), groupingWindowMs: pick(rnd, [0, 1000, 60_000, 300_000]) },
    quiet: { enabled: chance(0.7), startHour: hours[0], endHour: hours[1], timezone: pick(rnd, ["UTC", "UTC", "Asia/Kolkata", "America/New_York"]), bufferMax: pick(rnd, [0, 2, 5, 100]) },
    sender: senderSpec(),
    ...(chance(0.4) ? { chatId: pick(rnd, ["admin", ""]) } : {}),
  };
  const steps: Json[] = chance(0.85) ? [{ op: "start" }] : [];
  const length = 25 + n(40);
  for (let i = 0; i < length; i++) {
    const roll = rnd();
    if (roll < 0.3) steps.push({ op: "notify", payload: payload() });
    else if (roll < 0.36) {
      const first = payload();
      steps.push({ op: "burst", payloads: [first, chance(0.5) ? first : payload(), chance(0.5) ? first : payload()] });
    } else if (roll < 0.58) steps.push({ op: "emit", event: event() });
    else if (roll < 0.78) steps.push({ op: "advance", ms: pick(rnd, [500, 1000, 29_000, 30_000, 61_000, 301_000, 3_600_000, 4 * 3_600_000]) });
    else if (roll < 0.82) steps.push({ op: "setChatId", id: pick(rnd, ["first", "second", ""]) });
    else if (roll < 0.86) steps.push({ op: "maintenance", ahead: pick(rnd, [0, 61_000, 3_600_000]) });
    else if (roll < 0.9) steps.push({ op: "drain" });
    else if (roll < 0.93) steps.push({ op: "history", limit: pick(rnd, [1, 3, 100]), ...(chance(0.5) ? { level: pick(rnd, LEVELS) } : {}) });
    else if (roll < 0.96) steps.push({ op: "senderFails", value: chance(0.5) });
    else if (roll < 0.98) steps.push({ op: "stop" });
    else steps.push({ op: "start" });
  }
  return { options, steps };
}

let databases = 0;
const database = () => {
  const storage = new DaemonStorage(join(folder, `daemon-${databases++}.db`));
  storage.initialize();
  return storage;
};

function sender(spec: Json | null, sends: unknown[], fails: () => boolean): any {
  if (!spec) return undefined;
  return {
    ...(spec.name === undefined ? {} : { name: spec.name }),
    ...(spec.bindOwner === undefined ? {} : { bindOwner: (chatId: string, channelType: string) => { sends.push({ bind: [chatId, channelType] }); return spec.bindOwner === "undefined" ? undefined : spec.bindOwner === "true"; } }),
    sendText: async () => {},
    sendMarkdown: async (chatId: string, markdown: string) => {
      sends.push({ send: [chatId, markdown] });
      if (fails()) throw new Error("403: blocked");
    },
  };
}

async function runRouter(spec: Json): Promise<Json> {
  install(BASE);
  const storage = database();
  const bus = new TypedEventBus<any>();
  let trace: unknown[] = [];
  bus.on("daemon:notification_routed", (e: unknown) => trace.push({ routed: plain(e) }));
  let fails = false;
  const sends: unknown[] = [];
  lines = [];
  let router: NotificationRouter;
  const { config, quiet, chatId } = spec.options;
  try {
    router = new NotificationRouter({ config, quietHoursConfig: quiet, eventBus: bus as any, storage, channelSender: sender(spec.options.sender, sends, () => fails), ...(chatId === undefined ? {} : { chatId }) });
  } catch (error) {
    storage.close();
    return { error: (error as Error).message };
  }
  const make = (p: Json) => { const { offset, ...rest } = p; return { ...rest, timestamp: now() + offset } as any; };
  const out: Json[] = [];
  for (const step of spec.steps) {
    trace = [];
    lines = [];
    sends.length = 0;
    const got: Json = {};
    try {
      if (step.op === "start") router.start();
      else if (step.op === "stop") router.stop();
      else if (step.op === "notify") got.outcome = await router.notify(make(step.payload));
      else if (step.op === "burst") got.outcome = await Promise.all(step.payloads.map((p: Json) => router.notify(make(p))));
      else if (step.op === "emit") bus.emit(step.event.name, step.event.body);
      else if (step.op === "advance") await advance(step.ms);
      else if (step.op === "setChatId") router.setChatId(step.id);
      else if (step.op === "maintenance") await router.runMaintenance(now() + step.ahead);
      else if (step.op === "drain") await router.drainBufferedNotifications();
      else if (step.op === "history") got.history = router.getHistory(step.limit, step.level).map(({ id, ...row }) => row);
      else if (step.op === "senderFails") fails = step.value;
    } catch (error) {
      got.error = (error as Error).message;
    }
    await flush();
    out.push(plain({ ...got, trace, sends: [...sends], logs: lines.filter((l) => l.level !== "debug") }));
  }
  router.stop();
  const end = {
    history: storage.getNotificationHistory(10_000).map(({ id, ...row }) => row),
    buffer: storage.getBufferedNotifications().map(({ id, ...row }) => row),
  };
  storage.close();
  return { steps: out, end: plain(end) };
}

// The events of a script are drawn against the script's own clock, which starts at BASE and
// moves only by `advance`.
for (let i = 0; i < 130; i++) {
  install(BASE);
  const spec = routerWorld();
  await rec.caseAsync(`router ${i}`, "router", spec, () => runRouter(spec));
}

// ---- reporter
function reporterWorld(): Json {
  const zone = pick(rnd, ["UTC", "UTC", "Europe/Istanbul", "", "Foo/Bar"]);
  const daemonZone = pick(rnd, ["UTC", "Asia/Kolkata", "America/New_York", ""]);
  const bare = !zone && !daemonZone;
  const options = {
    config: {
      enabled: chance(0.85),
      schedule: bare ? pick(rnd, ["*/5 * * * *", "*/15 * * * *"]) : pick(rnd, ["*/5 * * * *", "0 9 * * *", "bad", "* * * * * * * *", "30 2 * * *", "0 0 30 2 *", "2091-03-01T10:00:00", "2001-01-01T00:00:00"]),
      timezone: zone,
      dashboardHistoryDepth: 10,
    },
    daemonTimezone: daemonZone,
    sender: chance(0.85),
    ...(chance(0.6) ? { chatId: pick(rnd, ["chat-1", ""]) } : {}),
    ...(chance(0.7) ? { channelType: pick(rnd, ["telegram", "discord", "web", "", "constructor"]) } : {}),
    ...(chance(0.3) ? { dashboardPort: pick(rnd, [0, 80, 8080, 70000]) } : {}),
    metrics: chance(0.7),
    learning: chance(0.6),
    budget: chance(0.6),
  };
  const data = () => ({
    op: "data",
    metrics: chance(0.1) ? null : { successCount: n(20), failureCount: n(5) },
    learning: chance(0.1) ? null : { instinctCount: n(9), activeInstinctCount: n(9) },
    budget: chance(0.1) ? null : { usedUsd: pick(rnd, [0, 1.005, 4.675, n(100) / 3]), ...(chance(0.7) ? { limitUsd: pick(rnd, [10, 0]) } : {}) },
  });
  const steps: Json[] = [data()];
  const length = 8 + n(16);
  for (let i = 0; i < length; i++) {
    const roll = rnd();
    if (roll < 0.25) steps.push({ op: "send" });
    else if (roll < 0.33) steps.push({ op: "preview" });
    else if (roll < 0.53) steps.push(data());
    else if (roll < 0.6) steps.push({ op: "setChatId", id: pick(rnd, ["bound", "other", ""]) });
    else if (roll < 0.68) steps.push({ op: "senderFails", value: chance(0.5) });
    else if (roll < 0.76) steps.push({ op: "start" });
    else if (roll < 0.8) steps.push({ op: "stop" });
    else if (roll < 0.83) steps.push({ op: "state", key: pick(rnd, ["digest_last_timestamp", "digest_last_tasks_completed", "digest_last_active_instincts", "digest_last_budget_used"]), value: pick(rnd, ["", "0", "3", "abc", " 7 ", "1e1"]) });
    else steps.push({ op: "advance", ms: pick(rnd, [1000, 29_999, 300_000, 301_000, 3_600_000, 6 * 3_600_000]) });
  }
  return { options, steps };
}

const KEYS = ["digest_last_timestamp", "digest_last_tasks_completed", "digest_last_active_instincts", "digest_last_budget_used"];
async function runReporter(spec: Json): Promise<Json> {
  install(BASE);
  const storage = database();
  const bus = new TypedEventBus<any>();
  let trace: unknown[] = [];
  bus.on("daemon:digest_sent", (e: unknown) => trace.push({ sent: plain(e) }));
  let fails = false;
  const sends: unknown[] = [];
  const data: Json = {};
  const source = (name: string) => () => {
    if (!data[name]) throw new Error(`${name} unavailable`);
    return data[name];
  };
  const o = spec.options;
  const reporter = new DigestReporter({
    config: o.config,
    daemonConfig: { timezone: o.daemonTimezone },
    storage,
    eventBus: bus as any,
    logger,
    ...(o.sender ? { channelSender: sender({}, sends, () => fails) } : {}),
    ...(o.chatId === undefined ? {} : { chatId: o.chatId }),
    ...(o.channelType === undefined ? {} : { channelType: o.channelType }),
    ...(o.dashboardPort === undefined ? {} : { dashboardPort: o.dashboardPort }),
    ...(o.metrics ? { metricsStorage: { getAggregation: source("metrics") } as any } : {}),
    ...(o.learning ? { learningStorage: { getStats: source("learning") } as any } : {}),
    ...(o.budget ? { budgetTracker: { getUsage: source("budget") } as any } : {}),
  });
  const out: Json[] = [];
  for (const step of spec.steps) {
    trace = [];
    lines = [];
    sends.length = 0;
    const got: Json = {};
    try {
      if (step.op === "data") Object.assign(data, step);
      else if (step.op === "send") got.delivery = await reporter.sendDigest();
      else if (step.op === "preview") got.preview = reporter.previewDigest();
      else if (step.op === "setChatId") reporter.setChatId(step.id);
      else if (step.op === "senderFails") fails = step.value;
      else if (step.op === "start") reporter.start();
      else if (step.op === "stop") reporter.stop();
      else if (step.op === "state") storage.setDaemonState(step.key, step.value);
      else if (step.op === "advance") await advance(step.ms);
    } catch (error) {
      got.error = (error as Error).message;
    }
    await flush();
    out.push(plain({ ...got, trace, sends: [...sends], logs: lines.filter((l) => l.level !== "debug"), state: KEYS.map((k) => storage.getDaemonState(k) ?? null) }));
  }
  reporter.stop();
  storage.close();
  return { steps: out };
}

for (let i = 0; i < 150; i++) {
  const spec = reporterWorld();
  await rec.caseAsync(`reporter ${i}`, "reporter", spec, () => runReporter(spec));
}
rmSync(folder, { recursive: true, force: true });
rec.write();
