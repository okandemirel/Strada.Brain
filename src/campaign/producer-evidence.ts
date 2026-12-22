/**
 * EVIDENCE THE COORDINATOR ASKED FOR, BOUND TO WHAT IT ASKED ABOUT.
 *
 * Every delivery proof today is a file a worker could have written: a verdict
 * JSON beside some frames, a suite record, a build report. Nothing ties one of
 * those to the invocation that produced it, to the source tree it measured, or
 * to the artifact it ran — so a stale file, a replayed record or a hand-made
 * one reads exactly like a measurement (Codex 2026-09-12 X#3, Y Job 2, AA Job
 * 2). The fix is a ticket the coordinator issues before the work and a receipt
 * it validates afterwards.
 *
 * This module is the receiver: the shapes, the refusal vocabulary and the
 * decision. It creates no evidence of its own and trusts nothing a producer
 * says about its own identity beyond what the ticket already fixed.
 */

import { createHash, randomUUID } from "node:crypto";

/** What kind of measurement a run was asked for. */
export type EvidenceKind = "compile" | "playmode-suite" | "player-build" | "playthrough" | "player-install";

/**
 * Which producer medium made it — a compiler, the editor, a builder, the
 * shipped player, or what an install put it on (unity_install_player).
 */
export type EvidenceMedium = "compiler" | "editor" | "builder" | "player" | "emulator" | "simulator" | "device";

/** The media that RAN the artifact: their record is bound to its bytes. */
const RAN_THE_ARTIFACT: ReadonlySet<EvidenceMedium> = new Set(["player", "emulator", "simulator", "device"]);

/**
 * What the coordinator fixed BEFORE the work ran. A producer cannot choose any
 * of it; a record that disagrees with the ticket is refused rather than
 * believed.
 */
export interface EvidenceBinding {
  readonly campaignId: string;
  readonly generation: number;
  readonly milestoneId: string;
  readonly attemptId: string;
  /** Issued per invocation, never per milestone: a replay is a different run. */
  readonly runId: string;
  readonly kind: EvidenceKind;
  /**
   * The medium the coordinator asked for — or the media it will accept.
   *
   * One dispatch can honestly be answered by more than one producer: "does
   * this compile" is answered by a live editor OR by a headless compiler, and
   * which one answers is the tool's decision, not the caller's. A single
   * medium in the ticket made every such dispatch a MEDIUM_MISMATCH (Codex
   * 2026-09-13 AI, the compile row). The record still states exactly one.
   */
  readonly medium: EvidenceMedium | readonly EvidenceMedium[];
  /** The project revision the work is about, or "" when the tree has none. */
  readonly revision: string;
  /** Whether that tree carried uncommitted build inputs when the ticket was issued. */
  readonly dirty: boolean;
  /** The platform this run is about, when it is about one. */
  readonly target?: string;
  /**
   * Whether the PRODUCER owns a process whose exit means something.
   *
   * Not the transport: the coordinator dispatches through a tool and owns no
   * process of its own, which it says by reporting no exit code. One flag for
   * both sides admitted a player receipt with no exit code at all (Codex
   * 2026-09-13 AI#10).
   *
   * A compile or a suite driven through a LIVE editor bridge has no process
   * of its own — the editor stays alive, and the operation's terminal result
   * IS the observation. Demanding an exit code refused those runs outright
   * (Codex 2026-09-12 AC). Default true: a batch Unity run owns its process.
   */
  readonly processOwned?: boolean;
  /**
   * WHICH of the accepted media own a process, when they differ.
   *
   * A compile is answered by a live editor OR a headless compiler: the first
   * never exits, the second always does. One boolean for the whole ticket had
   * to choose, and choosing "no" admitted a headless compiler receipt that
   * measured no exit at all (Codex 2026-09-13 AJ#10). Takes precedence over
   * `processOwned` for the medium the record names.
   */
  readonly ownsProcess?: readonly EvidenceMedium[];
  /** sha256 of the artifact a player run must have played. */
  readonly artifactSha256?: string;
}

