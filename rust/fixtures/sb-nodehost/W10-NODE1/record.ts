// Records W10-NODE1 against the original:
//   npx tsc -p tsconfig.json --outDir dist
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-nodehost/W10-NODE1/record.ts \
//     rust/fixtures/sb-nodehost/W10-NODE1/cases.json
import { writeFileSync } from "node:fs";
import { run } from "./run.ts";
import { SKILLS, STAND_INS, STT } from "./scenarios.mjs";

const BUNDLED = ["file-utils", "github-utils", "hello-world", "json-utils", "system-info", "unity-helpers", "web-search"];

const out = {
  bundled: run("bundled", "bundled", { names: BUNDLED }).results,
  skills: Object.fromEntries(Object.entries(SKILLS).map(([name, the]) => [name, { ...(the as object), expected: run("skill", name, the) }])),
  standIns: STAND_INS,
  stt: Object.fromEntries(Object.entries(STT).map(([name, the]) => [name, { ...(the as object), expected: run("stt", name, the, STAND_INS) }])),
};
writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify(out, null, 1) + "\n");
