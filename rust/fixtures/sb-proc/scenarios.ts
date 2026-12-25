// The scenarios of world.ts: real commands, scripted children, and seeded random scripted ones.
import { random } from "../../crates/sb-replay/node/recorder.mjs";
import type { Scenario } from "./world.js";

const sh = "/bin/sh";
const run = (script: string, more: Record<string, unknown> = {}, rest: Record<string, unknown> = {}) => ({
  fn: "run", options: { command: sh, args: ["-c", script], cwd: "$T", timeoutMs: 20_000, ...more }, ...rest,
});
const exec = (script: string, more: Record<string, unknown> = {}, rest: Record<string, unknown> = {}) => ({
  fn: "exec", options: { command: sh, args: ["-c", script], ...more }, ...rest,
});
const bounded = (script: string, more: Record<string, unknown> = {}, rest: Record<string, unknown> = {}) => ({
  fn: "bounded", options: { command: sh, args: ["-c", script], cwd: "$T", timeoutMs: 20_000, maxOutputChars: 1000, ...more }, ...rest,
});

/** A process that leaves the group and keeps the pipes. */
const escaped = (s: number) => `LC_ALL=C perl -MPOSIX -e 'POSIX::setsid(); sleep ${s}'`;
const marker = (s: number) => `(sleep ${s}; echo alive > alive) &`;
const emoji = "\\360\\237\\230\\200";

export const real: [string, Scenario][] = [];
const add = (name: string, scenario: Scenario) => real.push([name, scenario]);

for (const [kind, make] of [["run", run], ["exec", exec], ["bounded", bounded]] as const) {
  const make2 = make as typeof run;
  add(`${kind}: output and exit 0`, make2("printf out; printf err >&2"));
  add(`${kind}: exit 3`, make2("printf out; exit 3"));
  add(`${kind}: killed by its own signal`, make2("printf out; kill -TERM $$; sleep 1"));
  add(`${kind}: killed by SIGKILL`, make2("kill -KILL $$; sleep 1"));
  add(`${kind}: missing binary`, make2("", { command: "strada-no-such-binary-xyz", args: ["a"], cwd: "$T" }));
  add(`${kind}: missing working directory`, make2("exit 0", { cwd: "$T/gone" }));
  add(`${kind}: working directory is a file`, { ...make2("exit 0", { cwd: "$T/file" }), files: [["file", "x", 0o644]] });
  add(`${kind}: not executable`, { ...make2("", { command: "$T/plain", args: [], cwd: "$T" }), files: [["plain", "x", 0o644]] });
  add(`${kind}: a directory as command`, make2("", { command: "$T", args: [], cwd: "$T" }));
  add(`${kind}: relative command`, { ...make2("", { command: "./script", args: [], cwd: "$T" }), files: [["script", "#!/bin/sh\nprintf here\n", 0o755]] });
  add(`${kind}: empty command`, make2("", { command: "", args: [] }));
  add(`${kind}: NUL in the command`, make2("", { command: "a\u0000b", args: [] }));
  add(`${kind}: NUL in an argument`, make2("", { args: ["-c", "x", "é'\u0000\n"] }));
  add(`${kind}: NUL in a long argument`, make2("", { args: ["\u0000" + "long ".repeat(60)] }));
  add(`${kind}: NUL in the working directory`, make2("exit 0", { cwd: "$T\u0000" }));
}