/** A ticket the coordinator persists before dispatching the work. */
export interface EvidenceTicket {
  readonly binding: EvidenceBinding;
  readonly issuedAt: number;
  /**
   * Sessions a play-through was asked to play, when it was asked for any.
   *
   * `"all"` is the request the tools actually take — play every session the
   * catalogue holds — and a ticket that could only name indices had to leave
   * the field empty for those runs, which put NO session requirement on the
   * record at all: an empty session list was admitted for a run asked to play
   * the whole game (Codex 2026-09-12 AC J1). With `"all"` the record must say
   * how large the catalogue is and carry one verified observation per session
   * in it.
   */
  readonly requestedSessions?: readonly number[] | "all";
}

/** How the producer's process ended, as the transport observed it. */
export interface ExecutionObservation {
  readonly completed: boolean;
  readonly exitCode: number | null;
  readonly timedOut: boolean;
}

/** One session a play-through says it played. */
export interface SessionObservation {
  readonly requestedIndex: number;
  readonly index: number;
  readonly observedIndex?: number;
  readonly identityVerified: boolean;
  /**
   * WHERE that identity came from, when the producer says: "active-session"
   * (the game named this session), "start-acceptance" (the driver's request
   * was accepted and the game registers no identity service) or "unverified".
   * Carried, not yet gated: a receipt whose sessions all rest on acceptance
   * is weaker evidence than one the game confirmed, and the flag alone hid
   * the difference (Codex 2026-09-12 AC J1).
   */
  readonly identitySource?: "active-session" | "start-acceptance" | "unverified";
  readonly actions: number;
  readonly outcome: string;
  readonly reachedOutcome: boolean;
  readonly seconds: number;
}

/** The record a producer returns for the run it was given. */
export interface ProducerEvidence {
  readonly schemaVersion: 1;
  readonly runId: string;
  readonly kind: EvidenceKind;
  readonly medium: EvidenceMedium;
  readonly revision?: string;
  readonly target?: string;
  readonly artifactSha256?: string;
  readonly execution: ExecutionObservation;
  readonly sessions?: readonly SessionObservation[];
  /**
   * How many sessions the game's catalogue holds, as the producer read it.
   * Required to settle a `"all"` request: without it nothing says how many
   * sessions "every session" is.
   */
  readonly sessionCount?: number;
  /** Whatever the measurement itself is — counts, timings, paths. Judged elsewhere. */
  readonly payload?: Record<string, unknown>;
}

/** Why a record was not admitted. Persisted as a code, never as prose. */
export type EvidenceRefusal =
  | "EVIDENCE_MISSING"
  | "EVIDENCE_TOO_LARGE"
  | "EVIDENCE_SCHEMA_INVALID"
  | "EVIDENCE_VERSION_UNSUPPORTED"
  | "RUN_UNKNOWN"
  | "RUN_CONFLICT"
  | "KIND_MISMATCH"
  | "MEDIUM_MISMATCH"
  | "TARGET_MISMATCH"
  | "REVISION_MISMATCH"
  | "SOURCE_DIRTY"
  | "ARTIFACT_MISSING"
  | "ARTIFACT_MISMATCH"
  | "PROCESS_INCOMPLETE"
  | "PROCESS_FAILED"
  // A PROCESS NOBODY MEASURED. Not a failure — an absent measurement: the
  // producer owns a process and did not say how it ended (Codex 2026-09-13
  // AI#10).
  | "PROCESS_UNMEASURED"
  | "SESSION_MISSING"
  | "SESSION_UNVERIFIED"
  | "SESSION_MISMATCH";

/** The receiver's answer: admitted, or refused with the first reason in order. */
export type EvidenceDecision =
  // THE RECORD THAT WAS ADMITTED, so a caller reads the same bytes this
  // decision judged instead of parsing them again (Codex 2026-09-12 AB).
  | { readonly admitted: true; readonly recordSha256: string; readonly record: ProducerEvidence }
  | { readonly admitted: false; readonly refusal: EvidenceRefusal; readonly detail: string };

/** A record larger than this is refused whole, never truncated into a pass. */
export const MAX_EVIDENCE_BYTES = 1024 * 1024;
/** At most this many sessions in one record. */
export const MAX_SESSION_OBSERVATIONS = 24;

/**
 * At most this many sessions in ONE play-through run — the producer's own cap
 * (Strada.MCP `MAX_SESSIONS_PER_RUN`). A ticket that asks for more than a run
 * can play is a ticket nothing could settle.
 */
