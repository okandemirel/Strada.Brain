// Records the root commands of `src/index.ts` as processes: each runs in a throwaway home, with
// invented values, a fake `git`, `npm`, `ps` and `lsof` first on PATH and no network, and what
// it wrote and how it left is kept.
//
// `record-machine.ts` records `machine.json`, the cases whose text is the machine's own (its
// memory, its processor).
//
// `<home>` stands for the case's folder, `<install>` for the install it runs from, `<time>` for a
// time of day and `<version>` for the version in the install's `package.json`.
import { spawn } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { inJson, lay, windows } from "../W10-SET1/windows.js";

const record = recorder("sb-app/W10-SWT1");
const repository = fileURLToPath(new URL("../../../../", import.meta.url)).replace(/[\\/]$/, "");
const preload = (path: string): string => pathToFileURL(join(repository, path)).href;
const VERSION = (JSON.parse(readFileSync(join(repository, "package.json"), "utf8")) as { version: string }).version;

// The commands run from a copy of the sources: the updater writes its records into a git
// install, and the checkout must stay out of reach.
const install = realpathSync(mkdtempSync(join(tmpdir(), "i-")));
for (const part of ["src", "scripts", "package.json"]) cpSync(join(repository, part), join(install, part), { recursive: true });
symlinkSync(join(repository, "node_modules"), join(install, "node_modules"));

interface Setup {
  argv: string[];
  env?: Record<string, string>;
  /** Path under the home -> content. */
  files?: Record<string, string>;
  /** What the fake `git` answers: `current`, `behind`, `dirty` or `fail`. */
  git?: string;
  /** The case binds and asks on loopback only; the network fence, which refuses that, is left out. */
  loopback?: boolean;
  /** Written to standard input, which then ends. Absent: there is none. */
  stdin?: string;
}

/** The fake programs. Their text is data of the case, so the replay writes the same. */
const GIT = `#!/bin/sh
case "$GIT_MODE:$*" in
  fail:fetch*) echo "fatal: unable to access the remote" >&2; exit 128 ;;
  *:fetch*) exit 0 ;;
  *"rev-parse --abbrev-ref"*) echo origin/main ;;
  *"rev-parse HEAD") echo 1111111111111111111111111111111111111111 ;;
  *"rev-parse -q"*) exit 1 ;;
  current:"rev-parse origin/main") echo 1111111111111111111111111111111111111111 ;;
  *"rev-parse origin/main") echo 2222222222222222222222222222222222222222 ;;
  current:"rev-list --count"*) echo 0 ;;
  *"rev-list --count"*) echo 3 ;;
  *"show origin/main:package.json") echo '{"version":"99.0.0"}' ;;
  dirty:"status --porcelain"*) echo " M src/index.ts" ;;
  *"status --porcelain"*) exit 0 ;;
  *) echo "unexpected git $*" >&2; exit 2 ;;
esac
`;
const FAKES: Record<string, string> = {
  git: GIT,
  npm: "#!/bin/sh\nexit 0\n",
  ps: "#!/bin/sh\nexit 0\n",
  lsof: "#!/bin/sh\nexit 1\n",
  // A bundled skill asks only whether there is one.
  gh: "#!/bin/sh\nexit 1\n",
};

/** The least a configuration needs. The key is built from two pieces: it is nobody's. */
const CONFIG = [
  `ANTHROPIC_API_KEY=sk-ant-${"invented-key-for-a-recording"}`,
  "UNITY_PROJECT_PATH=<home>/project",
  "WEB_CHANNEL_PORT=47613",
  "DASHBOARD_PORT=47614",
  "LOG_FILE=<home>/strada.log",
  "",
].join("\n");
const CONFIGURED = { ".strada/.env": CONFIG, "project/Assets/.keep": "" };

