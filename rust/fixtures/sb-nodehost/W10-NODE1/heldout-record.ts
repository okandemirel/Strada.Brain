// Records the held-out cases of W10-NODE1 against the original (see `record.ts`):
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-nodehost/W10-NODE1/heldout-record.ts \
//     rust/fixtures/sb-nodehost/W10-NODE1/heldout.json
import { writeFileSync } from "node:fs";
import { SKILLS, STAND_INS, STT } from "./heldout-scenarios.mjs";
import { run } from "./run.ts";

/** What the replays read of an outcome. The console's lines carry the clock. */
function recorded(kind: "skill" | "stt", name: string, the: object) {
  const { results, logs, events } = run(kind, name, the, STAND_INS);
  return { ...the, expected: { results, logs, events } };
}

const all = (kind: "skill" | "stt", cases: Record<string, object>) =>
  Object.fromEntries(Object.entries(cases).map(([name, the]) => [name, recorded(kind, name, the)]));

const out = { skills: all("skill", SKILLS), standIns: STAND_INS, stt: all("stt", STT) };
writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify(out, null, 1) + "\n");
