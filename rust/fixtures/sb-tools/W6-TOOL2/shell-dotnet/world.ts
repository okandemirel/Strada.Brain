// One recorded case: a folder built from `files`, the calls of `steps` on the three tools in
// order, and what each answered, what the stand-in tools were started with and what is left on
// disk. `$T` stands for the project, `$B` for the folder it lies in.
import {
  chmodSync, copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync,
  readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { ShellExecTool } from "../../../../../src/agents/tools/shell-exec.js";
import { DotnetBuildTool, DotnetTestTool } from "../../../../../src/agents/tools/dotnet-tools.js";

/** The clock of every recording. */
export const NOW = 1_700_000_000_000;

/** A file, a folder (`dir`), or a link to `link`; `path` is read from `$T`. */
export type Entry = { path: string; text?: string; dir?: true; link?: string };
/** What the stand-in does for one key: `build`, `test`, `nobuild` (any run with --no-build). */
export type Plan = { out?: string; err?: string; code?: number; sleep?: true; trx?: Entry[] };
export interface Step {
  tool: "shell_exec" | "dotnet_build" | "dotnet_test";
  input: Record<string, unknown>;
  context?: { readOnly?: boolean; projectPath?: string; sourceProjectPath?: string; aborted?: true };
  /** Replaces the plan from this step on. */
  plan?: Record<string, Plan>;
}
export interface Scenario {
  files?: Entry[];
  /** Added to the environment of the process. */
  env?: Record<string, string>;
  plan?: Record<string, Plan>;
  steps: Step[];
}

const HERE = dirname(fileURLToPath(import.meta.url));
const FAKE = join(HERE, "fake-dotnet.sh");

// A program started by a bare name is an `.exe` on Windows, so the stand-in is compiled.
let exe: string | undefined;
const fakeExe = (): string => {
  if (exe === undefined) {
    const built = join(tmpdir(), `w6t2-fake-${process.pid}.exe`);
    execFileSync("rustc", ["--edition", "2021", join(HERE, "fake-dotnet.rs"), "-o", built]);
    exe = built;
  }
  return exe;
};

const toolFor = (name: string): any =>
  name === "shell_exec" ? new ShellExecTool() : name === "dotnet_build" ? new DotnetBuildTool() : new DotnetTestTool();

const build = (root: string, entries: Entry[], here: (s: string) => string) => {
  for (const entry of entries) {
    const at = join(root, entry.path);
    mkdirSync(dirname(at), { recursive: true });
    if (entry.dir) mkdirSync(at, { recursive: true });
    else if (entry.link !== undefined) symlinkSync(here(entry.link), at);
    else writeFileSync(at, here(entry.text ?? ""));
  }
};

const setPlan = (bin: string, plan: Record<string, Plan>, here: (s: string) => string) => {
  const dir = join(bin, "plan");
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  for (const [key, run] of Object.entries(plan)) {
    if (run.out !== undefined) writeFileSync(join(dir, `${key}.out`), here(run.out));
    if (run.err !== undefined) writeFileSync(join(dir, `${key}.err`), here(run.err));
    if (run.code !== undefined) writeFileSync(join(dir, `${key}.code`), String(run.code));
    if (run.sleep) writeFileSync(join(dir, `${key}.sleep`), "");
    if (run.trx) {
      mkdirSync(join(dir, `${key}.trx`));
      build(join(dir, `${key}.trx`), run.trx, here);
    }
  }
};

/** Every path under `dir`, in code-unit order, with what a file holds. */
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

const walk = (value: unknown, text: (s: string) => string): any => {
  if (typeof value === "string") return text(value);
  if (Array.isArray(value)) return value.map((v) => walk(v, text));
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, walk(v, text)]));
  }
  return value;
};

export async function run(scenario: Scenario): Promise<unknown> {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "w6t2-")));
  const root = join(base, "project");
  const bin = join(base, "bin");
  for (const dir of ["project", "bin", "home", "tmp"]) mkdirSync(join(base, dir));
  const here = (s: string) => s.replaceAll("$T", root).replaceAll("$B", base);
  // Inner folders first.
  const mask = (s: string) =>
    s.replaceAll(process.env["ComSpec"] ?? "$COMSPEC", "$COMSPEC").replaceAll(root, "$T").replaceAll(base, "$B").replace(/strada-dotnet-test-[A-Za-z0-9]{6}/g, "strada-dotnet-test-******");
  const windows = process.platform === "win32";
  for (const tool of ["dotnet", "git"]) {
    if (windows) {
      copyFileSync(fakeExe(), join(bin, `${tool}.exe`));
      continue;
    }
    copyFileSync(FAKE, join(bin, tool));
    chmodSync(join(bin, tool), 0o755);
  }
  const saved = { ...process.env };
  // `process.env` takes a name in any case; its copy does not.
  const system = process.env["SystemRoot"];
  const comspec = process.env["ComSpec"];
  const clock = Date.now;
  try {
    for (const key of Object.keys(process.env)) delete process.env[key];
    Object.assign(process.env, {
      PATH: `${bin}:/usr/bin:/bin`, HOME: join(base, "home"), TMPDIR: join(base, "tmp"), LANG: "en_US.UTF-8", TZ: "UTC",
      ...(windows
        ? {
            PATH: `${bin};${system}\\System32`, TEMP: join(base, "tmp"), TMP: join(base, "tmp"),
            USERPROFILE: join(base, "home"), SystemRoot: system, ComSpec: comspec,
            PATHEXT: ".COM;.EXE;.BAT;.CMD",
          }
        : {}),
      ...walk(scenario.env ?? {}, here),
    });
    Date.now = () => NOW;
    build(root, scenario.files ?? [], here);
    setPlan(bin, scenario.plan ?? {}, here);
    const results: unknown[] = [];
    for (const step of scenario.steps) {
      if (step.plan) setPlan(bin, step.plan, here);
      const context = walk(step.context ?? {}, here);
      const projectPath = context.projectPath ?? root;
      mkdirSync(projectPath, { recursive: true });
      try {
        const result = await toolFor(step.tool).execute(walk(step.input, here), {
          projectPath,
          workingDirectory: projectPath,
          readOnly: context.readOnly ?? false,
          ...(context.sourceProjectPath === undefined ? {} : { sourceProjectPath: context.sourceProjectPath }),
          ...(context.aborted ? { signal: AbortSignal.abort() } : {}),
        });
        results.push(JSON.parse(JSON.stringify(result)));
      } catch (error: any) {
        results.push({ thrown: { name: String(error?.name), message: String(error?.message) } });
      }
    }
    const log = join(bin, "calls.log");
    const calls = existsSync(log) ? readFileSync(log, "utf8").split("\n").filter(Boolean) : [];
    return walk({ results, calls, tree: tree(root), tmp: tree(join(base, "tmp")) }, mask);
  } finally {
    Date.now = clock;
    for (const key of Object.keys(process.env)) delete process.env[key];
    Object.assign(process.env, saved);
    rmSync(base, { recursive: true, force: true });
  }
}

/** What the model is told of each tool. */
export function describe(name: string): unknown {
  const tool = toolFor(name);
  return { name: tool.name, description: tool.description, inputSchema: tool.inputSchema };
}