export const MAX_SESSIONS_PER_RUN = 12;

/**
 * ONE RUN'S WALL-CLOCK BUDGET, and what fits in it.
 *
 * MIRRORS Strada.MCP's `PLAY_RUN_BUDGET_MS` and `sessionsThatFit`
 * (`src/tools/unity/run-player.ts`), which REFUSES a request needing more —
 * the coordinator asked for every session of a game whose document gives each
 * round a long time limit, and the producer answered "nothing was played" (Codex
 * 2026-09-13 AJ#1). The two numbers must agree; if they ever drift, the
 * producer's refusal names the batch that fits, so the failure is explicit
 * rather than a silent abandonment.
 */
export const PLAY_RUN_BUDGET_MS = 45 * 60 * 1000;
/** The producer's own defaults, for a spec that states neither. */
export const DEFAULT_SESSION_DEADLINE_SECONDS = 45;
export const DEFAULT_BOOT_DEADLINE_SECONDS = 30;

/**
 * How many sessions of this length fit ONE run's budget — ZERO when none
 * does. "At least one" answered a round whose allowance exceeds the budget
 * with the same one-session request the producer refuses (AK#5); the
 * batch plan decides what to do with a zero (batch-plan.ts).
 */
export function sessionsThatFitOneRun(
  deadlineSeconds: number,
  bootSeconds: number,
  budgetMs: number = PLAY_RUN_BUDGET_MS,
): number {
  const perSession = (deadlineSeconds + 5) * 1000;
  const overhead = (bootSeconds + 15) * 1000 + 30_000;
  return Math.max(0, Math.floor((budgetMs - overhead) / perSession));
}

/**
 * THE NEXT SESSIONS NOBODY HAS PLAYED YET, as a spec the runner understands.
 *
 * One run plays a batch bounded by its own budget, so asking for the first
 * batch every time left the last sessions of a large game never played at all
 * (Codex 2026-09-13 AJ#11). Nothing when the whole catalogue is already
 * covered — the caller then asks for the first batch again, which re-measures
 * rather than claims.
 */
export function nextSessionBatch(
  catalogue: number,
  alreadyPlayed: readonly number[],
  batchSize: number,
): string | undefined {
  if (!Number.isInteger(catalogue) || catalogue < 1) return undefined;
  const size = Math.max(1, Math.min(MAX_SESSIONS_PER_RUN, Math.floor(batchSize)));
  const done = new Set(alreadyPlayed);
  const next: number[] = [];
  for (let index = 1; index <= catalogue && next.length < size; index++) {
    if (!done.has(index)) next.push(index);
  }
  if (next.length === 0) return undefined;
  // A CONTIGUOUS RUN is written as a range; a scattered remainder as a list,
  // which is what the runner's own parser takes.
  const contiguous = next.every((value, i) => i === 0 || value === next[i - 1]! + 1);
  return contiguous && next.length > 1 ? `${next[0]}-${next[next.length - 1]}` : next.join(",");
}

/**
 * WHICH SESSIONS A PLAY-THROUGH WAS ASKED FOR, read from the spec the
 * producer receives ("all", "1-3", "2,5", a single index, or nothing).
 *
 * The ticket used to leave this empty, which put no session requirement on
 * the record at all: a run asked to play every level settled with a record
 * carrying one (Codex 2026-09-12 AC J1, 2026-09-13 AH#6). Parsed the same way
 * the runner parses it, so the ticket asks for what the run will attempt.
 */
export function sessionsRequested(spec: string | undefined): readonly number[] | "all" {
  const text = spec?.trim().toLowerCase() ?? "";
  if (text === "") return [1];
  if (text === "all") return "all";
  const out: number[] = [];
  for (const part of text.split(",")) {
    const range = part.trim().split("-");
    const a = Number(range[0]);
    if (range.length === 2 && Number.isInteger(a) && Number.isInteger(Number(range[1]))) {
      for (let i = a; i <= Number(range[1]) && out.length < MAX_SESSIONS_PER_RUN; i++) if (i >= 1) out.push(i);
    } else if (Number.isInteger(a) && a >= 1 && out.length < MAX_SESSIONS_PER_RUN) {
      out.push(a);
    }
  }
  // AN UNREADABLE SPEC IS NOT "NO SESSIONS": the runner falls back to its
  // default index, so the ticket asks for the session that will be played.
  return out.length === 0 ? [1] : out;
}

