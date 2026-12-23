/**
 * Campaign — the "GDD/idea in, finished game out" layer.
 *
 * A campaign is the persistent, restart-surviving envelope around a whole
 * game build. The goal system decomposes ONE task into a tree; a campaign is
 * the ladder of such tasks (milestones/sprints) walked in order, plus the two
 * moments a whole-game run needs that a single task never had:
 *
 *   1. Idea mode: no GDD yet — the first task WRITES the GDD, then the run
 *      stops at exactly one human gate (the approved design) before building.
 *   2. Sprint-to-sprint drive: when a milestone task lands, the next one is
 *      submitted automatically. Measured in a live campaign: a milestone
 *      advanced only when a person carried the next kick prompt into the CLI
 *      by hand, hours later. The campaign is that kick, in code.
 *
 * The campaign does NOT re-implement planning/execution/verification — each
 * milestone is submitted to the ordinary task pipeline (goal DAG, supervisor,
 * verifier gates) exactly as a hand-typed sprint prompt would be.
 */

import { z } from "zod";
// Type-only: visual-conformance.ts owns the visual-acceptance verdict and
// imports nothing from here, so there is no cycle.
import type { VisualAcceptance } from "./visual-conformance.js";
// Type-only, and scope-types imports nothing from here.
import type {
  JudgementBasis,
  ParkedRecord,
  RequirementLedger,
  ScopeVerdictRecord,
  WriterRepairs,
} from "./scope-types.js";

// =============================================================================
// STATE
// =============================================================================

/**
 * drafting-gdd:      a task is in flight writing docs/<Game>_GDD.md (idea mode only)
 * awaiting-approval: the single human gate — GDD drafted, waiting for the chat's yes
 * planning:          building the milestone ladder from the GDD (LLM pass)
 * executing:         a milestone task is in flight
 * done / failed / cancelled: terminal
 */
export type CampaignState =
  | "drafting-gdd"
  | "awaiting-approval"
  | "planning"
  | "executing"
  | "done"
  | "failed"
  | "cancelled";

export const ACTIVE_CAMPAIGN_STATES: readonly CampaignState[] = [
  "drafting-gdd",
  "awaiting-approval",
  "planning",
  "executing",
];

export type MilestoneStatus = "pending" | "running" | "green" | "failed";

