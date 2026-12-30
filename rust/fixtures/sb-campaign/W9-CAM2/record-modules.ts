// Records the string and ladder helpers of campaign-manager.ts. SB_SEED draws held-out inputs.
import { original } from "./probe.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const m = await original([
  "playthroughFailureTag", "coverageGapItems", "normalizeRel", "capitalised", "heldDocumentName", "GDD_DRAFT_PROMPT",
  "DRAFTED_GDD_PATH_RE", "GDD_NAME_RE", "gddNameDistance", "APPROVE_RE", "REVISE_RE", "AMEND_GDD_RE", "REVIVE_RE", "CANCEL_RE",
  "NOT_A_PLAYER_HERE_RE", "UNRUNNABLE_HERE_RE", "UNMEASURABLE_PROOF_RE", "coverageGapOf", "min2", "max2",
]);
const record = recorder("sb-campaign/W9-CAM2 (modules)");
const rand = random(Number(process.env.SB_SEED ?? 4177));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (p: number) => rand() < p;
pin({ now: 1_800_000_000_000, seed: 5 });

const PIECES = [
  "All providers failed or unavailable", "stalled without making progress", "made no progress for 600000ms", "Görev ilerleme kaydetmeden takıldı",
  "blocked:provider_unavailable", "quota", "rate limit", "cooldown", "provider", "Task execution failed", "“All providers failed or unavailable”",
  "capability gap: no tool renders audio", "CAPABILITY-GAP", "capability_gap(x)", "not a player this machine can run", "nothing was played",
  "cannot run on this host", "no verdict", "left no", "could not be measured", "not measured", "unmeasurable", "timed out", "exit code 3",
  "compile errors", "error CS0246", "PlayMode tests failed", "screenshot", "missing", "frame", "captured", "revision abc123", "rev 1a2b3c4d",
  "docs/GDD.md", "`Docs/Game_Design_Doc.md`", "(plans/x-gdd-v2.md)", "a\\b\\GDD.md", "notes.md,", "archive/GDD.md", "§7.4", "G-04",
  "art", "sprite", "sprites", "artifact", "texture", "placeholder art", "3D model", "model of damage", "UI icon", "animation state machine", "sound",
  "ses", "görsel", "Coverage completion 2.1 — ", "- ", "\n", "\r\n", "\n\n", ": ", " - ", " — ", ". ", '"', "  ", "\t", "İ", "😀", "",
  "TIME BOX (6h 12m, 2): narrow the work. A small green step beats another broad attempt.", "TIME BOX EXHAUSTED (13h): stop",
  "evet", "onay", "yes!", "approved.", "lgtm", "go ahead", "revise: harder", "Değiştir — daha kısa", "change-", "revize:",
  "/campaign amend gdd", "amend the gdd.", "gdd amendment", "gdd değişikliğini onayla", "kampanya devam", "KAMPANYAYI DEVAM ETTİR", "campaign resume please",
  "resume campaign", "kampanya iptal", "kampanya durdur!", "cancel the campaign", "stop campaign", " ",
];
const text = (max = 6) => Array.from({ length: int(max) + (chance(0.9) ? 1 : 0) }, () => pick(PIECES)).join(chance(0.5) ? " " : "");
const list = (max = 4) => Array.from({ length: int(max) }, () => text(3));
const milestone = (i: number) => {
  const out: any = { id: `m${i + 1}`, title: chance(0.3) ? `Coverage completion 1.${i} — ${text(2)}` : text(3), prompt: chance(0.5) ? `do it\n- ${text(2)}\nmore` : text(4), status: pick(["pending", "running", "green", "failed"]), attempts: int(3) };
  if (chance(0.4)) out.coverageGap = text(3);
  if (chance(0.3)) out.fromAudit = true;
  if (chance(0.3)) out.attemptStartedAtMs = 1000 + i;
  if (chance(0.3)) out.startedAtMs = 2000 + i;
  if (chance(0.1)) out.coverageClosed = chance(0.5);
  return out;
};
const ladder = () => Array.from({ length: int(5) }, (_, i) => milestone(i));
const each = (name: string, count: number, make: () => any, call: (input: any) => unknown) => {
  for (let i = 0; i < count; i++) {
    const input = make();
    // Each call gets its own copy: some of them change what they are given.
    record.case(`${name} ${i}`, name, input, () => call(structuredClone(input)));
  }
};