/** A run id nothing but the coordinator can guess. */
export function issueRunId(): string {
  return randomUUID();
}

/** The bytes' own identity, so a second delivery of the same record is idempotent. */
export function recordSha256(bytes: string): string {
  return createHash("sha256").update(bytes).digest("hex");
}

/** A sha256 is 64 hexadecimal characters; an empty string is not a measurement. */
export function isSha256(v: unknown): v is string {
  return typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
}

const isSafeCount = (v: unknown): v is number => typeof v === "number" && Number.isInteger(v) && v >= 0 && v < 1e9;
const isFiniteSeconds = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v) && v >= 0;

/**
 * Read a producer's bytes into a record, or say why they are not one.
 *
 * Nothing here trusts a field's meaning; it establishes that the fields exist
 * and have the right shape. Everything about WHAT was measured is judged
 * against the ticket in `admitEvidence`.
 */
export function parseProducerEvidence(bytes: string | undefined): ProducerEvidence | EvidenceRefusal {
  if (bytes === undefined || bytes.trim() === "") return "EVIDENCE_MISSING";
  if (Buffer.byteLength(bytes, "utf8") > MAX_EVIDENCE_BYTES) return "EVIDENCE_TOO_LARGE";
  let parsed: unknown;
  try {
    parsed = JSON.parse(bytes);
  } catch {
    return "EVIDENCE_SCHEMA_INVALID";
  }
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return "EVIDENCE_SCHEMA_INVALID";
  const r = parsed as Record<string, unknown>;
  if (r.schemaVersion !== 1) return "EVIDENCE_VERSION_UNSUPPORTED";
  if (typeof r.runId !== "string" || r.runId.trim() === "" || r.runId.length > 200) return "EVIDENCE_SCHEMA_INVALID";
  const kinds: readonly string[] = ["compile", "playmode-suite", "player-build", "playthrough", "player-install"];
  const media: readonly string[] = ["compiler", "editor", "builder", "player", "emulator", "simulator", "device"];
  if (typeof r.kind !== "string" || !kinds.includes(r.kind)) return "EVIDENCE_SCHEMA_INVALID";
  if (typeof r.medium !== "string" || !media.includes(r.medium)) return "EVIDENCE_SCHEMA_INVALID";
  // NOT NULL, NOT AN ARRAY: `typeof null === "object"`, so an envelope with
  // `execution: null` threw instead of being refused (Codex 2026-09-12 AB).
  const exec = r.execution as Record<string, unknown> | undefined;
  if (
    exec === undefined
    || exec === null
    || typeof exec !== "object"
    || Array.isArray(exec)
    || typeof exec.completed !== "boolean"
    || typeof exec.timedOut !== "boolean"
    || !(exec.exitCode === null || isSafeCount(exec.exitCode) || (typeof exec.exitCode === "number" && Number.isInteger(exec.exitCode)))
  ) {
    return "EVIDENCE_SCHEMA_INVALID";
  }
  let sessions: SessionObservation[] | undefined;
  if (r.sessions !== undefined) {
    if (!Array.isArray(r.sessions) || r.sessions.length > MAX_SESSION_OBSERVATIONS) return "EVIDENCE_SCHEMA_INVALID";
    sessions = [];
    for (const raw of r.sessions) {
      if (raw === null || typeof raw !== "object") return "EVIDENCE_SCHEMA_INVALID";
      const x = raw as Record<string, unknown>;
      if (
        !isSafeCount(x.requestedIndex)
        || !isSafeCount(x.index)
        || (x.observedIndex !== undefined && !isSafeCount(x.observedIndex))
        // A STRING IS NOT A BOOLEAN: "false" and null read as absence, and
        // absence used to be permission (Codex 2026-09-12 Z#5).
        || typeof x.identityVerified !== "boolean"
        || !isSafeCount(x.actions)
        || typeof x.outcome !== "string"
        || typeof x.reachedOutcome !== "boolean"
        || !isFiniteSeconds(x.seconds)
      ) {
        return "EVIDENCE_SCHEMA_INVALID";
      }
      const source = x.identitySource;
      if (source !== undefined && source !== "active-session" && source !== "start-acceptance" && source !== "unverified") {
        return "EVIDENCE_SCHEMA_INVALID";
      }
      sessions.push({
        ...(source !== undefined ? { identitySource: source } : {}),
        requestedIndex: x.requestedIndex,
        index: x.index,
        ...(x.observedIndex !== undefined ? { observedIndex: x.observedIndex } : {}),
        identityVerified: x.identityVerified,
        actions: x.actions,
        outcome: x.outcome,
        reachedOutcome: x.reachedOutcome,
        seconds: x.seconds,
      });
    }
  }
  return {
    schemaVersion: 1,
    runId: r.runId,
    kind: r.kind as EvidenceKind,
    medium: r.medium as EvidenceMedium,
    ...(typeof r.revision === "string" ? { revision: r.revision } : {}),
    ...(typeof r.target === "string" ? { target: r.target } : {}),
    ...(typeof r.artifactSha256 === "string" ? { artifactSha256: r.artifactSha256 } : {}),
    execution: {
      completed: exec.completed,
      exitCode: exec.exitCode === null ? null : (exec.exitCode as number),
      timedOut: exec.timedOut,
    },
    ...(sessions ? { sessions } : {}),
    ...(isSafeCount(r.sessionCount) ? { sessionCount: r.sessionCount } : {}),
    ...(r.payload !== null && typeof r.payload === "object" && !Array.isArray(r.payload)
      ? { payload: r.payload as Record<string, unknown> }
      : {}),
  };
}

