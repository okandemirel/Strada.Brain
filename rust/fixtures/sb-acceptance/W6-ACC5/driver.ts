// The other half of tests/interop_w6e.rs: the original writes a delivery-package database, or
// reads one. Everything is invented.
import Database from "better-sqlite3";
import { DeliveryPackageStore, assembleDeliveryPackage, renderDeliveryPackage } from "../../../../src/campaign/delivery-package.js";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";

const [mode, file] = process.argv.slice(2) as ["write" | "read", string];
const milestone = { id: "m1", title: "Ferry İskele 😀", prompt: "p", status: "green", attempts: 1, testVerdict: "12 passed (PlayMode)" };
const facts = (id: string, now: number) => ({
  campaign: { id, projectRoot: "/p/Game", state: "done", milestones: [milestone], createdAt: 1000, updatedAt: 2000, lastError: "lamp 𝕏 \u2028 out" },
  now,
  spend: { usd: 1.2345, durationMs: 180_000 },
});

const store = new DeliveryPackageStore(file);
if (mode === "write") {
  store.put(assembleDeliveryPackage(facts("c_a", 10) as never), 1);
  store.put(assembleDeliveryPackage(facts("c_b", 10) as never), 2);
  store.put(assembleDeliveryPackage({ ...facts("c_a", 11), spend: { usd: 3 } } as never), 3);
}
const ids = ["c_a", "c_b"];
const read = {
  latest: ids.map((id) => store.latest(id) ?? null),
  history: ids.map((id) => store.history(id)),
  index: store.index(),
  text: ids.map((id) => renderDeliveryPackage(store.latest(id)!.package)),
};
store.close();
const db = new Database(file);
process.stdout.write(JSON.stringify({ read: JSON.stringify(read), dump: dump(db) }));
