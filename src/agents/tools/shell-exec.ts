import path from "node:path";
import { normalizeToolPathInput, validatePath } from "../../security/path-guard.js";
import { lexShell, type ShellLex, type ShellWord } from "../../security/shell-lexer.js";
import { runProcess } from "../../utils/process-runner.js";
import { shellDotnet } from "./dotnet-tools.js";
import { buildShellEnv } from "./shell-env-policy.js";
import { sensitiveCommandPaths } from "./shell-sensitive-paths.js";
import type { ITool, ToolContext, ToolExecutionResult } from "./tool.interface.js";

const DEFAULT_TIMEOUT_MS = 30_000; // 30 seconds
const MIN_TIMEOUT_MS = 100; // 100 ms minimum
const MAX_TIMEOUT_MS = 600_000; // 10 minutes maximum

/**
 * Commands that are always blocked for safety.
 */
const BLOCKED_COMMANDS = [
  "rm -rf /",
  "rm -rf /*",
  "mkfs",
  "dd if=",
  ":(){",
  "fork bomb",
  "chmod -R 777 /",
  "chown -R",
  "wget|sh",
  "curl|sh",
  "curl|bash",
  "wget|bash",
] as const;

const DANGEROUS_PIPE_PATTERNS = [
  /\|\s*sh\b/i,
  /\|\s*bash\b/i,
  /\|\s*zsh\b/i,
  /\|\s*rm\b/i,
  />\s*\/dev\/sd/i,
  />\s*\/dev\/nvme/i,
];

/**
 * Patterns that detect command substitution, inline script execution,
 * and other shell injection vectors that bypass the simple blocklist.
 */