async function run(setup: Setup): Promise<unknown> {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "c-")));
  const fill = (text: string): string => text.replaceAll("<home>", home);
  const files: Record<string, string> = { ...(setup.files ?? {}) };
  for (const [name, text] of Object.entries(FAKES)) files[`bin/${name}`] = text;
  // A git install, with nothing an earlier case recorded in it.
  rmSync(join(install, ".strada"), { recursive: true, force: true });
  mkdirSync(join(install, ".git"), { recursive: true });
  mkdirSync(join(home, ".strada"), { recursive: true });
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(home, path)), { recursive: true });
    writeFileSync(join(home, path), fill(content));
    if (path.startsWith("bin/")) {
      chmodSync(join(home, path), 0o755);
      lay(join(home, path));
    }
  }
  const env: Record<string, string> = {
    PATH: windows ? join(home, "bin") : `${home}/bin:/usr/bin:/bin`,
    HOME: home,
    // `os.homedir()`, the state root and what starting a program takes there.
    ...(windows
      ? { USERPROFILE: home, TEMP: home, TMP: home, STRADA_HOME: join(home, ".strada"), SystemRoot: process.env.SystemRoot!, ComSpec: process.env.ComSpec!, PATHEXT: process.env.PATHEXT! }
      : {}),
    TMPDIR: home,
    TZ: "UTC",
    LANG: "en_US.UTF-8",
    NODE_OPTIONS: "--no-deprecation",
    STRADA_SOURCE_CHECKOUT: "false",
    STRADA_LAUNCH_CWD: home,
    GIT_MODE: setup.git ?? "current",
    ...Object.fromEntries(Object.entries(setup.env ?? {}).map(([k, v]) => [k, fill(v)])),
  };
  const child = spawn(
    process.execPath,
    [
      "--import", "tsx",
      ...(setup.loopback ? [] : ["--import", preload("rust/crates/sb-replay/node/sandbox.mjs")]),
      // `strada uninstall` stops at the launcher, which never starts the app for it.
      ...(setup.argv[0] === "uninstall"
        ? [join(install, "scripts/source-launcher.mjs"), "--wrapper-kind", "posix", "--wrapper-path", join(install, "strada")]
        : [join(install, "src/index.ts")]),
      ...setup.argv.map(fill),
    ],
    { cwd: install, env, stdio: [setup.stdin === undefined ? "ignore" : "pipe", "pipe", "pipe"] },
  );
  const read = (stream: NodeJS.ReadableStream): Promise<string> =>
    new Promise((resolve) => {
      const chunks: Buffer[] = [];
      stream.on("data", (chunk: Buffer) => chunks.push(chunk));
      stream.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    });
  child.stdin?.end(setup.stdin);
  const limit = setTimeout(() => child.kill("SIGKILL"), 90_000);
  const [stdout, stderr, code] = await Promise.all([
    read(child.stdout),
    read(child.stderr),
    new Promise((resolve) => child.on("close", (status, signal) => resolve(signal ?? status))),
  ]);
  clearTimeout(limit);
  const clean = (text: string): string =>
    text
      .replaceAll(inJson(home), "<home>")
      .replaceAll(home, "<home>")
      .replaceAll(inJson(install), "<install>")
      .replaceAll(install, "<install>")
      .replaceAll(repository, "<repository>")
      .replaceAll(VERSION, "<version>")
      .replace(/\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?/g, "<time>");
  rmSync(home, { recursive: true, force: true });
  return { code, stdout: clean(stdout), stderr: clean(stderr) };
}

const cases: Setup[] = [];
const add = (argv: string[], more: Omit<Setup, "argv"> = {}): void => {
  cases.push({ argv, ...more });
};

const COMMANDS = [
  "start", "cli", "status", "kill", "stop", "restart", "supervise", "metrics", "cross-session", "sync",
  "setup", "doctor", "assets-local-setup", "unity-link", "update", "uninstall", "version-info",
];
const GROUPS = ["preset", "daemon", "skill", "learning"];

