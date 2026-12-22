/**
 * A lease's seed: what each file looked like when the lease was taken, and the
 * sidecar that keeps it for a salvage after its owner is gone.
 */

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

/**
 * What a file looked like when the lease was taken.
 *
 * The mtime alone decided both questions this commit asks, and a rewrite that
 * PRESERVED the mtime — a timestamp-preserving copy, which asset pipelines do
 * — read as "the agent never touched it": publication returned empty success
 * arrays and release deleted the changed file (Codex 2026-09-11 N#3). The size
 * comes from the same stat and costs nothing.
 */
export interface SeedStamp {
  readonly m: number;
  readonly s: number;
  /**
   * The inode's change time. mtime and size are both settable from userland —
   * a one-character edit that preserves the mtime and the length reads as
   * "never written to" (Codex 2026-09-12 P#16). ctime is not settable: any
   * write, chmod or rename moves it forward, and `utimes` (how a
   * timestamp-preserving copy restores an mtime) moves it to now. NaN on a
   * seed written before it was recorded.
   */
  readonly c: number;
  /** The path did NOT exist at the baseline — recorded, not omitted. */
  readonly absent?: true;
  /**
   * sha256 of the bytes, for a project file that changed less than a settle
   * window before the snapshot began ("" when they could not be read). A
   * filesystem stamps in ticks — NTFS ~15.6 ms, HFS+ a second, FAT two — so a
   * same-length rewrite inside the tick of the write before it keeps size,
   * mtime and ctime: such a stamp cannot vouch for the bytes, and an
   * unchanged one is checked against this (980b16d5's racily clean rule).
   */
  readonly h?: string;
}

/**
 * The seed maps and the seeded revision, written BESIDE the lease at acquire so that a
 * crashed or restarted owner's work can still be committed by the rules the
 * live commit uses. Measured 2026-09-08: without them, salvage was
 * quarantine-only. A crashed owner's finished files went to
 * .strada/lease-conflicts and the project kept its older versions. Review
 * 2026-09-08: a file INSIDE the lease is writable by the agent's own tools —
 * a forged sourceSeed made salvage overwrite a user's concurrent edit, a
 * forged leaseSeed entry made it delete a user's scene — so the sidecar
 * lives outside the tree.
 */
const LEASE_SEED_SUFFIX = ".seed.json";
/** `<leaseRoot>/<lease-name>.seed.json` — a SIBLING of the workspace, like the claim file: the agent's tools cannot reach it. */
export function leaseSeedPath(leasePath: string): string {
  return `${leasePath}${LEASE_SEED_SUFFIX}`;
}

/** Where the worker's commits start, in the lease and in each of its submodules. */
export interface LeaseBaseline {
  readonly commit: string;
  readonly submodules: Readonly<Record<string, string>>;
}

export interface PersistedLeaseSeed {
  readonly seedHead: string | undefined;
  readonly leaseSeed: ReadonlyMap<string, SeedStamp>;
  readonly sourceSeed: ReadonlyMap<string, SeedStamp>;
  /** Absent for a temp copy, and in a sidecar from before it was recorded. */
  readonly baseline?: LeaseBaseline;
  /** Read from a sidecar of the previous version, which named no revision to trust (lease-seed-recovery.ts). */
  readonly revisionUnrecorded?: true;
}

export function writeLeaseSeed(leasePath: string, seed: PersistedLeaseSeed): void {
  const entry = ([rel, st]: [string, SeedStamp]): unknown[] =>
    st.h === undefined ? [rel, st.m, st.s, st.c, st.absent === true ? 1 : 0] : [rel, st.m, st.s, st.c, st.absent === true ? 1 : 0, st.h];
  try {
    writeFileSync(
      leaseSeedPath(leasePath),
      JSON.stringify({
        // Not `seedHead`, the key of seeds that named the HEAD after seeding.
        seedRevision: seed.seedHead ?? null,
        baseline: seed.baseline,
        leaseSeed: [...seed.leaseSeed.entries()].map(entry),
        sourceSeed: [...seed.sourceSeed.entries()].map(entry),
      }),
      "utf8",
    );
  } catch {
    // Best effort: without it, salvage falls back to quarantine-only.
  }
}

export function readLeaseSeed(leasePath: string): PersistedLeaseSeed | undefined {
  // Leases taken between 81985efd and a3b0f64e (2026-09-08) wrote the seed
  // INSIDE the workspace; a salvage after the move must still find it.
  const candidates = [leaseSeedPath(leasePath), join(leasePath, ".strada-lease-seed.json")];
  const file = candidates.find((f) => existsSync(f));
  if (!file) return undefined;
  try {
    const raw = JSON.parse(readFileSync(file, "utf8")) as {
      seedRevision?: unknown;
      baseline?: { commit?: unknown; submodules?: unknown };
      leaseSeed?: unknown;
      sourceSeed?: unknown;
    };
    const toMap = (v: unknown): ReadonlyMap<string, SeedStamp> | undefined => {
      if (!Array.isArray(v)) return undefined;
      const m = new Map<string, SeedStamp>();
      for (const e of v) {
        // [rel, mtime, size, ctime, absent, hash?] — and the shorter forms
        // from leases taken before those fields were recorded, which keep
        // behaving exactly as they did.
        if (!Array.isArray(e) || typeof e[0] !== "string") continue;
        // EXPLICIT ABSENCE CARRIES NO TIMESTAMPS. Its NaNs serialise as null,
        // and requiring a numeric mtime dropped the entry on reload — so a
        // salvage after a restart deleted a file the live commit had just
        // declined to delete (Codex 2026-09-12 Q#5).
        if (e[4] === 1) {
          m.set(e[0], { m: Number.NaN, s: Number.NaN, c: Number.NaN, absent: true });
          continue;
        }
        if (typeof e[1] !== "number") continue;
        m.set(e[0], {
          m: e[1],
          s: typeof e[2] === "number" ? e[2] : Number.NaN,
          c: typeof e[3] === "number" ? e[3] : Number.NaN,
          ...(typeof e[5] === "string" ? { h: e[5] } : {}),
        });
      }
      return m;
    };
    const leaseSeed = toMap(raw.leaseSeed);
    const sourceSeed = toMap(raw.sourceSeed);
    if (!leaseSeed || !sourceSeed) return undefined;
    // A missing key, not null: null is a seed of this version with no revision to name.
    const revisionUnrecorded = !("seedRevision" in raw);
    const { commit, submodules } = raw.baseline ?? {};
    const baseline = typeof commit === "string" && typeof submodules === "object" && submodules !== null
      ? { commit, submodules: submodules as Record<string, string> }
      : undefined;
    return {
      seedHead: typeof raw.seedRevision === "string" ? raw.seedRevision : undefined,
      leaseSeed,
      sourceSeed,
      ...(baseline ? { baseline } : {}),
      ...(revisionUnrecorded ? { revisionUnrecorded } : {}),
    };
  } catch {
    return undefined;
  }
}