const INJECTION_PATTERNS: [RegExp, string][] = [
  // Command substitution
  [/\$\(/, "command substitution $() — split into separate plain commands and run them one by one"],
  [/`[^`]+`/, "command substitution via backticks"],

  // Inline script execution via interpreters
  [/\bpython[23]?\s+-c\b/i, "inline Python execution"],
  [/\bnode\s+-e\b/i, "inline Node.js execution"],
  [/\bperl\s+-e\b/i, "inline Perl execution"],
  [/\bruby\s+-e\b/i, "inline Ruby execution"],
  [/\bphp\s+-r\b/i, "inline PHP execution"],

  // Dangerous binaries with broad targets
  [/\brm\s+(-[a-zA-Z]*f|-[a-zA-Z]*r){2}\b/, "recursive force remove"],
  [/\bchmod\s+(-R\s+)?[0-7]{3,4}\s+\/(?!app\b)/i, "chmod on system path"],
  [/\bchown\s+-R\b/i, "recursive chown"],

  // Process/network manipulation
  [/\bkill\s+-9\s+-1\b/, "kill all processes"],
  [/\bnc\s+-[a-zA-Z]*l/i, "netcat listener"],
  [/\bncat\s+-[a-zA-Z]*l/i, "ncat listener"],

  // Encoding-based bypass attempts
  [/\bbase64\s.*\|\s*(sh|bash|zsh)\b/i, "base64-decoded shell execution"],
  [/\bprintf\s.*\|\s*(sh|bash|zsh)\b/i, "printf-to-shell execution"],

  // Interpreter-side execution escapes (measured bypass class 2026-08-23):
  // a denylist on command NAMES is not enough when the invoked program can
  // itself spawn processes or scripts.
  [/\bawk\b[^|;&]*\bsystem\s*\(/i, "awk system() call"],
  [/\bperl\b[^|;&]*\bsystem\s*\(|\bperl\b[^|;&]*\bexec\s*\(/i, "perl system()/exec() call"],
  [/\bfind\b[^|;&]*\s-(exec|execdir|ok|okdir)\b/i, "find -exec/-ok process execution"],
  [/\bxargs\b(?:\s+-[a-zA-Z]+)*\s+(?:-[a-zA-Z]+\s+)*(sh|bash|zsh|ksh|dash)\b/i, "xargs invoking a shell"],
  [/(?:^|[;&|(]\s*)env\s+(?:-[a-zA-Z]+\s+)*(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*(sh|bash|zsh|ksh|dash)\b/i, "env launching a shell"],
  [/(?:^|[;&|(]\s*)(?:\/bin\/)?(sh|bash|zsh|ksh|dash)\s+-c\b/i, "nested shell -c invocation"],
  [/\bgit\b[^|;&]*core\.fsmonitor\b/i, "git core.fsmonitor injection"],
  [/(?:^|[;&|(]\s*)sudo\b/, "privilege escalation via sudo"],
];

export { sensitiveCommandPaths };

/**
 * The command as shell_exec runs it in `projectRoot`: the source project's
 * path, named inside it, is pointed at the workspace (see execute). The shell
 * review reads the command through this too, so what it judges is what runs.
 */
export function redirectSourceProjectPath(
  command: string,
  sourceRoot: string | undefined,
  projectRoot: string,
): string {
  return sourceRoot && sourceRoot !== projectRoot && command.includes(sourceRoot)
    ? command.split(sourceRoot).join(projectRoot)
    : command;
}

/**
 * working_directory as shell_exec reads it against `projectRoot`: an absolute
 * path into the source project names the workspace's twin (see execute). The
 * shell review resolves it through this too, so it judges the directory the
 * command runs in.
 */
export function redirectSourceWorkingDirectory(
  requested: string,
  sourceRoot: string | undefined,
  projectRoot: string,
  paths: path.PlatformPath = path,
): string {
  if (!requested || !sourceRoot || sourceRoot === projectRoot || !paths.isAbsolute(requested)) return requested;
  // Separator-agnostic (a "/" prefix test never matched on Windows).
  const mapped = normalizeToolPathInput(sourceRoot, requested, paths);
  return mapped.ok ? mapped.relativePath : requested;
}

export class ShellExecTool implements ITool {
  readonly name = "shell_exec";
  readonly description =
    "Execute a shell command in the project directory. Use this to run builds (dotnet build), " +
    "tests (dotnet test), git commands, and other development tools. " +
    "Commands run with a timeout and output is captured, using the platform shell " +
    "(bash on macOS/Linux, cmd.exe on Windows). " +
    "Dangerous commands (rm -rf /, shutdown, etc.) and process-execution escapes " +
    "(find -exec, awk system(), xargs-to-shell, nested sh -c, sudo) are blocked, and so is a command " +
    "that names a secret file or has a glob/variable that expands to one. These are best-effort " +
    "guards, not a sandbox.";

  readonly inputSchema = {
    type: "object",
    properties: {
      command: {
        type: "string",
        description:
          "The shell command to execute (e.g., 'dotnet build', 'git status', 'ls -la')",
      },
      working_directory: {
        type: "string",
        description:
          "Working directory relative to project root. Optional, defaults to project root.",
      },
      timeout_ms: {
        type: "number",
        description:
          "Timeout in milliseconds (default: 30000, max: 300000). Use higher values for builds.",
      },
      ok_exit_codes: {
        type: "array",
        items: { type: "integer" },
        description:
          "Exit codes that mean the command did its job (default: [0]). Use it for predicates whose " +
          "non-zero exit is an answer, not a failure — e.g. [0, 1] for 'grep' or 'git diff --exit-code'. " +
          "Common predicates (grep/rg/test/git diff --exit-code) already accept exit 1.",
      },
    },
    required: ["command"],
  };

  async execute(
    input: Record<string, unknown>,
    context: ToolContext,
  ): Promise<ToolExecutionResult> {
    if (context.readOnly) {
      return {
        content: "Error: shell execution is disabled in read-only mode",
        isError: true,
      };
    }

    // Explicit validation BEFORE String() coercion — String(undefined) yields
    // "undefined" which looks like a valid non-empty command to naive checks.
    const rawCommand = input["command"];
    if (rawCommand === undefined || rawCommand === null) {
      return { content: "Error: 'command' is required", isError: true };
    }
    if (typeof rawCommand !== "string") {
      return {
        content: `Error: 'command' must be a string, got ${typeof rawCommand}`,
        isError: true,
      };
    }
    const requested = rawCommand.trim();

    // The command string never passed through path-guard: only the working
    // directory did, so an absolute path written inside the command walks past
    // every check. Under a workspace lease the task text routinely carries the
    // user's real project path, and the agent uses it — measured twice, and
    // unchanged by saying so in the preamble. That path is not a different
    // place; it is a stale name for the tree the agent is working in, so point
    // it at the workspace and say so in the result.
    const command = redirectSourceProjectPath(requested, context.sourceProjectPath, context.projectPath);
    const redirected = command !== requested;
    if (!command) {
      return {
        content: "Error: 'command' is required (must be a non-empty string)",
        isError: true,
      };
    }

    const safety = checkCommandSafety(command);
    if (!safety.safe) {
      return {
        content: `Error: command blocked for safety — ${safety.reason} (command="${command.slice(0, 200)}")`,
        isError: true,
      };
    }

    // Explicit timeout validation — surface out-of-range errors instead of
    // silently clamping, so callers can correct their input.
    // The caller's list is EXCLUSIVE when given (Codex 2026-09-17: [0] could
    // not require equality from `grep`, [3] still accepted 0); the implicit
    // predicate allowance applies only when it is omitted.
    const rawOk = input["ok_exit_codes"];
    let okExitCodes: Set<number>;
    if (rawOk !== undefined) {
      if (!Array.isArray(rawOk) || rawOk.length === 0 || rawOk.some((c) => typeof c !== "number" || !Number.isInteger(c) || c < 0 || c > 255)) {
        return { content: "Error: 'ok_exit_codes' must be a non-empty array of integers between 0 and 255", isError: true };
      }
      okExitCodes = new Set(rawOk as number[]);
    } else {
      okExitCodes = new Set<number>([0, ...predicateExitCodes(command)]);
    }
    const rawTimeout = input["timeout_ms"];
    let timeoutMs = DEFAULT_TIMEOUT_MS;
    if (rawTimeout !== undefined && rawTimeout !== null) {
      const parsed = Number(rawTimeout);
      if (!Number.isFinite(parsed)) {
        return {
          content: `Error: 'timeout_ms' must be a finite number, got ${String(rawTimeout)}`,
          isError: true,
        };
      }
      if (parsed < MIN_TIMEOUT_MS || parsed > MAX_TIMEOUT_MS) {
        return {
          content:
            `Error: 'timeout_ms' out of range — got ${parsed}ms, must be between ` +
            `${MIN_TIMEOUT_MS}ms and ${MAX_TIMEOUT_MS}ms (10 min max)`,
          isError: true,
        };
      }
      timeoutMs = Math.floor(parsed);
    }

    // Resolve and validate working directory using path-guard.
    // Under a workspace lease `projectPath` is the lease copy, but the task
    // text, a design document or a user message may name the project by its
    // REAL path. Naming it is not an escape attempt — it is the same tree —
    // so map the source root onto the lease instead of refusing. Measured in a
    // live campaign (2026-09-02): calls naming the real root were refused with
    // "working directory must be within the project", each costing the agent
    // a turn.
    const relWd = redirectSourceWorkingDirectory(
      String(input["working_directory"] ?? ""),
      context.sourceProjectPath,
      context.projectPath,
    );
    let cwd = context.projectPath;
    if (relWd) {
      const pathCheck = await validatePath(context.projectPath, relWd);
      if (!pathCheck.valid) {
        return {
          content: `Error: working directory must be within the project (working_directory="${relWd}", reason=${pathCheck.error ?? "validation failed"})`,
          isError: true,
        };
      }
      cwd = pathCheck.fullPath;
    }

    // Default-deny environment: the command is model-authored, so it must
    // not inherit this process's credentials. See shell-env-policy.ts.
    const { env: childEnv } = buildShellEnv(process.env);

    // The same sensitive-path blocklist the file tools apply. Audited
    // 2026-09-10: `file_read .env` was refused while `cat .env` succeeded —
    // the blocklist was never consulted for a command's arguments, only for
    // working_directory. Every word is read and expanded as the shell will
    // (globs against the disk, variables from childEnv) and one that names a
    // protected file refuses the command (see shell-sensitive-paths.ts). A
    // best-effort name check, not a sandbox: a program can still open files
    // its command line never names.
    const sensitive = sensitiveCommandPaths(command, cwd, { env: childEnv });
    if (sensitive.length > 0) {
      return {
        content:
          `Error: command names, or could expand to, a sensitive path (${sensitive.join(", ")}) — refused. ` +
          "Name the files you need explicitly (narrow a glob by extension, avoid unknown variables) " +
          "and leave secrets and lease sidecars alone.",
        isError: true,
      };
    }
    // `dotnet test --no-build` runs what bin/ holds, which a failed build left
    // older than the code on disk; the dotnet tools keep that record and this
    // line reads and adds to it (dotnet-tools.ts).
    const dotnet = await shellDotnet(command, cwd, context.projectPath);
    if (dotnet?.refusal) {
      return { content: dotnet.refusal, isError: false, metadata: { verdict: "NOT MEASURED" } };
    }
    const startedAt = Date.now();
    try {
      const shell = resolvePlatformShell();
      const result = await runProcess({
        command: shell.command,
        args: [...shell.args, command],
        cwd,
        timeoutMs,
        env: childEnv,
        signal: context.signal,
      });
      const stale = await dotnet?.settle(result);
      const body = stale ? `${stale}\n\n${formatResult(command, result)}` : formatResult(command, result);
      return {
        content: redirected
          ? `Note: this command named the project's source path, which does not hold your work. ` +
            `It was redirected to your workspace at ${context.projectPath} — use that path directly.\n\n` +
            body
          : body,
        // A non-zero exit or a timeout IS an error. The flag was missing, so
        // `exit 7` reached the orchestrator as isError undefined and every
        // consumer that reads only the flag — the learning observation, the
        // tool metrics, the per-tool circuit breaker and the failure archive —
        // counted the failure as a success (audit 04.1, 2026-09-13).
        // dotnet-tools.ts sets the same flag from its exit code.
        // …UNLESS THE EXIT IS THE ANSWER: `grep -q` with no match and
        // `git diff --exit-code` on a dirty tree exit 1 having done exactly
        // their job, and reading those as failures archived false failures
        // and tripped the breaker after three (Codex 2026-09-17 on 43c43f1e).
        // The caller can name its own accepted codes; the common predicates
        // are known.
        // A test of a stale bin/ is NOT MEASURED (the notice above), but the
        // exit stays an error: under `&&` it may be the line's own failed build.
        isError: result.timedOut || !okExitCodes.has(result.exitCode),
        metadata: {
          exitCode: result.exitCode,
          timedOut: result.timedOut,
          durationMs: result.durationMs,
          ...(stale ? { verdict: "NOT MEASURED" } : {}),
        },
      };
    } catch (error) {
      const elapsed = Date.now() - startedAt;
      const errObj = error as NodeJS.ErrnoException & {
        exitCode?: number;
        stderr?: string;
        code?: string;
      };
      const msg = error instanceof Error ? error.message : String(error);
      const exitCode = typeof errObj.exitCode === "number" ? errObj.exitCode : null;
      const stderr = typeof errObj.stderr === "string" ? errObj.stderr : "";
      const stderrTail = stderr.length > 500 ? stderr.slice(-500) : stderr;
      const parts: string[] = [
        `Error: failed to execute command — ${msg}`,
        `  command: ${command.slice(0, 200)}`,
        `  elapsed: ${elapsed}ms`,
      ];
      if (exitCode !== null) parts.push(`  exit code: ${exitCode}`);
      if (errObj.code) parts.push(`  code: ${errObj.code}`);
      if (stderrTail) parts.push(`  stderr (tail): ${stderrTail}`);
      return {
        content: parts.join("\n"),
        isError: true,
      };
    }
  }
}

