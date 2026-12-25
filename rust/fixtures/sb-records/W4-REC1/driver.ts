// The Node half of `sb-records/tests/rec1_interop.rs`: opens with the original classes the files
// the port wrote, reads them, and writes into them.
import { createInterface } from "node:readline";
import { DaemonStorage } from "../../../../src/daemon/daemon-storage.js";
import { getProjectHistoryStore } from "../../../../src/history/project-history.js";
import { IdentityStateManager } from "../../../../src/identity/identity-state.js";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";

const lines = createInterface({ input: process.stdin });
for await (const line of lines) {
  const [daemon, identity] = JSON.parse(line) as [string, string];
  let reply: unknown;
  try {
    const storage = new DaemonStorage(daemon);
    storage.initialize();
    storage.migrateAgentBudget();
    storage.migrateBudgetSource();
    const manager = new IdentityStateManager(identity);
    manager.initialize();
    const history = getProjectHistoryStore(storage);
    const read = {
      spend: storage.sumBudgetSince(0),
      bySource: storage.sumBudgetBySource(0),
      task: storage.sumBudgetForTask("t1"),
      reservations: storage.listBudgetReservations(),
      owners: storage.listBudgetOwners(),
      approvals: storage.getPending(),
      buffered: storage.getBufferedNotifications(),
      notified: storage.getNotificationHistory(10),
      fired: storage.getTriggerFireHistory("n", 10),
      state: storage.getDaemonState("k"),
      history: history.list({ viewer: "ann" }),
      identity: manager.getState(),
    };
    storage.insertBudgetEntryWithSource({ costUsd: 4, timestamp: 9, source: "chat", taskId: "t1" });
    storage.touchBudgetOwner(9, "node", 100);
    history.record({ kind: "milestone", projectId: "P", summary: "by node", owner: { scope: "shared" }, recordedAt: 1 });
    manager.recordBoot();
    manager.recordShutdown();
    manager.close();
    const db = storage.getDatabase();
    const whole = dump(db) as any;
    storage.close();
    reply = { ok: { read, tables: Object.keys(whole.tables) } };
  } catch (error: any) {
    reply = { err: `${error.name}: ${error.message}` };
  }
  process.stdout.write(`${JSON.stringify(reply)}\n`);
}
