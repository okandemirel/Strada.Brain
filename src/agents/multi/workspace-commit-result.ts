/**
 * What a workspace lease's commit() reports: the result type of
 * WorkspaceLease.commit (workspace-lease-manager.ts), in a module of its own
 * so that a reader of the result does not have to import the manager.
 */

/** What a commit() moved, and what it refused to move. */
export interface WorkspaceCommitResult {
  /** Repo-relative paths copied back into the source root. */
  readonly written: string[];
  /**
   * Paths skipped because the source-root copy changed after the lease was
   * taken. Overwriting them would silently discard the user's own edit, so the
   * caller is told instead.
   */
  readonly conflicts: string[];
  /**
   * The part of `conflicts` that the agent wrote into the campaign's
   * acceptance folder (Assets/StradaAcceptance, see system-owned-path.ts).
   * The checks a milestone is judged by are the system's: a lease reads and
   * runs them, never publishes them. Absent when there were none.
   */
  readonly refusedSystemOwned?: string[];
  /**
   * The part of `conflicts` the agent wrote into a Strada framework package
   * (Packages/Submodules/Strada.*, see framework-package-path.ts): upstream's
   * code, read by a lease, never published from one. Packages/manifest.json is
   * here too when the agent changed its Strada package lines, which only the
   * installer writes. Absent when there were none.
   */
  readonly refusedFrameworkPackage?: string[];
  /**
   * Paths the agent deleted inside its workspace that still exist in the
   * project. They are LEFT IN PLACE — removing a user's files is not something a
   * commit should decide — but the divergence is reported so nobody has to
   * discover it later.
   *
   * Measured: a run repaired several malformed .asmdef files, then removed them
   * while restructuring. The project kept the original broken copies and nothing
   * said so; the next run started from a project the previous one believed it
   * had fixed.
   */
  readonly removed: string[];
  /**
   * Deletions that WERE applied, because the file was measurably the
   * system's own (see system-owned-path.ts): "<path> — <reason>".
   */
  readonly deleted: string[];
  /**
   * Paths that could not be processed at all (locked file, permission error,
   * target replaced by a directory mid-run…). The walk continues past them —
   * one unreadable file used to abort the entire commit and every file after
   * it was lost with no trace — but they are reported so nothing disappears
   * silently.
   */
  readonly failed: string[];
  /**
   * Where the agent's side of `conflicts` was preserved, if any of it could be
   * saved: `<sourceRoot>/.strada/lease-conflicts/<lease>/<rel>`. The source
   * copy still wins on disk; this is the agent's version kept for inspection
   * instead of being destroyed together with the released workspace. `null`
   * when there were no conflicts or none could be written.
   */
  readonly conflictsQuarantinedUnder: string | null;
  /**
   * How many of `conflicts` were actually written to quarantine. Salvage used
   * to read `conflicts.length` as "preserved" and delete the workspace on the
   * strength of it while the cpSync failures were swallowed (audited
   * 2026-09-02). `conflicts.length - quarantined` is the number of files that
   * exist ONLY in the workspace.
   */
  readonly quarantined: number;
  /**
   * Capture retention applied to <project>/Recordings after the copy-back:
   * how many top-level entries were deleted and how many bytes that freed.
   * See capture-retention.ts for the measurement behind it.
   */
  readonly capturesPruned?: { removed: number; bytes: number; kept: number };
  /**
   * Commits the agent made inside a git-worktree lease, replayed onto the
   * project's HEAD after the copy-back (see replayLeaseCommits). `skipped`
   * names lease commits that produced no project commit — every path they
   * touched was a conflict, a failure, a declined deletion, or already at
   * that content.
   */
  readonly commitsReplayed?: {
    replayed: number;
    skipped: number;
    shas: string[];
    /** Per submodule the lease checked out: commits replayed into the project's submodule, or why not. */
    submodules?: Array<{ path: string; replayed: number; note?: string }>;
  };
  /**
   * The keep/undo record this commit left behind (workspace-change-review.ts):
   * what it published, where the project's previous bytes are kept, and which
   * commits the replay made. Without it a published run was unreviewable — the
   * portal could show a diff and "accept" it in browser state alone, and the
   * only other copy of the project's previous version was deleted with the
   * workspace. Absent when the commit published nothing worth reviewing.
   */
  readonly changeReview?: {
    readonly id: string;
    /** Directory holding the record and the preserved previous versions. */
    readonly path: string;
    readonly changes: number;
    /** How many of them an undo can actually put back. */
    readonly undoable: number;
  };
}
