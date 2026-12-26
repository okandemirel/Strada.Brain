// Records W6-ACC5 (batch-plan, scene-hygiene, campaign-status, build-status, delivery-package) at
// its public surface, collaborator calls included. Everything is invented. SB_SEED draws held-out
// inputs.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { planSessionBatch, largestDeadlineThatFits } from "../../../../src/campaign/batch-plan.js";
import { assessSceneHygiene, renderSceneHygiene } from "../../../../src/campaign/scene-hygiene.js";
import {
  buildCampaignStatus, describeBuild, formatCampaignStatus, formatDuration, formatGuardianStatus,
  formatMeasurement, isRevivable, summarizeClaims,
} from "../../../../src/campaign/campaign-status.js";
import { buildBuildStatus } from "../../../../src/campaign/build-status.js";
import {
  DeliveryPackageStore, assembleDeliveryPackage, collectFalseGreens, gatherDeliveryPackageFacts,
  renderDeliveryPackage,
} from "../../../../src/campaign/delivery-package.js";
import { encodeRequirement } from "../../../../src/campaign/requirement-identity.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC5");
const seed = Number(process.env.SB_SEED ?? 6105);
const rand = random(seed);
const NOW = 1_800_000_000_000;
pin({ now: NOW, seed: 1 });
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));
const maybe = <T>(key: string, value: () => T, odds = 2): Record<string, T> => (chance(odds) ? {} : { [key]: value() });
const times = (count: number, body: (i: number) => void) => { for (let i = 0; i < count; i++) body(i); };
let n = 0;
const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v));
const call = (op: string, input: unknown, run: (input: any) => unknown) => {
  const data = clone(input);
  record.case(`${op} ${n++}`, op, data, () => run(clone(data)));
};

const WORDS = ["ferry", "lantern", "İskele", "é", "😀", "𝕏", "\n", " ", "  ", "\t", "—", "`", "\"", "\\", "\u2028", "\u00a0", "x", "Contest"];
const words = (most = 6) => many(most, () => pick(WORDS)).join(pick([" ", ""]));
const text = () => pick([() => "", () => "  ", () => words(), () => words(), () => words(40), () => "a".repeat(int(3) * 80 + 79) + "😀" + words(), () => words(200)])();
const num = () => pick([0, 1, 2, 3, 5, 12, 1.5, -1, 1000, 59_999, 3_600_000, 1_700_000_000_000]);
const sha = () => pick(["a", "b", "c", "0"]).repeat(40);

// ---- batch plan -----------------------------------------------------------------------------------
const seconds = () => pick([0, 1, 45, 465, 1800, 2614, 2615, 2620, 2621, 2625, 2715, 3000, 4515, -5, -100, 45.5, 1e9]);
times(260, () => {
  call("plan", {
    ...maybe("catalogue", () => pick([0, 1, 2, 4, 12, 13, 26, 2.5, -1])),
    played: many(14, () => int(16)),
    ...maybe("roundSeconds", seconds),
    ...maybe("deadlineSeconds", seconds),
    ...maybe("bootSeconds", () => pick([0, 1, 30, 30.5, 600, 2600, 2700, 3000, -50])),
  }, (i) => planSessionBatch(i));
});
times(20, () => call("largest", { boot: seconds(), ...maybe("budget", () => pick([0, 100_000, 2_700_000, -1])) }, (i) => largestDeadlineThatFits(i.boot, i.budget)));

