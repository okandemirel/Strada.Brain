/**
 * The judge of a write a chat request makes (ADR-017): deterministic, no model.
 *
 * It approves what can be undone or adds nothing risky, and finds what cannot
 * be undone or reaches outside. A finding of a kind that can be earned is
 * approved without asking once enough yes answers stand behind it; the rest
 * are asked about.
 *
 * What counts as a kept copy:
 *  - in a leased run, the lease: the project is written when the lease commits,
 *    and the change review then holds the previous bytes of what it replaces
 *    or deletes;
 *  - otherwise git (the working bytes are the ones committed at HEAD), or the
 *    task's own content (it wrote the file and nobody has touched it since).
 * Anything that cannot be shown to be one of these is not kept.
 */

import { createHash } from "node:crypto";
import { readFile, realpath, stat } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { isAtOrInside, isStrictlyInside } from "../common/path-containment.js";
import { runProcess } from "../utils/process-runner.js";
import { historyShellCommand } from "../security/dm-policy.js";
import { buildShellEnv, GIT_ENV_NAMES } from "./tools/shell-env-policy.js";

// ─── Limits ───────────────────────────────────────────────────────────────────

/** Existing files one task may change or delete before it is asked about. A yes covers as many again. */
export const BULK_CHANGED_FILES = 50;
/** Existing files one task may delete before it is asked about. A yes covers as many again. */
export const BULK_DELETED_FILES = 15;
/** Yes answers in a row, in tasks that completed, before a kind is approved without asking. */
export const TRUST_SMALL_AFTER = 3;
/** Yes answers in a row before the larger size is approved without asking. */
export const TRUST_LARGE_AFTER = 10;

export type TrustKind = "unkept-delete" | "unkept-overwrite" | "large-change";
/** Never earned: these are asked about every time. */
export type AlwaysAskedKind = "push" | "history" | "outward" | "directory-delete" | "outside-project" | "unrecognised";

/** Files per task each earned level covers. */
export const TRUST_SIZES: Record<TrustKind, { small: TrustSize; large: TrustSize }> = {
  "unkept-delete": { small: { files: 3, deleted: 3 }, large: { files: 10, deleted: 10 } },
  "unkept-overwrite": { small: { files: 5, deleted: 0 }, large: { files: 20, deleted: 0 } },
  "large-change": { small: { files: 150, deleted: 40 }, large: { files: 400, deleted: 120 } },
};

export interface TrustSize {
  readonly files: number;
  readonly deleted: number;
}

export function isTrustKind(kind: string): kind is TrustKind {
  return Object.hasOwn(TRUST_SIZES, kind);
}

// ─── What is judged ───────────────────────────────────────────────────────────

/** What a task (with its retries, nodes and sub-agents) has written so far. */
export interface Ledger {
  /** Existing files changed or deleted, project-relative. */
  changed: string[];
  deleted: string[];
  /** Files that were not there before the task wrote them. */
  created: string[];
  /** Content the task wholly owns, by path: the hash it left there. */
  own: Record<string, string>;
  /** Large-change questions answered yes. */
  windows: number;
  /** Files already approved by trust, per kind. */
  trusted: Partial<Record<TrustKind, number>>;
}

export const emptyLedger = (): Ledger => ({ changed: [], deleted: [], created: [], own: {}, windows: 0, trusted: {} });

export interface Operation {
  readonly tool: string;
  readonly input: Record<string, unknown>;
}

export interface JudgeContext {
  /** Where the run writes: the lease, or the project itself. */
  readonly root: string;
  /** The real project. */
  readonly sourceRoot: string;
}

export interface Finding {
  readonly kind: TrustKind | AlwaysAskedKind;
  readonly reason: string;
  readonly paths: readonly string[];
}

export interface Judged {
  readonly findings: Finding[];
  readonly changed: string[];
  readonly deleted: string[];
  readonly created: string[];
  /** Files whose content is the task's own once the call has succeeded. */
  readonly owned: { readonly path: string; readonly file: string }[];
  /** The task's totals with this call, for the large-change limit. */
  readonly totals: TrustSize;
}