each("text", 500, () => ({ text: text() }), ({ text: t }) => ({
  capabilityGapIn: m.capabilityGapIn(t) ?? null,
  stripTimeBox: m.stripTimeBoxDirectives(t),
  unmeasurable: m.hasUnmeasurableProof([t]),
  playthroughTag: m.playthroughFailureTag(t),
  capabilityWork: m.capabilityGapWork(t),
  artGap: m.isArtGap(t),
  requirementKey: m.requirementKey(t),
  gapKey: m.gapKey(t),
  normalizeRel: m.normalizeRel(t),
  capitalised: m.capitalised(t),
  nameDistance: m.gddNameDistance(t),
  gddName: m.GDD_NAME_RE.test(t),
  drafted: [...t.matchAll(m.DRAFTED_GDD_PATH_RE)].map((x: any) => x[1]),
  held: m.heldDocumentName({ gddPath: t }),
  approve: m.APPROVE_RE.test(t.trim()),
  revise: m.REVISE_RE.exec(t.trim())?.[1]?.trim() ?? null,
  amend: m.AMEND_GDD_RE.test(t.trim()),
  revive: m.REVIVE_RE.test(t.trim()),
  cancel: m.CANCEL_RE.test(t.trim()),
  notPlayer: m.NOT_A_PLAYER_HERE_RE.test(t),
  unrunnable: m.UNRUNNABLE_HERE_RE.test(t),
  unmeasurableProof: m.UNMEASURABLE_PROOF_RE.test(t),
}));
each("outage", 250, () => ({ text: text(5), cooling: pick([0, 1, 60000]), since: pick([null, 0, 1_800_000, 1_800_001]), during: pick([0, 0, 2]) }), (i) =>
  m.isOutageCausedSettle(i.text, i.cooling, i.since ?? Number.POSITIVE_INFINITY, i.during));
each("draft-prompt", 30, () => ({ idea: text(), note: chance(0.5) ? text(2) : null, path: chance(0.5) ? pick(["docs/GDD.md", ""]) : null }), (i) =>
  m.GDD_DRAFT_PROMPT(i.idea, i.note ?? undefined, i.path ?? undefined));
each("proofs", 120, () => ({ before: text(3), after: text(3), missing: list(), structure: chance(0.3), compile: chance(0.3) }), (i) => ({
  span: m.proofsSpanTwoRevisions(i.before, i.after),
  signature: m.proofSignature(i.missing, { structureRefused: i.structure, compileBroken: i.compile }),
}));
each("ladder", 250, () => ({ milestones: ladder(), candidates: list(5), reopen: chance(0.5), requirement: text(2), named: list(3), pending: chance(0.6) ? list(3) : null }), (i) => {
  const out: any = {
    unscheduled: m.unscheduledGaps(i.candidates, i.milestones, i.reopen),
    budget: m.withRepairBudget(i.candidates, i.milestones),
    repairs: m.repairsForRequirement(i.milestones, i.requirement),
    requirements: i.milestones.map((x: any) => m.coverageRequirementOf(x)),
    gaps: i.milestones.map((x: any) => m.coverageGapOf(x)),
    items: i.milestones.map((x: any) => m.coverageGapItems(x)),
    runIds: i.milestones.map((x: any) => m.attemptRunId(x)),
    restored: m.restoreLegacyWordings({ milestones: i.milestones, pendingCoverageGaps: i.pending ?? undefined }, i.named),
  };
  const changed = m.reconcileCapabilityGaps(i.milestones);
  out.reconciled = { changed, milestones: i.milestones.map((x: any) => [x.status, x.coverageGap ?? null]) };
  return out;
});
each("closure", 40, () => ({ closed: pick([true, false, null]), at: pick([null, "a", "b", ""]), now: pick(["a", "b", ""]) }), (i) =>
  m.closureHolds({ coverageClosed: i.closed ?? undefined, coverageClosedRevision: i.at ?? undefined }, i.now));
record.write();
