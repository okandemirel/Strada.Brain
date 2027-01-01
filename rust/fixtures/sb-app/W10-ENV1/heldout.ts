// The `.env` as text of any shape, laid over an environment of any shape: what `process.env`, a
// child and the clock of the original hold after `config.ts` was imported, and after each
// `reloadEnvAfterSetup`. The path of a reload is resolved again, as `index.ts` does.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-ENV1/heldout.ts \
//     rust/fixtures/sb-app/W10-ENV1/heldout.json
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { inJson, lay, windows } from "../W10-SET1/windows.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

/** Bytes are written as Latin-1 text. `null` makes a folder, `@x` a link to `x`. */
type Files = Record<string, string | null>;
type Step = { files: Files; removed: string[] };
/** `env` holds `name=value` in Latin-1, or `-name` for one of the usual names that is left out. */
type Scenario = { env: string[]; files: Files; steps: Step[] };

const repository = process.cwd();
const home = realpathSync(process.env["HOME"]!);
// `import` takes no Windows path.
const source = (path: string): string => JSON.stringify(windows ? pathToFileURL(join(repository, "src", path)).href : join(repository, "src", path));
const reader = join(home, "heldout.mts");
writeFileSync(
  reader,
  `import { execFileSync } from "node:child_process";
import { mkdirSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
await import(${source("config/config.ts")});
const { reloadEnvAfterSetup } = await import(${source("core/setup-env-reload.ts")});
const { initializeRuntimeEnvironment, resolveDotenvPath } = await import(${source("common/runtime-paths.ts")});
const { root, steps, out } = JSON.parse(process.argv[2]);
const moduleUrl = ${JSON.stringify(windows ? pathToFileURL(join(repository, "src", "index.ts")).href : `file://${repository}/src/index.ts`)};
initializeRuntimeEnvironment({ moduleUrl });
const mine = (name: string) => name.startsWith("ZZ") || ["HOME", "TMPDIR", "TZ", "STRADA_HOME", "DOTENV_KEY", "STRADA_DAEMON_ENABLED"].includes(name);
const look = () => {
  const values: Record<string, string> = {};
  for (const name of Object.keys(process.env).filter(mine).sort()) if (process.env[name] !== undefined) values[name] = process.env[name]!;
  const child = ${windows ? `execFileSync(process.execPath, ["-e", "process.stdout.write(Object.entries(process.env).map(([k, v]) => k + '=' + v).join(String.fromCharCode(0)))"])` : `execFileSync("/usr/bin/env", ["-0"])`}.toString("latin1").split("\\0").filter((entry) => mine(entry.split("=")[0]!)).sort();
  // A program found by its bare name.
  let tool = "none";
  try { tool = execFileSync("zz-tool", { stdio: "pipe" }).toString(); } catch { /* not there */ }
  const zone = process.env["TZ"] === undefined ? "not set" : Intl.DateTimeFormat().resolvedOptions().timeZone;
  return { values, child, tool, homedir: homedir(), tmpdir: tmpdir(), zone, clock: process.env["TZ"] === undefined ? 0 : new Date(1e12).getTimezoneOffset(), dotenv: resolveDotenvPath({ moduleUrl }), cwd: process.cwd() };
};
const seen = [look()];
for (const step of steps) {
  for (const [name, text] of Object.entries(step.files) as [string, string][]) {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), text.split("<root>").join(root), "latin1");
  }
  reloadEnvAfterSetup({ path: resolveDotenvPath({ moduleUrl }), removedKeys: step.removed });
  seen.push(look());
}
writeFileSync(out, JSON.stringify(seen));
`,
);

const at = (text: string): Files => ({ ".env": text });
/** Without a `STRADA_HOME` in the process; its folder is then `<root>/home/.strada`. */
const UNDER_HOME = ["-STRADA_HOME"];
const plain = (text: string, env: string[] = []): Scenario => ({ env, files: at(text), steps: [] });
const again = (env: string[], first: string, ...next: [string, string[]?][]): Scenario => ({
  env,
  files: at(first),
  steps: next.map(([text, removed]) => ({ files: at(text), removed: removed ?? [] })),
});
const SCENARIOS: [string, Scenario][] = [
  ["quotes, comments and blanks", plain(
    "ZZ_A=plain # note\nZZ_B='single # kept'\nZZ_C=\"double # kept\" # note\nZZ_D=`back 'tick' \"both\"`\nZZ_E= spaced out  \nZZ_F=\nZZ_G=#x\nZZ_H=a#b\n# ZZ_I=1\n  ZZ_J  =  j  \nZZ_K='open\nZZ_L=\"a\\\"b\"\n",
  )],
  ["several lines in one value", plain("ZZ_A=\"one\ntwo\n\"\nZZ_B='one\ntwo'\nZZ_C=\"one\\ntwo\\r\\tthree\"\nZZ_D='one\\ntwo'\nZZ_E=`x\ny`\n")],
  ["export, colon and odd names", plain("export ZZ_A=1\n  export   ZZ_B = 2\nZZ_C: 3\nZZ_D:4\nZZ.E=5\nZZ-F=6\nexport ZZ_G\nZZ_H 7\nZZ I=8\nexport\tZZ_J=9\n")],
  ["a name given twice", plain("ZZ_A=1\nZZ_A=2\nZZ_B=1\nZZ_B=\nZZ_C=1\nZZ_C=2\n", ["ZZ_C=p"])],
  ["line ends and a byte order mark", plain("\xef\xbb\xbfZZ_A=1\r\nZZ_B=2\rZZ_C=\"x\r\ny\"\r\nZZ_D=4")],
  ["bytes that are no text", plain("ZZ_A=a\xffb\nZZ_B=\xc3\xa9\nZZ\xe9_C=3\n")],
  ["NUL in a value and beside a name", plain("ZZ_A=a\0b\nZZ_B=\"\0b\"\nZZ_C\0=1\nZZ_D=4\n")],
  ["a value of the process that is no text", plain("ZZ_A=d\nZZ_B=d\n", ["ZZ_A=a\xffb", "ZZ_C=\xc3\xa9\xff"])],
  ["a value of the process that is the replacement character", plain("", ["ZZ_A=a\xef\xbf\xbdb"])],
  ["empty in the process, given in .env", plain("ZZ_A=d\nHOME=/invented/home\nTMPDIR=/invented/tmp/\n", ["ZZ_A=", "HOME=", "TMPDIR="])],
  ["empty in .env", plain("ZZ_A=\nTMPDIR=\nTZ=\n")],
  ["no .env", { env: ["ZZ_A=p"], files: {}, steps: [] }],
  [".env is a folder", { env: ["ZZ_A=p"], files: { ".env": null }, steps: [] }],
  [".env is a link to nothing", { env: ["ZZ_A=p"], files: { ".env": "@absent" }, steps: [] }],
  [".env is a link", { env: ["ZZ_A=p"], files: { "real.txt": "ZZ_A=d\nZZ_B=d\n", ".env": "@real.txt" }, steps: [] }],
  [".env moves the home folder of Strada", {
    env: UNDER_HOME,
    files: { "home/.strada/.env": "STRADA_HOME=<root>/second\nZZ_A=first\n", "second/.env": "ZZ_A=second\nZZ_B=second\n" },
    steps: [],
  }],
  [".env moves the home folder of Strada, then a reload", {
    env: UNDER_HOME,
    files: { "home/.strada/.env": "STRADA_HOME=<root>/second\nZZ_A=first\n" },
    steps: [{ files: { "second/.env": "ZZ_A=second\nZZ_B=second\n" }, removed: [] }],
  }],
  [".env moves HOME, under which the folder is", {
    env: UNDER_HOME,
    files: { "home/.strada/.env": "HOME=<root>/other\nZZ_A=first\n", "other/.strada/.env": "ZZ_A=second\nZZ_B=second\n" },
    steps: [{ files: {}, removed: [] }],
  }],
  [".env gives a DOTENV_KEY, no vault", again([], "DOTENV_KEY=invented\nZZ_A=1\n", ["ZZ_A=2\n"])],
  [".env gives a DOTENV_KEY, a vault stands beside it", { env: [], files: { ".env": "DOTENV_KEY=invented\nZZ_A=1\n", ".env.vault": "ZZ_V=1\n" }, steps: [] }],
  ["DOTENV_KEY in the process, no vault", again(["DOTENV_KEY=invented"], "ZZ_A=1\n", ["ZZ_A=2\n"])],
  ["an empty DOTENV_KEY in the process", { env: ["DOTENV_KEY="], files: { ".env": "DOTENV_KEY=invented\nZZ_A=1\n", ".env.vault": "ZZ_V=1\n" }, steps: [] }],
  ["DOTENV_KEY in the process, a vault it does not open", { env: ["DOTENV_KEY=invented"], files: { ".env": "ZZ_A=1\n", ".env.vault": "ZZ_V=1\n" }, steps: [] }],
  ["a reload with the DOTENV_KEY of .env, a vault it does not open", {
    env: [],
    files: { ".env": "DOTENV_KEY=invented\nZZ_A=1\n", ".env.vault": "ZZ_V=1\n" },
    steps: [{ files: {}, removed: [] }],
  }],
  ["PATH in .env, then in a reload", {
    env: [],
    files: { ".env": "PATH=<root>/bin\n", "bin/zz-tool": "#!/bin/sh\nprintf found\n" },
    steps: [{ files: { ".env": "PATH=<root>/bin:/usr/bin:/bin\n" }, removed: [] }],
  }],
  ["zone: only in .env", plain("TZ=Asia/Kolkata\n")],
  ["zone: a reload gives one", again([], "ZZ_A=1\n", ["TZ=Asia/Kolkata\n"])],
  ["zone: a reload gives another than .env", again([], "TZ=Asia/Kolkata\n", ["TZ=America/Lima\n"], ["ZZ_A=1\n"])],
  ["zone: a reload gives another than the process", again(["TZ=Asia/Tokyo"], "TZ=Asia/Kolkata\n", ["TZ=America/Lima\n"], ["TZ=Asia/Tokyo\n"], ["TZ=\n"])],
  ["three reloads", again(["ZZ_A=p", "ZZ_B=p", "STRADA_DAEMON_ENABLED=false"], "ZZ_C=1\n",
    ["ZZ_A=2\nSTRADA_DAEMON_ENABLED=true\n", ["ZZ_B"]], ["ZZ_B=3\n", ["ZZ_A", "ZZ_C"]], ["ZZ_A=4\n", ["ZZ_ABSENT"]])],
  ["a reload over values that are no text", again(["ZZ_A=a\xffb", "ZZ_B=b\xff"], "", ["ZZ_A=a\xef\xbf\xbdb\n"], ["ZZ_C=1\n", ["ZZ_B"]])],
  ["a reload with NUL", again(["ZZ_A=p"], "", ["ZZ_A=a\0b\nZZ_B=\"\0\"\n"])],
  ["a reload of home and temporary folder", again([], "TMPDIR=/invented/a\n", ["HOME=/invented/b\nTMPDIR=/invented/b/\n"], ["ZZ_A=1\n"])],
];

