/**
 * The roster: what probing has learned about each (seat, model) (design
 * sections 4, 5 and 9). It holds no model list of its own — what an account
 * serves is the served catalog's — only results, attempts, retry times and the
 * verdicts on the work each did (model-verdicts.ts).
 */

import { mkdirSync } from "node:fs";
import { dirname } from "node:path";
import Database from "better-sqlite3";
import { configureSqlitePragmas } from "../../../memory/unified/sqlite-pragmas.js";
import { getLoggerSafe } from "../../../utils/logger.js";
import { isChainName } from "../provider-identity.js";
import { feedModelId } from "./model-facts.js";

export type RosterState = "found" | "passed" | "rejected" | "unmeasured";
export type ProbeCheck = "answers" | "tool" | "structured" | "csharp";

/** What one probe established. `responseFormat` is absent when the probe did not get that far. */
export type ProbeVerdict =
  | { readonly state: "passed"; readonly responseFormat?: boolean }
  | { readonly state: "rejected"; readonly failedCheck: ProbeCheck; readonly reason: string; readonly responseFormat?: boolean }
  | { readonly state: "unmeasured"; readonly reason: string; readonly responseFormat?: boolean };

export interface RosterRow {
  readonly seat: string;
  readonly model: string;
  readonly state: RosterState;
  readonly failedCheck?: ProbeCheck;
  readonly reason?: string;
  readonly responseFormat?: boolean;
  /** Probes ever started. */
  readonly attempts: number;
  /** "Not measured" results in a row. */
  readonly failures: number;
  readonly firstSeenAt: number;
  readonly probedAt?: number;
  readonly nextAttemptAt?: number;
  /** Set while the seat's list does not name the model; what was learned is kept. */
  readonly goneAt?: number;
}

export const DAY_MS = 24 * 60 * 60 * 1000;
/** A rejection was paid for, so it is not repeated freely. */
const REJECTED_RETRY_MS = 30 * DAY_MS;
/** Not measured: 1, 2, 4 days; after the fourth in a row, 30. */
const UNMEASURED_RETRY_DAYS = [1, 2, 4, 30] as const;

interface Columns {
  seat: string;
  model: string;
  state: string;
  failed_check: string | null;
  reason: string | null;
  response_format: number | null;
  attempts: number;
  failures: number;
  first_seen_at: number;
  probed_at: number | null;
  next_attempt_at: number | null;
  gone_at: number | null;
}

/** One run's verdict on one (seat, model) for one kind of work. */
export interface VerdictRow {
  readonly seat: string;
  readonly model: string;
  readonly kind: string;
  readonly run: string;
  readonly success: boolean;
  readonly at: number;
}

/** Three empty answers in a row bench a model; each one after that doubles the bench. */
const STRIKES_TO_BENCH = 3;
const FIRST_STRIKE_BENCH_MS = 60 * 60 * 1000;

const key = (seat: string, model: string): string => `${seat}\u0000${feedModelId(seat, model)}`;

function rowOf(c: Columns): RosterRow {
  return {
    seat: c.seat,
    model: c.model,
    state: c.state as RosterState,
    failedCheck: (c.failed_check as ProbeCheck | null) ?? undefined,
    reason: c.reason ?? undefined,
    responseFormat: c.response_format === null ? undefined : c.response_format === 1,
    attempts: c.attempts,
    failures: c.failures,
    firstSeenAt: c.first_seen_at,
    probedAt: c.probed_at ?? undefined,
    nextAttemptAt: c.next_attempt_at ?? undefined,
    goneAt: c.gone_at ?? undefined,
  };
}

export class ModelRoster {
  private readonly db: Database.Database;
  /** Read on every request a provider builds, so it lives in memory beside the table. */
  private readonly rows = new Map<string, RosterRow>();

