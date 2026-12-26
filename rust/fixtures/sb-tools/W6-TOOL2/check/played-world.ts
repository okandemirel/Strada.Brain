// One case on a machine whose processes are played: calls of the shell, dotnet and git tools in
// order, each process answered by the next entry of the case, none started. `$T` stands for the
// project, `$B` for the folder it lies in, `$R` in an answer for the folder of a test run's
// reports.
import childProcess, { type ChildProcess } from "node:child_process";
import { EventEmitter } from "node:events";
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { PassThrough } from "node:stream";

/** A file (`text`, or `hex` for bytes that are no text), a folder or a link. */
export type Entry = { path: string; text?: string; hex?: string; dir?: true; link?: string };
/** What one process does: prints (`out` and `err`, or chunks of bytes), leaves reports, ends. */
export interface Played {
  out?: string;
  err?: string;
  chunks?: string[];
  code?: number;
  signal?: string;
  /** The `error` event in place of an end. */
  error?: { message: string; code: string };
  /** `spawn` itself throws. */
  throws?: { message: string; code: string };
  reports?: Entry[];
}
export interface Step {
  tool: string;
  input: Record<string, unknown>;
  context?: { readOnly?: true; project?: string; source?: string; aborted?: true };
  played?: Played[];
}
export interface Scenario { files?: Entry[]; env?: Record<string, string>; steps: Step[] }

let queue: Played[] = [];
let spawned: unknown[] = [];
let here = (s: string): string => s;

const build = (root: string, entries: readonly Entry[]): void => {
  for (const entry of entries) {
    const at = join(root, entry.path);
    mkdirSync(dirname(at), { recursive: true });
    if (entry.dir) mkdirSync(at, { recursive: true });
    else if (entry.link !== undefined) symlinkSync(here(entry.link), at);
    else writeFileSync(at, entry.hex === undefined ? here(entry.text ?? "") : Buffer.from(entry.hex, "hex"));
  }
};

const failure = (e: { message: string; code: string }): Error => Object.assign(new Error(e.message), { code: e.code });

const spawn = childProcess.spawn;
childProcess.spawn = ((command: string, args: string[], options: any): ChildProcess => {
  // Node refuses a NUL before it starts anything, and says so in its own words.
  if ([command, ...args, options.cwd].some((s) => s.includes("\0"))) return spawn(command, args, options);
  const answer = queue.shift() ?? {};
  spawned.push({
    command, args: args.map((a) => a.toWellFormed()), cwd: options.cwd,
    env: Object.fromEntries(Object.entries(options.env).sort(([a], [b]) => (a < b ? -1 : 1))),
  });
  if (answer.throws) throw failure(answer.throws);
  const child: any = Object.assign(new EventEmitter(), { stdout: new PassThrough(), stderr: new PassThrough(), pid: undefined, kill: () => false });
  const reports = args[args.indexOf("--results-directory") + 1];
  if (answer.reports && args.includes("--results-directory")) build(reports!, answer.reports);
  setImmediate(() => {
    if (answer.error) {
      child.emit("error", failure(answer.error));
      return;
    }
    for (const chunk of answer.chunks ?? []) child.stdout.write(Buffer.from(chunk, "hex"));
    child.stdout.end(here(answer.out ?? ""));
    child.stderr.end(here(answer.err ?? ""));
    let open = 2;
    for (const stream of [child.stdout, child.stderr]) {
      stream.on("end", () => {
        if (--open === 0) child.emit("close", answer.signal ? null : (answer.code ?? 0), answer.signal ?? null);
      });
    }
  });
  return child;
}) as typeof childProcess.spawn;
syncBuiltinESMExports();

const { ShellExecTool } = await import("../../../../../src/agents/tools/shell-exec.js");
const { DotnetBuildTool, DotnetTestTool } = await import("../../../../../src/agents/tools/dotnet-tools.js");
const { gitTools } = await import("../git-report/git-world.js");

const toolFor = (name: string): any =>
  name === "shell_exec" ? new ShellExecTool() : name === "dotnet_build" ? new DotnetBuildTool()
    : name === "dotnet_test" ? new DotnetTestTool() : gitTools[name]!();

const walk = (value: unknown, text: (s: string) => string): any => {
  if (typeof value === "string") return text(value);
  if (Array.isArray(value)) return value.map((v) => walk(v, text));
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, walk(v, text)]));
  }
  return value;
};

const tree = (root: string, under = ""): unknown[] => {
  const out: unknown[] = [];
  for (const name of readdirSync(join(root, under)).sort()) {
    const rel = under ? `${under}/${name}` : name;
    const stat = lstatSync(join(root, rel));
    if (stat.isSymbolicLink()) out.push([rel, "link"]);
    else if (stat.isDirectory()) out.push([rel, "dir"], ...tree(root, rel));
    else out.push([rel, readFileSync(join(root, rel), "utf8")]);
  }
  return out;
};

export async function play(scenario: Scenario): Promise<unknown> {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "w6t2-")));
  const root = join(base, "project");
  mkdirSync(root);
  mkdirSync(join(base, "tmp"));
  here = (s) => s.replaceAll("$T", root).replaceAll("$B", base);
  const mask = (s: string) => s.replaceAll(root, "$T").replaceAll(base, "$B").replace(/strada-dotnet-test-[A-Za-z0-9]{6}/g, "strada-dotnet-test-******");
  const saved = { ...process.env };
  const clock = Date.now;
  try {
    for (const key of Object.keys(process.env)) delete process.env[key];
    Object.assign(process.env, { PATH: "/nowhere", HOME: join(base, "home"), TMPDIR: join(base, "tmp"), ...walk(scenario.env ?? {}, here) });
    Date.now = () => 1_700_000_000_000;
    build(root, scenario.files ?? []);
    const results: unknown[] = [];
    spawned = [];
    for (const step of scenario.steps) {
      queue = [...(step.played ?? [])];
      const project = here(step.context?.project ?? "$T");
      try {
        const result = await toolFor(step.tool).execute(walk(step.input, here), {
          projectPath: project,
          workingDirectory: project,
          readOnly: step.context?.readOnly ?? false,
          ...(step.context?.source === undefined ? {} : { sourceProjectPath: here(step.context.source) }),
          ...(step.context?.aborted ? { signal: AbortSignal.abort() } : {}),
        });
        results.push(JSON.parse(JSON.stringify(result)));
      } catch (error: any) {
        results.push({ thrown: { name: String(error?.name), message: String(error?.message), code: error?.code ?? null } });
      }
      results.push({ left: queue.length });
    }
    if (existsSync(join(base, "home"))) throw new Error("a tool wrote to the home folder");
    return walk(JSON.parse(JSON.stringify({ results, spawned, tree: tree(root), tmp: tree(join(base, "tmp")) })), mask);
  } finally {
    Date.now = clock;
    for (const key of Object.keys(process.env)) delete process.env[key];
    Object.assign(process.env, saved);
    rmSync(base, { recursive: true, force: true });
  }
}
