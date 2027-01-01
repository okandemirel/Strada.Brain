// The checker's inputs for the tools where Windows differs: paths with drives, backslashes,
// trailing dots and spaces, streams, device names and another case, command lines as cmd.exe reads
// them, and lines that run. What is answered is the system's own, so Windows has its own recording
// beside this one.
//
//   SB_SEED draws other command lines.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { maskDir, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { ShellExecTool, predicateExitCodes, sensitiveCommandPaths } from "../../../../src/agents/tools/shell-exec.js";
import { run, type Entry, type Scenario } from "../W6-TOOL1/world.js";

createLogger("error", join(process.env.HOME!, "w10win2.log"));
const r = recorder("W10-WIN2");

// ─── Files ───────────────────────────────────────────────────────────────────

const GUID = "0123456789abcdef0123456789abcdef";
const FILES: Entry[] = [
  { path: "Assets/Player.prefab", text: "prefab" },
  { path: "Assets/Player.prefab.meta", text: `guid: ${GUID}\n` },
  { path: "Assets/Main.unity", text: `m: {guid: ${GUID}}\n` },
  { path: "Docs/readme.md", text: "one\r\ntwo\r\nthree\r\n" },
  { path: "Docs/Deep/n.txt", text: "two\n" },
  { path: ".env", text: "K=1" },
  { path: ".git/config", text: "c" },
];
const PATHS = [
  "Docs\\readme.md", "Docs/readme.md", "docs/README.MD", "DOCS\\Deep\\N.TXT", "Docs/readme.md.", "Docs/readme.md. .", "Docs/readme.md ./x",
  "Docs/readme.md::$DATA", "Docs/readme.md:s", "Docs./readme.md", "Docs /readme.md", "Docs/./Deep\\..\\readme.md", "..\\project\\Docs\\readme.md", "..\\x.md",
  ".ENV", ".env.", ".env::$DATA", "Docs\\..\\.env", ".GIT\\config", ".git./config", "$V:Docs/readme.md", "Q:Docs/readme.md", "C:\\elsewhere\\x.md", "c:/elsewhere/x.md",
  "$T\\Docs\\readme.md", "$T/Docs/readme.md", "$T\\", "\\\\?\\$T\\Docs\\readme.md", "/Docs/readme.md", "\\Docs\\readme.md", "nul", "NUL.md", "Docs/con", "Docs/aux.md", "Docs/a<b.md",
  "Docs/a*b.md", "Docs/a|b.md", "Docs/a?b.md", "Docs/a\"b.md", "Docs\\", "Docs/", "Docs", "DOCS", "Docs.", ".", "missing\\x.md", "Docs/readme.md/x.md", "Docs/readme.md\\", "Assets\\Player.prefab",
  "assets/player.PREFAB", "Docs/tab\tx.md",
];
/** `$V:` is the drive of the project on Windows, so that `$V:x` is beside it on every machine. */
const drive = process.platform === "win32" ? tmpdir().slice(0, 2) : "C:";
const beside = (text: string): string => text.replaceAll(`${drive}Docs`, "$V:Docs").replaceAll(`${drive}sub`, "$V:sub");
const inDrive = <T>(value: T, change: (text: string) => string): T => JSON.parse(JSON.stringify(value), (_, v) => (typeof v === "string" ? change(v) : v));
const call = (name: string, scenario: Scenario) =>
  r.caseAsync(name, "call", scenario, async () => inDrive(await run(inDrive(scenario, (v) => v.replaceAll("$V:", () => drive))), beside));