// ---- scene hygiene --------------------------------------------------------------------------------
const NAMES = ["Game", "Main", "Boot", "InitTestScene4d0f", "DockSmokeTest", "Contest", "Sandbox", "TideSandbox", "scratch2", "PlayGround", "debugMenu", "TESTScene", "TestSceneX", "My Game", "Level 2", "Smoke", "Test", "Ünite", "a.b"];
const scenePath = () => `Assets/${pick(["", "Scenes/", "Sandbox/", "Tests/x/"])}${pick(NAMES)}${pick([".unity", ".unity", ".UNITY", "", ".scene"])}`;
const sceneText = () => Array.from({ length: pick([0, 0, 1, 2, 3, 3, 4, 9]) }, () => pick(["GameObject:\n", "PrefabInstance:\n  x: 1\n", "GameObject: &1\r\n", "  GameObject:\n", "Camera:\n", "GameObject:\u2028"])).join("");
times(320, () => {
  const paths = many(pick([0, 1, 2, 3, 5, 16]), scenePath);
  const settings = chance(12) ? null : chance(15) ? words() : ["EditorBuildSettings:", "  m_Scenes:",
    ...paths.flatMap((p) => [`  - enabled: ${pick([1, 1, 1, 0])}`, `    path: ${p}${pick(["", "", " ", "\t"])}`]), ""].join(pick(["\n", "\n", "\r\n"]));
  const files: Record<string, string | null> = {};
  for (const p of paths) if (!chance(8)) files[p] = chance(8) ? null : sceneText();
  call("hygiene", { settings, settingsUnreadable: chance(15), files }, (i) => {
    const calls: string[] = [];
    const root = "/p/Game";
    const io = {
      exists: (p: string) => { calls.push(`exists ${p}`); return i.settings !== null; },
      readFile: (p: string) => {
        calls.push(`read ${p}`);
        if (p.endsWith("EditorBuildSettings.asset")) {
          if (i.settingsUnreadable) throw new Error("EACCES: permission denied");
          return i.settings as string;
        }
        const hit = Object.keys(i.files).find((k) => join(root, k) === p);
        if (hit === undefined || i.files[hit] === null) throw new Error("missing");
        return i.files[hit];
      },
    };
    const report = assessSceneHygiene(root, io as never);
    // The report is never serialized; its key order (an artefact of object spreads) is not compared.
    return { report: Object.fromEntries(Object.entries(report).sort(([a], [b]) => (a < b ? -1 : 1))), rendered: renderSceneHygiene(report), calls };
  });
});