export interface CampaignMilestone {
  /** Stable id inside the campaign ("m1", "m2", ...). */
  id: string;
  /** Human label, e.g. "Milestone 2 — Save slots & options menu". */
  title: string;
  /**
   * For a coverage-remediation sprint, the requirement it exists to close, in
   * full. The title truncates at 60 characters, and matching gaps by that
   * prefix merged different requirements and discarded them for good (Codex
   * 2026-09-11 J#13).
   */
  coverageGap?: string;
  /**
   * Set on a coverage sprint that spent its attempts and whose requirement a
   * later evidence audit found delivered anyway. Exhaustion stops the repair;
   * only evidence closes the requirement (Codex 2026-09-12 U).
   */
  /**
   * Set on a coverage sprint an AUDIT created, as against one drained from the
   * queue of requirements a previous audit had already named. The round budget
   * counts audits, and batching one audit's list across three rounds spent it
   * without a second audit running (Codex 2026-09-12 W#5).
   */
  fromAudit?: boolean;
  /**
   * One entry per target the build produced an artifact for, with what
   * happened when the player ran there. Only the first target was ever
   * played, so a second required platform's launch failure was invisible
   * (Codex 2026-09-12 W#11).
   */
  playerRunsByTarget?: Array<{
    target?: string;
    /** The artifact this target's run played: its coverage and its claims are its own (round 5 #2). */
    artifactPath?: string;
    ok: boolean;
    detail: string;
    /**
     * That target's own play-through evidence. A sentence cannot be held
     * against the document's numbers: "at least 60 fps" with one platform at
     * 60 and another at 10 passed, because only the primary's evidence
     * reached the claim check (Codex 2026-09-12 Y#J4.3).
     */
    evidence?: PlaythroughEvidence;
  }>;
  coverageClosed?: boolean;
  /**
   * The project revision that closure was read on. A closure is only as good
   * as the tree it was judged against: without this the flag was permanent,
   * and code implementing the requirement could be removed afterwards without
   * the gate ever looking again (Codex 2026-09-12 V#4).
   */
  coverageClosedRevision?: string;
  /**
   * When this requirement was last PUT to the evidence audit. The resolver
   * judges at most 30 requirements per call, so without this the same first
   * thirty were asked on every pass and the thirty-first was never judged at
   * all (Codex 2026-09-12 AD#16).
   */
  coverageJudgedAtMs?: number;
  /**
   * Which delivery gates failed on the last round, as flag names. The
   * delivery budget compares these rather than the sentences the gates
   * write, because prose carries measurements (Codex 2026-09-11 K#3-K#5).
   */
  deliveryFailureKinds?: string[];
  /**
   * The full self-contained sprint kick prompt submitted to the task pipeline
   * when this milestone starts — the same shape as a hand-typed sprint prompt
   * (scope, verification demands, commit discipline, delivery expectations).
   */
  prompt: string;
  status: MilestoneStatus;
  /** GDD section headings the planner assigned to this sprint (see milestonePlanSchema). */
  coveredSections?: string[];
  /** What the planner said this sprint leaves behind. */
  deliverables?: string[];
  /** Last task submitted for this milestone (for event correlation/resume). */
  taskId?: string;
  /**
   * EVERY task this milestone has owned, newest last. Retirement used to find
   * a campaign's abandoned lineages by matching the first 120 characters of a
   * task's prompt, so two unrelated missions sharing a chat and a generic
   * final-proof opening retired each other (Codex 2026-09-11 L#4). Ownership
   * is recorded, not inferred. Rides in milestones_json; no column needed.
   */
  taskIds?: string[];
  /** One retry is automatic; the second failure fails the campaign. */
  attempts: number;
  /** Short result excerpt recorded when the milestone landed green. */
  resultExcerpt?: string;
  /** Commit hash + file count from the envelope commit that closed it. */
  commitNote?: string;
  /**
   * The FULL shas this milestone's own commits landed as, oldest first, across
   * every attempt.
   *
   * The delivery package used to read the history by wall clock — every commit
   * since the sprint started — so a person's unrelated commit in that window
   * was presented as the campaign's work, and implementation committed in an
   * earlier attempt fell outside it (Codex round 11 #12). These are the commits
   * the campaign actually made.
   */
  commits?: string[];
  /** The mechanical test verdict observed when it landed green, if any. */
  /**
   * A tool this run was never offered, as the node reported it — kept out of
   * the FULL output, because the 500-character excerpt drops it (S#10).
   */
  capabilityGap?: string;
  testVerdict?: string;
  /**
   * Whether that verdict came from the WHOLE suite rather than a filtered
   * run. A filtered green is not the suite passing: a delivery's filtered runs
   * were green while its one unfiltered run was red (audited 2026-09-03).
   */
  testVerdictUnfiltered?: boolean;
  /** Where the verdict came from: the NUnit run record the tool wrote, or the tool's prose (2026-09-10). */
  testRunSource?: "nunit" | "prose";
  /**
   * Why the final sprint's campaign-run suite (CMP-8) does not prove the
   * suite green: no runner, a refused receipt, a record the run did not
   * write, or a run that was red. Unset when it does.
   */
  suiteRunMissing?: string;
  /** Tests the last observed run reported FAILING (bounded; see the verdict). */
  testFailures?: readonly string[];
  /** How many further failing names the run printed beyond those listed. */
  testFailuresOmitted?: number;
  /** One-shot flag: a reaped settlement already deferred once to the
   *  executor's pending keep-alive retry (see reconcileMilestoneAfterSettle). */
  reconcileDeferred?: boolean;
  /**
   * When the campaign first deferred to the executor's pending keep-alive
   * retry for the current settle cycle (epoch ms). Time-bounded deferral —
   * cleared when an outcome is finally judged. Replaces the one-shot
   * `reconcileDeferred` consumption (kept for row compat).
   */
  reconcileDeferredSince?: number;
  /** One-shot flag: completion was bounced once for missing capture frames
   *  (the visual-evidence gate); the second completion stands either way. */
  visualEvidenceBounced?: boolean;
  /**
   * The project's sprite art when a coverage-remediation sprint was first
   * submitted: how many sprite textures, and how many of them placeholder-grade
   * (see ArtInventory). Measured 2026-09-07: remediation attempts added no
   * art — the placeholder share was the same before and after each one, and
   * nothing compared the two numbers.
   */
  placeholderArtAtStart?: { sprites: number; placeholders: number };
  /** One-shot flag: completion was bounced once because the placeholder count did not drop. */
  artBounced?: boolean;
  /**
   * Whether the PLANNER's own prompt demanded a captured frame — recorded when
   * the ladder is built, because the gate that reads it must not be armed by
   * text the system appends later.
   *
   * Audited 2026-09-04: the gate tested /captur/i against the live prompt, so
   * a directive this manager itself appends ("let a captured frame … be your
   * report") armed it on a sprint the planner never gated, and the final
   * sprint bounced for evidence nobody had asked it to produce. Undefined on
   * rows persisted before this field existed — those fall back to the scan.
   */
  visualGateArmed?: boolean;
  /** What the compiler said at the delivery gate; absent = never measured. */
  compileVerdict?: { ok: boolean; ran: boolean; errors?: number; detail?: string; refused?: string };
  /**
   * The player build the campaign itself ran from the project root at the
   * delivery gate (unity_build_player). A delivery is a runnable artifact;
   * `ran: false` is disclosed as NOT MEASURED, never treated as a pass.
   */
  buildVerdict?: PlayerBuildEvidence;
  /** The project's own build target, kept once a phone build was made beside it (phone-build.ts). */
  projectBuildTarget?: string;
  /** The tool's own sentence when the Unity account link was dead during this sprint (see TaskTestVerdict). */
  assetSourcingBlind?: string;
  /** The channel was told once about it; later sprints do not repeat it. */
  assetSourcingBlindTold?: boolean;
  /**
   * What the capture scan found when the milestone went green, and whether
   * the gate could act on it — the gate only bounces when the sprint prompt
   * demanded a capture. Audited 2026-09-02: a gate that never ran rendered
   * identically to one that passed.
   *   observed                 — a fresh, meaningful captured frame existed
   *   none-gate-not-demanded   — no frame, and the prompt never demanded one (gate did not run)
   *   none-gate-spent          — no frame even after the one visual bounce
   */
  visualEvidence?: "observed" | "none-gate-not-demanded" | "none-gate-spent";
  /**
   * One-shot no-work bounce: a completion with a clean tree and no commits
   * since the sprint began is rejected once; the second stands either way.
   */
  noWorkBounced?: boolean;
  /** One-shot bounce: the sprint's commits were documentation only. */
  prosOnlyBounced?: boolean;
  /** One-shot bounce: the FINAL milestone landed green with no observed test run. */
  deliveryVerificationBounced?: boolean;
  /**
   * How many times the delivery-verification gate has bounced this milestone.
   * One bounce was not enough: the second attempt also ran no tests and the
   * ladder delivered a suite that was never seen to pass (measured live
   * 2026-09-03 08:33). Bounded by the milestone's attempt budget.
   */
  deliveryVerificationBounces?: number;
  /**
   * The final sprint's proofs still missing when its bounce budget ran out
   * (2026-09-10). Until then the campaign declared `done` with these as
   * caveats — "went green with NO observed test run" under "game build
   * complete". Now the campaign is NOT DELIVERED, names them here, and resumes
   * the final sprint by itself with a fresh budget.
   */
  deliveryProofsMissing?: string[];
  /**
   * How many times the scene-hygiene gate has bounced this milestone. A
   * delivered tree that leaves many scenes enabled in Build Settings leaves the
   * user unable to tell which one is the game (measured 2026-09-03). The gate
   * refuses ONLY the unopenable cases — no enabled scene at all, or no entry
   * scene that can be named — because deleting a user's scenes is not this
   * system's decision. Bounded by the milestone's attempt budget.
   */
  sceneHygieneBounces?: number;
  /**
   * Set when delivery was declared anyway, with the hygiene refusal still
   * standing (bounces exhausted). A waived gate must never read like a passed
   * one, so the delivery report carries this verbatim.
   */
  sceneHygieneUnresolved?: string;
  /**
   * What the delivery-only structural check measured on the SHIPPED scenes —
   * renderer counts, project vs built-in bindings, unbound art, geometry built
   * in code, and the GDD-vs-scene dimensionality disclosure. Rendered in the
   * delivery report so the reader sees the game that was actually built, not
   * the sprint titles that were ticked. Audited 2026-09-03.
   */
  structureFindings?: string[];
  /** True when the structural check refused delivery at least once. */
  structureRefused?: boolean;
  /** The rendered look-vs-GDD disclosure block for the delivery report. */
  visualConformance?: string;
  /**
   * VISUAL ACCEPTANCE (plan 6.12): whether the delivered look was judged
   * against the GDD, and what the judgement was — accepted, refused, or NOT
   * MEASURED with the reason named. Absent = never judged, and the delivery
   * report says so instead of staying silent (silence read as a pass).
   * Carried like compileVerdict / playthroughVerdict / buildVerdict.
   */
  visualVerdict?: VisualAcceptance;
  /** Bounces spent on the vision model saying the frame does not show the described game (max 1). */
  visualMismatchBounces?: number;
  /**
   * What unity_playthrough said about the game as delivered (read at the
   * delivery gate from Recordings/playthrough/playthrough-verdict.json; a
   * file older than the sprint is `stale`, not evidence). Absent = never read.
   */
  playthroughVerdict?: PlaythroughEvidence;
  /**
   * The play-through the campaign ran INSIDE the built player at the delivery
   * gate (unity_run_player, 2026-09-10): the same drive with real rendering,
   * the only frame rate that speaks for what a person sees. Absent = never run.
   */
  /** What the proven mobile build did on a device (handheld designs). */
  deviceRuns?: import("./device-run.js").DeviceRunEvidence[];
  playerPlaythrough?: PlaythroughEvidence;
  /**
   * The GDD's own numbers (a frame-rate target, a load-time budget, a level
   * count, a session length) held against what was measured at delivery —
   * one line per claim: met, NOT met, or not measurable yet, never silent.
   */
  gddClaims?: string[];
  /** When this milestone's current run began (epoch ms) — the time-box clock. */
  startedAtMs?: number;
  /** Time spent waiting for the budget window, for the time-box clock it names (campaign-budget-wait). */
  budgetWait?: { clock: number; taskId: string; seenAt: number; waitedMs: number };
  /**
   * When the CURRENT attempt at this milestone was submitted (every submit,
   * bounces included). The proof readers measure freshness against this: a
   * verdict earned before a bounce describes the game before the sprint
   * changed it again (Codex 2026-09-11 B#4).
   */
  attemptStartedAtMs?: number;
  /** How many times the time-box has forced a scope-narrowing escalation. */
  timeBoxEscalations?: number;
  /**
   * The requirement rows this milestone owns (`RequirementRow.rid`), in GDD
   * order. Its green has to come from these passing.
   */
  requirementIds?: string[];
  /**
   * The rows the CURRENT attempt's prompt was built with, recorded at every
   * submit while the gate is not off: the only rows that attempt is judged on
   * (`rowsJudgedFor`). A row owned after the prompt was sent waits for the
   * next submit, which shows it. Undefined for an attempt submitted before
   * this was recorded: it is judged on the rows as owned.
   */
  promptedRequirementIds?: string[];
  /** Project-relative path of this milestone's acceptance file, under ACCEPTANCE_DIR. */
  acceptanceFile?: string;
  /** The scope gate's last verdict on this milestone; in shadow it is recorded and not acted on. */
  scopeVerdict?: ScopeVerdictRecord;
  /** Bounces the scope gate has sent back; the first is free. */
  scopeBounces?: number;
  /**
   * Set when the milestone's budget ran out on failing rows. A parked
   * milestone is `failed`, its rows are queued and the ladder moves on;
   * delivery stays held by the queued rows.
   */
  parked?: ParkedRecord;
  /** How its green was judged: on the carried terminal key and owned rows, or before the gate existed. */
  judgementBasis?: JudgementBasis;
  /** The milestone this one was split from when that one's time box ran out. */
  timeBoxSplitFrom?: string;
  /** Writer calls spent repairing this milestone's acceptance checks. */
  writerRepairs?: WriterRepairs;
  /**
   * Uncharged resubmits the scope gate spent on a measurement the machine
   * could not take (no runner, a run it did not admit, a crash of the
   * runtime). One, then the milestone parks: an uncharged retry with no
   * bound is how a sprint is resubmitted for ever.
   */
  scopeResubmits?: number;
}

