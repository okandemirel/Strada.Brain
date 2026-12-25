// Records `src/history/project-history.ts` and `project-history-recorder.ts` in sessions, with
// the lines each call logs.
import { join } from "node:path";
import Database from "better-sqlite3";
import { DaemonStorage } from "../../../../src/daemon/daemon-storage.js";
import * as history from "../../../../src/history/project-history.js";
import * as recording from "../../../../src/history/project-history-recorder.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";
import { START, chance, int, pick, plain, rand, setNow, thrown, world } from "./world.js";

const record = recorder("sb-records/W4-REC1/history");
type Step = [string, ...any[]];

const logFile = world();
const logger = createLogger("debug", join(logFile.root, "log"));
logger.transports.forEach((t) => ((t as any).silent = !(t as any).constructor.name.includes("Ring")));

let logged = getLogRingBuffer().length;
const lines = (clean: (s: string) => string) => {
  const fresh = getLogRingBuffer().slice(logged);
  logged = getLogRingBuffer().length;
  return fresh.map((e) => ({ level: e.level, message: e.message, meta: JSON.parse(clean(JSON.stringify(e.meta ?? null))) }));
};

async function session(name: string, steps: Step[]) {
  const w = world();
  setNow(START);
  let storage = new DaemonStorage(w.file);
  storage.initialize();
  let store = history.getProjectHistoryStore(storage);
  let recorderFn: recording.ProjectHistoryRecorder | undefined;
  lines(w.clean);
  const run = ([op, ...a]: Step): unknown => {
    switch (op) {
      case "now": setNow(a[0]); return undefined;
      case "record": return store.record(a[0]);
      case "list": return store.list(a[0] ?? undefined);
      case "get": return store.get(a[0], a[1] ?? undefined);
      case "fresh": store = new history.ProjectHistoryStore(storage); return undefined;
      case "shared": store = history.getProjectHistoryStore(storage); return undefined;
      case "restart":
        storage.close();
        storage = new DaemonStorage(w.file);
        storage.initialize();
        store = history.getProjectHistoryStore(storage);
        return undefined;
      case "close": storage.close(); return undefined;
      case "create": recorderFn = recording.createProjectHistoryRecorder(storage, { projectId: a[0] }); return undefined;
      case "rec": return recorderFn!(a[0]);
      case "safe":
        return recording.safeRecordProjectHistory(
          a[0] === "none" ? undefined : a[0] === "throws" ? () => { throw new Error("broken"); } : recorderFn,
          a[1],
        );
      case "normalize": return history.normalizeProjectHistoryOwner(a[0] ?? undefined);
      case "idFor": return history.projectHistoryEventIdFor(a[0], a[1]);
      case "newId": return history.newProjectHistoryEventId(a[0], a[1] ?? undefined);
      case "isId": return history.isProjectHistoryEventId(a[0]);
      case "isKind": return history.isProjectHistoryKind(a[0]);
      case "clamp": return history.clampLimit(a[0]);
      case "sql": {
        const db = new Database(w.file);
        try {
          db.exec(a[0]);
        } finally {
          db.close();
        }
        return undefined;
      }
      case "dump": {
        const db = new Database(w.file);
        try {
          const whole = dump(db) as any;
          return { info: whole.tables.project_history.info, rows: whole.tables.project_history.rows };
        } finally {
          db.close();
        }
      }
      default: throw new Error(op);
    }
  };
  const out = steps.map((step) => {
    let outcome: any;
    try {
      outcome = { ok: plain(run(step)) };
    } catch (error) {
      outcome = thrown(error, w.clean);
    }
    const log = lines(w.clean);
    return log.length > 0 ? { ...outcome, log } : outcome;
  });
  try {
    storage.close();
  } catch {}
  record.case(name, "session", { steps }, () => out);
  w.done();
}

const T = START;
const ok = { kind: "decision", projectId: "P", summary: "s", owner: { scope: "shared" } };
const long = (n: number, c = "a") => c.repeat(n);

