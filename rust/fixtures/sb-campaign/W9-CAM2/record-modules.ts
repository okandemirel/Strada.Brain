// Records the string and ladder helpers of campaign-manager.ts. SB_SEED draws held-out inputs.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { original } from "./probe.js";
import { encodeRequirement, mintRequirementId } from "../../../../src/campaign/requirement-identity.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const m = await original([
  "playthroughFailureTag", "coverageGapItems", "normalizeRel", "capitalised", "heldDocumentName", "GDD_DRAFT_PROMPT",
  "DRAFTED_GDD_PATH_RE", "GDD_NAME_RE", "gddNameDistance", "APPROVE_RE", "REVISE_RE", "AMEND_GDD_RE", "REVIVE_RE", "CANCEL_RE",
  "NOT_A_PLAYER_HERE_RE", "UNRUNNABLE_HERE_RE", "UNMEASURABLE_PROOF_RE", "coverageGapOf", "min2", "max2",
  "pathIsInsideProject", "readGddFile", "locateNamedGdd", "sameProjectRoot", "quoteGddFor", "currentTestRef", "checkBytesSha",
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
// Requirements few enough to meet again, some of them carrying an identity.
const ASKS = ["Boss Alpha: absent", "Boss Beta: absent", "13 levels, attempt 2", "13 levels", "20 levels", "Assets/Art/Hero.png", "assets/art/hero.png", "  the  fog  ", "a lamp — try 3 of 5", "wind (round 4)", "save at 2026-09-12T10:00:00Z", "run abcdef12"];
const ask = () => {
  const words = chance(0.5) ? ASKS[int(2)]! : pick(ASKS);
  if (chance(0.55)) return words;
  const id = mintRequirementId(words, 1 + int(2));
  return encodeRequirement({ id, lineage: chance(0.5) ? id : mintRequirementId(pick(ASKS), 1), text: words } as any);
};
const asks = (max = 4) => Array.from({ length: int(max) }, ask);
const idOf = (encoded: string) => / rid:?(\S+)|rid:(\S+)/.exec(encoded)?.slice(1).find(Boolean) ?? encoded;
const milestone = (i: number) => {
  const out: any = { id: chance(0.7) ? `mcov${1 + int(3)}.${i + 1}` : `m${i + 1}`, title: chance(0.3) ? `Coverage completion 1.${i} — ${text(2)}` : text(3), prompt: chance(0.5) ? `do it${pick(["\n", "\r\n"])}- ${chance(0.7) ? ask() : text(2)}${pick(["\nmore", "\r\nmore", ""])}` : text(4), status: pick(["pending", "running", "green", "green", "failed"]), attempts: int(3) };
  if (chance(0.5)) out.coverageGap = chance(0.8) ? (chance(0.5) ? m.capabilityGapWork(ASKS[int(2)]) : ask()) : text(3);
  if (chance(0.4)) out.capabilityGap = chance(0.7) ? ASKS[int(2)] : pick(ASKS);
  if (chance(0.3)) out.requirementIds = asks(3).map(idOf);
  if (chance(0.3)) out.fromAudit = true;
  if (chance(0.3)) out.attemptStartedAtMs = 1000 + int(4);
  if (chance(0.3)) out.startedAtMs = 2000 + i;
  if (chance(0.1)) out.coverageClosed = chance(0.5);
  return out;
};
const ladder = () => Array.from({ length: int(8) }, (_, i) => milestone(i));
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
each("ladder", 250, () => ({ milestones: ladder(), candidates: [...list(3), ...asks(6)], reopen: chance(0.5), requirement: ask(), named: [...list(2), ...asks(5)], pending: chance(0.6) ? asks(4) : null }), (i) => {
  const out: any = {
    unscheduled: m.unscheduledGaps(i.candidates, i.milestones, { reopenCompleted: i.reopen }),
    budget: m.withRepairBudget(i.candidates, i.milestones),
    repairs: m.repairsForRequirement(i.milestones, i.requirement),
    requirements: i.milestones.map((x: any) => m.coverageRequirementOf(x)),
    gaps: i.milestones.map((x: any) => m.coverageGapOf(x)),
    items: i.milestones.map((x: any) => m.coverageGapItems(x)),
    runIds: i.milestones.map((x: any) => m.attemptRunId(x)),
    restored: m.restoreLegacyWordings({ milestones: i.milestones, pendingCoverageGaps: i.pending ?? undefined }, i.named),
  };
  const changed = m.reconcileCapabilityGaps(i.milestones);
  out.reconciled = { changed, milestones: i.milestones.map((x: any) => [x.status, x.capabilityGap ?? null]) };
  return out;
});
each("closure", 40, () => ({ closed: pick([true, false, null]), at: pick([null, "a", "b", ""]), now: pick(["a", "b", ""]) }), (i) =>
  m.closureHolds({ coverageClosed: i.closed ?? undefined, coverageClosedRevision: i.at ?? undefined }, i.now));