/**
 * Does this record answer the ticket that was issued — and does it describe a
 * run that actually finished?
 *
 * The phases are ordered so the FIRST thing wrong is the thing reported: a
 * record for another run is not judged on its measurements, and a process that
 * died is not judged on its numbers.
 */
/**
 * Receive a producer's bytes against the ticket that was issued: parse,
 * validate and hash THE SAME BYTES in one operation.
 *
 * Taking a parsed record and its bytes as separate arguments let a caller
 * hand over a valid object beside unrelated bytes, and the receipt was the
 * hash of the bytes nobody had validated (Codex 2026-09-12 AB). This is the
 * only entry point a caller should use.
 */
export function receiveEvidence(
  ticket: EvidenceTicket | undefined,
  bytes: string | undefined,
  transport: ExecutionObservation,
  opts: {
    readonly revisionNow?: string;
    readonly dirtyNow?: boolean;
    readonly artifactSha256?: string;
    /**
     * The caller could not read the project's repository state at all.
     *
     * An unborn or broken repository is NOT a project without one: both read
     * back an empty revision, and treating them alike would bind a
     * measurement to a tree nobody could identify (Codex 2026-09-12 AA#1,
     * 2026-09-13 AI#6).
     */
    readonly sourceUnknown?: boolean;
  } = {},
): EvidenceDecision {
  const parsed = parseProducerEvidence(bytes);
  if (typeof parsed === "string") return { admitted: false, refusal: parsed, detail: "the producer's record was not usable" };
  return admitEvidence(ticket, parsed, bytes as string, transport, opts);
}