  constructor(dbPath: string) {
    if (dbPath !== ":memory:") mkdirSync(dirname(dbPath), { recursive: true });
    this.db = new Database(dbPath);
    configureSqlitePragmas(this.db, "preferences");
    this.db.exec(`
      CREATE TABLE IF NOT EXISTS roster (
        seat TEXT NOT NULL, model TEXT NOT NULL, state TEXT NOT NULL,
        failed_check TEXT, reason TEXT, response_format INTEGER,
        attempts INTEGER NOT NULL, failures INTEGER NOT NULL,
        first_seen_at INTEGER NOT NULL, probed_at INTEGER, next_attempt_at INTEGER, gone_at INTEGER,
        PRIMARY KEY (seat, model)
      );
      CREATE TABLE IF NOT EXISTS probe_attempts (at INTEGER NOT NULL, seat TEXT NOT NULL, model TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS benches (
        seat TEXT NOT NULL, model TEXT NOT NULL, until INTEGER NOT NULL, strikes INTEGER NOT NULL, reason TEXT NOT NULL,
        PRIMARY KEY (seat, model)
      );
      CREATE TABLE IF NOT EXISTS verdicts (
        seat TEXT NOT NULL, model TEXT NOT NULL, kind TEXT NOT NULL, run TEXT NOT NULL,
        success INTEGER NOT NULL, at INTEGER NOT NULL,
        PRIMARY KEY (seat, model, kind, run)
      );
    `);
    for (const columns of this.db.prepare("SELECT * FROM roster").all() as Columns[]) {
      this.rows.set(key(columns.seat, columns.model), rowOf(columns));
    }
  }

  get(seat: string, model: string): RosterRow | undefined {
    return this.rows.get(key(seat, model));
  }

  list(): RosterRow[] {
    return [...this.rows.values()];
  }

  /** Whether a probe established that this (seat, model) takes `response_format`; undefined when none did. */
  responseFormat(seat: string, model: string): boolean | undefined {
    return this.get(seat, model)?.responseFormat;
  }

  setResponseFormat(seat: string, model: string, on: boolean): void {
    const row = this.get(seat, model);
    if (row && row.responseFormat !== on) this.save({ ...row, responseFormat: on });
  }

  /** Bring one seat up to date with its served list: new models are found, unlisted ones are gone. */
  sync(seat: string, models: readonly string[], now: number): void {
    const listed = new Set(models.map((model) => key(seat, model)));
    const found: string[] = [];
    const gone: string[] = [];
    this.db.transaction(() => {
      for (const model of models) {
        const row = this.get(seat, model);
        if (!row) {
          this.save({ seat, model, state: "found", attempts: 0, failures: 0, firstSeenAt: now });
          found.push(model);
        } else if (row.goneAt !== undefined) {
          this.save({ ...row, goneAt: undefined });
          found.push(model);
        }
      }
      for (const row of this.list()) {
        if (row.seat === seat && row.goneAt === undefined && !listed.has(key(seat, row.model))) {
          this.save({ ...row, goneAt: now });
          gone.push(row.model);
        }
      }
    })();
    if (found.length > 0) getLoggerSafe().info("Models found", { seat, count: found.length, models: found.slice(0, 20) });
    if (gone.length > 0) getLoggerSafe().info("Models gone", { seat, count: gone.length, models: gone.slice(0, 20) });
  }

  /**
   * A probe is about to make its first call. It counts against the day whatever
   * happens next, and a process that dies here does not retry at once.
   */
  startAttempt(seat: string, model: string, now: number): void {
    const row = this.get(seat, model) ?? { seat, model, state: "found" as const, attempts: 0, failures: 0, firstSeenAt: now };
    this.db.transaction(() => {
      this.db.prepare("INSERT INTO probe_attempts VALUES (?, ?, ?)").run(now, seat, model);
      this.db.prepare("DELETE FROM probe_attempts WHERE at < ?").run(now - REJECTED_RETRY_MS);
      this.save({ ...row, attempts: row.attempts + 1, nextAttemptAt: now + DAY_MS });
    })();
  }

  /** A probe the budget stopped part way: no verdict, and nothing against the model. */
  release(seat: string, model: string): void {
    const row = this.get(seat, model);
    if (row) this.save({ ...row, nextAttemptAt: undefined });
  }

  attemptsSince(since: number): number {
    return (this.db.prepare("SELECT COUNT(*) AS n FROM probe_attempts WHERE at > ?").get(since) as { n: number }).n;
  }

  record(seat: string, model: string, verdict: ProbeVerdict, now: number): void {
    const row = this.get(seat, model);
    if (!row) return;
    const failures = verdict.state === "unmeasured" ? row.failures + 1 : 0;
    const retry = verdict.state === "rejected"
      ? REJECTED_RETRY_MS
      : verdict.state === "unmeasured"
        ? UNMEASURED_RETRY_DAYS[Math.min(failures, UNMEASURED_RETRY_DAYS.length) - 1]! * DAY_MS
        : undefined;
    this.save({
      ...row,
      state: verdict.state,
      failedCheck: verdict.state === "rejected" ? verdict.failedCheck : undefined,
      reason: verdict.state === "passed" ? undefined : verdict.reason,
      responseFormat: verdict.responseFormat ?? row.responseFormat,
      failures,
      probedAt: now,
      nextAttemptAt: retry === undefined ? undefined : now + retry,
    });
  }

