// Sessions of `src/metrics/metrics-storage.ts` and `metrics-recorder.ts`, the lines each step logs
// included.
import Database from "better-sqlite3";
import { join } from "node:path";
import { MetricsStorage } from "../../../../src/metrics/metrics-storage.js";
import { MetricsRecorder } from "../../../../src/metrics/metrics-recorder.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";
import { START, DAY, chance, int, pick, plain, setByte, setNow, some, thrown, world } from "./world.js";

const record = recorder("sb-records/W4-REC2/metrics");
type Step = [string, ...any[]];

const logs = world();
const logger = createLogger("debug", join(logs.root, "log"));
logger.transports.forEach((t) => ((t as any).silent = !(t as any).constructor.name.includes("Ring")));
let logged = getLogRingBuffer().length;
const lines = (clean: (s: string) => string) => {
  const fresh = getLogRingBuffer().slice(logged);
  logged = getLogRingBuffer().length;
  return fresh.map((e) => ({ level: e.level, message: e.message, meta: JSON.parse(clean(JSON.stringify(e.meta ?? null))) }));
};

function session(name: string, steps: Step[], from?: string) {
  const w = world(from);
  setNow(START);
  let storage = new MetricsStorage(w.file);
  let rec = new MetricsRecorder(storage);
  const ids: string[] = [];
  lines(w.clean);
  const run = ([op, ...a]: Step): unknown => {
    switch (op) {
      case "now": setNow(a[0]); return undefined;
      case "init": return storage.initialize();
      case "close": return storage.close();
      case "new": storage = new MetricsStorage(w.file); rec = new MetricsRecorder(storage); return undefined;
      case "task": return storage.recordTaskMetric(a[0]);
      case "retrieval": return storage.recordRetrievalMetric(a[0]);
      case "tasks": return storage.getTaskMetrics(a[0]);
      case "aggregation": return storage.getAggregation(a[0]);
      case "retrievals": return storage.getRetrievalMetrics(a[0] ?? undefined);
      case "retrievalAggregation": return storage.getRetrievalAggregation(a[0] ?? undefined);
      case "leaderboard": return storage.getInstinctLeaderboard(a[0] ?? undefined);
      case "retain": return storage.applyRetention(a[0] ?? undefined);
      case "start": setByte(a[0]); { const id = rec.startTask(a[1]); ids.push(id); return id; }
      case "end": return rec.endTask(a[0], a[1]);
      case "retrieved": setByte(a[0]); return rec.recordRetrievalMetrics(a[1]);
      case "sql": {
        const db = new Database(w.file);
        try { db.exec(a[0]); } finally { db.close(); }
        return undefined;
      }
      case "dump": {
        const db = new Database(w.file);
        try { return dump(db); } finally { db.close(); }
      }
      default: throw new Error(op);
    }
  };
  record.case(name, "session", { steps, ...(from ? { from } : {}) }, () => {
    const out = steps.map((step) => {
      let outcome: any;
      try {
        const value = run(step);
        outcome = { ok: value === undefined ? { $js: "undefined" } : plain(value) };
      } catch (error) {
        outcome = thrown(error, w.clean);
      }
      const said = lines(w.clean);
      return said.length > 0 ? { ...outcome, logs: said } : outcome;
    });
    storage.close();
    w.done();
    return out;
  });
}