/** Tools that only read or add, or whose effect git or the vault keeps. */
const ADDS_ONLY = new Set([
  // Registered as writers; the file they name is only read.
  "rag_index",
  "code_quality",
  "git_commit",
  "vault_init",
  "vault_sync",
  "obsidian_append",
  "strada_create_module",
  "strada_create_component",
  "strada_create_mediator",
  "strada_create_system",
  "strada_create_service",
  "strada_create_controller",
  "strada_create_model",
  "strada_scaffold",
]);

/** Write tools whose names say what they touch: no readable target means a new thing. */
const KNOWN_WRITERS = /^(?:unity|strada|dotnet)_|^(?:switch_personality|create_personality|create_skill)$/;
/** Browser actions that can submit to a site somebody else runs. */
const BROWSER_ACTS = new Set(["click", "type", "fill", "select", "evaluate"]);

const PATH_FIELDS = ["path", "file_path", "filePath", "assetPath", "target", "targetPath", "destination", "old_path", "new_path"];
const REMOVES = /(?:^|_)(?:delete|remove|destroy|clear|purge)(?:_|$)/i;
const REACHES_OUT = /(?:^|_)(?:push|publish|deploy|reset|revert)(?:_|$)/i;

const text = (value: unknown): string => (typeof value === "string" ? value.trim() : "");

/** The real path of a file that may not exist yet. */
async function realTarget(path: string): Promise<string> {
  try {
    return await realpath(path);
  } catch {
    const parent = dirname(path);
    return parent === path ? path : join(await realTarget(parent), basename(path));
  }
}

/**
 * `target` is a GameObject's place in the scene in some tools
 * ("/Canvas/PlayButton") and a file in others. It is read as a file when one is
 * there, or when it is named like one.
 */
async function namesAFile(root: string, raw: string): Promise<boolean> {
  return /\.[A-Za-z][A-Za-z0-9]{0,11}$/.test(raw) || (await stat(resolve(root, raw)).catch(() => undefined)) !== undefined;
}

async function contentHash(file: string): Promise<string | undefined> {
  try {
    return createHash("sha256").update(await readFile(file)).digest("hex");
  } catch {
    return undefined;
  }
}

/** Whether git holds these exact bytes at HEAD. No repository, or any doubt, is no. */
async function gitKeeps(file: string): Promise<boolean> {
  const git = async (...args: string[]): Promise<string | undefined> => {
    try {
      const run = await runProcess({
        command: "git",
        args,
        cwd: dirname(file),
        timeoutMs: 10_000,
        env: { ...buildShellEnv(process.env, GIT_ENV_NAMES).env, GIT_TERMINAL_PROMPT: "0" },
      });
      return run.exitCode === 0 ? run.stdout.trim() : undefined;
    } catch {
      return undefined;
    }
  };
  const name = `./${basename(file)}`;
  const committed = await git("rev-parse", "--verify", "--quiet", `HEAD:${name}`);
  return committed !== undefined && committed !== "" && committed === (await git("hash-object", "--", name));
}

interface Roots {
  readonly run: string;
  readonly source: string;
  readonly leased: boolean;
}

interface Target {
  /** Project-relative, the same for every lease of the project. */
  readonly path: string;
  readonly file: string;
}

/** Where a written path lands, or null when that is outside the project. */
async function targetOf(roots: Roots, raw: string): Promise<Target | null> {
  let file = await realTarget(resolve(roots.run, raw));
  // Under a lease the real checkout's path names the lease's twin (path-guard).
  if (roots.leased && isAbsolute(raw) && !isAtOrInside(roots.run, file) && isAtOrInside(roots.source, file)) {
    file = join(roots.run, relative(roots.source, file));
  }
  return isStrictlyInside(roots.run, file) ? { path: relative(roots.run, file).split(sep).join("/"), file } : null;
}