// ---- campaign facts -------------------------------------------------------------------------------
const req = (t: string) => encodeRequirement({ id: "req-001-abc123abc123", lineage: "req-001-abc123abc123", text: t, gddSha256: "d".repeat(64), gddRevision: 3 });
const gap = () => pick([() => text(), () => req(text() || "Shop"), () => "Shop: absent", () => req("Lamp 😀 at dusk")])();
const playthrough = () => ({
  found: pick([true, true, true, false]),
  ...maybe("stale", () => chance(2), 4), ...maybe("unreadable", () => chance(2), 5),
  ...maybe("ok", () => chance(2), 4), ...maybe("reasons", () => many(3, text)), ...maybe("scene", text), ...maybe("session", num), ...maybe("outcome", () => pick(["", "Won", "Lost"])),
  ...maybe("autoStarted", () => chance(2)), ...maybe("actions", () => pick([0, 1, 60, 2.5])), ...maybe("missing", text, 3),
  ...maybe("frames", () => ({ count: num(), flat: num(), maxMotionShare: pick([0, 0.25, 1]) })),
  ...maybe("sessionCount", () => pick([0, 1, 3])),
  ...maybe("sessions", () => many(3, (i) => ({ index: i + 1, outcome: "Won", actions: 4, seconds: 9 }))),
  ...maybe("scenarios", () => many(5, () => ({
    id: pick(["menu-to-game", "win", "lose", "save-load", "scene-transition"]),
    status: pick(["reached", "refused", "not-measured", "not-reached"]),
    ...maybe("evidence", () => ({ ...maybe("frames", () => ({ ...maybe("before", () => int(9)), ...maybe("after", () => int(9)) })) })),
    ...maybe("reason", () => words() || "why"),
  })), 3),
});
const build = () => ({
  ran: pick([true, true, true, false]),
  ...maybe("ok", () => pick([true, true, false]), 4),
  ...maybe("reasons", () => pick([[], [""], ["", ""], [words()], ["9 errors", "b", "c", "d"], ["the GDD ALSO ASKS FOR iOS"], ["x", "Also asks for android"]])),
  ...maybe("unbuiltTargets", () => pick([[], ["iOS"], ["iOS", "Android"], [""]]), 3),
  ...maybe("target", () => pick(["", "StandaloneOSX", words()])),
  ...maybe("artifactPath", () => pick(["", "/p/Build/Game.app", "/p/Build/Game.exe", "/p/Build/g.apk", "/p/web/index.html", "/p/a b/Game.x86_64", "/p/out"]), 4),
  ...maybe("sizeBytes", () => pick([0, 1, 1_048_576, 5_000_000, 88_000_000, 52_428.8])),
  ...maybe("durationMs", () => pick([0, 499, 500, 1500, 2500, 118_000, -1500])),
  ...maybe("detail", () => pick(["", "no builder", words()])),
});
const milestone = (i: number) => ({
  id: pick([`m${i}`, `m${i}`, `m${i}`, ""]),
  title: text(), prompt: "p",
  status: pick(["pending", "running", "green", "green", "green", "failed"]),
  attempts: pick([0, 1, 2]),
  ...maybe("taskId", () => pick(["", "task_9", "task_12"]), 3),
  ...maybe("startedAtMs", () => pick([0, NOW - 7_200_000, NOW - 10_000_000_000, NOW + 5000]), 3),
  ...maybe("attemptStartedAtMs", () => pick([0, NOW - 60_000, 1234.5]), 4),
  ...maybe("timeBoxEscalations", () => pick([0, 1, 3]), 3),
  ...maybe("coverageGap", gap, 4), ...maybe("coverageClosed", () => chance(3) === false, 3), ...maybe("coverageClosedRevision", () => pick(["", sha(), "abc"]), 3),
  ...maybe("compileVerdict", () => ({ ok: chance(3) === false, ran: chance(4) === false, ...maybe("errors", () => pick([0, 3])), ...maybe("detail", () => pick(["", "no Unity"])), ...maybe("refused", () => pick(["", "STALE"]), 4) })),
  ...maybe("testVerdict", () => pick(["", "94 passed", "94 passed (PlayMode)", "12 passed (EditMode)"])),
  ...maybe("testVerdictUnfiltered", () => chance(3) === false),
  ...maybe("testFailures", () => many(7, () => words() || "T"), 3),
  ...maybe("visualEvidence", () => pick(["observed", "none-gate-not-demanded", "none-gate-spent"]), 3),
  ...maybe("visualVerdict", () => ({ status: pick(["accepted", "refused", "not-measured"]), detail: text(), ...maybe("reason", () => "no-frame"), ...maybe("unresolved", () => true), ...maybe("framePath", () => "/p/f.png") }), 4),
  ...maybe("placeholderArtAtStart", () => ({ sprites: num(), placeholders: num() }), 4),
  ...maybe("structureRefused", () => chance(2), 4), ...maybe("structureFindings", () => many(3, text), 4),
  ...maybe("sceneHygieneUnresolved", () => text(), 6),
  ...maybe("resultExcerpt", text, 4),
  ...maybe("playthroughVerdict", playthrough, 3), ...maybe("playerPlaythrough", playthrough, 4),
  ...maybe("buildVerdict", build, 3),
  ...maybe("gddClaims", () => many(5, () => pick(["fps: MET — 43", "rooms: NOT MET — 7 " + words(), "boot: NOT MEASURED — none", "odd line", "a: MET — b: NOT MET — c", words(60) + ": NOT MET — x"])), 3),
  ...maybe("deliveryProofsMissing", () => many(3, text), 4),
  ...maybe("deviceRuns", () => many(3, () => ({ platform: pick(["android", "ios"]), artifactPath: "/b/g.apk", status: pick(["ran", "defect", "unverified", "not-tried"]), detail: text() })), 4),
  ...maybe("scopeVerdict", () => ({ green: false, state: pick(["red", "unmeasurable", "check-fault"]), revision: "abc", reasons: many(2, () => ({ reasonClass: "red", code: "terminal", detail: words(), terminal: "error" })), atMs: 5, mode: pick(["shadow", "on"]) }), 4),
  ...maybe("parked", () => ({ atMs: 1, reasons: many(3, () => ({ reasonClass: "red", code: "terminal", detail: pick(["", text()]) })), queued: many(3, () => "r") }), 4),
  ...maybe("judgementBasis", () => pick(["typed", "legacy"]), 4),
});
const row = (i: number) => ({
  rid: `r${i}`, encoded: "e", text: "t", section: "S", line: 1, span: { start: 0, end: 1 },
  kind: pick(["rule", "rule", "look-and-feel", "aspiration", "number"]), source: "extracted", ownership: [],
  status: pick(["open", "passing", "failing", "check-fault", "unmeasured", "waived", "excluded"]), checks: [], gddSha256: "s", gddRevision: 1,
  ...maybe("owner", () => pick(["m0", "m1", "m2"])),
});
const ledger = () => ({ version: 1, gddSha256: "s", gddRevision: 1, extractedAtMs: 2, llmAdded: 0, numberingGaps: [], overflow: { count: 0, sections: [] }, rows: many(8, row) });
const campaign = () => ({
  id: pick(["campaign_1", "c_a", "c_b"]), chatId: "chat-a", channelType: "telegram", userId: "u",
  projectRoot: pick(["/proj", "/tmp/My Game", "/p/é"]),
  state: pick(["drafting-gdd", "awaiting-approval", "planning", "executing", "done", "done", "failed", "cancelled"]),
  ...maybe("gddPath", () => pick(["", "docs/GDD.md"])),
  draftAttempts: 0,
  milestones: chance(8) ? [] : chance(20) ? Array.from({ length: 45 }, (_, i) => milestone(i)) : many(4, milestone),
  currentMilestone: pick([0, 1, 2, 9, -1, 0.5]),
  createdAt: pick([0, NOW - 90_000_000, NOW - 5000, NOW + 100, 1000.7]),
  updatedAt: pick([0, NOW - 600_000, NOW, 4_601_000]),
  ...maybe("lastError", text), ...maybe("autoReviveAt", () => pick([0, NOW - 1, NOW, NOW + 1_800_000]), 3),
  ...maybe("deliveryReported", () => chance(2), 3), ...maybe("pendingCoverageGaps", () => many(3, gap), 3),
  ...maybe("coverageAuditNote", text, 4), ...maybe("deliveryRoundsTotal", () => pick([0, 1, 4]), 3),
  ...maybe("planCoverage", () => ({ covered: num(), total: num(), uncovered: pick([[], [""], many(9, text), ["Shop", "Bay"]]), excluded: pick([[], [""], many(5, text)]), minMilestones: 2, maxMilestones: 9 }), 3),
  ...maybe("independentReview", () => ({ ok: chance(2), model: "m", text: "t", ms: 4, ...maybe("error", text) }), 3),
  ...maybe("requirements", ledger, 3), ...maybe("requirementsUnreadable", () => true, 6),
});