// runProcess
add("run: environment in its order", run("", { command: "/usr/bin/env", args: [], env: [["B", "2"], ["A", "1"], ["10", "ten"], ["U", null], ["2", "two"], ["C", "=x="], ["E", ""]] }));
add("run: empty environment", run("", { command: "/usr/bin/env", args: [], env: [] }));
add("run: command found along the child's PATH", { ...run("", { command: "tool", args: [], env: [["PATH", "$T/bin"]] }), files: [["bin", null, 0o755], ["bin/tool", "#!/bin/sh\nprintf found\n", 0o755]] });
add("run: NUL in an environment value", run("exit 0", { env: [["A", "x\u0000"]] }));
add("run: NUL in an environment name", run("exit 0", { env: [["A\u0000B", "x"]] }));
add("run: empty working directory", run("printf ok", { cwd: "" }));
add("run: timeout", run("printf begun; sleep 30", { timeoutMs: 300 }));
add("run: timeout of a command that exits 1 on SIGTERM", run("exec 2>/dev/null; trap 'exit 1' TERM; printf ready; while :; do sleep 0.1; done", { timeoutMs: 400 }));
add("run: timeout escalates to SIGKILL", run("trap '' TERM; printf ready; sleep 30", { timeoutMs: 200 }));
add("run: timeout reaches a grandchild holding the pipe", run("sleep 30 | cat", { timeoutMs: 400 }));
add("run: timeout kills the whole group", { ...run(`${marker(1)} sleep 30`, { timeoutMs: 200 }), waitMs: 1500, look: ["alive"] });
add("run: a process outside the group is abandoned", run(`printf begun; ${escaped(14)} ; true`, { timeoutMs: 300 }));
add("run: exit waits for a grandchild's pipe", run("sleep 2 & printf done"));
add("run: exit with a grandchild's pipe held past the timeout", run("sleep 30 & printf done", { timeoutMs: 1200 }));
add("run: background work without the pipes is left", { ...run("(sleep 1; echo alive > alive) >/dev/null 2>&1 & printf done"), waitMs: 1500, look: ["alive"] });
add("run: cancelled", run("printf begun; printf warn >&2; sleep 30", {}, { abortAfterMs: 500 }));
add("run: cancelled with no output", run("sleep 30", {}, { abortAfterMs: 300 }));
add("run: cancelled before the start", { ...run("echo > alive", {}, { abortAfterMs: 0 }), waitMs: 300, look: ["alive"] });
add("run: cancelled and escaping", run(`${escaped(14)} ; true`, {}, { abortAfterMs: 300 }));
add("run: timeout of zero", run("sleep 30", { timeoutMs: 0 }));
add("run: timeout not a number", run("sleep 30", { timeoutMs: "NaN" }));
add("run: cancelled after the exit, pipe held", run("sleep 30 & printf done", {}, { abortAfterMs: 500 }));
add("run: missing binary then cancel", run("", { command: "strada-no-such-binary-xyz", args: [] }, { abortAfterMs: 1000 }));
for (const [label, max] of [["10", 10], ["7", 7], ["1", 1], ["0", 0], ["2.5", 2.5], ["5.5", 5.5], ["negative", -3], ["NaN", "NaN"], ["Infinity", "Infinity"]] as const) {
  add(`run: output cap ${label}`, run("printf abcd; sleep 0.2; printf efghij; sleep 0.2; printf klmnopqrstuv >&2; printf w; sleep 0.2; printf xyz", { maxOutput: max }));
  add(`run: output cap ${label} on astral characters`, run(`printf 'a${emoji}'; sleep 0.2; printf '${emoji}${emoji}'; sleep 0.2; printf '${emoji}b'`, { maxOutput: max }));
}
add("run: a character split across two reads", run("printf '\\305'; sleep 0.3; printf '\\237\\360\\237'; sleep 0.3; printf '\\230'; sleep 0.3; printf '\\200'"));
add("run: broken UTF-8 across reads and at the end", run("printf '\\340\\200'; sleep 0.3; printf 'a\\377\\360\\237\\230'; printf '\\302' >&2"));