const junk: any[] = [
  null, {}, { kind: "gossip" }, { kind: 5 }, { kind: null }, { kind: [1, [2]] }, { kind: {} }, { kind: true },
  { ...ok, projectId: undefined }, { ...ok, projectId: "  \n " }, { ...ok, projectId: 7 }, { ...ok, projectId: long(401) },
  { ...ok, projectId: long(400) }, { ...ok, projectId: long(200, "𝔘") }, { ...ok, projectId: long(201, "𝔘") },
  { ...ok, summary: " \u00a0 " }, { ...ok, summary: long(2001) }, { ...ok, summary: long(2000) },
  { ...ok, owner: undefined }, { ...ok, owner: {} }, { ...ok, owner: { scope: "nobody" } }, { ...ok, owner: { scope: 3 } },
  { ...ok, owner: { scope: "user", userId: 5 } }, { ...ok, owner: { scope: "user", userId: "a,b" } },
  { ...ok, owner: { scope: "user", userId: long(201) } }, { ...ok, owner: { scope: "user", profileId: false } },
  { ...ok, owner: { scope: "user", userId: "  ", sharedWith: ["bo"] } },
  { ...ok, owner: { scope: "shared", sharedWith: "bo" } }, { ...ok, owner: { scope: "shared", sharedWith: null } },
  { ...ok, owner: { scope: "shared", sharedWith: Array(65).fill("x") } },
  { ...ok, owner: { scope: "shared", sharedWith: ["a", " a ", "", null, "b"] } },
  { ...ok, owner: { scope: "shared", sharedWith: ["a", 1] } },
  { ...ok, version: null }, { ...ok, version: "v" }, { ...ok, version: { campaignRevision: 3 } },
  { ...ok, version: { campaignRevision: long(201) } }, { ...ok, version: { campaignRevision: " r " } },
  { ...ok, version: { commitSha: 9 } }, { ...ok, version: { commitSha: "xyz\"\n" } }, { ...ok, version: { commitSha: "ABCDEF1" } },
  { ...ok, version: { commitSha: "abc123" } }, { ...ok, version: { commitSha: long(65, "f") } }, { ...ok, version: { commitSha: "  " } },
  { ...ok, kind: "delivery" }, { ...ok, kind: "delivery", version: { commitSha: " " } },
  { ...ok, payload: 3 }, { ...ok, payload: [] }, { ...ok, payload: null }, { ...ok, payload: "x" },
  { ...ok, payload: { big: long(65536 - 10) } }, { ...ok, payload: { big: long(65536 - 9) } }, { ...ok, payload: { big: long(22000, "€") } },
  { ...ok, id: "nope" }, { ...ok, id: null }, { ...ok, id: 4 }, { ...ok, id: "hist_decision_abcdef_0123456" },
  { ...ok, id: "hist_delivery_abcdef_01234567" }, { ...ok, id: "hist_delivery_abcdef_01234567" },
  { ...ok, recordedAt: 5 }, { ...ok, recordedAt: T + 100.7 }, { ...ok, recordedAt: "9999999999999" }, { ...ok, recordedAt: -1 },
  { ...ok, recordedAt: 1e19 }, { ...ok },
  { kind: "milestone", projectId: " P ", summary: " 𝔘 \ud800 ", owner: { scope: "user", userId: " al\ud800 ", profileId: "p" }, payload: { "2": 1, a: [null] } },
];

await session("validation", [
  ...junk.map((input): Step => ["record", input]),
  ["list", { viewer: "al\ud800" }], ["list", { limit: 500 }], ["dump"],
]);

await session("reads", [
  ["record", { ...ok, owner: { scope: "user", userId: "ann", sharedWith: ["bobby"] } }],
  ["record", { ...ok, kind: "milestone", owner: { scope: "user", profileId: "prof" } }],
  ["record", { ...ok, owner: { scope: "unknown", userId: "ann" } }],
  ["record", { ...ok, projectId: "Q" }],
  ...["ann", "bo", "bobby", "prof", "", " ", " ann "].map((viewer): Step => ["list", { viewer }]),
  ["list", null], ["list", {}], ["list", { viewer: "ann", projectId: "Q" }], ["list", { viewer: "ann", kinds: ["milestone"] }],
  ["list", { viewer: "ann", kinds: [] }], ["list", { limit: 0 }], ["list", { limit: "1" }], ["list", { limit: -3 }], ["list", { limit: 1.9 }],
  ["get", "nope"], ["get", "hist_decision_abcdef_01234567"],
  ["sql", "INSERT INTO project_history (id,kind,project_id,owner_scope,shared_with,summary,payload,recorded_at) VALUES ('hist_decision_abcdef_01234567','odd','P','shared',',,bo,','s','[1]',1), ('hist_decision_abcdef_0123456a','decision','P','shared','','s','not json', 2)"],
  ["get", "hist_decision_abcdef_01234567"], ["get", "hist_decision_abcdef_0123456a", "zed"],
  ["list", { viewer: "bo" }], ["restart"], ["record", { ...ok, recordedAt: 1 }], ["fresh"], ["record", ok], ["shared"], ["record", ok],
  ["close"], ["list", {}], ["get", "hist_decision_abcdef_01234567"], ["get", "bad"], ["record", ok], ["record", { kind: "x" }],
]);