export async function judgeWrite(operations: readonly Operation[], context: JudgeContext, ledger: Ledger): Promise<Judged> {
  const run = await realTarget(resolve(context.root));
  const source = await realTarget(resolve(context.sourceRoot));
  const roots: Roots = { run, source, leased: run !== source };
  const findings: Finding[] = [];
  const changed = new Set<string>();
  const deleted = new Set<string>();
  const created = new Set<string>();
  const owned: Judged["owned"] = [];
  const own = new Map(Object.entries(ledger.own));

  const ask = (kind: Finding["kind"], reason: string, ...paths: string[]): void => {
    findings.push({ kind, reason, paths });
  };

  /** Whether the content at this file can be got back after the call. */
  const isKept = async (target: Target, leased: boolean): Promise<boolean> => {
    if (leased) return true;
    const mine = own.get(target.path);
    return (mine !== undefined && mine === (await contentHash(target.file))) || gitKeeps(target.file);
  };

  /**
   * One existing or new file a call writes over, moves or deletes. `whole`: the
   * call replaces the content, so what is left is the task's own. Returns
   * whether the file's content was kept or new before the call.
   */
  const touch = async (
    raw: string,
    action: "write" | "replace" | "delete",
    against: Roots = roots,
  ): Promise<boolean> => {
    if (raw === "") return true; // the tool refuses a call with no path
    const target = await targetOf(against, raw);
    if (!target) {
      ask("outside-project", `${raw} is outside the project`, raw);
      return false;
    }
    const found = await stat(target.file).catch(() => undefined);
    if (!found) {
      created.add(target.path);
      if (action !== "delete") owned.push(target);
      return true;
    }
    if (found.isDirectory()) {
      if (action === "delete") ask("directory-delete", `deletes the directory ${target.path}`, target.path);
      return action !== "delete";
    }
    const kept = await isKept(target, against.leased);
    if (!ledger.created.includes(target.path)) {
      changed.add(target.path);
      if (action === "delete") deleted.add(target.path);
    }
    if (!kept) {
      const kind = action === "delete" ? "unkept-delete" : "unkept-overwrite";
      ask(kind, `${action === "delete" ? "deletes" : "overwrites"} ${target.path}, which nothing keeps a copy of`, target.path);
    }
    if (action === "replace" || (action === "write" && kept)) owned.push(target);
    return kept;
  };

  /** A file and, under Unity, the .meta that goes with it. */
  const remove = async (raw: string): Promise<boolean> => {
    const kept = await touch(raw, "delete");
    const meta = await targetOf(roots, `${raw}.meta`);
    if (meta && !roots.leased && (await stat(meta.file).catch(() => undefined)) && !(await isKept(meta, false))) {
      ask("unkept-delete", `deletes ${meta.path}, which nothing keeps a copy of`, meta.path);
      return false;
    }
    return kept;
  };

  for (const { tool, input } of operations) {
    if (ADDS_ONLY.has(tool)) continue;
    switch (tool) {
      case "git_push":
        ask("push", "pushes to a remote");
        break;
      case "git_reset":
        ask("history", "resets the repository");
        break;
      case "git_stash": {
        const action = text(input["action"]) || "push";
        if (!["push", "pop", "list"].includes(action)) ask("history", `git stash ${action} discards stashed work`);
        break;
      }
      case "git_branch": {
        const action = text(input["action"]) || "list";
        if (!["list", "create", "checkout"].includes(action)) ask("history", `git branch ${action}`);
        break;
      }
      case "shell_exec": {
        // The local write review has already refused destructive commands.
        const outward = historyShellCommand(text(input["command"]));
        if (outward) ask(outward.kind, `the command runs ${outward.command}`);
        break;
      }
      case "file_delete_directory":
        ask("directory-delete", `deletes the directory ${text(input["path"])}`, text(input["path"]));
        break;
      case "file_delete":
        await remove(text(input["path"]));
        break;
      case "file_write":
        await touch(text(input["path"]), "replace");
        break;
      case "file_edit":
        await touch(text(input["path"]), "write");
        break;
      case "vault_write_note":
        // A note goes to the project itself, never to the lease: no review holds it.
        await touch(text(input["path"]), "replace", { run: source, source, leased: false });
        break;
      case "file_rename": {
        const from = await targetOf(roots, text(input["old_path"]));
        const to = await targetOf(roots, text(input["new_path"]));
        const kept = await remove(text(input["old_path"]));
        const same = from && to && (await stat(from.file).catch(() => undefined))?.ino ===
          (await stat(to.file).catch(() => undefined))?.ino;
        if (!same) await touch(text(input["new_path"]), "write");
        // The moved content is as recoverable under its new name as it was.
        if (kept && to) owned.push(to);
        break;
      }
      case "browser_automation": {
        const action = text(input["action"]);
        if (BROWSER_ACTS.has(action)) ask("outward", `browser ${action} acts on a web page`);
        break;
      }
      default: {
        if (REACHES_OUT.test(tool)) ask("outward", `${tool} may reach outside or rewrite history`);
        let named = false;
        for (const field of PATH_FIELDS) {
          const raw = text(input[field]);
          if (raw === "" || (field === "target" && !(await namesAFile(run, raw)))) continue;
          named = true;
          if (REMOVES.test(tool)) await remove(raw);
          else await touch(raw, "write");
        }
        if (!named && (REMOVES.test(tool) || !KNOWN_WRITERS.test(tool))) {
          ask("unrecognised", `runs ${tool}, and this check cannot read what it changes`);
        }
      }
    }
  }

  const totals = { files: 0, deleted: 0 };
  return againstTotals(
    { findings, changed: [...changed], deleted: [...deleted], created: [...created], owned, totals },
    ledger,
  );
}

