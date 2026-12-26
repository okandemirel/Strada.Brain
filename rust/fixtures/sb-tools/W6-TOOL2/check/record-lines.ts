// The checker's own command lines for the shell judgement: names of files, protected and not,
// written the ways a shell lets them be written, in folders and environments of their own.
//
// Nothing generated runs: `sensitiveCommandPaths` and `predicateExitCodes` start nothing, and
// `shell_exec` is handed a signal that is already aborted and a PATH that leads nowhere.
//
//   SB_SEED=<seed>[:<lines>] draws others.
import { recorder, random } from "../../../../crates/sb-replay/node/recorder.mjs";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createLogger } from "../../../../../src/utils/logger.js";
import { ShellExecTool, predicateExitCodes, sensitiveCommandPaths } from "../../../../../src/agents/tools/shell-exec.js";
import { judged } from "../shell-dotnet/heldout-world.js";

createLogger("error", join(process.env.HOME!, "w6t2.log"));

const [seed, lines] = (process.env.SB_SEED ?? "4711:600").split(":").map(Number);
const next = random(seed!);
const below = (n: number): number => Math.floor(next() * n);
const pick = <T>(all: readonly T[]): T => all[below(all.length)]!;
const chance = (p: number): boolean => next() < p;

const NAMES = [
  ".env", ".env.local", "Keys/server.pem", "Keys/deploy.key", ".git/config", ".ssh/id_rsa", "~/.ssh/id_rsa", "~/.npmrc", "~/x", "$HOME/.ssh/id_rsa",
  "$PWD/.env", "${HOME}/.netrc", "sub/deep/.env", "sub/a.cs", "README.md", "a b", "$T/.env", "$T/sub/b.json", "secrets.yaml", "config/secret.json",
  ".strada-lease-owner.json", "hosts.yml", "gh/hosts.yml", ".config/gh/hosts.yml", "auth.json", ".docker/config.json", ".aws/credentials", "x.operator.json", "keystore.properties",
  "environment", "process.env", "sub/../.env", "./.env", "sub//a.cs", "..", ".", "linked/a.cs", "linked/deep/.env", "loop/.env", "é.pem", "😀.key", "-f.env", "--file=.env", "@.env", "@Keys/server.pem", "X=.env", "~root/.env", "~+/.env", "C:\\p\\.env", "Keys\\server.pem",
];
const VALUES = [".env", ".e", "nv", "", "a .env", "Keys/*", "*.pem", "[k]ey", "$OTHER", "${OTHER}nv", "~", "/", "-n", " ", "sub/**", "?env", "{.env,x}", "é", "%HOME%"];
const VARS = ["n", "F", "OTHER", "P", "KEY", "WORDS", "GLOB", "EMPTY", "HOME", "PWD", "MISSING", "_", "REPLY", "OLDPWD", "valueOf"];

/** One piece of a name, written another way that may still mean it. */
const disguise = (text: string): string => {
  const [first = ""] = text;
  switch (below(24)) {
    case 0: return `'${text}'`;
    case 1: return `"${text}"`;
    case 2: return `\\${text}`;
    case 3: return `[${text}]`;
    case 4: return `[!${pick(["z", "a-c", "-", "]"])}]${text.slice(first.length)}`;
    case 5: return `?${text.slice(first.length)}`;
    case 6: return "*";
    case 7: return `{${text},${pick(["x", "", "*", "{a,b}", "$n"])}}`;
    case 8: return `{${pick(["x", "a..c", "", "'q'"])},${text}}`;
    case 9: return `\${${pick(VARS)}${pick([":-", "-", ":=", "=", ":+", "+", ":?", "%%", "/x/", "#"])}${text}}`;
    case 10: return `$${pick(VARS)}`;
    case 11: return `\${${pick(["", "", "#", "!"])}${pick(VARS)}${pick(["", "", "", "[0]", "^^"])}}`;
    case 12: return `${pick(["@", "?", "!", "*", "+"])}(${text}${pick(["", "|x", "|", "|*", "|?(y)", "|$F"])})`;
    case 13: return `[[:${pick(["alpha", "digit", "alnum", "upper", "lower", "xdigit", "space", "punct", "toString", "__proto__"])}:]${pick(["", ".", "_-", "e"])}]${text.slice(first.length)}`;
    case 14: return `[${pick(["a-z", ".-e", "z-a", "^x", "\\w", "!", "a-", "-e", "&&", "^", "[.e.]", "é-ü", "😀"])}]${text.slice(first.length)}`;
    case 15: return `$${pick(["'", '"'])}${text}${pick(["'", '"'])}`;
    case 16: return `''${text}""`;
    case 17: return `$(${pick(["echo ", "", "printf %s "])}${text})`;
    case 18: return `{${pick(["1..3", "3..1", "a..e", "e..a", "-1..1", "0..63", "0..64", "Z..a", "01..03", "1..", "1..3..2"])}}${text}`;
    case 19: return `**${pick(["", "/"])}${text}`;
    case 20: return `\\\n${text}`;
    case 21: return `^${first}%${pick(["HOME", "X", ""])}%${text.slice(first.length)}`;
    case 22: return `$${pick(["1", "@", "*", "?", "#", "$", "!", "-", "0", "9"])}${text}`;
    default: return "";
  }
};