// execFileNoThrow
add("exec: timeout", exec("printf begun; sleep 30", { timeoutMs: 300 }));
add("exec: exits 3 on SIGTERM after the timeout", exec("exec 2>/dev/null; trap 'exit 3' TERM; while :; do sleep 0.1; done", { timeoutMs: 300 }));
add("exec: exits 0 on SIGTERM after the timeout", exec("exec 2>/dev/null; trap 'exit 0' TERM; printf out; while :; do sleep 0.1; done", { timeoutMs: 300 }));
add("exec: ignores SIGTERM and finishes", exec("trap '' TERM; printf out; sleep 2; exit 7", { timeoutMs: 300 }));
add("exec: success while a grandchild holds the pipe", exec("sleep 5 & printf done", { timeoutMs: 400 }));
add("exec: failure while a grandchild holds the pipe", exec("sleep 5 & printf done; exit 5", { timeoutMs: 400 }));
add("exec: grandchild gets a broken pipe", { ...exec("(trap '' PIPE; sleep 1; printf x || echo broken > alive) &  sleep 5", { timeoutMs: 300, cwd: "$T" }), waitMs: 1500, look: ["alive"] });
add("exec: stdin stays open", exec("cat; printf after", { timeoutMs: 500 }));
add("exec: no timeout", exec("sleep 1; printf ok", { timeoutMs: 0 }));
add("exec: default timeout", exec("sleep 30"));
add("exec: negative timeout", exec("exit 0", { timeoutMs: -1 }));
add("exec: fractional timeout", exec("exit 0", { timeoutMs: 1.5 }));
add("exec: timeout not a number", exec("exit 0", { timeoutMs: "NaN" }));
add("exec: infinite timeout", exec("exit 0", { timeoutMs: "Infinity" }));
add("exec: huge timeout", exec("exit 0", { timeoutMs: 2 ** 60 }));
add("exec: timeout past 2**31 fires at once", exec("sleep 3", { timeoutMs: 2 ** 40 }));
add("exec: extra environment", exec('printf "%s %s" "$SB_A" "$SB_B"', { extraEnv: [["SB_A", "1"], ["SB_B", "x y"]] }));
add("exec: extra environment replaces", exec('printf "%s" "$LANG"', { extraEnv: [["LANG", "C"]] }));
add("exec: NUL in extra environment", exec("exit 0", { extraEnv: [["SB_A", "\u0000"]] }));
add("exec: working directory", exec("pwd", { cwd: "$T" }));
add("exec: empty working directory", exec("printf ok", { cwd: "" }));
add("exec: broken UTF-8", exec("printf '\\305'; sleep 0.3; printf '\\237a\\377\\360\\237\\230'"));
add("exec: a character held back when the timeout kills", exec("printf 'a\\305'; sleep 30", { timeoutMs: 400 }));
const big = (n: number, fd = "") => `head -c ${n} /dev/zero | tr '\\0' a ${fd}`;
add("exec: stdout just within maxBuffer", exec(big(1048576)));
add("exec: stdout over maxBuffer", exec(`${big(1048577)}; sleep 5`));
add("exec: stderr over maxBuffer", exec(`printf out; ${big(1200000, ">&2")}; sleep 5`));
add("exec: astral character cut at maxBuffer", exec(`${big(1048573)}; sleep 0.5; printf '${emoji}${emoji}${emoji}'; sleep 5`, { timeoutMs: 20_000 }));

