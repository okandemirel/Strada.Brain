/**
 * The workspace lease manager a bootstrap stage builds: the background
 * executor's (stage-runtime.ts) and the delegation manager's (stage-agents.ts).
 * Both read the same two settings from the environment:
 *
 * - WORKSPACE_COPY_EXCLUDES: comma-separated directory names a temp-copy lease
 *   leaves out. Unset, DEFAULT_WORKSPACE_COPY_EXCLUDES.
 * - WORKSPACE_LEASE_ROOT: the absolute directory leases are made in. Unset,
 *   the manager's default under os.tmpdir(), which every Strada.Brain on the
 *   machine shares. Under vitest the manager refuses that default, because a
 *   test once salvaged a live daemon's running lease. A test that boots the
 *   real bootstrap (the golden runs) sets this to a folder of its own. Before
 *   this setting existed it could not, and the executor ran with no lease.
 *
 * `codeIndex` is the process's shared code index: a lease that publishes into
 * the project updates it with what it published (lease-code-index.ts).
 *
 * Throws what the manager throws, and on a relative WORKSPACE_LEASE_ROOT,
 * which would resolve against whatever directory the process started in. The
 * caller logs the error and runs without isolation
 * (workspaceLeaseManagerOrNone, which both stages call).
 */

import { isAbsolute } from "node:path";
import type * as winston from "winston";
import { WorkspaceLeaseManager } from "../../agents/multi/workspace-lease-manager.js";
import { registerCheckoutCodeIndex, type PublishedCodeIndex } from "../../agents/multi/lease-code-index.js";
import { workspaceCopyExcludes } from "../../agents/multi/lease-copy-excludes.js";

export function createWorkspaceLeaseManager(
  projectRoot: string,
  env: NodeJS.ProcessEnv = process.env,
  codeIndex?: PublishedCodeIndex,
): WorkspaceLeaseManager {
  const additionalExcludes = workspaceCopyExcludes(env);
  const leaseRoot = env["WORKSPACE_LEASE_ROOT"]?.trim() || undefined;
  if (leaseRoot !== undefined && !isAbsolute(leaseRoot)) {
    throw new Error(`WORKSPACE_LEASE_ROOT must be an absolute path, got "${leaseRoot}"`);
  }
  return new WorkspaceLeaseManager({
    projectRoot,
    additionalExcludes,
    ...(leaseRoot ? { leaseRoot } : {}),
    ...(codeIndex ? { codeIndex } : {}),
  });
}

/**
 * The stage's lease manager, or undefined when it cannot be made: the error is
 * logged under `disabledMessage`, and the stage's runs work without isolation.
 */
export function workspaceLeaseManagerOrNone(
  projectRoot: string,
  logger: Pick<winston.Logger, "warn">,
  disabledMessage: string,
  codeIndex?: PublishedCodeIndex,
): WorkspaceLeaseManager | undefined {
  try {
    return createWorkspaceLeaseManager(projectRoot, process.env, codeIndex);
  } catch (error) {
    logger.warn(disabledMessage, { error: error instanceof Error ? error.message : String(error) });
    // No manager means no lease, so every run works in the checkout; the file tools, undo and
    // milestone merge find the index by the checkout, and only a manager registered it.
    if (codeIndex) registerCheckoutCodeIndex(projectRoot, codeIndex);
    return undefined;
  }
}
