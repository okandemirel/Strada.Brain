// Records `strada preset ...` as a process: the original entry point, run in a throwaway home,
// with what it wrote, how it left and every file of the home afterwards. Every value is
// invented; the config root is under the home, never the checkout.
//
// `<home>` stands for the case's folder, `<host>` for this machine, `<pid>` for a running
// process (the recorder itself).
import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { hostname, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-app/preset");
const repository = fileURLToPath(new URL("../../../", import.meta.url));
const preload = (path: string): string => pathToFileURL(join(repository, path)).href;
const HOST = hostname();

interface Setup {
  argv: string[];
  /** Added to the base environment; `null` takes a variable out. */
  env?: Record<string, string | null>;
  /** Path under the home -> content, `-> target` for a link, `dir` for a folder. */
  files?: Record<string, string>;
  columns?: number;
  errColumns?: number;
  /** The reader of standard output is gone before the command writes. */
  closedStdout?: boolean;
  /** Standard output is a full pipe, read only later (`full-pipe.pl`). */
  fullStdout?: boolean;
  /** The same, for standard error. */
  fullStderr?: boolean;
  /** The full pipe is handed over blocking, as a shell hands over a pipe. */
  blocking?: boolean;
  /** What a shell does first: a limit, or a redirection. The command then takes its place. */
  shell?: string;
  /**
   * The command runs from a copy of the sources instead of the checkout, and may take that copy
   * for its source checkout. Its `.env` comes back as `installEnv`.
   */
  install?: boolean;
}

const fill = (text: string, home: string): string =>
  text.replaceAll("<pid>", String(process.pid)).replaceAll("<host>", HOST).replaceAll("<home>", home);

function snapshot(dir: string, clean: (t: string) => string, under = ""): Array<[string, unknown]> {
  const out: Array<[string, unknown]> = [];
  for (const entry of readdirSync(join(dir, under), { withFileTypes: true })) {
    const name = under ? `${under}/${entry.name}` : entry.name;
    if (entry.isSymbolicLink()) out.push([name, "link"]);
    else if (entry.isDirectory()) out.push([name, "dir"], ...snapshot(dir, clean, name));
    else {
      const content = readFileSync(join(dir, name)).toString("utf8");
      out.push([name, [clean(content), statSync(join(dir, name)).mode & 0o777]]);
    }
  }
  return out;
}

async function run(setup: Setup): Promise<unknown> {
  const made = mkdtempSync(join(tmpdir(), "c-"));
  const home = realpathSync(made);
  const scratch = mkdtempSync(join(tmpdir(), "t-"));
  mkdirSync(join(home, ".strada"));
  for (const [path, content] of Object.entries(setup.files ?? {})) {
    mkdirSync(join(home, path, ".."), { recursive: true });
    if (content === "dir") mkdirSync(join(home, path), { recursive: true });
    else if (content.startsWith("-> ")) symlinkSync(content.slice(3), join(home, path));
    else writeFileSync(join(home, path), fill(content, home), { mode: 0o644 });
  }
  const env: Record<string, string> = {
    PATH: process.env["PATH"]!,
    HOME: home,
    TMPDIR: scratch,
    TZ: "UTC",
    LANG: "en_US.UTF-8",
    NODE_OPTIONS: "--no-deprecation",
    STRADA_SOURCE_CHECKOUT: "false",
    STRADA_LAUNCH_CWD: home,
    // The home and the temporary folder are named by other variables there.
    ...(process.platform === "win32"
      ? { USERPROFILE: home, TEMP: scratch, TMP: scratch, SystemRoot: process.env["SystemRoot"]! }
      : {}),
  };
  for (const [key, value] of Object.entries(setup.env ?? {})) {
    if (value === null) delete env[key];
    else env[key] = fill(value, home);
  }
  // Without this the command would take the checkout, and write its `.env`.
  if (!setup.install && env["STRADA_SOURCE_CHECKOUT"] !== "false") throw new Error("the checkout must stay out of reach");
  if (setup.columns !== undefined) env["SB_COLUMNS"] = String(setup.columns);
  if (setup.errColumns !== undefined) env["SB_ERR_COLUMNS"] = String(setup.errColumns);

  let install: string | undefined;
  if (setup.install) {
    install = realpathSync(mkdtempSync(join(tmpdir(), "i-")));
    cpSync(join(repository, "src"), join(install, "src"), { recursive: true });
    cpSync(join(repository, "package.json"), join(install, "package.json"));
    symlinkSync(join(repository, "node_modules"), join(install, "node_modules"));
  }
  let command = [
    process.execPath,
    "--import", "tsx",
    "--import", preload("rust/crates/sb-replay/node/sandbox.mjs"),
    "--import", preload("rust/fixtures/sb-app/tty.mjs"),
    "src/index.ts",
    ...setup.argv,
  ];
  if (setup.fullStderr) {
    // On a cold cache the TypeScript loader starts a compiler that inherits standard error,
    // which turns the pipe back to blocking; a built or once run program has no such child.
    spawnSync(command[0]!, [...command.slice(1, -setup.argv.length), "preset", "show", "free"], {
      cwd: install ?? repository,
      env,
      stdio: "ignore",
    });
  }
  if (setup.shell !== undefined) command = ["/bin/bash", "-c", `${setup.shell}; exec "$@"`, "bash", ...command];
  if (setup.fullStdout || setup.fullStderr) {
    command = [
      "perl", join(repository, "rust/fixtures/sb-app/full-pipe.pl"),
      // Far longer than a command takes to start, so that a write it gives up on stays lost.
      "30", setup.fullStderr ? "2" : "1", setup.blocking ? "blocking" : "nonblocking",
      ...command,
    ];
  }
  // Perl, which holds the full pipe, warns on standard error where the locale is not installed.
  if (setup.fullStdout || setup.fullStderr) env["PERL_BADLANG"] = "0";
  if (setup.shell !== undefined) env["TSX_DISABLE_CACHE"] = "1";
  const child = spawn(command[0]!, command.slice(1), {
    cwd: install ?? repository,
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const read = (stream: NodeJS.ReadableStream): Promise<string> =>
    new Promise((resolve) => {
      const chunks: Buffer[] = [];
      stream.on("data", (chunk: Buffer) => chunks.push(chunk));
      stream.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    });
  if (setup.closedStdout) child.stdout.destroy();
  const [stdout, stderr, code] = await Promise.all([
    setup.closedStdout ? Promise.resolve("") : read(child.stdout),
    read(child.stderr),
    new Promise((resolve) => child.on("close", (status, signal) => resolve(signal ?? status))),
  ]);
  const clean = (text: string): string =>
    text
      .replaceAll(home, "<home>")
      .replaceAll(made, "<home>")
      .replaceAll(HOST, "<host>")
      .replaceAll(`"pid":${process.pid}`, '"pid":<pid>')
      .replaceAll(`pid ${process.pid} `, "pid <pid> ")
      .replace(/\.env\.\d+\.\d+\.\d+\.[0-9a-f]{8}\.tmp/g, ".env.<tmp>.tmp");
  const files = Object.fromEntries(
    snapshot(home, clean)
      // A temp file a failed save leaves behind has a name of its own each time.
      .map(([name, found]): [string, unknown] => [clean(name), found])
      .sort(([a], [b]) => (a < b ? -1 : 1)),
  );
  let installEnv: string | null = null;
  if (install !== undefined) {
    if (existsSync(join(install, ".env"))) installEnv = readFileSync(join(install, ".env"), "utf8");
    rmSync(install, { recursive: true, force: true });
  }
  rmSync(made, { recursive: true, force: true });
  rmSync(scratch, { recursive: true, force: true });
  // Node follows the message of an unhandled write error with its stack and its own version;
  // the message is what the port keeps, after whatever the command said before it.
  const crash = /^node:events:\d+\n[\s\S]*?^(Error: .*)$[\s\S]*$/m;
  const said = stderr.replace(crash, "$1\n");
  const result = { stdout: clean(stdout), stderr: clean(said), code, files };
  return setup.install ? { ...result, installEnv } : result;
}

const queued: Array<[string, Setup]> = [];
/** Windows has no pseudo-terminal, no `/bin/bash` before the command and no `full-pipe.pl`. */
const needsUnix = (setup: Setup): boolean =>
  [setup.shell, setup.columns, setup.errColumns, setup.fullStdout, setup.fullStderr, setup.closedStdout].some(
    (given) => given !== undefined,
  );
const add = (name: string, setup: Setup): void => {
  if (process.platform === "win32" && needsUnix(setup)) return;
  queued.push([name, setup]);
};
const argv = (line: string): string[] => ["preset", ...line.split(" ").filter(Boolean)];
const cli = (line: string, setup: Omit<Setup, "argv"> = {}): void =>
  add(`preset ${line}`.trim(), { argv: argv(line), ...setup });

const PRESETS = ["free", "budget", "balanced", "performance", "premium"];
for (const line of ["", "list", "list --json", "list extra args", "list --nope", "list --jsn", "list -x",
  "list --json=1", "list --json --json", "list -", "list -- --json", "list -V", "list --version", "list --web"]) {
  cli(line);
}
for (const name of PRESETS) {
  cli(`show ${name}`);
  cli(`show ${name} --json`);
}
for (const line of ["show", "show --json", "show nope", "show toString", "show constructor", "show __proto__",
  "show budget extra", "show --bad budget", "show --jso budget", "show budget --help", "show -h", "show -- -h",
  "show --bad --help", "show -hx", "show %s", "show --json budget", "show -- budget --json"]) {
  cli(line);
}
add("preset show empty name", { argv: ["preset", "show", ""] });
add("preset show name with a space", { argv: ["preset", "show", "a b"] });
add("preset show non ascii name", { argv: ["preset", "show", "ütf-😀"] });

const PROVIDERS = ["claude", "openai", "deepseek", "gemini", "groq", "mistral", "kimi", "qwen", "minimax",
  "together", "fireworks", "opencode"];
const INHERITED = ["constructor", "__defineGetter__", "__defineSetter__", "hasOwnProperty", "__lookupGetter__",
  "__lookupSetter__", "isPrototypeOf", "propertyIsEnumerable", "toString", "valueOf", "__proto__",
  "toLocaleString"];
cli("models");
cli("models --json");
for (const name of [...PROVIDERS, ...INHERITED, "nope", "Claude"]) {
  cli(`models ${name}`);
  cli(`models ${name} --json`);
}
cli("models claude extra");
add("preset models empty name", { argv: ["preset", "models", ""] });
add("preset models empty name --json", { argv: ["preset", "models", "", "--json"] });

for (const line of ["--help", "-h", "help", "help list", "help show", "help set", "help models", "help nope",
  "help help", "help --json", "--help list", "list -h", "models --help", "set -h", "nope", "lst", "shwo", "sett",
  "model", "modles", "lis", "x", "--json", "-x", "--jsn", "--hel", "--hlep", "-- list", "--", "-- help",
  "-- nope", "nope --bad", "nope --help", "--bad list", "helpx", "show-", "--help=1"]) {
  cli(line);
}
add("preset help empty name", { argv: ["preset", "help", ""] });
add("root flags before preset", { argv: ["--web", "preset", "show", "free"] });
add("two root flags before preset", { argv: ["--daemon", "--cli", "preset", "list", "--json"] });
add("every root flag before preset", {
  argv: ["--daemon", "--web", "--terminal", "--cli", "--telegram", "--discord", "--slack", "--teams", "preset", "show", "nope"],
});

for (const columns of [0, 20, 40, 41, 44, 47, 50, 55, 60, 64, 69, 70, 71, 72, 75, 80, 81, 100, 200]) {
  add(`help on a terminal of ${columns}`, { argv: ["preset", "--help"], columns, errColumns: 33 });
  add(`error help on a terminal of ${columns}`, { argv: ["preset"], columns: 33, errColumns: columns });
}
for (const columns of [42, 52, 62]) {
  for (const sub of ["list", "show", "set", "models"]) {
    add(`${sub} help on a terminal of ${columns}`, { argv: ["preset", sub, "--help"], columns });
  }
}

const ENVS: Record<string, string> = {
  empty: "",
  "with keys": "# keys\nANTHROPIC_API_KEY=made-up\nSYSTEM_PRESET=free\nOTHER=1\n",
  "no preset yet": "A=1\n",
  "multi line quoted": 'CERT="line1\nline2"\nSYSTEM_PRESET=free\n',
  "two presets": "SYSTEM_PRESET=free\nX=1\nSYSTEM_PRESET=premium\n",
  "export preset": "export SYSTEM_PRESET=free\n",
  crlf: "A=1\r\nSYSTEM_PRESET=free\r\n",
  bom: "\uFEFFSYSTEM_PRESET=free\nB=2\n",
  "no final newline": "A=1\nSYSTEM_PRESET=free",
  "only comments": "# nothing here\n",
  blank: "   \n\n",
};
for (const [name, content] of Object.entries(ENVS)) {
  cli_set(`preset set over an env ${name}`, "budget", { ".strada/.env": content });
}
function cli_set(name: string, preset: string, files: Record<string, string>): void {
  add(name, { argv: ["preset", "set", preset], files });
}
for (const name of PRESETS) add(`preset set ${name} on a fresh home`, { argv: ["preset", "set", name] });
for (const line of ["set", "set nope", "set toString", "set --json budget", "set budget --help", "set budget extra",
  "set start", "set -- budget"]) {
  cli(line, { files: { ".strada/.env": "SYSTEM_PRESET=free\n" } });
}
add("root flag --web with set", { argv: ["--web", "preset", "set", "budget"] });
add("set through a link", {
  argv: ["preset", "set", "budget"],
  files: { "shared.env": "K=1\n", ".strada/.env": "-> ../shared.env" },
});
add("set with env a folder", { argv: ["preset", "set", "budget"], files: { ".strada/.env": "dir" } });
add("set with a dead lock", {
  argv: ["preset", "set", "budget"],
  files: { ".strada/.env": "K=1\n", ".strada/.env.lock": '{"pid":2147483646,"host":"<host>"}' },
});
add("set with a live lock", {
  argv: ["preset", "set", "budget"],
  files: { ".strada/.env": "K=1\n", ".strada/.env.lock": '{"token":"x","pid":<pid>,"host":"<host>","startedAt":0}' },
});
add("set with a null lock", {
  argv: ["preset", "set", "budget"],
  files: { ".strada/.env": "K=1\n", ".strada/.env.lock": "null" },
});

// Where the configuration root is: the variables, and what the `.env` found there adds.
add("set under STRADA_HOME", { argv: ["preset", "set", "budget"], env: { STRADA_HOME: "<home>/own" } });
add("set under a relative STRADA_HOME", { argv: ["preset", "set", "budget"], env: { STRADA_HOME: "rel/home" } });
add("set under a blank STRADA_HOME", { argv: ["preset", "set", "budget"], env: { STRADA_HOME: "  " } });
add("set under a padded launch folder", {
  argv: ["preset", "set", "budget"],
  env: { STRADA_HOME: "rel", STRADA_LAUNCH_CWD: "  <home>/from  " },
});
add("the env file moves the home", {
  argv: ["preset", "set", "budget"],
  files: { ".strada/.env": "STRADA_HOME=<home>/moved\n" },
});
add("the environment outranks the env file", {
  argv: ["preset", "set", "budget"],
  env: { STRADA_HOME: "<home>/own" },
  files: { "own/.env": "STRADA_HOME=<home>/moved\nK=1\n" },
});
add("list makes the config root", { argv: ["preset", "list"], env: { STRADA_HOME: "<home>/made/here" } });
add("help makes the config root", { argv: ["preset", "--help"], env: { STRADA_HOME: "<home>/made" } });
add("source checkout said no", { argv: ["preset", "show", "free", "-h"], env: { STRADA_SOURCE_CHECKOUT: "false" } });

for (const line of ["list", "list --json", "show budget", "show budget --json", "models", "models claude --json",
  "set budget", "--help", "help show", "show nope", "nope"]) {
  add(`preset ${line} into a closed pipe`, { argv: argv(line), closedStdout: true });
}

// A standard output that takes nothing yet, takes nothing at all, or stops taking.
for (const line of ["list", "list --json", "show budget", "models", "models claude --json", "set budget",
  "models constructor", "--help", "show nope"]) {
  add(`preset ${line} into a full pipe`, { argv: argv(line), fullStdout: true });
}
// A full pipe handed over blocking: the original stops it blocking before it writes.
for (const line of ["--help", "models", "models constructor", "show nope", "nope"]) {
  add(`preset ${line} into a full blocking pipe`, { argv: argv(line), fullStdout: true, blocking: true });
}
for (const line of ["show nope", "nope", "models constructor"]) {
  add(`preset ${line} with a full blocking pipe for stderr`, { argv: argv(line), fullStderr: true, blocking: true });
}
for (const line of ["list", "list --json", "set budget", "models constructor", "--help"]) {
  add(`preset ${line} with stdout open for reading`, { argv: argv(line), shell: "exec 1</dev/null" });
}
add("preset show nope with stderr open for reading", { argv: argv("show nope"), shell: "exec 2</dev/null" });
add("preset list with stdout closed", { argv: argv("list"), shell: "exec 1>&-" });
for (const blocks of [0, 1]) {
  add(`preset list to a file limited to ${blocks} blocks`, {
    argv: argv("list"),
    shell: `ulimit -f ${blocks}; exec 1>"$HOME/out.txt"`,
  });
  add(`preset set under a file size limit of ${blocks} blocks`, {
    argv: argv("set budget"),
    files: { ".strada/.env": `K=${"v".repeat(1997)}\n` },
    shell: `ulimit -f ${blocks}`,
  });
}
add("preset models to a file limited to 1 block", {
  argv: argv("models"),
  shell: 'ulimit -f 1; exec 1>"$HOME/out.txt"',
});

// A NUL in the `.env`: the environment holds a value up to it.
add("the env file moves the home to a name with a NUL", {
  argv: ["preset", "set", "budget"],
  files: { ".strada/.env": 'STRADA_HOME="<home>/y\0zz"\n' },
});
for (const value of ["true\0x", "false\0x", "true"]) {
  add(`the env file says source checkout ${JSON.stringify(value)}`, {
    argv: ["preset", "set", "budget"],
    env: { STRADA_SOURCE_CHECKOUT: null },
    files: { ".strada/.env": `STRADA_SOURCE_CHECKOUT="${value}"\n` },
    install: true,
  });
}

// A holder named by half of a surrogate pair, as the refusal reaches a terminal.
add("set with a lock held by a host with a lone surrogate", {
  argv: ["preset", "set", "budget"],
  files: { ".strada/.env": "K=1\n", ".strada/.env.lock": '{"pid":1,"host":"\\ud800x"}' },
});

// Held out: with `SB_SEED` set, command lines drawn at random stand in for the list above.
if (process.env["SB_SEED"] !== undefined) {
  const rand = random(Number(process.env["SB_SEED"]));
  const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
  const words = ["list", "show", "set", "models", "help", "--json", "--help", "-h", "--", "-x", "--jso", "free",
    "budget", "premium", "claude", "openai", "nope", "Set", "", "a b", "--web", "-V", "shw", "modls", "=", "-"];
  queued.length = 0;
  for (let i = 0; i < 150; i += 1) {
    const rest = Array.from({ length: Math.floor(rand() * 4) }, () => pick(words));
    add(`held out ${i} ${JSON.stringify(rest)}`, {
      argv: [...(rand() < 0.2 ? ["--daemon"] : []), "preset", ...rest],
      ...(rand() < 0.3 ? { columns: 20 + Math.floor(rand() * 90), errColumns: 20 + Math.floor(rand() * 90) } : {}),
      ...(rand() < 0.3 ? { files: { ".strada/.env": pick(["", "SYSTEM_PRESET=free\n", "A=1", "\uFEFFA=1\r\n"]) } } : {}),
    });
  }
}

let next = 0;
const done: unknown[] = new Array(queued.length);
await Promise.all(
  Array.from({ length: 4 }, async () => {
    while (next < queued.length) {
      const at = next;
      next += 1;
      done[at] = await run(queued[at]![1]);
    }
  }),
);
queued.forEach(([name, setup], at) => record.case(name, "cli", [setup], () => done[at]));
record.write();