// runBoundedProcess
add("bounded: environment in its order", bounded("", { command: "/usr/bin/env", args: [], env: [["B", "2"], ["A", "1"], ["3", "c"], ["U", null]] }));
add("bounded: no arguments", { fn: "bounded", options: { command: "./script", cwd: "$T", timeoutMs: 20_000, maxOutputChars: 100 }, files: [["script", "#!/bin/sh\nprintf 'n=%s' $#\n", 0o755]] });
add("bounded: exit with a grandchild holding the pipe", bounded("sleep 30 & printf done", {}));
add("bounded: a grandchild is left running", { ...bounded(`${marker(1)} printf done`), waitMs: 1500, look: ["alive"] });
add("bounded: kill the tree on exit", { ...bounded(`${marker(1)} printf done`, { killTreeOnExit: true }), waitMs: 1500, look: ["alive"] });
add("bounded: kill on exit does not reach another group", bounded(`${escaped(3)} & sleep 0.3; printf done`, { killTreeOnExit: true }));
add("bounded: output after the drain window is not kept", bounded("(sleep 1.5; printf late) & printf early", {}, { waitMs: 1500 }));
add("bounded: output within the drain window is kept", bounded("(sleep 0.2; printf late) & printf early"));
add("bounded: timeout", bounded("printf begun; sleep 30", { timeoutMs: 300 }));
add("bounded: timeout escalates to SIGKILL", bounded("trap '' TERM; printf ready; sleep 30", { timeoutMs: 200 }));
add("bounded: timeout of a command that exits 0 on SIGTERM", bounded("exec 2>/dev/null; trap 'exit 0' TERM; while :; do sleep 0.1; done", { timeoutMs: 300 }));
add("bounded: timeout kills the whole group", { ...bounded(`${marker(1)} sleep 30`, { timeoutMs: 200 }), waitMs: 1500, look: ["alive"] });
add("bounded: hard deadline past a process outside the group", bounded(`printf begun; ${escaped(10)} ; true`, { timeoutMs: 300 }));
add("bounded: timeout after the exit", bounded("sleep 30 & printf done", { timeoutMs: 300 }));
add("bounded: onSpawn", bounded("printf ok", {}, { onSpawn: "see" }));
add("bounded: onSpawn kills", bounded("sleep 30", {}, { onSpawn: "kill" }));
add("bounded: onSpawn throws", bounded("sleep 1", {}, { onSpawn: "throw" }));
add("bounded: onSpawn of a missing binary", bounded("", { command: "strada-no-such-binary-xyz", args: [] }, { onSpawn: "see" }));
for (const [label, max] of [["0", 0], ["5", 5], ["2.5", 2.5], ["0.5", 0.5], ["negative", -1], ["NaN", "NaN"], ["Infinity", "Infinity"]] as const) {
  add(`bounded: output cap ${label}`, bounded("printf abc; sleep 0.2; printf defgh; printf 123456789 >&2", { maxOutputChars: max }));
}
add("bounded: astral character cut at the cap", bounded(`printf 'ab${emoji}'; printf '${emoji}' >&2`, { maxOutputChars: 3 }));
add("bounded: astral characters after a cut", bounded(`printf 'a${emoji}'; sleep 0.3; printf zz`, { maxOutputChars: 2 }));
add("bounded: a character split across two reads", bounded("printf '\\305'; sleep 0.3; printf '\\237'"));
add("bounded: timeout not a number", bounded("sleep 30", { timeoutMs: "NaN" }));

// ---------------------------------------------------------------------------------------------
// Scripted children.

const hex = (s: string) => Buffer.from(s).toString("hex");
const env = [["A", "1"]];
const sRun = (more: Record<string, unknown> = {}, rest: Record<string, unknown> = {}) => ({
  fn: "run", options: { command: "cmd.exe", args: ["/d", "/s", "/c", "ping"], cwd: ".", timeoutMs: 20, env, ...more }, present: ["."], ...rest,
});
const sBounded = (more: Record<string, unknown> = {}, rest: Record<string, unknown> = {}) => ({
  fn: "bounded", options: { command: "tool", args: ["x"], cwd: ".", timeoutMs: 20, maxOutputChars: 100, ...more }, ...rest,
});
const close = (code: number | null = null, signal: string | null = null) => ["close", code, signal];
const ends = [["end", "out"], ["end", "err"]];

/** What Linux itself decides: a socket cannot be opened again by name, a shell runs a script without a shebang, it doubles
 * the size of a buffer, and it has signals of its own. */
