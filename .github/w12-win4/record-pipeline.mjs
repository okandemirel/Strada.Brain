// Temporary (W12-WIN4): the pipeline cases of the original on Windows, over the fake git.
// Prints, gzipped in base64, the cases that differ once their separators are read as one.
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { gzipSync } from "node:zlib";
import { readFixtureText } from "../../rust/crates/sb-replay/node/pack.mjs";

const temp = realpathSync.native(mkdtempSync(join(process.env.RUNNER_TEMP, "pipe-")));
const found = spawnSync("where", ["git.exe"], { encoding: "utf8" }).stdout.split(/\r?\n/).filter(Boolean);
const sh = found.map((git) => join(dirname(dirname(git)), "usr", "bin", "sh.exe")).find((path) => existsSync(path));
const shim = join(temp, "shim.exe");
const built = spawnSync("rustc", ["--edition", "2024", "-o", shim, "rust/crates/sb-codeintel/tests/win_git/shim.rs"], { stdio: "inherit", env: { ...process.env, SB_SH: sh } });
if (built.status !== 0) process.exit(1);
const fold = (text) => text.replaceAll("\\\\\\\\", "/").replaceAll("\\\\", "/");
const cases = (text) => new Map(text.split(/\r?\n/).slice(1).map((l) => l.replace(/,$/, "")).filter((l) => l.startsWith("{")).map((l) => [JSON.parse(l).name, l]));
for (const name of ["pipeline", "check_pipeline"]) {
  const out = join(temp, `${name}.json`);
  const ran = spawnSync(process.execPath, ["--no-deprecation", "--import", "tsx", `rust/fixtures/sb-codeintel/W3-CI2/${name}.ts`], {
    encoding: "utf8", timeout: 240_000, env: { ...process.env, TEMP: temp, TMP: temp, SB_REPLAY_OUT: out, SB_GIT_SHIM: shim },
  });
  console.log(`${name}: exit ${ran.status}\n${ran.stdout.slice(-300)}\n${ran.stderr.slice(-1500)}`);
  if (ran.status !== 0) continue;
  const before = cases(readFixtureText(`rust/fixtures/sb-codeintel/W3-CI2/${name}.json`));
  const kept = [...cases(readFileSync(out, "utf8"))].filter(([n, line]) => fold(line) !== fold(before.get(n) ?? ""));
  console.log(`${name} differs in: ${JSON.stringify(kept.map(([n]) => n))}`);
  const packed = gzipSync(kept.map(([, line]) => line).join("\n")).toString("base64");
  for (let i = 0; i < packed.length; i += 1000) console.log(`PACKED ${name} ${packed.slice(i, i + 1000)}`);
}