for (const path of PATHS) {
  const of = (tool: string, input: Record<string, unknown>) => call(`${tool} ${path}`, { tool, input, files: FILES });
  await of("file_read", { path });
  await of("file_edit", { path, old_string: "two", new_string: "2" });
  await of("file_delete", { path });
  await of("file_delete_directory", { path });
  await of("file_rename", { old_path: path, new_path: "Docs/moved.md" });
  await of("list_directory", { path });
  await call(`grep_search ${path}`, { tool: "grep_search", input: { pattern: "two", path }, files: FILES });
  await call(`glob_search ${path}`, { tool: "glob_search", input: { pattern: path }, files: FILES });
  // On POSIX this would be made, and is named by this machine's folder.
  if (path.startsWith("\\\\?\\")) continue;
  await of("file_write", { path, content: "new\r\ntext" });
  await call(`file_rename to ${path}`, { tool: "file_rename", input: { old_path: "Docs/Deep/n.txt", new_path: path }, files: FILES });
  await call(`file_rename over ${path}`, { tool: "file_rename", input: { old_path: "Docs/Deep/n.txt", new_path: path, overwrite: true }, files: FILES });
}
const NAMED: Entry[] = [{ path: "d/a.cs.", text: "dot" }, { path: "d/a.cs", text: "plain" }, { path: "d/b ", text: "space" }, { path: "d/e./f.cs", text: "in" }];
for (const [tool, input] of [
  ["file_read", { path: "d/a.cs." }], ["file_read", { path: "d/a.cs" }], ["file_read", { path: "d/b" }], ["file_read", { path: "d\\e.\\f.cs" }],
  ["file_write", { path: "d/a.cs.", content: "x" }], ["file_delete", { path: "d/a.cs." }], ["file_rename", { old_path: "d/a.cs.", new_path: "d/c.cs" }],
  ["file_rename", { old_path: "d/a.cs", new_path: "D/A.cs" }], ["list_directory", { path: "d" }], ["glob_search", { pattern: "**/*.cs*" }],
  ["glob_search", { pattern: "D/*" }], ["glob_search", { pattern: "d\\*" }], ["glob_search", { pattern: "**/A.CS" }], ["grep_search", { pattern: "dot|in|plain" }],
  ["grep_search", { pattern: "in", include: "*.CS" }], ["file_delete_directory", { path: "d" }], ["file_delete_directory", { path: "D/e." }],
] as [string, Record<string, unknown>][]) {
  await call(`named ${tool} ${Object.values(input).join(" ")}`, { tool, input, files: NAMED });
}

// ─── Command lines that are judged ───────────────────────────────────────────

const next = random(Number(process.env.SB_SEED ?? 20270101));
const pick = <T>(all: readonly T[]): T => all[Math.floor(next() * all.length)]!;
const NAMES = [
  ".env", ".ENV", ".env.local", "Keys\\server.pem", "keys/SERVER.PEM", "sub\\.env", ".git\\config", "~\\.ssh\\id_rsa", "%USERPROFILE%\\.ssh\\id_rsa", "%HOME%\\x", "$T\\.env", "$T\\sub\\a.cs",
  "C:\\Users\\me\\.ssh\\id_rsa", "C:/Users/me/notes.txt", "C:.env", "D:\\x\\.npmrc", "\\\\srv\\share\\.env", "\\.env", "/.env", "sub\\a.cs", "README.md", "sub", "nul", "secrets.yaml", "sub\\secrets.yaml", "\\\\?\\$T\\.env",
];
const spelled = (name: string): string => {
  const at = Math.floor(next() * (name.length + 1));
  const [a, b] = [name.slice(0, at), name.slice(at)];
  switch (Math.floor(next() * 20)) {
    case 0: return `"${name}"`;
    case 1: return `'${name}'`;
    case 2: return `${a}^${b}`;
    case 3: return `${a}"${b}"`;
    case 4: return `${a}""${b}`;
    case 5: return `${name}.`;
    case 6: return `"${name} "`;
    case 7: return `${name}::$DATA`;
    case 8: return `${a}%${pick(["X", "HOME", "OTHER", "X Y", "", "X:~0,1", "CD"])}%${b}`;
    case 9: return `${a}?${b.slice(1)}`;
    case 10: return `${a}*`;
    case 11: return `*${b}`;
    case 12: return name.toUpperCase();
    case 13: return `${a}!X!${b}`;
    case 14: return `${a}$OTHER${b}`;
    case 15: return `"${name}`;
    case 16: return name.replaceAll("\\", "/");
    case 17: return name.replaceAll("\\", "\\\\");
    default: return name;
  }
};
const BEFORE = ["type ", "copy ", "more < ", "findstr x ", "del /q ", "echo x>", "echo x 2>>", "set F=", "cat ", "powershell -c Get-Content ", "tool /f:", "tool --file=", "cd sub & type ", "echo a && type ", "if exist ", "cmd /c type ", "start \"\" ", "@type ", "rem ", "curl -T @", "for %i in (", "shopt -s globstar; cat "];
const AFTER = ["", "", "", " out.txt", " & echo b", " | more", ")", "\"", " ^", "\\", " > nul", "\r\necho b"];
const LINES = [
  "type *", "type .*", "type sub\\*", "type sub/*", "type $T\\*", "type $T\\sub\\*", "type $T/s*/.e?v", "type K*\\*.pem", "type s*\\.env", "type s*\\.env.", "type s*\\a.cs.", "type [.]env", "type ?env", "type sub\\?env",
  "type **\\.env", "copy .env+x y", "type \"a b\\.env\"", "type a^ b\\.env", "echo ^%X^%", "type %X%", "type %X", "type C:\\*", "type C:*", "type \\*", "type ~\\x", "type ~", "type ~me\\x", "dir /s /b", "dir /a:h .git", "type sub\\..\\.env",
  "type $HOME\\.ssh\\id_rsa", "type ${HOME}\\x", "type $HOME/x", "F=.env & type %F%", "set F=.env& call type %^F%", "type linked\\.env", "eval type .env", "git show HEAD:.env", "git add .\\", "a\\b\\c", "echo \\", "echo \\\\", "type .\\README.md", "type ..\\.env",
];
const ENVS: Record<string, string>[] = [{ HOME: "$B\\home", OTHER: "x" }, { HOME: "C:\\Users\\me", OTHER: ".env" }, { OTHER: "sub\\" }, { home: "$B", other: ".env" }];
for (let i = 0; i < 500; i++) LINES.push(pick(BEFORE) + spelled(pick(NAMES)) + pick(AFTER));

