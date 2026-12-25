// Records the functions that touch nothing: the environment policy, `planTreeKill`,
// `resolveNodeCliCommand`, and the constants. SB_SEED draws other inputs.
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import * as policy from "../../../src/agents/tools/shell-env-policy.js";
import { planTreeKill } from "../../../src/utils/process-runner.js";
import { resolveNodeCliCommand, EXIT_DRAIN_GRACE_MS, KILL_GRACE_MS } from "../../../src/daemon/deployment/bounded-process.js";

const record = recorder("sb-proc/pure");
const next = random(Number(process.env["SB_SEED"] ?? 11));
const pick = <T>(list: T[]) => list[Math.floor(next() * list.length)]!;
const some = <T>(max: number, make: () => T) => Array.from({ length: Math.floor(next() * max) }, make);

record.case("constants", "constants", [], () => ({
  allow: [...policy.SHELL_ENV_ALLOWLIST], prefixes: [...policy.SHELL_ENV_ALLOWED_PREFIXES],
  proxy: [...policy.PROXY_NAMES], git: [...policy.GIT_ENV_NAMES], passthrough: policy.PASSTHROUGH_VAR,
  grace: [EXIT_DRAIN_GRACE_MS, KILL_GRACE_MS],
}));

const space = [" ", "\t", "\n", "\u00a0", "\ufeff", "\u0085", "\u2028", "\u200b", ""];
const names = [
  "PATH", "HOME", "LC_ALL", "LC_", "LC_X", "lc_x", "path", "ProgramFiles(x86)", "http_proxy", "NODE_OPTIONS",
  "GIT_ASKPASS", "SSH_AUTH_SOCK", "XDG_CONFIG_HOME", "FORCE_COLOR", "__proto__", "constructor", "0", "7", "10",
  "007", "4294967294", "4294967295", "-1", "SHELL_EXEC_ENV_PASSTHROUGH", "A", "B", "Ş", "😀", "",
];
const passthrough = () => some(5, () => pick(space) + pick([...names, ""]) + pick(space)).join(pick([",", ",", ";", ",,"]));

record.case("parse-undefined", "parse", [], () => policy.parsePassthroughNames(undefined));
for (let i = 0; i < 60; i++) {
  const raw = i < 9 ? space[i]! : passthrough();
  record.case(`parse-${i}`, "parse", [raw], () => policy.parsePassthroughNames(raw));
}

for (let i = 0; i < 150; i++) {
  const keys = new Set<string>();
  const entries: [string, string | null][] = [];
  if (next() < 0.6) entries.push(["SHELL_EXEC_ENV_PASSTHROUGH", next() < 0.1 ? null : passthrough()]);
  for (const name of some(14, () => pick(names))) entries.push([name, next() < 0.15 ? null : pick(["x", "", "1", "a,b"])]);
  const unique = entries.filter(([key]) => !keys.has(key) && keys.add(key));
  if (next() < 0.5) unique.reverse();
  const also = pick([[], ["SSH_AUTH_SOCK", "XDG_CONFIG_HOME"], ["A"], ["__proto__", "FORCE_COLOR"]]);
  record.case(`env-${i}`, "env", [unique, also], () => {
    const source = {} as Record<string, string | undefined>;
    for (const [key, value] of unique) {
      Object.defineProperty(source, key, { value: value ?? undefined, enumerable: true, writable: true });
    }
    const out = policy.buildShellEnv(source, also);
    return { env: Object.entries(out.env), withheld: out.withheld, viaPassthrough: out.viaPassthrough };
  });
}

const bits = ["C:", "c:", "\\", "/", "\\\\", "//", ".", "..", "?", "server", "share", "Windows", "a b", "CON", "con:", "NUL", "COM1:", "LPT¹:", ":", "x", "Ş", "😀", "CONx", "1:", ""];
const winish = () => some(7, () => pick(bits)).join("");
for (let i = 0; i < 700; i++) {
  const env: [string, string][] = [];
  for (const key of ["SystemRoot", "SYSTEMROOT", "windir"]) {
    if (next() < 0.5) env.push([key, i < 3 ? "" : winish()]);
  }
  const platform = pick(["win32", "win32", "win32", "win32", "linux", "darwin", "aix"]);
  const pid = pick([4321, 0, 1, -5, 2147483647]);
  const signal = pick(["SIGTERM", "SIGKILL", "SIGINT"]);
  record.case(`plan-${i}`, "plan", [platform, pid, signal, env], () =>
    planTreeKill(platform as NodeJS.Platform, pid, signal as NodeJS.Signals, Object.fromEntries(env)));
}

for (let i = 0; i < 500; i++) {
  const command = pick(["npm", "npx", "NPM.cmd", "Npx.CMD", "npm.cmd.cmd", "npm.exe", "npm ", "dotnet", "yarn", ".cmd", "C:\\npm", winish()]);
  const args = some(3, () => pick(["test", "a b", ""]));
  const platform = pick(["win32", "win32", "win32", "linux", "darwin"]);
  const execPath = pick(["C:\\Program Files\\nodejs\\node.exe", "node", "", "/usr/bin/node", winish(), winish(), winish()]);
  const found = next() < 0.8;
  record.case(`cli-${i}`, "cli", [command, args, platform, execPath, found], () => {
    const asked: string[] = [];
    const out = resolveNodeCliCommand(command, args, platform as NodeJS.Platform, execPath, (file) => {
      asked.push(file);
      return found;
    });
    return { ...out, asked };
  });
}
record.write();
