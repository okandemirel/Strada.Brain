/**
 * The commit ledger: `<leaseRoot>/<lease-name>.commit.json`, the files a
 * lease's commit is about to write, on disk for the length of its write phase.
 *
 * A commit that dies part-way (a crash, a kill) leaves it behind, and the
 * boot salvage reads it to say which planned writes may be half-applied
 * (workspace-lease-manager.ts, salvageOrphanedLeases). Best effort on both
 * ends: the commit itself never fails on its ledger.
 */

import { readFileSync, rmSync, writeFileSync } from "node:fs";

const LEASE_COMMIT_LEDGER_SUFFIX = ".commit.json";

function leaseCommitLedgerPath(leasePath: string): string {
  return `${leasePath}${LEASE_COMMIT_LEDGER_SUFFIX}`;
}

export interface LeaseCommitLedger {
  readonly startedAt: number;
  readonly sourceRoot: string;
  readonly planned: readonly string[];
}

/** Written just before the write phase, removed right after it (best effort — the commit itself must not fail on it). */
export function writeCommitLedger(leasePath: string, ledger: LeaseCommitLedger): void {
  try {
    writeFileSync(leaseCommitLedgerPath(leasePath), JSON.stringify(ledger));
  } catch {
    /* advisory */
  }
}

export function clearCommitLedger(leasePath: string): void {
  try {
    rmSync(leaseCommitLedgerPath(leasePath), { force: true });
  } catch {
    /* advisory: a ledger that cannot be removed must not fail a commit whose files already landed (Codex 2026-09-11 #8) */
  }
}

/** The ledger of a commit that never finished, if one is on disk for this lease. */
export function readCommitLedger(leasePath: string): LeaseCommitLedger | undefined {
  try {
    const raw = JSON.parse(readFileSync(leaseCommitLedgerPath(leasePath), "utf8")) as Partial<LeaseCommitLedger>;
    if (typeof raw.startedAt !== "number" || !Array.isArray(raw.planned)) return undefined;
    return { startedAt: raw.startedAt, sourceRoot: typeof raw.sourceRoot === "string" ? raw.sourceRoot : "", planned: raw.planned.filter((x): x is string => typeof x === "string") };
  } catch {
    return undefined;
  }
}