export interface Campaign {
  id: string;
  /** Origin conversation — approval gate and reports are delivered here. */
  chatId: string;
  channelType: string;
  userId: string;
  conversationId?: string;
  projectRoot: string;
  state: CampaignState;
  /** Raw idea text (idea mode). */
  ideaText?: string;
  /**
   * WHICH DOOR THIS CAMPAIGN CAME THROUGH, as intake decided: an idea the
   * system drafts a design for, a design the message named plainly, or one it
   * named in any other form and so confirmed at the gate first.
   *
   * Recorded because it could not be inferred: a campaign started from a
   * named design carries `gddPath`, and so does one whose design was drafted
   * and approved, so "one message was enough" was unanswerable from the store
   * (measured 2026-10-14 against the north-star scorecard's rung 2). Absent on
   * every campaign from before it was recorded.
   */
  startedFrom?: "idea" | "named-design" | "confirmed-design";
  /** Project-relative path to the GDD once known (drafted or supplied). */
  gddPath?: string;
  /**
   * The gate holds a document the user named, to be confirmed as the design —
   * not a draft this system wrote. It is approved or cancelled, never revised:
   * a revision redrafts the gate's document in place, and here that is the
   * user's own file.
   */
  gddToConfirm?: boolean;
  /** How the plan covers the GDD's measured section inventory (2026-09-10). */
  planCoverage?: { covered: number; total: number; uncovered: string[]; excluded: string[]; minMilestones: number; maxMilestones: number };
  /** The GDD's full text as it was taken in (supplied, or read from docs at intake). */
  gddText?: string;
  /**
   * sha256 of the APPROVED document — the text the plan and every gate were
   * built on. The file on disk is what workers read and what the gates judge;
   * when its hash no longer matches, the delivery is judged against a
   * document nobody approved, which is a named missing proof until the
   * amendment is acknowledged (plan 1.9 / audit 06.2 / D06).
   */
  gddSha256?: string;
  /** Bumped on approval and on every amendment: a save from behind it does not overwrite the newer document (round 7 #7). */
  gddRevision?: number;
  /** Task id of the in-flight GDD draft (drafting-gdd state). */
  draftTaskId?: string;
  /** Number of GDD draft rounds (feedback loops at the approval gate). */
  draftAttempts: number;
  /**
   * When the draft path first deferred to the executor's pending keep-alive
   * retry for the current settle cycle (epoch ms) — the draft counterpart of
   * `CampaignMilestone.reconcileDeferredSince`. Time-bounded deferral;
   * cleared when an outcome is finally judged or a new draft is issued.
   */
  draftDeferredSince?: number;
  milestones: CampaignMilestone[];
  /** Index into milestones of the current/next work item. */
  currentMilestone: number;
  createdAt: number;
  updatedAt: number;
  lastError?: string;
  /**
   * When set on a `failed` campaign: the self-revival appointment (epoch ms).
   * Armed when the stop was a full provider outage; cleared on any revive.
   */
  autoReviveAt?: number;
  /**
   * True only once the delivery report has actually been handed to the
   * messenger without error. A `done` campaign whose flag is unset lost its
   * report to a crash or a messenger failure and is re-reported at boot —
   * done campaigns are not active, not revivable and not queryable, so
   * nothing else would ever notice (audited 2026-09-02).
   */
  /**
   * Consecutive self-revivals spent on proofs this machine cannot produce
   * (no Unity, no builder, an artifact it cannot execute). Past
   * MAX_UNMEASURABLE_REVIVES the campaign stops and asks a person instead of
   * retrying forever (Codex 2026-09-11 C#2).
   */
  unmeasurableRevives?: number;
  /**
   * Self-revivals spent on an ORDINARY implementation failure — a sprint that
   * ran out of attempts on a healthy chain. Without this the campaign ended
   * `failed` with no revival at all and waited for a person to type "kampanya
   * devam", which is not autonomy (Codex 2026-09-11 F#1).
   */
  implementationRevives?: number;
  /**
   * Coverage gaps the audit named and no round has scheduled yet. Persisted
   * because the round budget used to strip them: nine gaps, two rounds of
   * four, and the ninth was never scheduled — the next audit was skipped as
   * "round budget spent" and the campaign delivered `done` with a
   * requirement it had explicitly identified as missing (Codex 2026-09-11
   * F#9). A known gap is drained, never dropped.
   */
  pendingCoverageGaps?: string[];
  /**
   * Delivery rounds spent on the SAME missing proofs. The "resumes by itself
   * with a fresh budget" path had no durable counter at all: 100 completed
   * sprints produced 100 submissions and the campaign never stopped, once a
   * repeatable missing proof stopped counting as unmeasurable (Codex
   * 2026-09-11 H#1). Progress — a different set of missing proofs — starts the
   * budget again, so a campaign that is getting somewhere is never stopped by
   * it.
   */
  deliveryRevives?: number;
  /**
   * EVERY delivery round this campaign has run, whatever the proofs were.
   *
   * The per-signature counter above gives a newly-identified defect its own
   * patience, which is right — but two defects that alternate ("actions, no
   * frames", then "frames, no actions") each reset it, and twelve rounds ran
   * with the counter stuck at one (Codex 2026-09-11 O#5). This one never
   * resets, so the bouncing ends even when the identity keeps changing.
   */
  deliveryRoundsTotal?: number;
  /**
   * When a PERSON's stop was recorded, and which generation of this campaign
   * it belongs to.
   *
   * The stop used to be applied only when its queued handler ran, so a
   * completion ahead of it in the queue reached `done` first and the stop then
   * saw a finished campaign and returned — and a stop queued before a person
   * revived the campaign was replayed into the NEW generation, failing work
   * nobody had cancelled (Codex 2026-09-11 L#3). The stop is persisted the
   * moment it is seen; the generation says which campaign it was meant for.
   */
  stopRequestedAt?: number;
  stopGeneration?: number;
  /** The missing proofs the last delivery round ended with, to detect progress. */
  deliveryProofsSignature?: string;
  deliveryReported?: boolean;
  /**
   * The independent reviewer's verdict text for the last delivery report
   * (Codex / gpt-6-astra, read-only), or the reason it could not run.
   * Rendered verbatim in the report; never folded into the campaign's own verdict.
   * `gate` is what its findings tail did to the requirement ledger: rows reopened or added, and what was only disclosed.
   */
  independentReview?: {
    ok: boolean;
    model: string;
    text: string;
    ms: number;
    error?: string;
    gate?: { reopened: string[]; added: string[]; disclosed: string[]; mode?: "shadow" | "on" };
  };
  /**
   * Set when the GDD-coverage audit did NOT run clean (skipped, budget spent,
   * or errored). Rendered in the delivery report so an unaudited delivery
   * cannot read like an audited one.
   */
  coverageAuditNote?: string;
  /**
   * Set when the persisted requirement queue held something the reader could
   * not use. An unreadable obligation set used to hydrate as an empty one, so
   * requirements a previous run had discovered simply stopped existing (Codex
   * 2026-09-12 AD#18). Derived at load, never a column: it clears as soon as
   * a readable queue is written.
   */
  coverageQueueUnreadable?: boolean;
  /**
   * The GDD's requirement rows, read from the approved `gddText` (never the
   * copy on disk), with each row's owner, checks and last result.
   */
  requirements?: RequirementLedger;
  /**
   * Set when the persisted ledger could not be read — derived at load like
   * `coverageQueueUnreadable`, never a column. An unreadable ledger is not an
   * empty one.
   */
  requirementsUnreadable?: boolean;
  /**
   * Row ids whose system-written check could not be made to work; a person
   * decides. Derived at load from the ledger rows whose status is
   * `check-fault` (`checkFaultsOf` in campaign-storage.ts), never a column: a
   * fault persists only as that row status, so set the row, not just this list.
   */
  checkFaults?: string[];
  /**
   * When the scope gate first DECIDED for this campaign (mode on, epoch ms):
   * the delivery counters started again then, once. Shadow records verdicts
   * and decides nothing, so it does not stamp this.
   */
  scopeGateSince?: number;
  /**
   * Which sessions have been PLAYED TO AN OUTCOME, accumulated across runs,
   * and the artifact they were measured on.
   *
   * One play run covers a batch bounded by its own wall-clock budget, so a
   * game bigger than that batch is only fully played across several runs —
   * and nothing remembered which ones had been played, so session 13 of a
   * 13-level game was never played at all (Codex 2026-09-13 AJ#11). Coverage
   * of one build says nothing about the next, which is why the artifact it
   * was measured on is part of it.
   */
  /**
   * Session coverage accumulated across runs. `artifact`/`indices` are the
   * last artifact remembered (the shape older rows carry); `byArtifact` keys
   * every artifact's coverage by its digest, so two targets never share one
   * count (plan 1.10).
   */
  verifiedSessions?: {
    artifact: string;
    indices: number[];
    byArtifact?: Record<string, number[]>;
    /** The catalogue each artifact reported, by digest: a count read on another build is not this build's (plan 0-B.4). */
    catalogueByArtifact?: Record<string, number>;
    /** The worst timing each artifact has shown across gates: a 10 fps session must not vanish behind a later 60 (round 6 #22). */
    perfByArtifact?: Record<string, { avgFps?: number; worstFrameMs?: number; bootSeconds?: number }>;
  };
}