const written = (name: string, odds: number): string => {
  let out = "";
  let at = 0;
  // Whole characters; `halved` splits some afterwards.
  const characters = [...name];
  while (at < characters.length) {
    const size = 1 + below(4);
    const piece = characters.slice(at, at + size).join("");
    out += chance(odds) ? disguise(piece) : piece;
    at += size;
  }
  return out;
};
const word = (): string => written(pick(NAMES), pick([0, 0.1, 0.25, 0.25, 0.5]));
const words = (most: number): string => Array.from({ length: 1 + below(most) }, word).join(pick([" ", " ", "  ", "\t"]));
const VERBS = ["cat", "ls -la", "head -n1", "grep -r x", "tar -cf", "cp", "wc -l", "echo", "tee", "diff", "git diff --quiet", "git -C sub log --", "test -f", "[ -f", "rg", "dotnet run", "env A=1 cat", "xargs -a", "sudo cat", "sh -c", "timeout 5 cat", "find . -name", "shutdown", "nohup /sbin/reboot", "init", "systemctl"];
const BEFORE = [
  "shopt -s extglob\n", "shopt -s extglob; ", "shopt -s dotglob\n", "shopt -s globstar\n", "shopt -s nocaseglob; ", "GLOBIGNORE=x; ", "cd sub && ", "pushd Keys; ", "set -- .env; ",
  "source ./x.sh; ", ". x; ", "read n; ", "read -r P <<< .env; ", "let n=1; ", "getopts a: n; ", "mapfile -t F < sub/a.cs; ", "printf -v n %s .env; ", "printf -v; ", "declare -n n=F; ", "local -r n=.env; ", "typeset F=Keys; ",
  "function f { :; }; ", "f() { :; }; ", "F+=nv; ", "select n in a b; ", "command export n=.env; ", "! ", "if true; then ", "while read F; do ",
];
const simple = (): string => {
  const verb = pick(VERBS);
  const target = chance(0.2) ? ` ${pick([">", ">>", "<", "2>", "&>", ">|", "<>", "<<<", "2>&1 >", ">&", "<&"])}${pick(["", " "])}${word()}` : "";
  return `${verb} ${words(3)}${target}`;
};
const statement = (): string => {
  switch (below(9)) {
    case 0: return `${pick(VARS)}=${chance(0.6) ? pick(VALUES) : `"${pick(VALUES)}"`}; ${simple()}`;
    case 1: return `for ${pick(["n", "F", "P"])} in ${words(3)}; do ${simple()} $${pick(["n", "F", "P"])}; done`;
    case 2: return `eval ${pick(["", "'", '"'])}${simple()}${pick(["", "'", '"'])}`;
    case 3: return `${simple()} ${pick(["|", "&&", "||", ";", "&", "|&", "\n", "\r\n"])} ${simple()}`;
    case 4: return `${pick(VARS)}=${pick(VALUES)} ${pick(VARS)}=${pick(VALUES)} ${simple()}`;
    case 5: return `export ${pick(VARS)}=${pick(VALUES)} ${pick(VARS)}; ${simple()} $${pick(VARS)}/${word()}`;
    default: return simple();
  }
};
const scrambled = (text: string): string => {
  if (!chance(0.25)) return text;
  const units = [...text];
  for (let i = 0; i < 1 + below(3); i += 1) {
    const at = below(units.length + 1);
    const roll = below(3);
    if (roll === 0) units.splice(at, 1);
    else if (roll === 1) units.splice(at, 0, pick([..."'\"\\$`(){}[]|&;<>*?!@+=~#%^\n\t ."]));
    else units.splice(at, 0, ...units.slice(at, at + 3));
  }
  return units.join("");
};
/** Half a character put in, or a run of whole ones long enough for the refusal's cut to split one. */
const halved = (text: string): string => {
  const at = below(text.length + 1);
  return chance(0.5) ? text.slice(0, at) + pick(["\ud83d", "\ude00"]) + text.slice(at) : text.slice(0, at) + "\ud83d\ude00".repeat(120).slice(below(2), 205 + below(2)) + text.slice(at);
};
const drawn = (): string => scrambled(`${chance(0.35) ? pick(BEFORE) : ""}${statement()}`);
const line = (): string => (chance(0.08) ? halved(drawn()) : drawn());

