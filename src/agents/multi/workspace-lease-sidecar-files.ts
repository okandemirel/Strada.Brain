/**
 * Files the workspace lease manager itself writes at a lease's root: who owns
 * the lease, and its seed. `git add -A` in a worktree sweeps them into the
 * agent's commits, and a scan of the lease must not read them as the
 * project's files (verifier-pipeline-project-checks.ts).
 *
 * A leaf module: the verifier needs the names without loading the manager,
 * whose imports reach back into the verifier (an import cycle left the set
 * undefined while the verifier loaded: "LEASE_SIDECAR_FILES is not iterable").
 */
export const LEASE_SIDECAR_FILES: ReadonlySet<string> = new Set([".strada-lease-owner.json", ".strada-lease-seed.json"]);