  /** Replaces the run's earlier verdict of the same kind; rows older than `keepSince` are dropped. */
  recordVerdict(row: VerdictRow, keepSince: number): void {
    if (isChainName(row.seat)) return;
    this.db.transaction(() => {
      this.db.prepare("DELETE FROM verdicts WHERE at < ?").run(keepSince);
      this.db.prepare("INSERT OR REPLACE INTO verdicts VALUES (?, ?, ?, ?, ?, ?)").run(
        row.seat, feedModelId(row.seat, row.model), row.kind, row.run, row.success ? 1 : 0, row.at,
      );
    })();
  }

  dropVerdict(row: Pick<VerdictRow, "seat" | "model" | "kind" | "run">): void {
    this.db
      .prepare("DELETE FROM verdicts WHERE seat = ? AND model = ? AND kind = ? AND run = ?")
      .run(row.seat, feedModelId(row.seat, row.model), row.kind, row.run);
  }

  /** Newest first: all of them, or those of one (seat, model). */
  verdicts(since: number, seat?: string, model?: string): VerdictRow[] {
    const one = seat !== undefined && model !== undefined;
    const rows = this.db
      .prepare(`SELECT * FROM verdicts WHERE at >= ?${one ? " AND seat = ? AND model = ?" : ""} ORDER BY at DESC, rowid DESC`)
      .all(...(one ? [since, seat, feedModelId(seat, model)] : [since])) as Array<Omit<VerdictRow, "success"> & { success: number }>;
    return rows.map((row) => ({ ...row, success: row.success === 1 }));
  }

  /** When a benched (seat, model) may be picked again; undefined when it may now. */
  benchedUntil(seat: string, model: string, now: number): number | undefined {
    const until = this.benchRow(seat, model)?.until;
    return until !== undefined && until > now ? until : undefined;
  }

  /** Not picked for `ms`. A longer bench already running is kept. */
  bench(seat: string, model: string, ms: number, reason: string, now: number): number {
    const row = this.benchRow(seat, model);
    const until = Math.max(row?.until ?? 0, now + ms);
    this.saveBench(seat, model, until, row?.strikes ?? 0, reason);
    return until;
  }

  /** An empty answer, silence or a server error. Returns when the bench it earned ends, if it earned one. */
  strike(seat: string, model: string, reason: string, now: number): number | undefined {
    const row = this.benchRow(seat, model);
    const strikes = (row?.strikes ?? 0) + 1;
    const earned = strikes < STRIKES_TO_BENCH
      ? undefined
      : now + Math.min(FIRST_STRIKE_BENCH_MS * 2 ** (strikes - STRIKES_TO_BENCH), DAY_MS);
    this.saveBench(seat, model, Math.max(row?.until ?? 0, earned ?? 0), strikes, reason);
    return earned;
  }

  /** An answer: the strikes were not in a row. */
  clearStrikes(seat: string, model: string): void {
    this.db.prepare("UPDATE benches SET strikes = 0 WHERE seat = ? AND model = ?").run(seat, feedModelId(seat, model));
  }

  close(): void {
    this.db.close();
  }

  private benchRow(seat: string, model: string): { until: number; strikes: number } | undefined {
    return this.db.prepare("SELECT until, strikes FROM benches WHERE seat = ? AND model = ?")
      .get(seat, feedModelId(seat, model)) as { until: number; strikes: number } | undefined;
  }

  private saveBench(seat: string, model: string, until: number, strikes: number, reason: string): void {
    this.db.prepare("INSERT OR REPLACE INTO benches VALUES (?, ?, ?, ?, ?)")
      .run(seat, feedModelId(seat, model), until, strikes, reason);
  }

  private save(row: RosterRow): void {
    this.db.prepare("INSERT OR REPLACE INTO roster VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)").run(
      row.seat, row.model, row.state, row.failedCheck ?? null, row.reason ?? null,
      row.responseFormat === undefined ? null : row.responseFormat ? 1 : 0,
      row.attempts, row.failures, row.firstSeenAt, row.probedAt ?? null, row.nextAttemptAt ?? null, row.goneAt ?? null,
    );
    this.rows.set(key(row.seat, row.model), row);
  }
}
