// Seeded random inputs drawn after the port was written: command lines for the shell judgement
// and the path guards, and sequences of calls for the failed-build record.
//
// No generated command runs: shell_exec is handed a signal that is already aborted, so what
// passes its guards is answered before any process starts, and PATH leads nowhere.
//
//   SB_SEED=<seed>[:<lines>[:<sequences>]] draws others.
import { recorder, random } from "../../../../crates/sb-replay/node/recorder.mjs";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createLogger } from "../../../../../src/utils/logger.js";
import { ShellExecTool, predicateExitCodes, sensitiveCommandPaths } from "../../../../../src/agents/tools/shell-exec.js";
import { judged } from "./heldout-world.js";
import { run, trxLike } from "./heldout-sequences.js";

createLogger("error", join(process.env.HOME!, "w6t2.log"));

const [seed, lines, sequences] = (process.env.SB_SEED ?? "20261225:1500:60").split(":").map(Number);
const next = random(seed!);
const pick = <T>(all: readonly T[]): T => all[Math.floor(next() * all.length)]!;

// No word begins with "/" and none holds "..": a glob stays inside the case's own folders.
const WORDS = [
  "cat", "ls", "grep", "echo", "sudo", "rm", "sh", "bash", "zsh", "python3", "node", "perl", "find", "xargs", "env", "awk",
  "git", "kill", "chmod", "chown", "dd", "mkfs", "shutdown", "reboot", "init", "systemctl", "poweroff", "nohup", "timeout",
  "if", "then", "eval", "read", "for", "in", "do", "done", "export", "declare", "set", "printf", "cd", "source", "dotnet",
  "build", "test", "diff", "cmp", "base64", "nc", "curl", "wget", "function", "local", "let", "mapfile", "shift", "command",
];
const FLAGS = ["-n", "-r", "-f", "-rf", "-c", "-e", "-l", "-v", "-R", "-9", "-1", "-exec", "--output=", "--exit-code", "--quiet", "-s", "extglob", "dotglob", "globstar", "nocaseglob", "GLOBIGNORE", "shopt", "core.fsmonitor", "system("];
const PATHS = [
  ".env", ".e", "nv", "*", "**", "?", "[e]", "[", "]", "[!a]", "[^a-c]", "[z-a]", "[[:alpha:]]", "[[:nope:]]", "[[:constructor:]]",
  "{", "}", ",", "{1..3}", "{a..e}", "{-2..2}", "{1..99}", "Keys", "Keys/", ".git/", "config", "c*g", ".ssh/", "id_rsa", "*.pem",
  "server.pem", "sub/", "linked/", "README.md", "x", "a", "key", ".local", "@", "~", "~/", "~root", "secrets.json", ".npmrc", "é",
  "😀", "\ud800", "\udc00", "\udfff", "\udb7f", "\u00a0", "\ufeff", "\ue000", "\ue001", "\ue002", "\ue010", "\ue003", "\ue004",
];
const SYNTAX = [
  "$", "${", "}", "$HOME", "$PWD", "$KEY", "$WORDS", "$GLOB", "$EMPTY", "$1", "$@", "$?", "$f", "$x", "$constructor", ":-", ":+", ":=",
  "#", "!", "'", '"', "\\", "|", "||", "&&", ";", "&", "<", ">", "2>&1", ">>", "<(", "(", ")", "`", "$(", "@(", "!(", "?(", "*(", "+(",
  "=", "F=", "x=", "A+=", "%X%", "^", "\n", " ", " ", " ", " ", " ", " ", " ", " ",
];
const line = (): string => {
  const count = 1 + Math.floor(next() * 14);
  let out = "";
  for (let i = 0; i < count; i += 1) {
    const roll = next();
    out += roll < 0.18 ? pick(WORDS) : roll < 0.24 ? pick(FLAGS) : roll < 0.62 ? pick(PATHS) : pick(SYNTAX);
    if (next() < 0.35) out += " ";
  }
  return next() < 0.5 ? `${pick(["cat ", "ls ", "echo ", "shopt -s extglob\ncat ", "n=.env; cat ", ""])}${out}` : out;
};

// Lines that are mostly globs over the folder's own names, so that the walk is taken.
const PIECES = [
  ".", "e", "n", "v", "env", ".env", "*", "**", "?", "[e]", "[!x]", "[a-z]", "[[:alpha:]]", "[[:punct:]]", "K", "eys", "s", "ub", "git", "ssh",
  "con", "fig", "id_", "rsa", "pem", "server", "a", "b", "{a,e}", "{.e,x}", "/", "/", "linked", "README", "md", "json", "@(a|.e)", "!(x)", "+(e|n)",
];
const globLine = (): string => {
  const word = () => {
    let out = pick(["", "", "", "./", "~/", "-f", "--in=", "@"]);
    const count = 1 + Math.floor(next() * 6);
    // A "/" never starts the word or follows a flag: the walk stays inside the folders.
    const rooted = (s: string) => !s.endsWith("./") && !s.endsWith("~/");
    for (let i = 0; i < count; i += 1) out += i === 0 && rooted(out) ? pick(PIECES.filter((p) => p !== "/")) : pick(PIECES);
    return out;
  };
  const before = pick(["", "", "", "shopt -s dotglob; ", "shopt -s globstar\n", "shopt -s nocaseglob; ", "shopt -s extglob\n", "cd sub && "]);
  return `${before}${pick(["cat", "ls", "wc -l <"])} ${word()}${next() < 0.3 ? ` ${word()}` : ""}`;
};

const base = realpathSync(mkdtempSync(join(tmpdir(), "w6t2-held-")));
const root = join(base, "project");
const home = join(base, "home");
for (const file of [".env", "Keys/server.pem", ".git/config", ".ssh/known", "sub/a.cs", "sub/b.json", "README.md", "a b"]) {
  mkdirSync(dirname(join(root, file)), { recursive: true });
  writeFileSync(join(root, file), "x");
}
symlinkSync("sub", join(root, "linked"));
mkdirSync(join(home, ".ssh"), { recursive: true });
writeFileSync(join(home, ".ssh", "id_rsa"), "x");

const env = { HOME: home, KEY: join(root, "Keys", "server.pem"), WORDS: "a .env", GLOB: "Keys/*", EMPTY: "" };
const mask = (s: string) => s.replaceAll(root, "$T").replaceAll(base, "$B");
const tool = new ShellExecTool();

const record = recorder("sb-tools/W6-TOOL2/shell-dotnet/heldout");
const saved = { ...process.env };
for (const key of Object.keys(process.env)) delete process.env[key];
Object.assign(process.env, { PATH: join(base, "nowhere"), ...env });
for (let i = 0; i < lines!; i += 1) {
  const command = next() < 0.3 ? globLine() : line();
  const cmd = next() < 0.1;
  await record.caseAsync(`line ${i}`, "judge", { command, cmd }, () =>
    judged(mask, async () => ({
      scan: () => sensitiveCommandPaths(command, root, { env, home, cmd }),
      predicate: () => [...predicateExitCodes(command)],
      exec: () => tool.execute({ command }, { projectPath: root, workingDirectory: root, readOnly: false, signal: AbortSignal.abort() } as never),
    })));
}
for (const key of Object.keys(process.env)) delete process.env[key];
Object.assign(process.env, saved);
rmSync(base, { recursive: true, force: true });

for (let i = 0; i < sequences!; i += 1) {
  const scenario = trxLike(next);
  await record.caseAsync(`sequence ${i}`, "run", scenario, () => run(scenario));
}
record.write();