each("quote", 60, () => {
  const blocks = Array.from({ length: 1 + int(9) }, () => pick(["## The lamp", "# Fog", "    # not a heading", "The lamp burns oil and the keeper trims it.", "Fog hides the ships 😀 near the reef.", "Boss Alpha walks the reef at night.", " ", "wind"]));
  return { gdd: blocks.join(pick(["\n\n", "\n \n", "\n\n\n"])), topic: pick(["the lamp oil", "Boss Alpha: absent", "fog", "nothing here"]), budget: pick([10, 40, 80, 200]) };
}, (i) => m.quoteGddFor(i.gdd, i.topic, i.budget));
record.case("quote default budget", "quote", { gdd: "The lamp. ".repeat(2401), topic: "wind", budget: null }, () => m.quoteGddFor("The lamp. ".repeat(2401), "wind"));

const row = (i: number) => {
  const encoded = ask();
  const outcome = pick(["pass", "pass", "pass", "fail", "flaky", "check-fault"]);
  const test = (more: object) => ({ kind: "test", testName: `T${i}`, path: "Assets/T.cs", bodySha: `b${i}`, ...more });
  return {
    rid: chance(0.5) ? idOf(encoded) : `req-00${i}-x`, encoded, text: "t", section: "s", line: 1, span: { start: 0, end: 1 },
    kind: pick(["rule", "rule", "constant", "claim", "aspiration", "judgement"]), source: "gdd", ownership: [], gddSha256: "s", gddRevision: 1,
    status: pick(["open", "passing", "passing", "failing", "check-fault", "waived", "excluded"]),
    checks: pick([[], [test({})], [test({})], [test({ supersededAtMs: 5 })], [test({ supersededAtMs: 5 }), test({})], [test({ weak: "w" })], [{ kind: "scenario", requirement: "r" }]]),
    ...(chance(0.85) ? { last: { revision: pick(["r1", "r1", "r2"]), atMs: 1, outcome, detail: "" } } : {}),
  };
};
each("rows", 120, () => {
  const rows = Array.from({ length: 1 + int(6) }, (_, i) => row(i));
  return { ledger: { version: 1, gddSha256: "s", gddRevision: 1, extractedAtMs: 1, rows, overflow: { count: 0, sections: [] }, numberingGaps: [], llmAdded: 0 }, ids: chance(0.5) ? [pick(rows).rid, "none"] : null, gap: pick([null, "", ask(), pick(rows).encoded]), revision: pick(["r1", "r1", "r2", "", " "]) };
}, (i) => ({
  carried: m.rowsCarriedBy(i.ledger, { requirementIds: i.ids ?? undefined, coverageGap: i.gap ?? undefined }).map((r: any) => i.ledger.rows.indexOf(r)),
  open: m.openLedgerRows(i.ledger, i.revision).map((r: any) => i.ledger.rows.indexOf(r)),
  current: i.ledger.rows.map((r: any) => r.checks.indexOf(m.currentTestRef(r))),
}));

record.case("checkSha", "checkSha", { sha256: "beef" }, () => m.checkBytesSha({ sha256: "beef" }));

