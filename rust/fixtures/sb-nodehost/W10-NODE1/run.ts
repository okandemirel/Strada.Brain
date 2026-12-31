// One case of W10-NODE1 in a throwaway world, run by `child.mjs` against the original.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repository = join(here, "../../../..");
const sandbox = pathToFileURL(join(repository, "rust/crates/sb-replay/node/sandbox.mjs")).href;

function write(root: string, files: Record<string, string>) {
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), text);
  }
}

export function run(kind: "skill" | "stt" | "bundled", name: string, the: any, standIns: Record<string, string> = {}) {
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
      Object.entries(standIns).filter(([path]) =>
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