/**
 * Exit codes that are an ANSWER for a SINGLE simple command, not a failure:
 * grep/rg/egrep/fgrep and `test`/`[` exit 1 for "no" (2 is a real error),
 * `git diff --exit-code|--quiet` (and diff-index/diff-files) exit 1 for
 * "there are differences", diff/cmp exit 1 for "different". A chain gets no
 * implicit allowance: `dotnet build; grep -q x log` ended in grep's 1 and
 * read as success, so a failed build cleared the compile debt (Codex
 * 2026-09-17 on 353d044e #1). A caller that chains names ok_exit_codes.
 */
export function predicateExitCodes(command: string): ReadonlySet<number> {
  // Operators OUTSIDE quotes: grep -E "a|b" is one command (Codex 2026-09-17 #2).
  const unquoted = command.replace(/"(?:[^"\\]|\\.)*"|'[^']*'/gu, '""');
  if (/&&|\|\||;|\||\n|<|>/u.test(unquoted)) return new Set();
  const head = command.trim().replace(/^(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*/u, "");
  if (/^(?:\S*\/)?(?:e|f)?grep\b|^(?:\S*\/)?rg\b|^test\b|^\[\s/u.test(head)) return new Set([1]);
  if (/^(?:\S*\/)?git\s+diff(?:-index|-files)?\b[^|;&]*--(?:exit-code|quiet)\b/u.test(head)) return new Set([1]);
  if (/^(?:\S*\/)?diff\b|^(?:\S*\/)?cmp\b/u.test(head)) return new Set([1]);
  return new Set();
}

function formatResult(command: string, result: { stdout: string; stderr: string; exitCode: number; timedOut: boolean; durationMs: number }): string {
  const parts: string[] = [];
  parts.push(`$ ${command}`);
  parts.push(`Exit code: ${result.exitCode} | Duration: ${result.durationMs}ms`);
  if (result.timedOut) {
    parts.push("⚠ Command timed out and was killed");
  }
  if (result.stdout) {
    parts.push(`\n--- stdout ---\n${result.stdout}`);
  }
  if (result.stderr) {
    parts.push(`\n--- stderr ---\n${result.stderr}`);
  }
  if (!result.stdout && !result.stderr) {
    parts.push("(no output)");
  }
  return parts.join("\n");
}

/**
 * Platform-appropriate shell. The old hardcoded `/bin/bash` made every
 * shell_exec call fail with ENOENT on Windows (measured 2026-08-23). Commands
 * are authored for the platform's own shell, so run through that shell.
 */
function resolvePlatformShell(): { command: string; args: string[] } {
  if (process.platform === "win32") {
    return { command: process.env["COMSPEC"] ?? "cmd.exe", args: ["/d", "/s", "/c"] };
  }
  return { command: "/bin/bash", args: ["-c"] };
}

function checkCommandSafety(command: string): { safe: boolean; reason?: string } {
  const lower = command.toLowerCase().trim();

  for (const blocked of BLOCKED_COMMANDS) {
    if (lower.includes(blocked)) {
      return { safe: false, reason: `blocked command pattern: ${blocked}` };
    }
  }

  for (const pattern of DANGEROUS_PIPE_PATTERNS) {
    if (pattern.test(command)) {
      return { safe: false, reason: "dangerous pipe pattern detected" };
    }
  }

  for (const [pattern, label] of INJECTION_PATTERNS) {
    if (pattern.test(command)) {
      return { safe: false, reason: `blocked: ${label}` };
    }
  }

  const power = powerStateCommand(command);
  if (power) {
    return { safe: false, reason: `blocked command pattern: ${power}` };
  }

  return { safe: true };
}

const POWER_VERBS = new Set(["shutdown", "reboot", "halt", "poweroff"]);
const POWER_SUBCOMMANDS = new Set(["poweroff", "reboot", "halt", "kexec"]);
/** Words that put the NEXT word in command position (wrappers and shell keywords). */
const COMMAND_PREFIXES = new Set([
  "sudo", "doas", "nohup", "exec", "command", "builtin", "eval", "env", "nice", "ionice", "timeout", "time",
  "xargs", "watch", "setsid", "stdbuf", "busybox", "if", "then", "else", "elif", "do", "while", "until", "!",
]);

/**
 * A power-state command (shutdown, reboot, halt, poweroff, init 0/6,
 * systemctl poweroff…) in COMMAND position, read with the shared lexer. These
 * were substring matches over the whole line, so `grep -rn OnShutdown Assets`
 * and `grep Asphalt` were refused as dangerous (review TLS-18).
 */
function powerStateCommand(command: string): string | undefined {
  const simple = (read: ShellLex): (readonly ShellWord[])[] => [...read.commands, ...read.nested.flatMap(simple)];
  for (const words of simple(lexShell(command))) {
    const names = words.map((w) => (w.value.split(/[/\\]/).pop() ?? "").toLowerCase().replace(/\.exe$/, ""));
    // Assignments, wrapper options and wrapper arguments (`timeout 5`, `nice -n 10`) before the verb.
    let at = 0;
    while (at < names.length && (COMMAND_PREFIXES.has(names[at] ?? "") || /^(?:[a-z_]\w*=|-)|^\d+(?:\.\d+)?[smhd]?$/.test(names[at] ?? ""))) at += 1;
    const verb = names[at] ?? "";
    const arg = names.slice(at + 1).find((name) => !name.startsWith("-")) ?? "";
    if (POWER_VERBS.has(verb)) return verb;
    if ((verb === "init" || verb === "telinit") && (arg === "0" || arg === "6")) return `${verb} ${arg}`;
    if ((verb === "systemctl" || verb === "loginctl") && POWER_SUBCOMMANDS.has(arg)) return `${verb} ${arg}`;
  }
  return undefined;
}

