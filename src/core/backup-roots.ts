/**
 * Where this installation keeps its data, for `scripts/backup.sh`.
 *
 * The script took `${MEMORY_DB_PATH:-.strada-memory}` against the directory it
 * was run from. The runtime does not: it chdirs to its config root, loads that
 * root's `.env`, and moves the default under an explicit STRADA_HOME. A run
 * from cron, or with either variable set only in `.env`, therefore backed up a
 * directory the application does not use and reported success. This asks the
 * runtime's own code instead; importing `config.js` is what loads the `.env`.
 *
 *   node dist/core/backup-roots.js
 *
 * Prints `memory-root=<dir>` and `strada-home=<dir>`, or exits 1 saying why the
 * memory root is not one that can be backed up.
 */

import { realpathSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { resolveRuntimePaths, resolveStradaHome } from "../common/runtime-paths.js";
import { resolveMemoryDbPath } from "../config/config.js";
import {
  listRuntimeDatabases,
  MEMORY_DATABASE_DIRECTORIES,
  MEMORY_DATABASE_FILES,
} from "./database-backup.js";

export interface BackupRoots {
  readonly memoryRoot: string;
  readonly stradaHome: string;
}

/** The roots the runtime would use. Throws when the memory root holds no database. */
export function resolveBackupRoots(env: NodeJS.ProcessEnv = process.env): BackupRoots {
  const { configRoot } = resolveRuntimePaths({ env, moduleUrl: import.meta.url });
  const configured = resolveMemoryDbPath(env["MEMORY_DB_PATH"], env, configRoot).path;
  const memoryRoot = path.resolve(configRoot, configured);
  const from = `resolved from the config root ${configRoot}; MEMORY_DB_PATH or STRADA_HOME moves it`;
  if (!statSync(memoryRoot, { throwIfNoEntry: false })?.isDirectory()) {
    throw new Error(`Memory root not found at ${memoryRoot} (${from})`);
  }
  if (listRuntimeDatabases(memoryRoot, MEMORY_DATABASE_FILES, MEMORY_DATABASE_DIRECTORIES).length === 0) {
    throw new Error(`No database under the memory root ${memoryRoot} (${from})`);
  }
  return { memoryRoot, stradaHome: resolveStradaHome(env) };
}

export function runBackupRootsCli(argv: readonly string[]): number {
  if (argv.length > 0) {
    process.stderr.write("usage: backup-roots (takes no arguments; reads the runtime's environment)\n");
    return 2;
  }
  try {
    const roots = resolveBackupRoots();
    // Prefixed: a line anything else prints while loading is not read as a root.
    process.stdout.write(`memory-root=${roots.memoryRoot}\nstrada-home=${roots.stradaHome}\n`);
    return 0;
  } catch (err) {
    process.stderr.write(`${(err as Error).message}\n`);
    return 1;
  }
}

/* c8 ignore start — CLI wiring, exercised by scripts/backup.sh */
// Both sides resolved: compared by spelling, an install root behind a symlink
// skips the CLI and prints nothing.
function isDirectExecution(): boolean {
  if (process.argv[1] === undefined) return false;
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}
if (isDirectExecution()) {
  process.exitCode = runBackupRootsCli(process.argv.slice(2));
}
/* c8 ignore stop */
