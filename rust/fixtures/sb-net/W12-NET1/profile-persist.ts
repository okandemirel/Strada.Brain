// `DynamicBehavioralProfileStore` over a persistence whose `load` and `save` reject: the store
// starts empty, keeps what it could not save and saves it at the next flush.
// `sb-providers/tests/w12_net1_profile_persist.rs` plays the same.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-net/W12-NET1/profile-persist.ts rust/fixtures/sb-net/W12-NET1/profile-persist.json
import { writeFileSync } from "node:fs";

/* eslint-disable @typescript-eslint/no-explicit-any */

const { DynamicBehavioralProfileStore } = await import("../../../../src/agents/providers/dynamic-behavioral-profiles.js");

const seen: unknown[] = [];
let loads = 0;
let saves = 0;
const persist = {
  load: async () => {
    seen.push(["load", ++loads]);
    throw new Error("the disk is gone");
  },
  save: async (rows: unknown[]) => {
    seen.push(["save", ++saves, rows]);
    if (saves === 1) throw new Error("the disk is full");
  },
};
const store = new DynamicBehavioralProfileStore(persist as any);
const step = (name: string) => seen.push([name, store.toRows()]);

await store.initialize();
step("initialized");
await store.flush();
step("flushed with nothing to save");
store.ingest({ provider: "claude", model: "claude-opus-4-8", role: "executor", phase: "executing", source: "supervisor-strategy", status: "approved", reason: "", task: { type: "code-generation", complexity: "moderate", criticality: "medium" }, timestamp: 1000 } as any);
step("ingested");
await store.flush();
step("after the save that failed");
await store.flush();
step("after the save that took");
await store.flush();
step("with nothing left");

writeFileSync(process.env.SB_REPLAY_OUT!, `${JSON.stringify(seen, null, 1)}\n`);