add(["--help"]);
add(["-h"]);
add(["help"]);
add(["help", "bogus"]);
add(["help", ""]);
add(["--web", "--help"]);
for (const name of [...COMMANDS, ...GROUPS]) {
  add([name, "--help"]);
  add(["help", name]);
  add([name, "--bogus"]);
}
for (const name of GROUPS) add([name]);
add(["status", "-h"]);
add(["status", "-V"]);
add(["status", "extra", "--help"]);
add(["-V"]);
add(["--version"]);
add(["-Vx"]);
add(["-hV"]);
add(["-xV"]);
add(["--bogus", "-V"]);
add(["-V", "--bogus"]);
add(["--bogus"]);
add(["-x"]);
add(["--daemon=1"]);
add(["--Web"]);
add(["--versio"]);
add(["--chanel", "web"]);
add(["--bogus", "status"]);
add(["--web", "--bogus", "status"]);
add(["--", "status"]);
add(["status", "extra"]);
add(["start", "--channel"]);
add(["restart", "--channel"]);
add(["supervise", "--channel"]);
add(["start", "--daemo"]);
add(["start", "--chanel=web"]);
add(["kill", "--forc"]);
add(["kill", "--force=1"]);
add(["stop", "--frce"]);
add(["sync"]);
add(["sync", "--core-path"]);
add(["sync", "--core-path", "<home>/nowhere"]);
add(["sync", "--core-pat", "x"]);
add(["setup", "--web", "--terminal"]);
add(["metrics", "--session"]);
add(["assets-local-setup", "--model"]);
add(["unity-link"], { files: { ".strada/unity-asset-store.json": '{"accessToken":"a","refreshToken":"b","expiresAt":9999999999999}' } });
add(["uninstall"]);
add(["--web", "uninstall", "--help"]);
add(["--web", "uninstall", "--bogus"]);
add(["status"]);
add(["--web", "status"]);
add(["status"], { files: CONFIGURED, loopback: true });
add(["daemon", "status"]);
add(["daemon", "approve", "abc"]);
add(["daemon", "status"], { files: CONFIGURED, loopback: true });
add(["daemon", "approve", "abc"], { files: CONFIGURED, loopback: true });
add(["metrics"]);
add(["cross-session"]);
add(["learning", "suspects"]);
add(["skill", "list"]);
add(["preset", "list"]);
add(["--daemon", "status", "--bogus"]);
add(["--web", "start", "--help"]);
add(["kill", "extra", "-h"]);
add(["kill"]);
add(["kill", "--force"]);
add(["stop"]);
add(["restart", "--channel", "bogus"]);
add(["restart", "--channel", "web,bogus"]);
add(["start", "--channel", "bogus"], { files: CONFIGURED });
add(["start", "--channel=web,bogus"], { files: CONFIGURED });
add(["supervise"]);
add(["supervise", "--channel", "cli"]);
for (const git of ["current", "behind", "fail"]) {
  add(["update", "--check"], { git });
  add(["version-info"], { git });
}
add(["update"], { git: "current" });
add(["update"], { git: "fail" });
add(["update"], { git: "dirty" });
add(["update", "--check"], { git: "behind", files: CONFIGURED });
add(["version-info"], { files: CONFIGURED });
add([], { files: CONFIGURED, loopback: true });
add([], { files: CONFIGURED, loopback: true, stdin: "5\n" });
add(["bogus"], { files: CONFIGURED, loopback: true, stdin: "x\n\n" });
add([], { files: CONFIGURED, loopback: true, stdin: "x\ny\nz\n" });
add([]);
add(["bogus"]);
add(["statu"]);
add(["--terminal"]);

if ((globalThis as { swt1Machine?: boolean }).swt1Machine) {
  cases.length = 0;
  add(["assets-local-setup", "--model", "no-such-model"]);
}

const names = new Map<string, number>();
for (const setup of cases) {
  const base = `${setup.argv.join(" ") || "(nothing)"}${setup.git && setup.git !== "current" ? ` [${setup.git}]` : ""}${setup.files ? " [files]" : ""}${setup.stdin === undefined ? "" : ` [stdin ${JSON.stringify(setup.stdin)}]`}`;
  const seen = names.get(base) ?? 0;
  names.set(base, seen + 1);
  await record.caseAsync(seen ? `${base} #${seen}` : base, "run", { ...setup, git: setup.git ?? "current", fakes: FAKES }, () => run(setup));
}
rmSync(install, { recursive: true, force: true });
record.write();