// ---- campaign status ------------------------------------------------------------------------------
const task = (id: string) => ({
  id, chatId: "chat-a", title: text(), status: pick(["pending", "planning", "executing", "completed", "failed", "blocked", "cancelled", "paused", "waiting_for_input"]),
  createdAt: pick([NOW - 3_600_000, NOW - 40_000_000, NOW]), updatedAt: pick([NOW - 60_000, NOW]),
  progress: many(2, () => ({ timestamp: pick([NOW - 180_000, NOW]), message: text() })),
});
times(130, () => {
  call("status", {
    campaign: campaign(),
    tasks: pick([[], [task("task_9")], [task("task_9"), task("task_12"), task("t3")], Array.from({ length: 9 }, (_, i) => task(`t${i}`))]),
    known: chance(4) === false,
    attempts: pick([1, 2]), box: pick([1000, 21_600_000, 0]),
    ...maybe("scopeGate", () => ({ mode: pick(["off", "shadow", "on"]), writer: pick([null, "", "openai:x"]), runner: chance(2) })),
    now: pick([NOW, NOW, 0, NOW + 90_000_000]),
  }, (i) => {
    const calls: string[] = [];
    const snapshot = buildCampaignStatus(i.campaign, {
      maxMilestoneAttempts: i.attempts, milestoneTimeBoxMs: i.box,
      getTask: (id) => { calls.push(`get ${id}`); return i.known ? (i.tasks.find((t: any) => t.id === id) ?? null) : undefined; },
      listTasks: (chat) => { calls.push(`list ${chat}`); return i.tasks; },
      ...(i.scopeGate === undefined ? {} : { scopeGate: i.scopeGate }),
    });
    return { snapshot: JSON.stringify(snapshot), rendered: formatCampaignStatus(snapshot, i.now), calls, revivable: isRevivable(i.campaign) };
  });
});
times(150, () => call("describeBuild", { b: build() }, (i) => describeBuild(i.b)));
times(30, () => call("claims", { lines: many(6, () => pick(["x: MET — 1", "y: NOT MET — 2", "z: NOT MEASURED — 3", "", "MET — x", "y: NOT MET — : MET — "])) }, (i) => summarizeClaims(i.lines)));
for (const ms of [0, -0, -5, 59_999, 60_000, 3_599_999, 3_600_000, 86_400_000, 93_600_000, 1e15, 1e300]) call("duration", { ms }, (i) => formatDuration(i.ms));
times(150, () => {
  call("guardian", {
    g: {
      projectRoot: "/proj", lastVerdict: pick(["unknown", "green", "red", "blind"]), lastCheckedAt: pick([0, NOW - 240_000, -1]),
      ...maybe("lastErrorCount", () => pick([0, 3])), lastDetail: pick(["", " ", words(), "x".repeat(299) + "😀tail", words(300)]),
      ...maybe("fixTaskId", () => pick(["", "task_fix"])), fixTaskStartedAt: NOW - 540_000, fixAttempts: int(4), maxFixAttempts: 3,
      ...maybe("bestErrorCount", () => pick([0, 3])), attemptsWithoutProgress: int(3), escalated: chance(3), blindStreak: int(5),
      nextVerifyAt: pick([0, NOW + 60_000, NOW - 1]), lastPlayVerdict: pick(["unknown", "ok", "failed", "blind"]),
      lastPlayDetail: pick(["", words(), words(300)]), lastPlayedAt: pick([0, NOW - 60_000]), playFixAttempts: int(3),
    },
    now: NOW,
  }, (i) => formatGuardianStatus(i.g, i.now));
});