// The documents on disk. "<root>" is a throwaway folder that holds the project and what is beside it.
const DISK: [string, string, string?][] = [
  ["file", "project/docs/GDD.md", "\ufeff# Lamp"], ["file", "project/docs/Two.md", "a"], ["file", "project/docs/Two.txt", "b"], ["file", "project/Plain.pdf", "c"],
  ["file", "project/docs/..design/In.md", "in"], ["bytes", "project/docs/Bad.md", "4142ff43e282"], ["dir", "project/design"], ["dir", "project/docs/Folder.md"],
  ["file", "outside/victim.md", "victim"], ["dir", "outside/empty"], ["file", "home/Home_GDD.md", "home"],
  ["link", "project/docs/Leaf.md", "<root>/outside/victim.md"], ["link", "project/docs/Gone.md", "<root>/outside/new.md"], ["link", "project/docs/Later.md", "../design/Later.md"],
  ["link", "project/docs/Up.md", "../../outside/victim.md"], ["link", "project/out", "<root>/outside/empty"], ["link", "project/missing-dir", "design/not-there"],
  ["link", "project/loop-a", "loop-b"], ["link", "project/loop-b", "loop-a"], ["link", "project/self", "."], ["link", "alias", "project"], ["link", "home/InProject.md", "<root>/project/docs/GDD.md"],
  ...Array.from({ length: 11 }, (_, i) => ["link", `project/hop${i}`, i === 10 ? "design/end.md" : `hop${i + 1}`] as [string, string, string]),
];
const NAMES = [
  "docs/GDD.md", "./docs//GDD.md", "docs\\GDD.md", "GDD", "GDD.md", "docs/GDD", "Two", "docs/Two", "docs/Two.txt", "Plain", "Plain.pdf", "docs/Folder.md", "docs/..design/In.md", "docs/Bad.md",
  "../outside/victim.md", "docs/../../outside/victim.md", "<root>/project/docs/GDD.md", "<root>/alias/docs/GDD.md", "<root>/outside/victim.md", "<root>/project/docs/GDD", "docs/Leaf.md", "docs/Leaf", "docs/Gone.md", "docs/Later.md", "docs/Up.md",
  "out/x.md", "out", "missing-dir/x.md", "missing-dir", "loop-a", "loop-a/x.md", "self/docs/GDD.md", "hop0", "hop1", "hop2", "hop3", "hop2/below.md", "", ".", "..", "new/deep/New_GDD.md", "docs/GDD.md/under.md", "docs/Two.v2",
  "https://example.com/GDD.md", "file:///x.md", "C:\\docs\\GDD.md", "c:/GDD.md", "~/Home_GDD.md", "~\\Home_GDD.md", "~/InProject.md", "~", "~x/GDD.md", "docs/", "docs/None.md", "None", "docs/Tasarım.md", "docs/a.b.c",
];
const onDisk = (call: (root: string, fill: (s: string) => string) => unknown) => {
  const root = mkdtempSync(join(tmpdir(), "cam2-disk-"));
  const fill = (s: string) => s.split("<root>").join(root);
  const home = process.env.HOME;
  const profile = process.env.USERPROFILE;
  try {
    for (const [kind, at, what] of DISK) {
      const path = join(root, at);
      mkdirSync(kind === "dir" ? path : dirname(path), { recursive: true });
      if (kind === "file") writeFileSync(path, what!);
      if (kind === "bytes") writeFileSync(path, Buffer.from(what!, "hex"));
      if (kind === "link") symlinkSync(fill(what!), path);
    }
    process.env.HOME = join(root, "home");
    // `os.homedir()` reads this one on Windows.
    if (process.platform === "win32") process.env.USERPROFILE = join(root, "home");
    return JSON.parse(JSON.stringify(call(root, fill)).split(root).join("<root>"));
  } finally {
    process.env.HOME = home;
    if (process.platform === "win32") process.env.USERPROFILE = profile;
    // Windows removes no folder a store still holds open; the recorder's own folder goes with it.
  try { rmSync(root, { recursive: true, force: true }); } catch { /* left behind */ }
  }
};
const after = (path: string) => {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return null;
  }
};
for (const [n, name] of NAMES.entries()) {
  for (const project of n % 4 === 0 ? ["project", "alias", "project/", "absent"] : ["project"]) {
    record.case(`disk ${project} ${name}`, "disk", { disk: DISK, project, name }, () => onDisk((root, fill) => {
      const at = `${root}/${project}`;
      const named = fill(name);
      const keep = (text: string) => m.CampaignManager.prototype.keepGddText.call({ projectRoot: at }, text, named) ?? null;
      return {
        inside: m.pathIsInsideProject(at, named),
        read: m.readGddFile(at, named) ?? null,
        located: m.locateNamedGdd(at, named),
        same: [m.sameProjectRoot(at, `${root}/project`), m.sameProjectRoot(at, named)],
        distance: m.gddNameDistance(name),
        // Last, because it writes: the text that is there already, then another.
        kept: [keep("\ufeff# Lamp"), keep("new 😀 text")],
        after: after(join(at, named)),
        victims: [after(join(root, "outside/victim.md")), after(join(root, "outside/new.md")), after(join(root, "project/design/Later.md"))],
      };
    }));
  }
}
record.write();
