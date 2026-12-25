// Records `src/daemon/daemon-storage.ts` in sessions: calls on one store over one database file,
// and what each gave back, the whole database included.
import Database from "better-sqlite3";
import { DaemonStorage } from "../../../../src/daemon/daemon-storage.js";
import { encode, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";
import { BYTE, START, chance, getNow, int, pick, plain, rand, setNow, thrown, world } from "./world.js";

const record = recorder("sb-records/W4-REC1/daemon");
type Step = [string, ...unknown[]];

async function session(name: string, steps: Step[], from?: string) {
  const w = world(from);
  setNow(START);
  let store = new DaemonStorage(w.file);
  const beside = <T>(use: (db: Database.Database) => T): T => {
    const db = new Database(w.file);
    try {
      return use(db);
    } finally {
      db.close();
    }
  };
  const run = ([op, ...a]: Step): unknown => {
    const s = store as any;
    switch (op) {
      case "new": store = new DaemonStorage(w.file); return undefined;
      case "now": setNow(a[0] as number); return undefined;
      case "sql": return beside((db) => void db.exec(a[0] as string));
      case "dump": {
        const whole = beside(dump) as any;
        // The port leaves out `digest_state`, which nothing reads; a database that already
        // holds it keeps it.
        if (from !== "legacy-wallet.db") {
          whole.master = whole.master.filter((m: any) => m.tbl_name !== "digest_state");
          delete whole.tables.digest_state;
        }
        return whole;
      }
      case "getDatabase": s.getDatabase(); return undefined;
      case "sumBudgetGroupByAgent": return [...s.sumBudgetGroupByAgent(a[0])];
      case "getAllCircuitStates": return [...s.getAllCircuitStates()];
      case "transaction":
        return s.budgetTransaction(() => {
          const out = (a[0] as Step[]).map(outcome);
          if (a[1] !== null) throw new Error(a[1] as string);
          return out;
        });
      default: return plain(s[op](...a.map((x) => (x === null ? undefined : x))));
    }
  };
  const outcome = (step: Step) => {
    try {
      return { ok: run(step) };
    } catch (error) {
      return thrown(error, w.clean);
    }
  };
  // `null` stands for an argument left out; the two calls that pass `null` on are kept.
  const out = steps.map(outcome);
  try {
    store.close();
  } catch {}
  record.case(name, "session", { steps, from: from ?? null }, () => out);
  w.done();
}

const T = START;
const MIGRATIONS: Step[] = [["migrateAgentBudget"], ["migrateBudgetSource"]];

const EVERY: Step[] = [
  ["insertBudgetEntry", { costUsd: 1.5, timestamp: T - 10 }],
  ["sumBudgetSince", 0],
  ["sumBudgetForTask", "t"],
  ["sumBudgetForCampaign", "c"],
  ["sumBudgetSinceForAgent", 0, "a"],
  ["sumBudgetGroupByAgent", 0],
  ["sumBudgetBySource", 0],
  ["sumBudgetForSource", "daemon", 0],
  ["getDailyHistory", 0],
  ["insertBudgetEntryWithSource", { costUsd: 1, timestamp: T, source: "chat" }],
  ["insertBudgetEntryWithSource", { costUsd: 1, timestamp: T, source: "chat", agentId: "a" }],
  ["upsertBudgetReservation", { id: "r1", source: "s", estimateUsd: 2, chargedUsd: 0, ownerPid: 5, createdAt: T }],
  ["chargeBudgetReservation", "r1", 1, T + 1],
  ["reconcileBudgetReservation", "r1", T + 2],
  ["listBudgetReservations"],
  ["deleteBudgetReservation", "r1"],
  ["touchBudgetOwner", 5, "g1", T],
  ["listBudgetOwners"],
  ["pruneBudgetOwners", T + 9],
  ["nextBudgetClaimSeq"],
  ["getBudgetConfig", "k"],
  ["setBudgetConfig", "k", "v"],
  ["getAllBudgetConfig"],
  ["getSettingsOverride", "k"],
  ["setSettingsOverride", "k", "v"],
  ["insertApproval", { id: "a1", toolName: "w", params: { p: [1, "x"] }, status: "pending", createdAt: T, expiresAt: T + 5 }],
  ["getPending"],
  ["getApprovalById", "a1"],
  ["updateApprovalDecision", "a1", "approved", "u"],
  ["getExpiredApprovals", T + 100],
  ["pruneOldApprovals", T + 100],
  ["insertAuditEntry", { toolName: "w", decision: "approved", timestamp: T }],
  ["getRecentAudit"],
  ["upsertCircuitState", "trig", "OPEN", 3, null, 60000],
  ["getAllCircuitStates"],
  ["setDaemonState", "k", "v"],
  ["getDaemonState", "k"],
  ["getDaemonState", "none"],
  ["insertNotificationBuffer", { urgency: "low", title: "t", message: "m", createdAt: 1, chatId: "", channelType: "web", actionHint: "" }],
  ["getBufferedNotifications"],
  ["pruneNotificationBuffer", 0, []],
  ["clearNotificationBuffer"],
  ["insertNotificationHistory", { urgency: "high", title: "t", message: "m", deliveredTo: ["chat"], createdAt: 1 }],
  ["getNotificationHistory", 5],
  ["getNotificationHistory", 5, "low"],
  ["insertTriggerFireHistory", { triggerName: "n", result: "success", timestamp: 1 }],
  ["getTriggerFireHistory", "n", 5],
  ["pruneTriggerFireHistoryByAge", 10],
  ["pruneLedgers", { notificationRetentionMs: 0, deploymentRetentionMs: 0, budgetRetentionMs: 0 }],
  ["insertProjectHistoryRow", { id: "i1", kind: "decision", project_id: "P", owner_scope: null, summary: "s", payload: "{}", recorded_at: 4 }],
  ["getProjectHistoryHighWaterMark"],
  ["getProjectHistoryRow", "i1"],
  ["listProjectHistoryRows"],
];

// Every call before `initialize`, after `close`, without the migrations, and after all of them.
await session("closed", [["getDatabase"], ...EVERY, ["close"], ["transaction", [], null]]);
await session("unmigrated", [["initialize"], ...EVERY, ["dump"]]);
await session("migrated", [
  ["initialize"], ...MIGRATIONS, ...EVERY, ["dump"],
  ["close"], ["close"], ["getDatabase"], ["sumBudgetSince", 0],
  ["initialize"], ["getDatabase"],
  // The statements of the migrations still belong to the closed connection.
  ["sumBudgetForTask", "t"], ["sumBudgetSinceForAgent", 0, "a"], ["insertBudgetEntryWithSource", { costUsd: 1, timestamp: 1, source: "x" }],
  ...MIGRATIONS, ["sumBudgetForTask", "t"], ["migrateBudgetSource"], ["dump"],
]);

await session("transactions", [
  ["initialize"], ...MIGRATIONS,
  ["transaction", [["setDaemonState", "a", "1"], ["getDaemonState", "a"]], null],
  ["transaction", [["setDaemonState", "b", "2"]], "no"],
  ["getDaemonState", "b"],
  ["transaction", [["transaction", [["setDaemonState", "c", "3"]], "inner"], ["setDaemonState", "d", "4"]], null],
  ["getDaemonState", "c"], ["getDaemonState", "d"],
  ["transaction", [["transaction", [["setDaemonState", "e", "5"]], null]], "outer"],
  ["getDaemonState", "e"],
  ["transaction", [["pruneLedgers", { notificationRetentionMs: 1, deploymentRetentionMs: 1, budgetRetentionMs: 1 }]], null],
  ["transaction", [["upsertBudgetReservation", { id: "r", source: "s", estimateUsd: 1, chargedUsd: 0, ownerPid: 1, createdAt: T }]], null],
  ["transaction", [["close"]], null],
  ["transaction", [], null],
  ["dump"],
]);

await session("bad rows", [
  ["initialize"], ...MIGRATIONS,
  ["sql", "INSERT INTO approval_queue VALUES ('bad', 't', 'nope', NULL, 'pending', 1, NULL, NULL, 2)"],
  ["getPending"], ["getApprovalById", "bad"], ["getExpiredApprovals", 9],
  ["sql", "INSERT INTO notification_history (urgency, title, message, delivered_to, created_at) VALUES ('low','t','m','{', 1)"],
  ["getNotificationHistory", 3],
  ["sql", "UPDATE notification_history SET delivered_to = ''"],
  ["getNotificationHistory", 3],
  ["getRecentAudit", 1.5], ["getTriggerFireHistory", "n", -1],
  ["insertBudgetEntry", { costUsd: 1, timestamp: T }], ["insertBudgetEntry", { costUsd: 2, timestamp: -5 }],
  ["sql", "UPDATE budget_entries SET source = NULL WHERE id = 1; UPDATE budget_entries SET agent_id = '' WHERE id = 2"],
  ["sumBudgetBySource", -100], ["getDailyHistory", -100], ["sumBudgetGroupByAgent", -100],
  ["setBudgetConfig", "__proto__", "x"], ["setBudgetConfig", "7", "seven"], ["setBudgetConfig", "a", "first"],
  ["getAllBudgetConfig"],
  ["insertProjectHistoryRow", { id: "dup", kind: "k", project_id: "P", owner_scope: "shared", summary: "s", payload: "[1]", recorded_at: 4 }],
  ["insertProjectHistoryRow", { id: "dup", kind: "k", project_id: "P", owner_scope: "shared", summary: "s", payload: "{}", recorded_at: 5 }],
  ["listProjectHistoryRows", { limit: 1.5 }],
  ["listProjectHistoryRows", { viewer: "  ", projectId: "", kinds: [] }],
]);

await session("prune", [
  ["initialize"],
  ["insertNotificationHistory", { urgency: "low", title: "old", message: "m", deliveredTo: [], createdAt: T - 1000 }],
  ["insertNotificationHistory", { urgency: "low", title: "new", message: "m", deliveredTo: [], createdAt: T }],
  ["sql", `INSERT INTO deployment_log (id, proposed_at, status) VALUES ('d1', 1, 'proposed'), ('d2', 1, 'approved'), ('d3', 1, 'completed'), ('d4', ${T}, 'failed'), ('d5', 1, 'post_verify_failed')`],
  ["insertBudgetEntry", { costUsd: 1, timestamp: 1 }],
  ["pruneLedgers", { notificationRetentionMs: 500, deploymentRetentionMs: 500, budgetRetentionMs: 500 }],
  ["dump"],
  ["migrateBudgetSource"],
  ["insertBudgetEntryWithSource", { costUsd: 1, timestamp: 1, source: "c", campaignId: "camp" }],
  ["insertBudgetEntryWithSource", { costUsd: 1, timestamp: 1, source: "c", agentId: "" }],
  ["pruneLedgers", { notificationRetentionMs: 0, deploymentRetentionMs: 0, budgetRetentionMs: 0, now: T + 1 }],
  ["dump"],
]);

for (const from of ["legacy-wallet.db", "legacy-leftover.db", "legacy-partial.db"]) {
  await session(from, [
    ["initialize"], ["dump"],
    ["listBudgetOwners"], ["listBudgetReservations"], ["getBufferedNotifications"],
    ...MIGRATIONS, ["sumBudgetBySource", 0],
    ["touchBudgetOwner", 41, "gen-live", T], ["touchBudgetOwner", 41, "gen-next", T + 1], ["touchBudgetOwner", 7, "gen-kept", T, "h"],
    ["listBudgetOwners"],
    ["upsertBudgetReservation", { id: "r-old", source: "daemon", estimateUsd: 3, chargedUsd: 1, ownerPid: 41, createdAt: T }],
    ["listBudgetReservations"], ["listProjectHistoryRows", { viewer: "a" }], ["getProjectHistoryHighWaterMark"],
    ["getDaemonState", "k"], ["dump"],
    ["close"], ["new"], ["initialize"], ["dump"],
  ], from);
}

// Drawn sessions.
const users = ["ann", "bo", "bobby", "", " ann ", "zed"];
const levels = ["silent", "low", "medium", "high", "critical"];
const text = () => pick(["", "a", "ünï 𝔘", "x,y", "line\nbreak", "'q'", "\ud800"]);
const draw = (): Step => {
  const at = T + int(2000) - 1000;
  return pick<() => Step>([
    () => ["insertBudgetEntry", { costUsd: int(500) / 100, timestamp: at, ...(chance(0.5) ? { model: text(), tokensIn: int(9), tokensOut: int(9), triggerName: text() } : {}) }],
    () => ["insertBudgetEntryWithSource", { costUsd: rand(), timestamp: at, source: pick(["daemon", "chat", "verification"]), agentId: pick([undefined, "", "a1", "a2"]), taskId: pick([undefined, "t1", "t2"]), campaignId: pick([undefined, "c1"]) }],
    () => ["sumBudgetSince", at],
    () => ["sumBudgetForTask", pick(["t1", "t2", "t3"])],
    () => ["sumBudgetForCampaign", "c1"],
    () => ["sumBudgetSinceForAgent", at, pick(["a1", "a2"])],
    () => ["sumBudgetGroupByAgent", at],
    () => ["sumBudgetBySource", at],
    () => ["sumBudgetForSource", pick(["daemon", "chat", "none"]), at],
    () => ["getDailyHistory", pick([0, at])],
    () => ["upsertBudgetReservation", { id: pick(["r1", "r2", "r3"]), source: text(), sourceId: pick([undefined, null, "s"]), estimateUsd: rand(), chargedUsd: rand(), ownerPid: int(3), ownerGeneration: pick([null, "g1"]), ownerHost: pick([null, "h"]), createdAt: at, lastActivityAt: pick([null, at]) }],
    () => ["chargeBudgetReservation", pick(["r1", "r2"]), rand(), at],
    () => ["deleteBudgetReservation", pick(["r1", "r2"])],
    () => ["reconcileBudgetReservation", pick(["r1", "r2", "r3"]), at],
    () => ["listBudgetReservations"],
    () => ["touchBudgetOwner", int(3), pick(["g1", "g2"]), at, pick([null, "", "h"])],
    () => ["listBudgetOwners"],
    () => ["pruneBudgetOwners", at],
    () => ["setSettingsOverride", pick(["k1", "k2"]), text(), pick([null, "s"])],
    () => ["getSettingsOverride", pick(["k1", "k2"]), pick([null, "s"])],
    () => ["insertApproval", { id: `a${int(8)}`, toolName: text(), params: { [pick(["k", "2", "1"])]: text(), n: rand(), deep: [null, { a: true }] }, triggerName: pick([undefined, "tr"]), status: pick(["pending", "pending", "denied"]), createdAt: at, expiresAt: at + int(100) }],
    () => ["updateApprovalDecision", `a${int(8)}`, pick(["approved", "denied", "expired"]), pick([null, "u"])],
    () => ["getPending"],
    () => ["getExpiredApprovals", at],
    () => ["pruneOldApprovals", at],
    () => ["insertAuditEntry", { toolName: text(), paramsSummary: pick([undefined, "", text()]), decision: text(), decidedBy: pick([undefined, "u"]), triggerName: pick([undefined, "tr"]), timestamp: at }],
    () => ["getRecentAudit", pick([null, 2])],
    () => ["upsertCircuitState", pick(["b", "a", "c"]), pick(["CLOSED", "OPEN", "HALF_OPEN"]), int(5), pick([null, at]), 60000],
    () => ["getAllCircuitStates"],
    () => ["insertNotificationBuffer", { urgency: pick(levels), title: text(), message: text(), actionHint: pick([undefined, "h"]), sourceEvent: pick([undefined, "e"]), createdAt: int(50), chatId: pick([undefined, "", "c"]), channelType: pick([undefined, "web"]) }],
    () => ["pruneNotificationBuffer", pick([0, 1, 2, 3, 1.5, -1]), [pick(levels), pick(levels)]],
    () => ["getBufferedNotifications"],
    () => ["insertNotificationHistory", { urgency: pick(levels), title: text(), message: text(), deliveredTo: pick([[], ["chat"], ["chat", "dashboard"]]), createdAt: int(50) }],
    () => ["getNotificationHistory", int(4), pick([null, pick(levels)])],
    () => ["insertTriggerFireHistory", { triggerName: pick(["n", "m"]), result: pick(["success", "failure", "deduplicated"]), durationMs: pick([undefined, int(99)]), taskId: pick([undefined, "t"]), timestamp: at }],
    () => ["getTriggerFireHistory", pick(["n", "m"]), int(4)],
    () => ["pruneTriggerFireHistoryByAge", int(1000)],
    () => ["insertProjectHistoryRow", { id: `i${int(20)}`, kind: pick(["decision", "delivery", "milestone"]), project_id: pick(["P", "Q"]), owner_scope: pick(["user", "shared", "unknown", null]), owner_user_id: pick([null, ...users]), owner_profile_id: pick([null, ...users]), shared_with: pick([null, "bo,zed", "bobby"]), campaign_revision: pick([null, "r1"]), commit_sha: pick([null, "abcdef1"]), summary: text(), payload: "{}", recorded_at: int(30) }],
    () => ["getProjectHistoryRow", `i${int(20)}`, pick([null, ...users])],
    () => ["listProjectHistoryRows", { viewer: pick([undefined, ...users]), projectId: pick([undefined, "P"]), kinds: pick([undefined, ["decision"], ["delivery", "milestone"]]), limit: pick([undefined, 1, 3, 0]) }],
    () => ["pruneLedgers", { notificationRetentionMs: int(2000), deploymentRetentionMs: int(2000), budgetRetentionMs: int(2000) }],
    () => ["now", T + int(100000)],
  ])();
};
for (let i = 0; i < 12; i++) {
  await session(`drawn ${i}`, [["initialize"], ...MIGRATIONS, ...Array.from({ length: 90 }, draw), ["dump"]]);
}

record.write();
void encode;
void BYTE;
void getNow;