const report = () => ({
  measured: chance(5) === false, scenes: [],
  shippedScenes: many(3, () => ({ scene: pick(["", "Assets/A.unity", "Assets/é 2.unity"]) })),
  shippedRenderers: int(30), shippedWorldRenderers: int(30), referencedOnlyRenderers: 0, shippedProjectRefs: int(30), shippedBuiltInRefs: int(9),
  shippedMeshRenderers: int(9), shippedSpriteRenderers: int(9),
  artInventory: { prefabs: int(9), models: int(9), sprites: int(600), placeholderSprites: int(9), audio: int(9), duplicateAudio: int(9), shortAudio: int(9), ...maybe("proceduralModels", () => 2, 3), ...maybe("synthesizedAudio", () => 3, 3), ...maybe("synthesizedMusic", () => 1, 3) },
  unboundPrefabs: many(3, () => "a"), unboundModels: many(3, () => "b"), unboundSprites: many(3, () => "c"), placeholderSpritePaths: [],
  boundPlaceholderSprites: int(9), primitiveScripts: many(2, () => "Assets/G.cs"), primitiveCallSites: int(9),
  ...maybe("refusal", () => pick(["", " ", words(), words(200)])), disclosures: [],
  incomplete: pick([[], [""], ["", "x"], many(3, () => text())]),
});
times(120, () => call("measure", { report: report(), root: pick(["/proj", ""]), now: pick([NOW, 0, -1.5, 8.7e15, -62_198_755_200_001]) }, (i) => formatMeasurement(i.report, i.root, i.now)));