/**
 * The large-change limit of a judged call, against these totals. Calls of one
 * task run side by side and judging reads files, so the gate applies this once
 * more to the ledger as it is when the call is booked. Synchronous for that.
 */
export function againstTotals(judged: Judged, ledger: Ledger): Judged {
  const totals = {
    files: new Set([...ledger.changed, ...judged.changed]).size,
    deleted: new Set([...ledger.deleted, ...judged.deleted]).size,
  };
  const windows = 1 + ledger.windows;
  const findings = judged.findings.filter((finding) => finding.kind !== "large-change");
  if (
    judged.changed.length > 0 &&
    (totals.files > BULK_CHANGED_FILES * windows || totals.deleted > BULK_DELETED_FILES * windows)
  ) {
    findings.push({
      kind: "large-change",
      reason: `this task has changed ${totals.files} existing files and deleted ${totals.deleted}`,
      paths: judged.changed,
    });
  }
  return { ...judged, findings, totals };
}

/** Hashes what the call left behind, for the files whose content is now the task's own. */
export async function ownedContent(judged: Judged): Promise<Record<string, string>> {
  const own: Record<string, string> = {};
  for (const { path, file } of judged.owned) {
    const hash = await contentHash(file);
    if (hash !== undefined) own[path] = hash;
  }
  return own;
}

// ─── The verdict ──────────────────────────────────────────────────────────────

export interface Verdict {
  readonly verdict: "approve" | "ask" | "deny";
  readonly reason: string;
  /** Findings earlier yes answers cover. */
  readonly byTrust: Finding[];
  readonly asked: Finding[];
}

export function ruleOn(
  judged: Judged,
  state: { readonly closed?: string; readonly ledger: Ledger },
  streak: (kind: TrustKind) => number,
): Verdict {
  const byTrust: Finding[] = [];
  const asked: Finding[] = [];
  const used: Partial<Record<TrustKind, number>> = { ...state.ledger.trusted };
  for (const finding of judged.findings) {
    const kind = finding.kind;
    const yes = isTrustKind(kind) ? streak(kind) : 0;
    if (!isTrustKind(kind) || yes < TRUST_SMALL_AFTER) {
      asked.push(finding);
      continue;
    }
    const size = TRUST_SIZES[kind][yes >= TRUST_LARGE_AFTER ? "large" : "small"];
    const count = (used[kind] ?? 0) + finding.paths.length;
    const covered = kind === "large-change"
      ? judged.totals.files <= size.files && judged.totals.deleted <= size.deleted
      : count <= size.files;
    if (covered) {
      used[kind] = count;
      byTrust.push(finding);
    } else {
      asked.push(finding);
    }
  }
  const reasons = (list: Finding[]): string => [...new Set(list.map((f) => f.reason))].join("; ");
  if (asked.length === 0) {
    const reason = byTrust.length > 0 ? `covered by earlier yes answers: ${reasons(byTrust)}` : "can be undone or only adds";
    return { verdict: "approve", reason, byTrust, asked };
  }
  if (state.closed !== undefined) {
    return { verdict: "deny", reason: `an earlier question of this task got no yes; ${reasons(asked)}`, byTrust, asked };
  }
  return { verdict: "ask", reason: reasons(asked), byTrust, asked };
}