// =============================================================================
// PLANNER OUTPUT (external data — Zod-validated)
// =============================================================================

export const milestonePlanSchema = z.object({
  title: z.string().min(1).max(200),
  prompt: z.string().min(40).max(8000),
  /**
   * The GDD section headings this sprint covers, as the document spells them
   * (2026-09-10). Until then a milestone was {title, prompt} only, so which
   * sections a plan covered could not be asked of anything but a later LLM.
   */
  coveredSections: z.array(z.string().min(1).max(160)).max(40).default([]),
  /** Concrete things this sprint leaves behind: scenes, prefabs, systems, screens, clips. */
  deliverables: z.array(z.string().min(1).max(200)).max(30).default([]),
});

export const milestoneLadderSchema = z.object({
  milestones: z.array(milestonePlanSchema).min(2).max(24),
  /** What the planner dropped because the GDD explicitly excludes it, with the GDD's reason. */
  excluded: z.array(z.string().min(1).max(200)).max(30).default([]),
});

export type MilestoneLadder = z.infer<typeof milestoneLadderSchema>;

/** A validated ladder plus what the measured GDD scope says about it. */
export interface PlannedLadder extends MilestoneLadder {
  /** GDD headings no milestone claims, after one re-plan asked for them. */
  readonly uncoveredSections: string[];
  /** Headings the GDD has (trivial apparatus removed). */
  readonly totalSections: number;
  readonly minMilestones: number;
  readonly maxMilestones: number;
}