export const linux: [string, Scenario][] = [
  ["run: stderr opened by name", run("echo x > /dev/fd/2; printf $?")],
  ["run: stdout opened by name", run("echo x > /dev/stdout; printf $?")],
  ["exec: stdin opened by name", exec("cat < /dev/stdin; printf $?", { timeoutMs: 500 })],
];
const sizes = "for (*STDIN, *STDOUT, *STDERR) { for my $of (SO_SNDBUF, SO_RCVBUF) { my $size = getsockopt($_, SOL_SOCKET, $of); print defined $size ? unpack('i', $size) : '-', ' ' } }";
for (const [kind, make] of [["run", run], ["exec", exec], ["bounded", bounded]] as const) {
  const make2 = make as typeof run;
  linux.push([`${kind}: script without a shebang`, { ...make2("", { command: "$T/script", args: ["one"], cwd: "$T" }), files: [["script", "printf 'ran %s' \"$1\"\n", 0o755]] }]);
  linux.push([`${kind}: the size of the buffers`, make2(`LC_ALL=C exec perl -MSocket -e "${sizes.replaceAll("$", "\\$")}"`)]);
  for (const signal of [16, 30, 34, 64]) linux.push([`${kind}: killed by signal ${signal}`, make2(`printf out; kill -${signal} $$; sleep 1`)]);
}

export const scripted: [string, Scenario][] = [];
const script = (name: string, scenario: Scenario) => scripted.push([name, scenario]);

for (const platform of ["linux", "win32"]) {
  script(`run ${platform}: timeout, the child closes on the first kill`, sRun({}, { platform, on: { "kill:SIGTERM": [close(null, "SIGTERM")], taskkill: [close(1)] } }));
  script(`run ${platform}: nothing closes`, sRun({}, { platform, afterMs: 200 }));
  script(`run ${platform}: no pid`, sRun({}, { platform, pid: null, on: { "child.kill:SIGTERM": [close(null)] } }));
  script(`bounded ${platform}: nothing answers`, sBounded({}, { platform }));
  script(`bounded ${platform}: exit on the first kill`, sBounded({}, { platform, on: { "kill:SIGTERM": [["exit", null, "SIGTERM"]], taskkill: [["exit", 1, null]] } }));
  script(`bounded ${platform}: kill tree on exit`, sBounded({ killTreeOnExit: true, timeoutMs: 5000 }, { platform, steps: [["exit", 0, null], ["out", hex("late")], close(0)] }));
  script(`bounded ${platform}: exit, no close`, sBounded({ timeoutMs: 5000 }, { platform, steps: [["exit", 2, null], ["out", hex("drained")], ["sleep", 700], ["out", hex("after")]], afterMs: 300 }));
}
for (const taskkill of ["ok", "error", "exit128", "throw"]) {
  script(`run win32: taskkill ${taskkill}`, sRun({}, { platform: "win32", taskkill, hostEnv: [["SystemRoot", "C:\\Windows"]], on: { taskkill: [close(1)], "child.kill:SIGTERM": [close(null)] } }));
  script(`bounded win32: taskkill ${taskkill}`, sBounded({}, { platform: "win32", taskkill, on: { taskkill: [["exit", 1, null]], "child.kill:SIGTERM": [["exit", null, "SIGTERM"]] } }));
}
for (const root of ["SYSTEMROOT", "windir"]) {
  script(`run win32: taskkill under ${root}`, sRun({}, { platform: "win32", hostEnv: [[root, "D:/Win/"]], on: { taskkill: [close(1)] } }));
}
script("run: kill that throws", sRun({}, { killThrows: true, on: { "kill:SIGTERM": [["sleep", 10], close(0)] } }));
script("bounded: kill that throws", sBounded({}, { killThrows: true, on: { "kill:SIGTERM": [["exit", null, "SIGTERM"]] } }));
script("bounded: a signal that is refused", sBounded({}, { killThrows: true, killRefused: true, steps: [["out", hex("a")]], afterMs: 6200 }));
script("run: spawn throws", sRun({}, { spawnThrows: ["EPERM", "spawn EPERM"] }));
script("bounded: spawn throws", sBounded({}, { spawnThrows: ["EPERM", "spawn EPERM"] }));
script("run: error event, directory present", sRun({ cwd: "/w" }, { present: ["/w"], steps: [["error", "ENOENT", "spawn x ENOENT"], close(-2)] }));
script("run: error event, directory gone", sRun({ cwd: "/w" }, { present: [], steps: [["error", "ENOENT", "spawn x ENOENT"], close(-2)] }));
script("run: error event of another kind", sRun({ cwd: "/w" }, { present: [], steps: [["error", "EACCES", "spawn x EACCES"], close(-13)] }));
script("run: cancel then error", sRun({ timeoutMs: 5000 }, { signal: true, pid: null, present: [], steps: [["abort"], ["error", "ENOENT", "spawn x ENOENT"]] }));
script("run: cancel, the child closes", sRun({ timeoutMs: 5000 }, { signal: true, steps: [["out", hex("  text ")], ["err", hex("e\n\n")], ["abort"], ...ends, close(0)] }));
script("run: cancel after a timeout", sRun({}, { signal: true, steps: [["sleep", 80], ["abort"], close(null, "SIGTERM")] }));
script("run: cancel twice as long, no close", sRun({ timeoutMs: 5000 }, { signal: true, steps: [["abort"]] }));
script("run: aborted signal given", sRun({}, { signal: true, abortedAtStart: true }));
script("run: close with no code", sRun({ timeoutMs: 5000 }, { steps: [...ends, close(null, "SIGHUP")] }));
script("run: close before the streams end", sRun({ timeoutMs: 5000 }, { steps: [["out", "c5"], close(0)] }));
script("bounded: error event", sBounded({}, { steps: [["out", hex("a")], ["error", "EACCES", "spawn tool EACCES"], close(-13)] }));
script("bounded: error after the exit", sBounded({ timeoutMs: 5000 }, { steps: [["exit", 0, null], ["error", "EPERM", "kill EPERM"]] }));
script("bounded: close without an exit", sBounded({ timeoutMs: 5000 }, { steps: [close(4)] }));
script("bounded: onSpawn", sBounded({ timeoutMs: 5000 }, { onSpawn: "see", steps: [["exit", 0, null], close(0)] }));
script("bounded: onSpawn throws", sBounded({}, { onSpawn: "throw" }));
script("bounded win32: npm beside node", sBounded({ command: "npm.CMD", args: ["test"], timeoutMs: 5000 }, { platform: "win32", execPath: "C:\\n\\node.exe", present: ["C:\\n\\node_modules\\npm\\bin\\npm-cli.js"], steps: [close(0)] }));
script("bounded win32: npx not beside node", sBounded({ command: "npx", args: ["x"], timeoutMs: 5000 }, { platform: "win32", execPath: "C:\\n\\node.exe", steps: [close(0)] }));

