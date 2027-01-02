// What `src/index.ts` says and how it ends under a Node of each version. The version is put over
// `process.versions.node` before the entry is loaded; the Node that runs is the recorder's.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W12-APP1/node-version.ts \
//     rust/fixtures/sb-app/W12-APP1/node-version.json
import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("sb-app/W12-APP1/node-version");
const preload = join(process.env["HOME"]!, "fake-version.mjs");
writeFileSync(preload, `Object.defineProperty(process.versions, "node", { value: process.env.W12_NODE });\n`);

const VERSIONS = [
  "18.19.1", "19.9.0", "20.0.0", "20.18.3", "20.19.0", "21.0.0", "21.7.3",
  "22.0.0", "22.11.0", "22.12.0", "23.0.0", "24.0.0",
];
for (const version of VERSIONS) {
  rec.case(version, "guard", { version }, () => {
    const ran = spawnSync(
      process.execPath,
      ["--import", "tsx", "--import", pathToFileURL(preload).href, "src/index.ts", "--version"],
      { encoding: "utf8", env: { ...process.env, W12_NODE: version } },
    );
    const refusal = ran.stderr.split("\n").find((line) => line.includes("requires Node.js"));
    return { code: ran.status, refusal: refusal ?? null };
  });
}
rec.write();