// =============================================================================
// FACTORY
// =============================================================================

let campaignCounter = 0;

export function generateCampaignId(): string {
  campaignCounter += 1;
  return `campaign_${Date.now()}_${campaignCounter.toString(36)}${Math.random()
    .toString(36)
    .slice(2, 6)}`;
}

/** The campaign's view of a unity_playthrough verdict (see playthrough-verdict.ts). */
export interface PlaythroughEvidence {
  /** A verdict for THIS sprint exists and was readable. */
  found: boolean;
  /** The file exists but predates the sprint. */
  stale?: boolean;
  unreadable?: boolean;
  /** sha256 of the exact bytes this reading parsed — what a receipt is held against. */
  bytesSha256?: string;
  /** What the batch plan changed about the allowance this run was given (round 5 #11). */
  allowanceNote?: string;
  ok?: boolean;
  reasons?: string[];
  scene?: string;
  session?: number;
  /** PlaythroughOutcome name the driver reported: Won, Lost, Ended (None while unfinished). */
  outcome?: string;
  /** IsSessionActive read after boot, before StartSession: does the game start play by itself? */
  autoStarted?: boolean;
  actions?: number;
  /** Why the test could not drive at all (no driver registered, no scene, no bootstrapper). */
  missing?: string;
  frames?: { count: number; flat: number; maxMotionShare: number };
  /**
   * Strada.Core.Play.ISessionCatalog.SessionCount when the game registers
   * one; absent when it does not (the level count is then not measurable).
   */
  sessionCount?: number;
  /** Every session the run played: index, outcome (None = never ended), actions. */
  /**
   * `index` and `actions` are OPTIONAL on purpose: a record that omitted them
   * used to be read as index 0 with 0 actions, which is a played level as far
   * as a counter is concerned (Codex 2026-09-11 E#7). Absent stays absent.
   */
  sessions?: Array<{
    index?: number;
    outcome: string;
    actions?: number;
    /**
     * OPTIONAL for the same reason as `index`: a record that omits the clock
     * used to be read as a zero-second session, which a duration floor then
     * dropped as "not a real number" — so a session that took no time at all
     * and a session nobody timed were the same thing, and neither failed
     * (Codex 2026-09-12 AC J4.3).
     */
    seconds?: number;
    reachedOutcome?: boolean;
    /**
     * Whether this session IS the content the run asked for. False when the
     * run adopted a session the game had already started and nothing could
     * identify it (Strada.Core.Play.IActiveSession); absent on records from
     * producers that do not report it yet (Codex 2026-09-12 X).
     */
    identityVerified?: boolean;
    requestedIndex?: number;
    /**
     * WHERE the identity came from: "active-session" (the game named this
     * session), "start-acceptance" (the driver's request was accepted and the
     * game registers no identity service) or "unverified". A verified flag
     * alone could not tell a game that CONFIRMED the content from one that
     * merely did not deny it (Codex 2026-09-12 AC J1).
     */
    identitySource?: string;
    /** The index the game itself reported as active, when it can report one. */
    observedIndex?: number;
    /**
     * What the RUNNER saw of the loaded content — the active scene, its root
     * objects, how much draws — independently of the game's own claim about
     * which session it started. Two sessions with the SAME fingerprint are one
     * level played twice (Codex 2026-09-13 AG#1).
     */
    contentFingerprint?: string;
  }>;
  /**
   * What was on screen at the end of play (2026-09-10): world renderers, the
   * sprite/mesh names they bind, engine primitives, audio. The file scan
   * cannot see what code instantiates; this can.
   */
  runtime?: RuntimeSceneDump;
  /**
   * Boot time and frame timing of the play-through. `medium` names the
   * conditions (the editor in play mode under -batchmode): boot time and
   * hitches transfer to the player, the average frame rate is a floor.
   */
  perf?: PlaythroughPerf;
  measuredAt?: string;
}

