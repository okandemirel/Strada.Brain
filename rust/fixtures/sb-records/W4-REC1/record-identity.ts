// Records `src/identity/identity-state.ts` in sessions.
import { resolve } from "node:path";
import Database from "better-sqlite3";
import { IdentityStateManager } from "../../../../src/identity/identity-state.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";
import { START, chance, int, pick, plain, setNow, thrown, world } from "./world.js";

const record = recorder("sb-records/W4-REC1/identity");
type Step = [string, ...any[]];

async function session(name: string, steps: Step[], path = "db/store.db") {
  const w = world();
  setNow(START);
  const file = `${w.root}/${path}`;
  const real = resolve(file);
  let manager = new IdentityStateManager(file);
  const beside = <T>(use: (db: Database.Database) => T): T => {
    const db = new Database(real);
    try {
      return use(db);
    } finally {
      db.close();
    }
  };
  const run = ([op, ...a]: Step): unknown => {
    switch (op) {
      case "new": manager = new IdentityStateManager(file, a[0] ?? undefined); return undefined;
      case "now": setNow(a[0]); return undefined;
      case "sql": return beside((db) => void db.exec(a[0]));
      case "dump": return beside(dump);
      default: return plain((manager as any)[op](...a));
    }
  };
  const out = steps.map((step) => {
    try {
      return { ok: run(step) };
    } catch (error) {
      return thrown(error, w.clean);
    }
  });
  try {
    manager.close();
  } catch {}
  record.case(name, "session", { steps, path }, () => out);
  w.done();
}

const T = START;
const ALL: Step[] = [
  ["getState"], ["wasCrash"], ["flush"], ["recordBoot"], ["updateUptime", 5], ["recordActivity"],
  ["incrementMessages"], ["incrementTasks"], ["setProjectContext", "/p"], ["getState"], ["recordShutdown"], ["close"], ["getState"],
];
await session("never initialized", ALL);
await session("closed", [["initialize"], ["close"], ...ALL, ["dump"]]);
await session("life", [
  ["initialize"], ["getState"], ["dump"], ["recordBoot"], ["wasCrash"], ["getState"], ["dump"],
  ["now", T + 1000], ["updateUptime", 400], ["now", T + 1500], ["recordActivity"], ["incrementMessages"], ["incrementTasks"], ["setProjectContext", "/a \ud800"],
  ["dump"], ["flush"], ["dump"], ["now", T + 2500], ["recordShutdown"], ["recordShutdown"], ["getState"], ["dump"], ["close"],
  ["new", "Other"], ["initialize"], ["recordBoot"], ["wasCrash"], ["getState"], ["close"],
  ["new", null], ["initialize"], ["recordBoot"], ["wasCrash"], ["getState"], ["dump"],
]);
await session("odd values", [
  ["initialize"],
  ["sql", "UPDATE identity_state SET value = 'x' WHERE key IN ('boot_count','last_activity_ts'); UPDATE identity_state SET value = '12.7abc' WHERE key = 'total_messages'; UPDATE identity_state SET value = '' WHERE key IN ('agent_uuid','clean_shutdown'); UPDATE identity_state SET value = ' 42' WHERE key = 'cumulative_uptime_ms'; INSERT INTO identity_state VALUES ('extra', 'e', 'w')"],
  ["new", "Re"], ["initialize"], ["getState"], ["recordBoot"], ["wasCrash"], ["getState"],
  ["incrementMessages"], ["updateUptime", 1.5], ["updateUptime", -1e21], ["updateUptime", 0], ["getState"],
  ["now", T - 5000], ["recordShutdown"], ["dump"],
  ["sql", "DELETE FROM identity_state WHERE key IN ('agent_name','total_tasks','agent_uuid')"],
  ["new", null], ["initialize"], ["getState"], ["dump"],
]);
await session("uptime before boot", [["initialize"], ["updateUptime", 100], ["now", T + 9], ["recordShutdown"], ["getState"]]);
await session("nested folder", [["initialize"], ["dump"]], "a/b/../c/identity.db");

for (let i = 0; i < 6; i++) {
  let t = T;
  await session(`drawn ${i}`, [["initialize"], ...Array.from({ length: 60 }, (): Step => pick<() => Step>([
    () => ["recordBoot"], () => ["wasCrash"], () => ["updateUptime", int(10000)], () => ["recordActivity"],
    () => ["incrementMessages"], () => ["incrementTasks"], () => ["setProjectContext", pick(["", "/x", "ü"])],
    () => ["recordShutdown"], () => ["getState"], () => ["flush"], () => ["now", (t += int(100000) - 1000)],
    () => (chance(0.5) ? ["close"] : ["getState"]), () => ["initialize"], () => ["new", pick([null, "n", ""])], () => ["dump"],
  ])()), ["initialize"], ["dump"]]);
}
record.write();
