// One git case: a project folder, a fake `git` first on PATH that logs how it was started and
// prints canned text, one call of one git tool, and what it answered, started and left on disk.
// `$T` stands for the project's folder.
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  GitBranchListTool, GitBranchTool, GitCommitTool, GitDiffTool, GitLogTool, GitPushTool, GitStashTool, GitStatusTool,
} from "../../../../../src/agents/tools/git-tools.js";

export const gitTools: Record<string, () => any> = {
  git_status: () => new GitStatusTool(),
  git_diff: () => new GitDiffTool(),
  git_log: () => new GitLogTool(),
  git_commit: () => new GitCommitTool(),
  git_branch_list: () => new GitBranchListTool(),
  git_branch: () => new GitBranchTool(),
  git_push: () => new GitPushTool(),
  git_stash: () => new GitStashTool(),
};

/** What git answers when started with these leading arguments; each rule answers once. */
export interface Rule { argv: string[]; stdout?: string; stderr?: string; code?: number; always?: boolean }

export interface GitScenario {
  tool: string;
  input: Record<string, unknown>;
  rules?: Rule[];
  files?: { path: string; text: string }[];
  context?: { readOnly?: boolean; aborted?: boolean };
  /** The process's whole environment, but for PATH. */
  env?: Record<string, string>;
  /** No `git` to be found, or a project folder that is not there. */
  noGit?: boolean;
  noProject?: boolean;
}

// The fake itself. It finds its rules beside itself: the tools hand git a filtered environment.
const FAKE = `#!${process.execPath}
const fs = require("node:fs");
const path = require("node:path");
const argv = process.argv.slice(2);
const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => k !== "PATH" && !k.startsWith("__CF")).sort());
fs.appendFileSync(path.join(__dirname, "log.jsonl"), JSON.stringify({ argv, cwd: process.cwd(), env }) + "\\n");
const rules = JSON.parse(fs.readFileSync(path.join(__dirname, "rules.json"), "utf8"));
for (let i = 0; i < rules.length; i++) {
  const rule = rules[i];
  if (!rule.argv.every((part, at) => argv[at] === part)) continue;
  if (!rule.always) {
    try { fs.writeFileSync(path.join(__dirname, "used-" + i), "", { flag: "wx" }); } catch { continue; }
  }
  if (rule.stdout) process.stdout.write(rule.stdout);
  if (rule.stderr) process.stderr.write(rule.stderr);
  process.exitCode = rule.code ?? 0;
  break;
}
`;

const sub = (value: any, from: string, to: string): any => {
  if (typeof value === "string") return value.replaceAll(from, to);
  if (Array.isArray(value)) return value.map((v) => sub(v, from, to));
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, sub(v, from, to)]));
  }
  return value;
};

const tree = (root: string, under = ""): unknown[] => {
  const out: unknown[] = [];
  if (!existsSync(join(root, under))) return out;
  for (const name of readdirSync(join(root, under)).sort()) {
    const rel = under ? `${under}/${name}` : name;
    if (lstatSync(join(root, rel)).isDirectory()) out.push([rel, "dir"], ...tree(root, rel));
    else out.push([rel, readFileSync(join(root, rel), "utf8")]);
  }
  return out;
};

/** The two listings of `git_commit` run side by side; they are logged in the order started. */
const ordered = (calls: any[]) => {
  for (let i = 0; i + 1 < calls.length; i++) {
    if (calls[i].argv[0] === "ls-files" && calls[i + 1].argv.includes("--diff-filter=d")) {
      [calls[i], calls[i + 1]] = [calls[i + 1], calls[i]];
    }
  }
  return calls;
};

export async function runGitScenario(scenario: GitScenario): Promise<unknown> {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "w6t2-")));
  const root = join(base, "project");
  const bin = join(base, "bin");
  mkdirSync(root);
  mkdirSync(bin);
  const saved = { ...process.env };
  try {
    for (const file of scenario.files ?? []) {
      mkdirSync(dirname(join(root, file.path)), { recursive: true });
      writeFileSync(join(root, file.path), file.text.replaceAll("$T", root));
    }
    writeFileSync(join(bin, "rules.json"), JSON.stringify(sub(scenario.rules ?? [], "$T", root)));
    if (!scenario.noGit) {
      writeFileSync(join(bin, "git"), FAKE);
      chmodSync(join(bin, "git"), 0o755);
    }
    for (const name of Object.keys(process.env)) delete process.env[name];
    Object.assign(process.env, scenario.env ?? {}, { PATH: bin });

    const project = scenario.noProject ? join(root, "gone") : root;
    const controller = new AbortController();
    if (scenario.context?.aborted) controller.abort();
    const context = {
      projectPath: project,
      workingDirectory: project,
      readOnly: scenario.context?.readOnly ?? false,
      signal: controller.signal,
    };
    let outcome: Record<string, unknown>;
    try {
      const result = await gitTools[scenario.tool]!().execute(sub(scenario.input, "$T", root), context);
      outcome = { result: sub(result, root, "$T") };
    } catch (error) {
      outcome = { threw: { name: (error as Error).name, message: (error as Error).message.replaceAll(root, "$T") } };
    }
    const log = join(bin, "log.jsonl");
    const calls = existsSync(log) ? readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)) : [];
    return { ...outcome, calls: sub(ordered(calls), root, "$T"), tree: sub(tree(root), root, "$T") };
  } finally {
    for (const name of Object.keys(process.env)) delete process.env[name];
    Object.assign(process.env, saved);
    rmSync(base, { recursive: true, force: true });
  }
}