// ---- build status ---------------------------------------------------------------------------------
const buildInputs = Array.from({ length: 80 }, () => ({
  withCampaign: chance(3), measure: chance(4) === false,
  ...maybe("projectRoot", () => pick(["", "/p"]), 4),
  measurer: pick(["value", "value", "promise", "throws", "rejects", "throwsString"]),
  report: report(), now: pick([NOW, NOW, 0, 8.7e15]),
  ...maybe("deliveryPackages", () => ({ latest: null, index: [], note: "no delivery has been packaged on this machine yet" })),
  ...maybe("guardian", () => true, 3),
}));
for (const input of buildInputs) {
  const calls: string[] = [];
  const guardian = { lastPlayVerdict: "ok", lastPlayDetail: "", lastPlayedAt: 1, playFixAttempts: 0, projectRoot: "/p", lastVerdict: "red", lastCheckedAt: 2, lastErrorCount: 3, lastDetail: "d", fixTaskStartedAt: 0, fixAttempts: 1, maxFixAttempts: 3, attemptsWithoutProgress: 0, escalated: false, blindStreak: 0, nextVerifyAt: 5 };
  const measurer = (root: string): any => {
    calls.push(`measure ${root}`);
    if (input.measurer === "throws") throw new Error("EACCES Assets/");
    if (input.measurer === "throwsString") throw "plain";
    if (input.measurer === "rejects") return Promise.reject(new Error("walk failed"));
    return input.measurer === "promise" ? Promise.resolve(clone(input.report)) : clone(input.report);
  };
  const data = clone(input);
  await record.caseAsync(`build ${n++}`, "build", data, async () => {
    const campaign = data.withCampaign ? buildCampaignStatus({ id: "c", chatId: "h", channelType: "web", userId: "u", projectRoot: "/p", state: "done", draftAttempts: 0, milestones: [], currentMilestone: 0, createdAt: 1, updatedAt: 2 } as never, { maxMilestoneAttempts: 2, milestoneTimeBoxMs: 5, getTask: () => null, listTasks: () => [] }) : undefined;
    const status = await buildBuildStatus({
      campaign, guardian: data.guardian ? (guardian as never) : undefined, projectRoot: data.projectRoot, measure: data.measure,
      ...(data.deliveryPackages === undefined ? {} : { deliveryPackages: data.deliveryPackages }), measurer, now: data.now,
    });
    return { status: JSON.stringify(status), calls };
  });
}

// ---- delivery package -----------------------------------------------------------------------------
const commit = () => ({ sha: pick([sha(), "abc", "", "a".repeat(11) + "😀z", words()]), subject: text() });
const diff = () => ({
  ...maybe("unreadable", () => chance(2), 5), ...maybe("range", () => pick(["", "a^..b"])), ...maybe("attribution", () => pick(["campaign", "time-window"])),
  commits: chance(5) ? Array.from({ length: 14 }, commit) : many(3, commit),
  ...maybe("filesChanged", () => pick([0, 1, 7])), ...maybe("insertions", () => pick([0, 9])), ...maybe("deletions", () => pick([0, 2])),
  ...maybe("command", () => pick(["", "git diff"])), ...maybe("note", () => pick(["", words()])),
});
const receipt = (i: number) => ({
  runId: pick([`run${i}-0123456789`, "r", "abcdefg😀h"]), campaignId: "campaign_1", generation: 0, milestoneId: "m1", attemptId: "a1",
  kind: pick(["player-build", "playthrough"]), medium: "builder", ...maybe("target", () => pick(["", "iOS"])), issuedAt: i,
  state: pick(["pending", "admitted", "refused", "odd"]), ...maybe("refusal", () => pick(["", "ARTIFACT_MISMATCH"])), ...maybe("detail", text), ...maybe("recordSha256", () => sha()),
});
const facts = () => ({
  campaign: campaign(), now: pick([5, NOW]),
  ...maybe("diff", diff, 3),
  ...maybe("artifact", () => ({ ...maybe("verdict", build, 3), ...maybe("onDisk", () => chance(2)), ...maybe("sha256", () => pick(["", sha()])), ...maybe("runCommand", () => pick(["", 'open "/x.app"'])), ...maybe("note", () => pick(["", words()])) })),
  ...maybe("howToRun", () => ({ ...maybe("path", () => pick(["", "HOW_TO_RUN.md"])), ...maybe("writtenAt", num), ...maybe("suiteCommand", () => pick(["", "run tests"])), ...maybe("note", () => pick(["", words()])) })),
  ...maybe("recording", () => ({ ...maybe("path", () => pick(["", "Recordings/f.png"])), ...maybe("href", () => pick(["", "/a/1"])), ...maybe("note", () => pick(["", words()])), ...maybe("sizeBytes", num), ...maybe("kind", () => "captured frame") })),
  ...maybe("spend", () => ({ ...maybe("usd", () => pick([0, 1.005, 1.2345, 2.5, -0.001, 1e21])), ...maybe("usdNote", () => pick(["", words()])), ...maybe("durationMs", () => pick([0, 180_000, 5_400_000, 7_200_000])), ...maybe("durationNote", () => pick(["", words()])), ...maybe("source", () => pick(["", words()])) }), 3),
  ...maybe("receipts", () => (chance(5) ? Array.from({ length: 16 }, (_, i) => receipt(i)) : many(3, receipt)), 3),
  ...maybe("receiptsNote", () => pick(["", words()]), 4),
});
times(140, () => {
  call("assemble", facts(), (i) => {
    const pkg = assembleDeliveryPackage(i);
    return { document: JSON.stringify(pkg), rendered: renderDeliveryPackage(pkg), greens: collectFalseGreens(i) };
  });
});

