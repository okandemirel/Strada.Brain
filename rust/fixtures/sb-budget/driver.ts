// The original's wallet in a process of its own, for `sb-budget/tests/contention.rs`: one command a
// line on stdin, one answer a line on stdout.
//
//   node --import tsx rust/fixtures/sb-budget/driver.ts <daemon.db>
import { createInterface } from "node:readline";
import { UnifiedBudgetManager } from "../../../src/budget/unified-budget-manager.js";
import { DaemonStorage } from "../../../src/daemon/daemon-storage.js";

const storage = new DaemonStorage(process.argv[2]!);
storage.initialize();
storage.migrateAgentBudget();
storage.migrateBudgetSource();
const manager = new UnifiedBudgetManager(storage, { emit: () => undefined }, {});
const say = (value: unknown): void => void process.stdout.write(`${JSON.stringify(value)}\n`);
say("ready");

for await (const line of createInterface({ input: process.stdin })) {
  const [op, amount, id] = line.split(" ");
  if (op === "limit") {
    manager.updateConfig({ dailyLimitUsd: Number(amount) });
    say("ok");
  } else if (op === "admit") {
    say(manager.reserveIfAffordable(Number(amount), "chat") ?? null);
  } else if (op === "record") {
    manager.recordCost(Number(amount), "chat", id === undefined ? {} : { reservationId: id });
    say("ok");
  } else if (op === "hammer") {
    let admitted = 0;
    for (let i = 0; i < Number(id); i++) if (manager.reserveIfAffordable(Number(amount), "chat") !== undefined) admitted++;
    say(admitted);
  } else if (op === "state") {
    const s = manager.getSnapshot();
    say([s.global.daily.usedUsd, s.estimates!.outstandingUsd, s.estimates!.reconciledUsd]);
  } else if (op === "release") {
    manager.release(amount!);
    say("ok");
  }
}
// Exits without releasing what it holds, as a killed daemon would.
process.exit(0);