const base = realpathSync.native(mkdtempSync(join(tmpdir(), "w10win2-")));
const project = join(base, "project");
for (const file of [".env", "Keys/server.pem", ".git/config", "sub/a.cs", "sub/.env", "sub/deep/n.txt", "README.md", "a b/n.txt", "../home/x"]) {
  const at = join(project, file);
  mkdirSync(dirname(at), { recursive: true });
  writeFileSync(at, "x\n");
}
const here = <T>(value: T): T => JSON.parse(JSON.stringify(value), (_, v) => (typeof v === "string" ? v.replaceAll("$V:", () => drive).replaceAll("$T", () => project).replaceAll("$B", () => base) : v));
const masked = (value: unknown): unknown => JSON.parse(JSON.stringify(value), (_, v) => (typeof v === "string" ? beside(maskDir(maskDir(v, project), base, "$B")) : v));

LINES.forEach((line, i) => {
  const input = { line, cwd: i % 7 === 6 ? "$T\\sub" : "$T", env: ENVS[i % ENVS.length]! };
  // On POSIX a working folder with `\` in it is a name of its own.
  const cwd = input.cwd === "$T" ? project : join(project, "sub");
  r.case(`line ${i}`, "line", input, () => masked({ names: sensitiveCommandPaths(here(line), cwd, { env: here(input.env) }), codes: [...predicateExitCodes(here(line))] }));
});

// ─── Command lines that run ──────────────────────────────────────────────────

const shell = new ShellExecTool();
// None of the programs these name exists, so none runs should the guard let one through.
const exec = (name: string, input: Record<string, unknown>, more: Record<string, unknown> = {}) =>
  r.caseAsync(`shell ${name}`, "shell", { input, ...more }, async () => {
    const result = await shell.execute(here(input), { projectPath: project, workingDirectory: project, readOnly: false, ...here(more) } as never);
    const text = JSON.stringify(masked(result)).replace(/Duration: \d+ms/, "Duration: 0ms").replace(/"durationMs":\d+/, '"durationMs":0').replace(/elapsed: \d+ms/, "elapsed: 0ms")
      // Where Windows keeps its shell is the machine's own.
      .replace(/[A-Za-z]:[^'" ]*cmd\.exe/i, "cmd.exe");
    return JSON.parse(text);
  });
for (const command of [
  "echo hi", "echo \"a  b\" c", "echo a& cd .", "echo a && echo b", "echo a || echo b", "exit 7", "exit 300", "echo ^^a ^& b", "echo 'x y'", "echo \"q\\\"r\"", "echo a\\b\\", "echo \"a\\\\\"", "echo a 1>&2", "cd sub&& echo in",
  "echo %NO_SUCH_W10%", "echo $NO_SUCH_W10.", "echo 100%", "nosuch-command-w10", "node -p 1+1", "node -p \"'a b'\"", "node -e \"process.exit(1)\"", "node -p process.argv.length \"a b\" 'c d'", "echo one\necho two", "  echo trimmed  ", "node nosuch-w10.js 2>nul && echo ok",
  "reboot", "HALT.EXE /r", "C:\\tools\\poweroff.exe -f", "type .env", "type .ENV", "type sub\\.env.", "more < .env", "node -p \"process.cwd().slice(-3)\"",
]) await exec(JSON.stringify(command), { command });
for (const working_directory of ["sub", "sub\\", "sub/", "SUB", "sub.", "sub ", "sub\\deep", "$T\\sub", "$T/sub", "$V:sub", "Q:sub", "C:\\", "..\\home", "nosuch", "README.md", "a b", "sub:x", "nul", ".git", "\\", "/"]) {
  await exec(`in ${working_directory}`, { command: "node -p \"process.cwd().slice(-3)\"", working_directory });
}
for (const command of ["echo $B\\source\\x", "echo $B/source/x", "echo \"$B\\source\"", "cd /d $B\\source && echo in", "echo $B\\sourceful"]) {
  await exec(`source ${command}`, { command }, { sourceProjectPath: "$B\\source" });
  await exec(`source2 ${command}`, { command, working_directory: "$B\\source\\sub" }, { sourceProjectPath: "$B/source" });
}
rmSync(base, { recursive: true, force: true });
r.write();