function admitEvidence(
  ticket: EvidenceTicket | undefined,
  record: ProducerEvidence,
  bytes: string,
  transport: ExecutionObservation,
  opts: {
    readonly revisionNow?: string;
    readonly dirtyNow?: boolean;
    readonly artifactSha256?: string;
    readonly sourceUnknown?: boolean;
  } = {},
): EvidenceDecision {
  if (!ticket) return { admitted: false, refusal: "RUN_UNKNOWN", detail: `no ticket was issued for run ${record.runId}` };
  const b = ticket.binding;
  if (record.runId !== b.runId) {
    return { admitted: false, refusal: "RUN_UNKNOWN", detail: `the record names run ${record.runId}, not ${b.runId}` };
  }
  if (record.kind !== b.kind) {
    return { admitted: false, refusal: "KIND_MISMATCH", detail: `asked for ${b.kind}, got ${record.kind}` };
  }
  const asked = Array.isArray(b.medium) ? b.medium : [b.medium as EvidenceMedium];
  if (!asked.includes(record.medium)) {
    return { admitted: false, refusal: "MEDIUM_MISMATCH", detail: `asked for ${asked.join(" or ")}, got ${record.medium}` };
  }
  // A BINDING THE RECORD DOES NOT ANSWER IS NOT A BINDING IT MET. Omitting
  // the field was an escape from every check (Codex 2026-09-12 AB): unknown
  // is not "unchanged".
  if (b.target !== undefined && record.target !== b.target) {
    return { admitted: false, refusal: "TARGET_MISMATCH", detail: `asked for ${b.target}, got ${record.target ?? "no target"}` };
  }
  // THE TREE THE TICKET WAS ABOUT. A measurement of another revision is
  // another game's measurement, and one taken while the tree was moving
  // describes neither (Codex 2026-09-12 V#4, Y#3, Z#1).
  if (b.dirty || opts.dirtyNow === true) {
    return { admitted: false, refusal: "SOURCE_DIRTY", detail: "the project had uncommitted build inputs" };
  }
  // A TREE NOBODY COULD IDENTIFY binds nothing. An unborn or broken repository
  // reads back the same empty revision as a project that HAS no repository,
  // and only the second of those is a tree state two sides can agree on
  // (Codex 2026-09-13 AI#6).
  if (opts.sourceUnknown === true) {
    return {
      admitted: false,
      refusal: "REVISION_MISMATCH",
      detail: "the project's repository state could not be read, so nothing binds this run to a tree",
    };
  }
  if (record.revision !== b.revision) {
    return {
      admitted: false,
      refusal: "REVISION_MISMATCH",
      detail: `the record names ${record.revision === undefined ? "no revision" : record.revision.slice(0, 8)}, the ticket ${b.revision.slice(0, 8)}`,
    };
  }
  // …AND THE CALLER MUST SAY WHAT THE TREE WAS WHEN THE RUN ENDED. Without
  // that observation the record's own word is all there is, which is what
  // this receiver exists to stop.
  if (opts.revisionNow === undefined || opts.dirtyNow === undefined) {
    return { admitted: false, refusal: "REVISION_MISMATCH", detail: "the tree was not observed when the run ended" };
  }
  if (opts.revisionNow !== b.revision) {
    return { admitted: false, refusal: "REVISION_MISMATCH", detail: `the project moved to ${opts.revisionNow.slice(0, 8)} during the run` };
  }
  // A PLAYER RUN IS ABOUT ONE ARTIFACT. Paths and sizes are not identity: the
  // bytes that ran must be the bytes the build produced.
  if (RAN_THE_ARTIFACT.has(record.medium)) {
    // A DIGEST, not any string: the empty one equalled itself on all three
    // sides and was admitted (Codex 2026-09-12 AC).
    if (!isSha256(b.artifactSha256)) {
      return { admitted: false, refusal: "ARTIFACT_MISSING", detail: "the ticket names no artifact digest" };
    }
    if (!isSha256(record.artifactSha256)) {
      return { admitted: false, refusal: "ARTIFACT_MISSING", detail: "the record names no artifact digest" };
    }
    // MEASURED BY THE CALLER, not echoed by the producer: a record that
    // repeats the digest it was given proves nothing (Codex 2026-09-12 AB).
    if (!isSha256(opts.artifactSha256)) {
      return { admitted: false, refusal: "ARTIFACT_MISSING", detail: "nobody measured the artifact that ran" };
    }
    if (record.artifactSha256 !== b.artifactSha256 || opts.artifactSha256 !== b.artifactSha256) {
      return { admitted: false, refusal: "ARTIFACT_MISMATCH", detail: "the artifact that ran is not the artifact built" };
    }
  }
  // HOW IT ENDED, from the TRANSPORT as well as the record: a producer's own
  // account of its exit is not the one that counts (Codex 2026-09-12 Y#J4.5).
  if (!transport.completed || transport.timedOut || !record.execution.completed || record.execution.timedOut) {
    return { admitted: false, refusal: "PROCESS_INCOMPLETE", detail: "the producer's process did not run to a normal end" };
  }
  // BOTH ACCOUNTS, EACH JUDGED ON WHAT ITS OWN SIDE CAN MEASURE. Falling back
  // from one to the other let a null transport code be covered by the
  // producer's own "0", and a transport 0 cover the producer's own 42 (Codex
  // 2026-09-12 AB) — but ONE flag for both sides was wrong in the other
  // direction: a coordinator that dispatches through a tool owns no process
  // while the player it dispatched owns one, and treating the pair as a unit
  // admitted a player receipt that reported no exit code at all (Codex
  // 2026-09-13 AI#10).
  // THE TRANSPORT reports a code only when it read one; a code it did read
  // must be zero.
  if (transport.exitCode !== null && transport.exitCode !== 0) {
    return { admitted: false, refusal: "PROCESS_FAILED", detail: `the transport reported ${transport.exitCode}` };
  }
  // THE PRODUCER's own ownership is what the ticket fixed: a batch Unity run
  // or a shipped player owns a process and must report its exit; a compile or
  // a suite driven through a LIVE editor bridge never exits, and demanding a
  // code refused those runs outright (Codex 2026-09-12 AC).
  // WHICH SIDE THIS PRODUCER IS. A ticket that accepts several media says
  // which of them own a process; one that accepts a single medium says so with
  // `processOwned` (Codex 2026-09-13 AJ#10).
  const producerOwnsProcess = b.ownsProcess !== undefined
    ? b.ownsProcess.includes(record.medium)
    : b.processOwned !== false;
  if (producerOwnsProcess) {
    if (record.execution.exitCode === null) {
      return {
        admitted: false,
        refusal: "PROCESS_UNMEASURED",
        detail: "the producer owns a process and reported no exit code for it",
      };
    }
    if (record.execution.exitCode !== 0) {
      return { admitted: false, refusal: "PROCESS_FAILED", detail: `the producer reported ${record.execution.exitCode}` };
    }
  } else if (record.execution.exitCode !== null && record.execution.exitCode !== 0) {
    return { admitted: false, refusal: "PROCESS_FAILED", detail: `the producer reported ${record.execution.exitCode}` };
  }
  // THE SESSIONS THAT WERE ASKED FOR, each identified. An absent session is a
  // missing measurement, and an unverified or contradictory identity certifies
  // no content (Codex 2026-09-12 X, Z#5).
  // EVERY SESSION THE RECORD CARRIES. Validating only the requested ones let
  // an unverified extra session ride along inside an admitted record, where
  // the rest of the system reads it as evidence (Codex 2026-09-12 AC).
  // EVERY SESSION ONCE, AND INSIDE THE GAME. Uniqueness and bounds were
  // checked only for the sessions the ticket ASKED for, so a record could
  // carry two observations of session 2 or a session 99 of a two-session game
  // and still be admitted — evidence the rest of the system then reads
  // (Codex 2026-09-13 AJ#9).
  const seenIndices = new Set<number>();
  for (const s of record.sessions ?? []) {
    if (seenIndices.has(s.index)) {
      return {
        admitted: false,
        refusal: "SESSION_MISMATCH",
        detail: `the record carries session ${s.index} more than once`,
      };
    }
    seenIndices.add(s.index);
    if (isSafeCount(record.sessionCount) && record.sessionCount > 0 && (s.index < 1 || s.index > record.sessionCount)) {
      return {
        admitted: false,
        refusal: "SESSION_MISMATCH",
        detail: `the record carries session ${s.index} of a game it says holds ${record.sessionCount}`,
      };
    }
  }
  for (const s of record.sessions ?? []) {
    if (!s.identityVerified) {
      return {
        admitted: false,
        refusal: "SESSION_UNVERIFIED",
        detail: `the record carries session ${s.index} with no identity the game confirmed`,
      };
    }
    if (s.observedIndex !== undefined && s.observedIndex !== s.index) {
      return {
        admitted: false,
        refusal: "SESSION_MISMATCH",
        detail:
          `the record says session ${s.index} while the game reported ` +
          `${s.observedIndex === 0 ? "no session running" : s.observedIndex}`,
      };
    }
    // …AND IT MUST BE THE SESSION THAT WAS ASKED FOR. The extra-session loop
    // compared the record's own two fields to each other, so a session
    // requested as 8 and played as 9 rode along inside an admitted record
    // (Codex 2026-09-13 AF#1).
    if (s.requestedIndex !== s.index) {
      return {
        admitted: false,
        refusal: "SESSION_MISMATCH",
        detail: `the record asked for session ${s.requestedIndex} and played ${s.index}`,
      };
    }
    // A CONTRADICTION IS NOT A VERIFICATION: `identitySource: "unverified"`
    // beside `identityVerified: true` is a record disagreeing with itself
    // (AF#1).
    if (s.identitySource === "unverified") {
      return {
        admitted: false,
        refusal: "SESSION_UNVERIFIED",
        detail: `session ${s.index} says its identity is verified and unverified at once`,
      };
    }
    // AN OBSERVATION SOURCE WITHOUT ITS OBSERVATION. "active-session" means
    // the game's own service named this session; a record claiming that and
    // carrying no observed index claims a measurement it does not show (Codex
    // 2026-09-13 AJ#9). `start-acceptance` is the deliberate other case: the
    // game registers no such service, so there is nothing to carry.
    if (s.identitySource === "active-session" && s.observedIndex === undefined) {
      return {
        admitted: false,
        refusal: "SESSION_UNVERIFIED",
        detail: `session ${s.index} says the game named it and carries no observation`,
      };
    }
  }
  // "ALL" IS THE REQUEST THE TOOLS TAKE. Resolved against the catalogue the
  // producer itself reports: a run asked to play the whole game must say how
  // large the game is and answer for every session in it (Codex 2026-09-12 AC
  // J1).
  let wantedSessions: readonly number[];
  if (ticket.requestedSessions === "all") {
    const catalogue = record.sessionCount;
    // A CATALOGUE LARGER THAN ONE RUN CAN REPORT is not a refusal of the
    // producer — it is a request no single run can answer, and the ticket
    // should have asked for a batch. Said as its own code so the caller can
    // split the work instead of reading "schema invalid" (Codex 2026-09-13
    // AF#1).
    // THE PRODUCER'S CAP, not this record's. A play-through plays at most
    // MAX_SESSIONS_PER_RUN sessions, so a 13-session game was told "one record
    // may carry 24" — true of the record, false of any run that could fill it
    // (measured 2026-09-13 while closing AH#6/#7).
    if (isSafeCount(catalogue) && catalogue > MAX_SESSIONS_PER_RUN) {
      return {
        admitted: false,
        refusal: "SESSION_MISSING",
        detail:
          `the game holds ${catalogue} sessions and one run plays at most ${MAX_SESSIONS_PER_RUN}: ` +
          "ask for them in batches and accumulate the receipts",
      };
    }
    if (!isSafeCount(catalogue) || catalogue < 1) {
      return {
        admitted: false,
        refusal: "SESSION_MISSING",
        detail: "every session was asked for and the record does not say how many the game holds",
      };
    }
    wantedSessions = Array.from({ length: catalogue }, (_unused, i) => i + 1);
  } else {
    wantedSessions = ticket.requestedSessions ?? [];
  }
  for (const wanted of wantedSessions) {
    // ONE observation per requested session: a good first entry hid a
    // contradictory second one (Codex 2026-09-12 AB).
    const played = (record.sessions ?? []).filter((s) => s.requestedIndex === wanted);
    if (played.length === 0) {
      return { admitted: false, refusal: "SESSION_MISSING", detail: `session ${wanted} was asked for and is not in the record` };
    }
    if (played.length > 1) {
      return {
        admitted: false,
        refusal: "SESSION_MISMATCH",
        detail: `session ${wanted} has ${played.length} observations in one record`,
      };
    }
    const one = played[0]!;
    if (!one.identityVerified) {
      return { admitted: false, refusal: "SESSION_UNVERIFIED", detail: `session ${wanted} could not be identified by the game` };
    }
    // …AND IT MUST BE THE SESSION THAT WAS ASKED FOR. Comparing the record's
    // own two fields to each other admitted "asked for 7, played 1" as long
    // as it was consistent about playing 1 (Codex 2026-09-12 AB), and an
    // explicit zero — no session running — passed as well.
    if (one.index !== wanted) {
      return {
        admitted: false,
        refusal: "SESSION_MISMATCH",
        detail: `session ${wanted} was asked for and the record played ${one.index}`,
      };
    }
    if (one.observedIndex !== undefined && one.observedIndex !== wanted) {
      return {
        admitted: false,
        refusal: "SESSION_MISMATCH",
        detail: `session ${wanted} was asked for and the game reported ${one.observedIndex === 0 ? "no session running" : one.observedIndex}`,
      };
    }
  }
  return { admitted: true, recordSha256: recordSha256(bytes), record };
}