await session("recorder", [
  ["create", "  WidgetShop "],
  ["rec", { kind: "milestone", summary: "a", owner: { userId: "alice" } }],
  ["rec", { kind: "decision", summary: "nobody" }],
  ["rec", { kind: "milestone", summary: "shared", owner: { shared: true, userId: "x", sharedWith: ["y"] } }],
  ["rec", { kind: "milestone", summary: "s", owner: { shared: false, profileId: "p", sharedWith: [] } }],
  ["rec", { kind: "milestone", summary: "s", owner: { userId: "" } }],
  ["rec", { kind: "milestone", summary: "s", projectId: "  Other " }],
  ["rec", { kind: "milestone", summary: "s", projectId: "   " }],
  ["rec", { kind: "delivery", summary: "no build" }],
  ["rec", { kind: "delivery", summary: "build", version: { commitSha: "ABCDEF12" }, payload: { n: 1 } }],
  ["rec", { kind: "milestone", summary: "once", dedupeKey: "c1:m1" }],
  ["rec", { kind: "milestone", summary: "once", dedupeKey: "c1:m1" }],
  ["restart"], ["create", "WidgetShop"],
  ["rec", { kind: "milestone", summary: "once", dedupeKey: "c1:m1" }],
  ["rec", { kind: "milestone", summary: "once", dedupeKey: "" }],
  ["rec", { kind: "gossip", summary: "x" }],
  ["safe", "none", { kind: "decision", summary: "x" }],
  ["safe", "throws", { kind: "decision", summary: "x" }],
  ["safe", "wired", { kind: "decision", summary: "x" }],
  ["create", "  "], ["rec", { kind: "decision", summary: "x" }],
  ["close"], ["rec", { kind: "milestone", summary: "after", owner: { shared: true } }],
  ["rec", { kind: "milestone", summary: "after", owner: { shared: true }, dedupeKey: "k" }],
]);

await session("functions", [
  ...[null, {}, { scope: null }, { scope: "shared" }, { scope: "user" }, { scope: "user", userId: null, profileId: " p " }].map((o): Step => ["normalize", o]),
  ...["x", "", "c1:m1:green:1", "\ud800", "ü"].map((key): Step => ["idFor", "milestone", key]),
  ...[0, 1, 60466175, 60466176, T, -5, 12.9, 1e19, 2 ** 62].map((n): Step => ["newId", "decision", n]),
  ["newId", "gossip", 5],
  ...["", "hist_decision_abcdef_01234567", "hist_milestone_abcdefabcdefa_01234567", "hist_delivery_ABCDEF_01234567", "hist_delivery_abcde_01234567", "hist_delivery_abcdef_01234567\n", "x_hist_delivery_abcdef_01234567", 5, null].map((v): Step => ["isId", v]),
  ...["decision", "Decision", 1, null].map((v): Step => ["isKind", v]),
  ...[null, "", "12abc", " 7", "-1", 0, 3.7, 501, 1e300, true, [9], {}, "0x10"].map((v): Step => ["clamp", v]),
]);

const who = ["ann", "bo", "bobby", " prof ", "", "x"];
const owner = () => ({ scope: pick(["user", "shared", "unknown"]), ...(chance(0.6) ? { userId: pick(who) } : {}), ...(chance(0.4) ? { profileId: pick(who) } : {}), ...(chance(0.3) ? { sharedWith: [pick(who), pick(who)] } : {}) });
const draw = (): Step => pick<() => Step>([
  () => ["record", { kind: pick(["decision", "delivery", "milestone"]), projectId: pick(["P", "Q", " R "]), summary: pick(["a", "ü 𝔘", "x".repeat(int(5))]), owner: owner(), ...(chance(0.5) ? { version: { commitSha: pick(["abcdef1", "nothex!", "DEADBEEF00"]), campaignRevision: pick(["r1", "", "r2"]) } } : {}), ...(chance(0.5) ? { payload: { k: int(9), s: "t" } } : {}), ...(chance(0.4) ? { recordedAt: T + int(100) - 50 } : {}) }],
  () => ["list", { viewer: pick(who), ...(chance(0.3) ? { projectId: pick(["P", "Q"]) } : {}), ...(chance(0.3) ? { kinds: [pick(["decision", "delivery"])] } : {}), ...(chance(0.5) ? { limit: int(5) } : {}) }],
  () => ["now", T + int(10000)],
  () => ["rec", { kind: pick(["decision", "milestone"]), summary: pick(["a", "b"]), owner: { userId: pick(who), shared: chance(0.2) }, ...(chance(0.6) ? { dedupeKey: `k${int(4)}` } : {}) }],
  () => ["restart"],
  () => ["fresh"],
])();
for (let i = 0; i < 6; i++) {
  await session(`drawn ${i}`, [["create", "P"], ...Array.from({ length: 50 }, () => draw()).flatMap((s): Step[] => (s[0] === "restart" ? [s, ["create", "P"]] : [s])), ["dump"]]);
}
record.write();
void rand;