/** Random chunks through both captures: what the decoder and the cuts make of them. */
export function randomScripted(seed: number, count: number): [string, Scenario][] {
  const next = random(seed);
  const pick = <T>(list: T[]) => list[Math.floor(next() * list.length)]!;
  const atoms = ["61", "62", "0a", "20", "c59f", "e282ac", "f09f9880", "f0a08080", "c5", "9f", "e2", "82", "f0", "9f98", "80", "ff", "c0", "eda080", "f4908080", "e0a0"];
  const chunk = () => Array.from({ length: Math.floor(next() * 8) }, () => pick(atoms)).join("") || "61";
  const out: [string, Scenario][] = [];
  for (let i = 0; i < count; i++) {
    const steps: unknown[] = [];
    for (let n = Math.floor(next() * 9); n > 0; n--) steps.push([pick(["out", "out", "err"]), chunk()]);
    const max = pick([0, 1, 2, 3, 4, 5, 6, 7, 9, 12, 16, 33, 2.5, 7.5, -2, undefined, "NaN"]);
    const run = next() < 0.75;
    steps.push(...ends, close(pick([0, 0, 1, 2])));
    out.push([`random ${seed}/${i}`, run
      ? sRun({ timeoutMs: 60_000, ...(max === undefined ? {} : { maxOutput: max }) }, { steps })
      : sBounded({ timeoutMs: 60_000, maxOutputChars: max ?? 8 }, { steps })]);
  }
  return out;
}