export interface RuntimeSceneDump {
  renderers: number;
  worldRenderers: number;
  spriteRenderers: number;
  meshRenderers: number;
  canvases: number;
  particleSystems: number;
  audioSources: number;
  audioPlaying: number;
  sprites: string[];
  meshes: string[];
  primitiveMeshes: number;
}

/** The phone platform chosen for a design that names none, and what became of its build. */
export interface PhoneBuildRecord {
  readonly platform: "android" | "ios";
  /** `project`: the project's own build is already for it. `not-built`: this machine could not. */
  readonly outcome: "project" | "built" | "failed" | "not-built";
  /** The platforms this Editor has no build support for, in the builder's words. */
  readonly missing?: readonly string[];
  /** Why this platform's build was not made or did not pass. */
  readonly why?: string;
  /** It is, or was to be, a simulator export. */
  readonly simulatorSdk?: true;
}

export interface PlayerBuildEvidence {
  /**
   * The producer's RECEIPT for this dispatch, verbatim, when it emitted one:
   * the bytes Strada.Brain holds against the ticket it issued (Codex
   * 2026-09-12 AC Job 2). Absent from producers that do not stamp receipts.
   */
  readonly receipt?: string;
  /** The target the campaign ASKED for, from the GDD's platform (Codex 2026-09-11 B#11). */
  readonly requestedTarget?: string;
  /**
   * Platforms the document asked for and this build is not. Structured rather
   * than a sentence in `reasons`, because a FAILED build renders only its
   * first two reasons and the disclosure vanished exactly when the campaign
   * needed it (Codex 2026-09-11 J#21).
   */
  readonly unbuiltTargets?: readonly string[];
  /**
   * Every target this build produced an artifact for, in request order. The
   * evidence carried ONE artifact — the first target's — so a second required
   * platform was built and never played, and a player that crashed at launch
   * there was invisible to the gate (Codex 2026-09-12 W#11).
   */
  readonly artifacts?: ReadonlyArray<{ readonly target?: string; readonly artifactPath: string; readonly iosSdk?: string }>;
  /** The SDK the builder says an iOS export was made for; an older one says none. */
  readonly iosSdk?: string;
  /** The exit code the builder's own report states, when it wrote one. */
  readonly builderExitCode?: number;
  /** Set when the design asks for a phone and names no system (phone-build.ts). */
  readonly phoneBuild?: PhoneBuildRecord;
  /** The build tool ran to a verdict (ok or failed). false = could not run / not attempted. */
  ran: boolean;
  ok?: boolean;
  reasons?: string[];
  target?: string;
  /** Absolute path of the artifact on disk, when built. */
  artifactPath?: string;
  sizeBytes?: number;
  durationMs?: number;
  scenes?: number;
  /** Why it did not run, or the tool's first line. */
  detail?: string;
  measuredAt?: string;
}

export interface PlaythroughPerf {
  medium: string;
  bootSeconds?: number;
  playSeconds: number;
  playFrames: number;
  avgFps?: number;
  worstFrameMs?: number;
}