const gitReply = () => pick([
  () => ({ ok: "" }), () => ({ ok: `${sha()}\tsecond ${words()}\n${sha()}\tfirst\n` }), () => ({ ok: `${sha()}\n  \nnotab\tx\ty\n` }),
  () => ({ ok: "a.cs\nb.cs\n a.cs \n\n" }), () => ({ ok: "parent\n" }), () => ({ err: pick(["not a git repository", "", "bad object"]) }), () => ({ ok: ` ${sha()}\t${words()} \n` }),
])();
times(90, () => {
  call("gather", {
    campaign: campaign(),
    sources: {
      projectRoot: pick(["/tmp/Game", "/p/My Game"]),
      ...maybe("git", () => many(8, gitReply), 8),
      ...maybe("sizes", () => pick([{}, { "/p/Build/Game.app": 5, "Recordings/f.png": 0 }, { "Recordings/f.png": 77, "/p/out": 1 }]), 3),
      ...maybe("frame", () => pick([{}, { path: "Recordings/f.png", capturedAtMs: 4 }, { reason: "no frame" }, { reason: "" }, { path: "" }])),
      ...maybe("artifactSha256", () => sha(), 3), ...maybe("howToRunPath", () => pick(["", "HOW_TO_RUN.md"])), ...maybe("howToRunNote", () => words(), 3),
      ...maybe("ledgerRows", () => many(2, receipt), 3), ...maybe("ledgerNote", () => words(), 4),
      ...maybe("spend", () => ({ totalUsd: pick([0, 1.2345, 9]), entries: pick([0, 1, 7]) })),
      ...maybe("ownedCommits", () => pick([[], ["nothex"], [sha(), "b".repeat(7)], [sha(), "nothex", "C".repeat(40), "d".repeat(41), "abcdef1"]]), 3),
      now: pick([42, NOW]),
    },
  }, (i) => {
    const calls: string[] = [];
    const s = i.sources;
    let next = 0;
    const out = gatherDeliveryPackageFacts(i.campaign, {
      projectRoot: s.projectRoot,
      ...(s.git === undefined ? {} : { git: (args: readonly string[]) => {
        calls.push(`git ${args.join(" ")}`);
        const reply = s.git[next++] ?? { err: "no more replies" };
        if (reply.err !== undefined) throw new Error(reply.err);
        return reply.ok;
      } }),
      ...(s.sizes === undefined ? {} : { statSize: (p: string) => { calls.push(`stat ${p}`); return s.sizes[p]; } }),
      ...(s.frame === undefined ? {} : { selectFrame: (root: string, since: number) => { calls.push(`frame ${root} ${since}`); return s.frame; } }),
      ...Object.fromEntries(["artifactSha256", "howToRunPath", "howToRunNote", "ledgerRows", "ledgerNote", "spend", "ownedCommits", "now"].filter((k) => s[k] !== undefined).map((k) => [k, s[k]])),
    });
    const { campaign: _, ...rest } = out;
    const pkg = assembleDeliveryPackage(out);
    const sortedDeep = (v: any): any => (Array.isArray(v) ? v.map(sortedDeep) : v !== null && typeof v === "object" ? Object.fromEntries(Object.entries(v).filter(([, x]) => x !== undefined).sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, x]) => [k, sortedDeep(x)])) : v);
    return { facts: sortedDeep(rest), document: JSON.stringify(pkg), calls };
  });
});