const record = recorder("W10-ENV1-HELDOUT");
/** A shell word: the entries hold bytes no argument of Node can. */
const word = (entry: string): string => `"$(printf '${[...entry].map((c) => `\\${c.charCodeAt(0).toString(8).padStart(3, "0")}`).join("")}')"`;
for (const [name, scenario] of SCENARIOS) {
  const root = mkdtempSync(join(tmpdir(), "held-"));
  const out = join(root, "out.json");
  const fill = (text: string): string => text.split("<root>").join(root);
  for (const [file, text] of Object.entries(scenario.files)) {
    const path = join(root, file);
    mkdirSync(dirname(path), { recursive: true });
    if (text === null) mkdirSync(path);
    else if (text.startsWith("@")) symlinkSync(text.slice(1), path);
    else writeFileSync(path, fill(text), "latin1");
    if (file.startsWith("bin/")) {
      chmodSync(path, 0o755);
      lay(path);
    }
  }
  const dropped = scenario.env.filter((entry) => entry.startsWith("-")).map((entry) => entry.slice(1));
  const env = [`PATH=${process.env["PATH"]!}`, `HOME=${join(root, "home")}`, `STRADA_HOME=${root}`, "STRADA_SOURCE_CHECKOUT=false", ...scenario.env.map(fill)]
    .filter((entry) => !entry.startsWith("-") && !dropped.includes(entry.split("=")[0]!));
  const command = `exec env -i ${env.map(word).join(" ")} "$@"`;
  // Windows holds text only, so bytes that are none cannot be given to a process there.
  const text = (entry: string): string => Buffer.from(entry, "latin1").toString("utf8");
  if (windows && env.some((entry) => Buffer.from(text(entry), "utf8").toString("latin1") !== entry)) continue;
  const asked = JSON.stringify({ root, steps: scenario.steps, out });
  const run = windows
    ? spawnSync(process.execPath, ["--import", "tsx", reader, asked], {
        cwd: repository,
        encoding: "utf8",
        // `os.homedir()` and `os.tmpdir()` there, and what starting a program takes.
        env: Object.fromEntries([
          ...(dropped.includes("USERPROFILE") ? [] : [["USERPROFILE", join(root, "home")]]),
          ["SystemRoot", process.env["SystemRoot"]!],
          ["TEMP", root],
          ["TMP", root],
          ...env.map((entry) => [entry.slice(0, entry.indexOf("=")), text(entry.slice(entry.indexOf("=") + 1))]),
        ]),
      })
    : spawnSync("sh", ["-c", command, "sh", process.execPath, "--import", "tsx", reader, asked], { cwd: repository, encoding: "utf8" });
  if (run.status !== 0) {
    // Which words it stops with is not compared: the port refuses every vault.
    if (!run.stderr.includes("INVALID_DOTENV_KEY")) throw new Error(`${name}: ${run.stderr}`);
    record.case(name, "laid", scenario, () => "stopped");
    continue;
  }
  const seen = JSON.parse(readFileSync(out, "utf8").split(inJson(root)).join("<root>"));
  const said = run.stdout.split("\n").filter((line) => line.startsWith("[dotenv"));
  record.case(name, "laid", scenario, () => ({ seen, said }));
}
record.write();
