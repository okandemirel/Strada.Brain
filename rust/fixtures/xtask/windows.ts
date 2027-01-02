// What the recorders of `xtask` need on Windows. Elsewhere nothing here changes anything.
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";

const windows = process.platform === "win32";

/** Git's own shell: `bash` found by name may be WSL's. */
const bash = () => resolve(execFileSync("git", ["--exec-path"], { encoding: "utf8" }).trim(), "..", "..", "..", "bin", "bash.exe");

/** Windows finds a program by its extension: a `.cmd` of the same name runs the script. */
export function runnable(file: string, content: unknown): void {
  if (windows && typeof content === "string" && content.startsWith("#!/bin/sh")) {
    writeFileSync(`${file}.cmd`, `@"${bash()}" "%~dp0${basename(file)}" %*\r\n`);
  }
}

/** What a program needs to start at all on Windows. */
export function windowsEnv(base: string): Record<string, string> {
  if (!windows) return {};
  const env: Record<string, string> = { USERPROFILE: base, TEMP: join(base, "tmp"), TMP: join(base, "tmp") };
  for (const name of ["SystemRoot", "SystemDrive", "windir", "ComSpec", "PATHEXT"]) {
    const value = process.env[name];
    if (value) env[name] = value;
  }
  return env;
}

/** Git for Windows would rewrite line ends and leave links out. */
export function windowsGit(git: (...args: string[]) => unknown): void {
  if (!windows) return;
  git("config", "core.autocrlf", "false");
  git("config", "core.symlinks", "true");
}

/**
 * Node's own text, which the port has none of: its deprecation warning for a shell given arguments
 * (it names the process), and the CRLF its console writes an uncaught error's message with.
 */
export function windowsStderr(text: string): string {
  if (!windows) return text;
  return text
    .replace(/\(node:\d+\) \[DEP0190\][^\n]*\r?\n(\(Use `node --trace-deprecation[^\n]*\r?\n)?/g, "")
    .replace(/[^]*\n {4}at [^]*/, (traced) => traced.replaceAll("\r\n", "\n"));
}