const id = () => pick(["m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8"]);
const at = () => pick([START - int(200) * DAY, START - 90 * DAY, START - 91 * DAY + int(DAY), START - int(1000), START]);
const task = () => ({
  id: id(), sessionId: pick(["s1", "s2"]), ...(chance(0.3) ? { parentTaskId: id() } : {}),
  taskType: pick(["interactive", "background", "subtask"]),
  taskDescription: pick(["d", "", "é 😀 \ud800"]), completionStatus: pick(["success", "failure", "partial"]),
  paorIterations: int(9), toolCallCount: int(20), instinctIds: some(["i1", "i2", "i3", "i4"], 3), instinctCount: int(4),
  startedAt: at(), completedAt: at(), durationMs: int(5000),
});
const retrieval = () => ({ id: id(), retrievalTimeMs: int(100), candidatesLoaded: int(9), instinctsScanned: int(9), scopeFiltered: int(3), insightsReturned: int(5), recordedAt: at() });
const filter = () => ({
  ...(chance(0.3) ? { sessionId: pick(["s1", "s2", ""]) } : {}), ...(chance(0.3) ? { taskType: pick(["interactive", "background", "subtask"]) } : {}),
  ...(chance(0.25) ? { completionStatus: pick(["success", "failure", "partial"]) } : {}), ...(chance(0.3) ? { since: pick([0, at(), at() + 1]) } : {}),
  ...(chance(0.3) ? { until: at() } : {}), ...(chance(0.2) ? { limit: pick([0, 1, 3, -1]) } : {}),
});
function step(): Step {
  const makers: Array<() => Step> = [
    () => ["task", task()], () => ["task", task()], () => ["task", task()], () => ["retrieval", retrieval()], () => ["retrieval", retrieval()],
    () => ["tasks", filter()], () => ["aggregation", filter()], () => ["aggregation", filter()], () => ["retrievals", pick([null, 1, 3])],
    () => ["retrievalAggregation", pick([null, 0, at()])], () => ["leaderboard", pick([null, 1, 2])], () => ["retain", pick([null, at() + 90 * DAY])],
    () => ["now", START + pick([0, 1000, DAY - 1, DAY, 3 * DAY, 100 * DAY])],
    () => ["start", int(4), { sessionId: pick(["s1", "s2"]), taskDescription: pick(["x", "y"]), taskType: pick(["interactive", "background", "subtask"]), ...(chance(0.3) ? { parentTaskId: "p" } : {}), ...(chance(0.5) ? { instinctIds: some(["i1", "i2"], 2) } : {}) }],
    () => {
      const byte = int(4).toString(16).padStart(2, "0");
      const half = `${byte}${byte}`;
      return ["end", `metric_${half}${half}-${half}-4${byte[1]}${byte}-8${byte[1]}${byte}-${half}${half}${half}`, {
        agentPhase: pick(["planning", "executing", "reflecting", "replanning", "complete", "failed"]), iterations: int(9), toolCallCount: int(9),
        ...(chance(0.3) ? { hitMaxIterations: chance(0.5) } : {}), ...(chance(0.3) ? { terminatedByIterationBudget: chance(0.5) } : {}),
      }];
    },
    () => ["retrieved", int(9), { retrievalTimeMs: int(50), candidatesLoaded: int(5), instinctsScanned: int(5), scopeFiltered: int(5), insightsReturned: int(5) }],
  ];
  return pick(makers)();
}

for (let i = 0; i < 25; i++) {
  const steps: Step[] = [["init"]];
  for (let s = 0; s < 70; s++) steps.push(step());
  steps.push(["aggregation", {}], ["leaderboard", null], ["retrievalAggregation", null], ["dump"]);
  session(`random ${i}`, steps);
}
const one = { retrievalTimeMs: 1, candidatesLoaded: 0, instinctsScanned: 0, scopeFiltered: 0, insightsReturned: 0 };
const start = { sessionId: "s", taskDescription: "d", taskType: "interactive" };
const end = { agentPhase: "complete", iterations: 1, toolCallCount: 0 };
const metric = `metric_01010101-0101-4101-8101-010101010101`;
session("unopened", [["tasks", {}], ["start", 1, start], ["end", metric, end], ["retrieved", 1, one], ["retrieved", 1, one], ["start", 1, start], ["end", metric, end], ["init"], ["close"], ["close"], ["start", 1, start], ["end", metric, end], ["retrieved", 1, one], ["aggregation", {}], ["retain", null], ["leaderboard", null], ["init"], ["retrieved", 1, one], ["dump"]]);
session("retention fails", [["init"], ["sql", "DROP TABLE task_metrics_rollup"], ["now", START + 2 * DAY], ["retrieved", 1, one], ["retrieved", 2, one], ["retain", null], ["dump"]]);
session("odd rows", [["init"], ["task", task()], ["sql", "UPDATE task_metrics SET instinct_ids = '{bad'"], ["tasks", {}], ["aggregation", {}], ["leaderboard", null], ["retain", START + 400 * DAY], ["sql", "UPDATE task_metrics SET instinct_ids = '[1,\"a\",null]'"], ["tasks", {}], ["leaderboard", null], ["sql", "UPDATE task_metrics SET instinct_ids = '7'"], ["tasks", {}], ["dump"]]);
session("legacy", [["dump"], ["init"], ["tasks", {}], ["aggregation", {}], ["aggregation", { taskType: "subtask" }], ["retrievalAggregation", null], ["retrievals", null], ["leaderboard", null], ["dump"]], "legacy-metrics.db");
session("statements missing", [["init"], ["task", task()], ["retrieval", retrieval()], ["leaderboard", null], ["tasks", {}], ["close"], ["init"], ["dump"]], "legacy-badmetrics.db");
session("ids in a blob", [["init"], ["task", { id: "m1", sessionId: "s", taskType: "interactive", taskDescription: "d", completionStatus: "success", paorIterations: 1, toolCallCount: 1, instinctIds: [], instinctCount: 0, startedAt: START, completedAt: START, durationMs: 0 }],
  ...['["a"]', "", "{bad"].flatMap((t): Step[] => [["sql", `UPDATE task_metrics SET instinct_ids = x'${Buffer.from(t).toString("hex")}'`], ["tasks", {}]])]);

record.write();
logs.done();