// The store: a sequence of operations on one file, with rows damaged along the way.
const root = mkdtempSync(join(tmpdir(), "w6a5-"));
let dbs = 0;
const DAMAGE = ["{truncated", "null", "7", "\"x\"", "[1]", "{}", "{\"schemaVersion\":2,\"campaignId\":\"c_a\",\"pieces\":[]}", "{\"schemaVersion\":1,\"campaignId\":3,\"pieces\":[]}", "{\"schemaVersion\":1,\"campaignId\":\"c_a\",\"pieces\":{}}", "{\"pieces\":[],\"schemaVersion\":1,\"campaignId\":\"c_a\",\"extra\":1,\"2\":0,\"1\":\"\\ud800\"}"];
const small = () => ({ id: pick(["c_a", "c_b", "c_c"]), projectRoot: "/p", state: pick(["done", "failed"]), milestones: chance(3) ? [] : [milestone(1)], createdAt: 1, updatedAt: 2 });
times(40, () => {
  const made = Array.from({ length: 3 }, () => ({ campaign: small(), now: pick([10, 20]) }));
  const ops = Array.from({ length: 4 + int(12) }, () => pick([
    () => ({ op: "put", pkg: int(3), ...maybe("restamp", () => pick([1, 2]), 3), now: pick([1, 5, 5, 9, 2.5]) }),
    () => ({ op: "put", pkg: int(3), now: pick([1, 7]) }),
    () => ({ op: "latest", id: pick(["c_a", "c_b", "missing"]) }),
    () => ({ op: "get", id: pick(["c_a", "c_b"]), revision: pick([0, 1, 2, 3, 1.5]) }),
    () => ({ op: "history", id: pick(["c_a", "c_b", "c_c"]), ...maybe("limit", () => pick([0, 1, 2, -1])) }),
    () => ({ op: "index", ...maybe("limit", () => pick([0, 1, 2])) }),
    () => ({ op: "damage", id: pick(["c_a", "c_b"]), json: pick(DAMAGE) }),
    () => ({ op: "close" }),
  ])());
  call("store", { made, ops }, (i) => {
    const path = join(root, `d${dbs++}`, "deep", "p.db");
    const store = new DeliveryPackageStore(path);
    const packages = i.made.map((f: any) => assembleDeliveryPackage(f));
    const results = i.ops.map((o: any) => {
      try {
        switch (o.op) {
          case "put": return JSON.stringify(store.put(o.restamp === undefined ? packages[o.pkg] : assembleDeliveryPackage({ ...i.made[o.pkg], now: o.restamp }), o.now));
          case "latest": return JSON.stringify(store.latest(o.id) ?? null);
          case "get": return JSON.stringify(store.get(o.id, o.revision) ?? null);
          case "history": return JSON.stringify(store.history(o.id, o.limit));
          case "index": return JSON.stringify(store.index(o.limit));
          case "damage": {
            const db = new Database(path);
            db.prepare("UPDATE delivery_packages SET document_json = ? WHERE campaign_id = ?").run(o.json, o.id);
            db.close();
            return "damaged";
          }
          default: store.close(); return "closed";
        }
      } catch (error) {
        return `threw ${(error as Error).message}`;
      }
    });
    store.close();
    const db = new Database(path);
    const schema = db.prepare("SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name").all();
    const rows = db.prepare("SELECT *, typeof(stored_at) AS at_type, typeof(revision) AS rev_type FROM delivery_packages ORDER BY campaign_id, revision").all();
    db.close();
    return { results, schema, rows };
  });
});
rmSync(root, { recursive: true, force: true });
record.write();
