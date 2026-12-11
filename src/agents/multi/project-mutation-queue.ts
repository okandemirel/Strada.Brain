/**
 * The change review's own queue: one keep or undo of a project at a time, in
 * this process (workspace-change-review.ts). Bulk writers in any process are
 * kept apart by the project write lock, which an undo takes inside this queue.
 */

import { resolve } from "node:path";

/**
 * One project mutation at a time (Codex round 12 #13).
 *
 * THE DEFECT THIS CLOSES. Two undos of the same review could overlap — a portal
 * retry, two tabs, a double click. Both previewed "ready", both kept their
 * rollback copy at the same fixed path, and then one of them lost git's
 * compare-and-swap on HEAD and rolled ITS files back from that copy: the
 * version the user had just rejected was written back into the project under a
 * HEAD that said it had been reverted. Nothing detected it, because each undo
 * on its own did exactly what it was asked.
 *
 * The queue is per project root (one project, one tree, one HEAD) and it is
 * FIFO: every caller waits on the previous one and hands the next its own
 * promise. The lock is taken BEFORE the record is read, so the second undo
 * re-reads the record and re-previews the project the first one left behind
 * instead of acting on a measurement taken before it ran.
 */
const projectMutations = new Map<string, Promise<void>>();

export async function withProjectMutation<T>(projectRoot: string, run: () => Promise<T>): Promise<T> {
  const key = resolve(projectRoot);
  const previous = projectMutations.get(key);
  let release = (): void => {};
  const mine = new Promise<void>((resolveMine) => {
    release = resolveMine;
  });
  projectMutations.set(key, mine);
  if (previous) await previous;
  try {
    return await run();
  } finally {
    release();
    // Only the LAST waiter clears the entry; a queue that formed behind us
    // keeps its chain, or the next caller would run unserialized.
    if (projectMutations.get(key) === mine) projectMutations.delete(key);
  }
}
