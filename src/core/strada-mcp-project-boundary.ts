/**
 * The boundary of a run's project for Unity tools: how two spellings of a path
 * compare, and what happens to a projectPath argument that leaves the project.
 */

import { existsSync, realpathSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import type { ToolContext } from "../agents/tools/tool.interface.js";
import { isAtOrInside } from "../common/path-containment.js";

/**
 * The path as the filesystem knows it: symlinks in every EXISTING ancestor
 * resolved, the non-existent remainder appended, and on a case-insensitive
 * platform folded to one case for comparison.
 *
 * Codex review 2026-09-07: containment was lexical, so a symlink inside the
 * lease pointing at the real checkout (lease copies preserve symlinks)
 * passed the guard and ran the Editor against the real tree while the note
 * claimed the lease; and on Windows `C:\GAME` was refused as a stranger to
 * `C:\Game`.
 */
export function canonicalPath(path: string): string {
  const absolute = resolve(path);
  let existing = absolute;
  let remainder = "";
  while (!existsSync(existing)) {
    const parent = dirname(existing);
    if (parent === existing) break;
    remainder = join(existing.slice(parent.length), remainder);
    existing = parent;
  }
  let canonical: string;
  try {
    canonical = realpathSync.native(existing);
  } catch {
    canonical = existing;
  }
  return remainder === "" ? canonical : join(canonical, remainder);
}

/** The canonical path folded for comparison on case-insensitive platforms. */
export function pathKey(path: string, platform: NodeJS.Platform = process.platform): string {
  const canonical = canonicalPath(path);
  return platform === "win32" || platform === "darwin" ? canonical.toLowerCase() : canonical;
}

function within(path: string, root: string): boolean {
  return isAtOrInside(pathKey(root), pathKey(path));
}

/**
 * A `projectPath` argument that points outside this run's project.
 *
 * Three Strada.MCP tools accept an explicit projectPath and honour it over the
 * context's, adding only a note. Measured in a live campaign: a sub-agent
 * refused by the path guard for reading the real checkout passed that checkout
 * as projectPath to a Unity verification tool. The capture ran against a tree
 * WITHOUT the run's edits, wrote its output into the real project (which then
 * conflicted with the lease at commit), and the result claimed success for the
 * real project path — verification of the wrong tree, reported as resolution.
 * The file tools' sandbox has to bind the Unity tools too.
 *
 * The real checkout is a special case: the run works in a leased copy of
 * exactly that tree, so the call the agent meant is the same call against the
 * lease. The same refusal was answered again and again in one run with the
 * same argument, each time a verification turn spent on a sentence. The real
 * checkout is therefore REDIRECTED to the lease and the result says so; any
 * other tree is still refused.
 */
export function projectPathEscape(
  input: Record<string, unknown>,
  context: Pick<ToolContext, "projectPath" | "sourceProjectPath">,
): { redirect: string; note: string } | { refuse: string } | undefined {
  const requested = typeof input["projectPath"] === "string" ? input["projectPath"].trim() : "";
  if (requested === "" || !context.projectPath) return undefined;
  const target = canonicalPath(requested);
  const own = resolve(context.projectPath);
  if (within(target, own)) return undefined;
  const refuse = (why: string): { refuse: string } => ({
    refuse:
      `projectPath ${requested} is outside this run's project (${context.projectPath}). ${why} ` +
      "Unity tools run only against the project this run was given. " +
      "Omit projectPath — the run's own project is the default.",
  });
  const real = context.sourceProjectPath ? canonicalPath(context.sourceProjectPath) : undefined;
  if (real === undefined || !within(target, real)) return refuse("");
  const redirect = target.length === real.length ? own : join(own, target.slice(real.length));
  if (!within(redirect, own)) {
    return refuse(`(that path is the real checkout, but its twin in the lease, ${redirect}, resolves outside the lease through a link.)`);
  }
  return {
    redirect,
    note:
      `[projectPath ${requested} is the real checkout; this run works in a leased copy of it, so the call ` +
      `ran against ${redirect} — the tree WITH this run's edits. Omit projectPath: the run's own project ` +
      "is the default.]",
  };
}
