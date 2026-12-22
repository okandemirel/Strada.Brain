/**
 * A worktree checks a whole repository out at the lease's path, so for a project
 * below the top the lease is not the project, and every repository-relative path
 * git reports lands one folder too deep. Such a project is leased as a copy.
 */

import { existsSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";

/** Whether the nearest `.git` at or above `projectRoot` belongs to a folder above it. */
export function isBelowRepositoryTop(projectRoot: string): boolean {
  const start = realpathSync.native(projectRoot);
  for (let at = start; ; at = dirname(at)) {
    if (existsSync(join(at, ".git"))) return at !== start;
    if (dirname(at) === at) return false;
  }
}
