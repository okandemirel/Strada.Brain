// Records W10-NODE1 against the original:
//   npx tsc -p tsconfig.json --outDir dist
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-nodehost/W10-NODE1/record.ts \
//     rust/fixtures/sb-nodehost/W10-NODE1/cases.json
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { SKILLS, STAND_INS, STT } from "./scenarios.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const repository = join(here, "../../../..");
const sandbox = pathToFileURL(join(repository, "rust/crates/sb-replay/node/sandbox.mjs")).href;

function write(root: string, files: Record<string, string>) {
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), text);
  }
}

function run(kind: "skill" | "stt" | "bundled", name: string, the: any) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "sb-node1-")));
  const root = join(home, "world");
  const bin = join(home, "bin");
  mkdirSync(root, { recursive: true });
  // No FFmpeg: `which` finds nothing.
  write(bin, { which: "#!/bin/sh\nexit 1\n" });
  spawnSync("chmod", ["755", join(bin, "which")]);
  if (kind === "skill") {
    write(join(root, "demo"), the.files);
  } else if (kind === "stt") {
    const files = Object.fromEntries(
      Object.entries(STAND_INS).filter(([path]) =>
        path.includes("transformers") ? the.config.transformers !== null : the.config.wavefile !== null,
      ),
    );
    write(root, { ...files, "config.json": JSON.stringify(the.config) });
  }
  const caseFile = join(home, "case.json");
  writeFileSync(caseFile, JSON.stringify(the));
  const env = Object.fromEntries(Object.entries((the.env ?? {}) as Record<string, string>).map(([k, v]) => [k, v.replaceAll("<root>", root)]));
  const done = spawnSync(process.execPath, ["--import", sandbox, join(here, "child.mjs"), repository, root, kind, caseFile], {
    env: { PATH: `${bin}:${process.env.PATH}`, HOME: join(home, "h"), STRADA_HOME: join(home, "h/.strada"), TMPDIR: home, TZ: "UTC", ...env },
    encoding: "utf8",
  });
  if (done.status !== 0) throw new Error(`${name}: ${done.stderr}`);
  const masked = readFileSync(join(home, "outcome.json"), "utf8").replaceAll(root, "<root>").replaceAll(home, "<home>");
  rmSync(home, { recursive: true, force: true });
  return { ...JSON.parse(masked), stdout: done.stdout, stderr: done.stderr.replaceAll(root, "<root>") };
}

const BUNDLED = ["file-utils", "github-utils", "hello-world", "json-utils", "system-info", "unity-helpers", "web-search"];

const out = {
  bundled: run("bundled", "bundled", { names: BUNDLED }).results,
  skills: Object.fromEntries(Object.entries(SKILLS).map(([name, the]) => [name, { ...(the as object), expected: run("skill", name, the) }])),
  standIns: STAND_INS,
  stt: Object.fromEntries(Object.entries(STT).map(([name, the]) => [name, { ...(the as object), expected: run("stt", name, the) }])),
};
writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify(out, null, 1) + "\n");