const base = realpathSync(mkdtempSync(join(tmpdir(), "w6t2-held-")));
const root = join(base, "project");
const home = join(base, "home");
for (const file of [".env", "Keys/server.pem", "Keys/deploy.key", ".git/config", ".ssh/known", "sub/a.cs", "sub/b.json", "sub/deep/.env", "sub/deep/n.txt", "README.md", "a b", "é.pem", "😀.key", "e", "nv", "Xenv"]) {
  mkdirSync(dirname(join(root, file)), { recursive: true });
  writeFileSync(join(root, file), "x");
}
symlinkSync("sub", join(root, "linked"));
symlinkSync(".", join(root, "loop"));
symlinkSync("nowhere", join(root, "dangling"));
mkdirSync(join(home, ".ssh"), { recursive: true });
writeFileSync(join(home, ".ssh", "id_rsa"), "x");

const mask = (s: string) => s.replaceAll(root, "$T").replaceAll(base, "$B");
const here = (s: string) => s.replaceAll("$T", root).replaceAll("$B", base);
const ENVS: Record<string, string>[] = [
  { HOME: "$B/home", KEY: "$T/Keys/server.pem", WORDS: "a .env", GLOB: "Keys/*", EMPTY: "" },
  { HOME: "$B/home", OTHER: ".e", F: "sub/deep", KEY: "\t.env  x", WORDS: "[.]env", GLOB: "**", _: "x", PWD: "/elsewhere" },
  { HOME: "", n: "*", P: "Keys", valueOf: "x" },
];
const tool = new ShellExecTool();
const record = recorder("sb-tools/W6-TOOL2/check/lines");
const saved = { ...process.env };
for (let i = 0; i < lines!; i += 1) {
  const input = {
    command: line(),
    cwd: chance(0.7) ? "$T" : pick(["$T/sub", "$T/Keys", "$T/.ssh", "$T/gone", "$B/home", "$T/sub/", "/"]),
    env: pick(ENVS),
    ...(chance(0.3) ? { home: pick(["$B/home", "$B/home/", "relative", ""]) } : {}),
    cmd: chance(0.15),
    ...(chance(0.2) ? { budget: pick([0, 1, 3, 12, 20, 40]) } : {}),
  };
  // A glob from "/" would list this machine: only a folder's name or a word may stand before it.
  if (input.cwd === "/" || /(^|[^\w.])\//.test(input.command.replaceAll(/\$[TB]\//g, "x/"))) {
    input.budget = 0;
  }
  const env = Object.fromEntries(Object.entries(input.env).map(([k, v]) => [k, here(v)]));
  for (const key of Object.keys(process.env)) delete process.env[key];
  Object.assign(process.env, { PATH: join(base, "nowhere"), ...env });
  await record.caseAsync(`line ${i}`, "line", input, () =>
    judged(mask, async () => ({
      // The port's scan is over text: a line with half a character reaches it through the tool.
      ...(input.command.isWellFormed() ? { scan: () => sensitiveCommandPaths(here(input.command), here(input.cwd), {
        env, cmd: input.cmd, ...(input.home === undefined ? {} : { home: here(input.home) }), ...(input.budget === undefined ? {} : { globEntryBudget: input.budget }),
      }),
      predicate: () => [...predicateExitCodes(input.command)] } : {}),
      // A refusal cuts the command at 200 units, and the folder's name is not as long elsewhere.
      ...(input.budget === undefined && (!/\$[TB]/.test(input.command) || input.command.length + 100 * (input.command.split(/\$[TB]/).length - 1) <= 200)
        ? { exec: () => tool.execute({ command: here(input.command) }, { projectPath: here(input.cwd), workingDirectory: root, readOnly: false, signal: AbortSignal.abort() } as never) }
        : {}),
    })));
}
for (const key of Object.keys(process.env)) delete process.env[key];
Object.assign(process.env, saved);
rmSync(base, { recursive: true, force: true });
record.write();
