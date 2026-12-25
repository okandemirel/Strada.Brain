// Records the originals of visual-conformance.ts (without renderVisualConformance) and
// device-run.ts, with the provider calls, ledger records, warnings, tickets and installs in the
// order they were made. Everything is invented. SB_SEED draws held-out inputs.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { installProviderUsageLedger } from "../../../../src/agents/providers/billed-call.js";
import { forCampaign } from "../../../../src/campaign/campaign-billing.js";
import {
  deviceArtifactsOf, deviceDefectClause, deviceProofs, deviceReportLines, deviceStageAnswers, installBinding, oneLine, runDeviceStage,
} from "../../../../src/campaign/device-run.js";
import {
  artDirectionText, deliveryVisualBlock, describeVisualAcceptance, extractLookDescription, frameMediaType, judgeVisualConformance, parseMatchLine,
  renderVisualAcceptance, selectGameplayFrame, visualAcceptance, visualAcceptanceCaveat, visualAcceptanceNotRun,
} from "../../../../src/campaign/visual-conformance.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC2 (view)");
const seed = Number(process.env.SB_SEED ?? 8117);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: () => T): T[] => Array.from({ length: int(most + 1) }, one);
/** What JSON keeps of a result, its keys sorted: the port's structs do not keep the order the spreads leave. */
const sorted = (_: string, value: unknown) =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1))) : value;
const plain = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value), sorted));
const call = (name: string, op: string, input: unknown[], run: () => unknown) => record.case(name, op, input, () => plain(run()));

const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-view-")));
/** The inputs name the folder of their case `<root>`; so do the outputs. */
const unmask = <T>(value: T, dir: string): T => JSON.parse(JSON.stringify(value ?? null).split("<root>").join(dir)) as T;
const mask = (value: unknown, dir: string) => JSON.parse(JSON.stringify(value ?? null).split(dir).join("<root>")) as unknown;

/** Events in the order they happened; the logger's warnings join them. */
let events: unknown[] = [];
const log = createLogger("info", join(root, "record.log"));
log.transports.forEach((t) => { t.silent = true; });
log.warn = ((message: string, meta?: unknown) => {
  events.push(["warn", message, plain(meta)]);
  return log;
}) as typeof log.warn;
installProviderUsageLedger({ record: (served, billing) => { events.push(["record", plain(served), plain(billing)]); } });

const WORDS = ["cliffs", "lanterns", "the", "art", "style", "palette", "Art", "look", "Players", "puzzle", "warm", "amber", "😀", "𝔸", "İ", "é", "Écrans", "watercolour", "watercolor", "line-art", "PIXEL"];
const sentence = () => many(9, () => pick(WORDS)).join(" ") + pick([".", "!", "?", "", ":", ";"]);
const LINES = () => [
  "## Art Direction", "### Palette", "# Part Two", "## Gameplay", "## Art Direction: Monochrome.", "#### Visual style", "1. Art Direction", "2. Gameplay",
  "33. Look and feel", "34. Weather", "3) Écrans du jeu", "Art style:", "art style: flat : solid", "look and feel", "  visual identity\u00a0", "ART DIRECTION",
  "USE FLAT COLOURS ONLY.", "MINIMALIST ART FOR ALL LEVELS AND EVERY SINGLE SCREEN HERE", "BIG PIXEL ART", "---", "* * *", "|---|:--|", "", "   ", "\ufeff", "- a list item of art",
  "#nospace art", "####### art direction", sentence(), sentence(), sentence(), `${sentence()} ${sentence()}`, "a".repeat(int(3) * 700) + " painted 😀", `x${"😀".repeat(1005)}`,
];
const doc = () => many(14, () => pick(LINES())).join(pick(["\n", "\n", "\r\n"]));
for (let i = 0; i < 260; i++) {
  const gdd = chance(30) ? pick(["", "  \n ", "\u00a0"]) : doc();
  call(`look ${i}`, "look", [gdd], () => extractLookDescription(gdd));
}
for (let i = 0; i < 260; i++) {
  const gdd = chance(12) ? undefined : doc();
  const look = chance(3) ? undefined : chance(2) ? extractLookDescription(doc()) : { found: chance(4) ? false : true, ...(chance(3) ? {} : { text: chance(4) ? "" : sentence() }) };
  call(`art direction ${i}`, "art", [look ?? null, gdd ?? null], () => artDirectionText(look, gdd));
}
const MAGIC = [[], [0xff, 0xd8], [0xff, 0xd8, 0xff], [0xff, 0xd8, 0xfe], [0x89, 0x50, 0x4e], [0x89, 0x50, 0x4e, 0x47, 1], [1, 2, 3, 4]];
const FRAME_NAMES = ["a.png", "a.JPG", "a.jpeg", "a.jpg.png", "jpg", "a.Jpeg", "a.gif", "a.jpg\n", "dir.jpg/a", ""];
for (let i = 0; i < 60; i++) {
  const path = pick(FRAME_NAMES);
  const bytes = chance(4) ? undefined : pick(MAGIC);
  call(`media type ${i}`, "media", [path, bytes ?? null], () => frameMediaType(path, bytes === undefined ? undefined : Uint8Array.from(bytes)));
}
for (let i = 0; i < 80; i++) {
  const text = many(5, () => pick(["MATCH: yes", "match:NO", "MATCH:  Yes.", "MATCH: maybe", "REMATCH: yes", "MATCH:\nno", "MATCH:\u00a0yes", "MATCH: yesterday", "no", "the frame", "ſ", "İ"])).join(pick([" ", "\n", ""]));
  call(`match line ${i}`, "match", [text], () => parseMatchLine(text));
}

// ---- the newest frame -----------------------------------------------------------------------------
const BASE_MS = 1_750_000_000_000;
interface Spec {
  files?: { path: string; at: number; bytes?: number[] }[];
  dirs?: string[];
  links?: { path: string; to: string }[];
  bulk?: { dir: string; count: number };
}
function build(spec: Spec, dir: string): void {
  const make = (path: string) => { mkdirSync(dirname(join(dir, path)), { recursive: true }); return join(dir, path); };
  for (const d of spec.dirs ?? []) mkdirSync(join(dir, d), { recursive: true });
  for (const f of spec.files ?? []) {
    const path = make(f.path);
    writeFileSync(path, Uint8Array.from(f.bytes ?? [1]));
    utimesSync(path, f.at / 1000, f.at / 1000);
  }
  for (const l of spec.links ?? []) symlinkSync(l.to, make(l.path));
  if (spec.bulk) for (let i = 0; i < spec.bulk.count; i++) writeFileSync(make(`${spec.bulk.dir}/n${i}.txt`), "");
}
let dirs = 0;
function frames(name: string, spec: Spec, since: number): void {
  const dir = join(root, `f${dirs++}`);
  mkdirSync(dir);
  build(spec, dir);
  record.case(name, "frame", [spec, since], () => plain(mask(selectGameplayFrame(dir, since), dir)));
  rmSync(dir, { recursive: true, force: true });
}
const DIRS = ["Recordings", "Recordings", "Recordings/run", "Recordings/a", "Recordings/Z", "Recordings/device-install", "Recordings/run/device-install", "Recordings/é", "Assets/Art"];
for (let i = 0; i < 90; i++) {
  const since = BASE_MS + int(5) * 125 + pick([0, 0, 0.5, 49.75]);
  // Names differ in more than letter case: the same tree on a case-folding disk.
  const files = many(7, () => ({ path: `${pick(DIRS)}/${pick(["b", "c2", "K3", "ü"])}${pick([".png", ".JPG", ".jpeg", ".txt", ".png.bak"])}`, at: since - (since % 125) + pick([-600_000, -250, -125, 0, 0, 125, 1000, 1000, 2000]) }));
  const unique = files.filter((f, k) => files.findIndex((g) => g.path === f.path) === k);
  const spec: Spec = {
    files: unique,
    ...(chance(6) ? { dirs: [pick(["Recordings/shot.png", "Recordings", "Recordings/empty"])] } : {}),
    ...(chance(5) && unique.length > 0 ? { links: [{ path: "Recordings/link.png", to: chance(2) ? "gone.png" : `../${unique[0]!.path}` }] } : {}),
  };
  frames(`frame ${i}`, spec, since);
}
frames("frame budget spent", { files: [{ path: "Recordings/a/old.png", at: BASE_MS + 1000 }], bulk: { dir: "Recordings/b", count: 20_001 } }, BASE_MS);
frames("frame recordings is a file", { files: [{ path: "Recordings", at: BASE_MS }] }, BASE_MS);

// ---- the judgement --------------------------------------------------------------------------------
const REPLIES = ["", "   ", "MATCH: yes", "MATCH: no\n", "An empty sky.\nMATCH: no", "  Cliffs as described.  \r\nmatch: YES", "MATCH: yes\nLow cliffs.", "Looks right.", "\n\n  MATCH: no\n\n two\nthree", "a".repeat(299) + "😀 tail\nMATCH: yes", "\ufeffkiln 𝔸\nMATCH:no", "Fine but password=hunter2-invented\nMATCH: yes"];
async function judged(name: string, input: {
  look: { found: boolean; text?: string; reason?: string };
  frame: { path?: string; reason?: string };
  file: null | { name: string; head: number[]; size: number; dir?: boolean };
  provider: null | { name: string; text?: string; usage?: unknown; fails?: string };
  campaign: string | null;
}): Promise<void> {
  const dir = join(root, `j${dirs++}`);
  mkdirSync(dir);
  if (input.file) {
    const path = join(dir, input.file.name);
    if (input.file.dir) mkdirSync(path);
    else {
      const bytes = new Uint8Array(input.file.size);
      bytes.set(input.file.head.slice(0, input.file.size));
      writeFileSync(path, bytes);
    }
  }
  const p = input.provider;
  const visionProvider = p === null ? null : {
    name: p.name,
    provider: {
      name: p.name,
      capabilities: {} as never,
      chat: async (system: string, messages: unknown, tools: unknown) => {
        events.push(["chat", system, plain(messages), plain(tools)]);
        if (p.fails !== undefined) throw new Error(p.fails);
        return { text: p.text, toolCalls: [], stopReason: "end_turn", ...(p.usage === undefined ? {} : { usage: p.usage }) } as never;
      },
    },
  };
  events = [];
  await record.caseAsync(name, "judge", [input], async () => {
    const run = () => judgeVisualConformance({ look: input.look, frame: unmask(input.frame, dir), visionProvider });
    const result = await (input.campaign === null ? run() : forCampaign(input.campaign, run));
    return plain(mask({ result, events }, dir));
  });
  rmSync(dir, { recursive: true, force: true });
}
const PNG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const judgement = () => {
  const name = pick(["f.png", "f.jpg", "g.JPEG", "ü.png"]);
  const file = chance(8) ? null : { name, head: pick([PNG, [0xff, 0xd8, 0xff, 0xe0], [7, 7]]), size: pick([0, 1, 3, 4, 9, 64]) };
  return {
    look: chance(6) ? { found: false, ...(chance(2) ? {} : { reason: "no section" }) } : { found: true, ...(chance(5) ? {} : { text: sentence() }) },
    frame: chance(8) ? { ...(chance(2) ? { path: "" } : {}), ...(chance(2) ? {} : { reason: "nothing captured" }) } : { path: `<root>/${name}` },
    file,
    provider: chance(8) ? null : {
      name: pick(["claude", "deepseek"]),
      ...(chance(5) ? { fails: pick(["429 rate limited", "", "socket closed\nafter 2 s"]) } : { text: pick(REPLIES) }),
      ...(chance(3) ? {} : { usage: pick([{ inputTokens: 1700, outputTokens: 45, totalTokens: 1745 }, { inputTokens: 0, outputTokens: 0, totalTokens: 0 }, { inputTokens: 0, outputTokens: 7, totalTokens: 7 }]) }),
    },
    campaign: chance(2) ? null : pick(["cmp_lantern", "cmp_kiln"]),
  };
};
for (let i = 0; i < 140; i++) await judged(`judge ${i}`, judgement());
const whole = (size: number, over: object = {}) => ({
  look: { found: true, text: "cliffs" }, frame: { path: "<root>/f.png" }, file: { name: "f.png", head: PNG, size },
  provider: { name: "claude", text: "Cliffs.\nMATCH: yes" }, campaign: "cmp_kiln", ...over,
});
await judged("judge a frame over the limit", whole(5 * 1024 * 1024 + 1));
await judged("judge a frame far over the limit", whole(7_654_321));
await judged("judge a folder as the frame", { ...whole(0), file: { name: "f.png", head: [], size: 0, dir: true } });
await judged("judge a frame with a zero byte in its name", { ...whole(0), frame: { path: "<root>/a\u0000b.png" } });

// ---- the verdict and its lines --------------------------------------------------------------------
const REASONS = ["no-look-description", "no-frame", "no-vision-provider", "frame-unreadable", "frame-too-large", "provider-failed", "no-answer", "no-verdict-line", "check-threw", "never-ran"] as const;
const result = () => ({
  status: pick(["checked", "checked", "not-checked"] as const), detail: sentence(),
  ...(chance(2) ? { matches: chance(2) } : {}), ...(chance(3) ? {} : { framePath: pick(["/p/f.png", ""]) }),
  ...(chance(3) ? {} : { provider: pick(["claude", ""]) }), ...(chance(2) ? { reason: pick(REASONS) } : {}),
});
const verdict = () => ({
  status: pick(["accepted", "refused", "not-measured"] as const), detail: sentence(),
  ...(chance(2) ? { framePath: "Recordings/f.png" } : {}), ...(chance(2) ? { provider: pick(["claude", ""]) } : {}),
  ...(chance(2) ? { unresolved: chance(2) } : {}), ...(chance(2) ? { bounces: pick([0, 1, 2, 1.5]) } : {}), ...(chance(3) ? { frameScanTruncated: chance(2) } : {}),
});
for (let i = 0; i < 160; i++) {
  const r = result();
  const frame = chance(2) ? {} : { truncated: chance(2) };
  const opts = chance(3) ? undefined : { ...(chance(2) ? { unresolved: chance(2) } : {}), ...(chance(2) ? { bounces: pick([0, 1, 3]) } : {}) };
  call(`acceptance ${i}`, "acceptance", [r, frame, opts ?? null], () => visualAcceptance(r, frame, opts));
}
for (let i = 0; i < 12; i++) {
  const detail = sentence();
  const reason = chance(2) ? undefined : pick(REASONS);
  call(`not run ${i}`, "not-run", [detail, reason ?? null], () => visualAcceptanceNotRun(detail, reason));
}
for (let i = 0; i < 120; i++) {
  const a = chance(9) ? undefined : verdict();
  call(`words ${i}`, "words", [a ?? null], () => [describeVisualAcceptance(a), renderVisualAcceptance(a), visualAcceptanceCaveat(a) ?? null]);
  const milestones = many(3, () => ({ ...(chance(3) ? { visualVerdict: verdict() } : {}), ...(chance(3) ? { visualConformance: pick(["**Look**\n- old", ""]) } : {}) }));
  call(`delivery ${i}`, "delivery", [milestones], () => deliveryVisualBlock(milestones));
}

// ---- the device stage -----------------------------------------------------------------------------
const GDDS = ["Ships on Android and iOS.", "A mobile puzzle game.", "Ships on Windows.", "A WebGL game. Not for tablets.", "Platforms: PC, tablets.", ""];
const TARGETS = ["Android", "iOS", "ios", "StandaloneOSX", "WebGL", "", "toaster"];
const ARTIFACTS = ["/b/Game.apk", "/b/ios", "/b/Game.app", "/b/Game.aab", "/b/G.ipa", "/b/x.exe", "", "<root>/Builds/ios", "<root>/Builds/ios/"];
const LOG = ["FATAL EXCEPTION: main", "  NullReferenceException at Kiln.Fire()\r\n", "a\u0007\u0000b", "\u007f", "", "   ", "x".repeat(330), `${"y".repeat(298)}😀z`, "Authorization: Bearer invented.token.value-0000000000", "𝔸 İ"];
const playerBuild = () => ({
  ran: !chance(5), ...(chance(5) ? {} : { ok: !chance(5) }),
  ...(chance(3) ? {} : { target: pick(TARGETS) }), ...(chance(5) ? {} : { artifactPath: pick(ARTIFACTS) }),
  ...(chance(4) ? { iosSdk: pick(["simulator", "device"]) } : {}),
  ...(chance(3) ? { artifacts: many(3, () => ({ ...(chance(8) ? {} : { target: pick(TARGETS) }), artifactPath: pick(ARTIFACTS), ...(chance(3) ? { iosSdk: pick(["simulator", "Simulator"]) } : {}) })) } : {}),
  ...(chance(3) ? { phoneBuild: { platform: pick(["android", "ios"]), outcome: pick(["built", "built", "project", "failed", "not-built"]) } } : {}),
});
for (let i = 0; i < 200; i++) {
  const gdd = chance(10) ? undefined : pick(GDDS);
  const b = chance(10) ? undefined : playerBuild();
  call(`artifacts ${i}`, "artifacts", [gdd ?? null, b ?? null], () => deviceArtifactsOf(gdd, b as never));
}
const XCODE: Spec = { files: [{ path: "Builds/ios/Unity-iPhone.xcodeproj/project.pbxproj", at: BASE_MS }, { path: "Builds/plain", at: BASE_MS }] };
for (let i = 0; i < 40; i++) {
  const dir = join(root, `b${dirs++}`);
  mkdirSync(dir);
  build(XCODE, dir);
  const platform = pick(["ios", "ios", "android"] as const);
  const path = pick(["<root>/Builds/ios", "<root>/Builds/ios/", "<root>/Builds/plain", "<root>/gone", "<root>/Builds/Game.APP", "<root>/Builds/Game.app/", "<root>/x.ipa", "/b/Game.apk"]);
  const namesADevice = chance(2);
  record.case(`binding ${i}`, "binding", [XCODE, namesADevice, platform, path], () =>
    plain(mask(installBinding({ namesADevice } as never, platform, unmask(path, dir)), dir)));
  rmSync(dir, { recursive: true, force: true });
}
const run = () => ({
  platform: pick(["android", "ios"] as const), artifactPath: pick(ARTIFACTS), status: pick(["ran", "defect", "unverified", "not-tried"] as const),
  detail: chance(5) ? "d".repeat(260) + "😀" : sentence(),
  ...(chance(2) ? { target: pick(["simulator iPhone (A1)", ""]) } : {}), ...(chance(2) ? { watchedSeconds: pick([30, 0, 2.5, 1e21]) } : {}),
  ...(chance(3) ? { screenshot: "Recordings/device-install/a.png" } : {}), ...(chance(3) ? { note: pick([sentence(), ""]) } : {}),
  ...(chance(3) ? { lines: many(3, () => pick(LOG)) } : {}), ...(chance(3) ? { onSimulatorExport: true } : {}),
  ...(chance(3) ? { chosenPlatform: true as const } : {}), ...(chance(3) ? { simulatorSdk: true as const } : {}),
});
for (let i = 0; i < 200; i++) {
  const gdd = chance(6) ? undefined : pick(GDDS);
  const runs = chance(8) ? undefined : many(3, run);
  const asked = chance(8) ? undefined : pick([...TARGETS, ...ARTIFACTS]);
  call(`report ${i}`, "report", [gdd ?? null, runs ?? null, asked ?? null], () => ({
    lines: deviceReportLines(gdd, runs), proofs: deviceProofs(runs), clause: deviceDefectClause(runs), answers: deviceStageAnswers(runs, asked),
  }));
}
for (let i = 0; i < 80; i++) {
  const text = many(4, () => pick(LOG)).join(pick(["", " ", "\n"]));
  const max = chance(2) ? undefined : pick([0, 1, 20, 160, 299, 600]);
  call(`one line ${i}`, "one-line", [text, max ?? null], () => oneLine(text, max));
}

const STAGE_FILES: Spec = {
  files: [
    { path: "project/Builds/ios/Unity-iPhone.xcodeproj/project.pbxproj", at: BASE_MS },
    { path: "project/Recordings/device-install/screen.png", at: BASE_MS },
    { path: "outside.png", at: BASE_MS },
  ],
  links: [{ path: "project/Recordings/out.png", to: "../../outside.png" }],
};
const SHOTS = [null, "<root>/project/Recordings/device-install/screen.png", "<root>/project/Recordings/out.png", "<root>/outside.png", "<root>/project/gone.png", "<root>/project", 7];
const maybe = <T>(odds: number, value: () => T, other: () => unknown) => (chance(odds) ? other() : value());
const report = () => {
  const passing = chance(2);
  const body: Record<string, unknown> = {
    ok: passing || chance(2), installed: passing || !chance(3), launched: passing || !chance(4),
    stillRunning: passing ? true : pick([true, false, null]),
    crashLines: passing ? [] : maybe(2, () => [], () => many(12, () => pick(LOG))),
    exceptionLines: passing ? [] : maybe(3, () => [], () => maybe(5, () => many(8, () => pick(LOG)), () => pick(["boom", [1, "e"]]))),
    reasons: maybe(2, () => [], () => many(3, () => pick([...LOG, "locked.", "no signing identity.", "z".repeat(400)]))),
    watchSeconds: pick([30, 0, "30", null, 4.5]),
    screenshotPath: pick(SHOTS),
    target: pick([{ kind: "simulator", name: "iPhone 16", id: "ABCD" }, { kind: "simulator", name: "n".repeat(200), id: "1" }, { kind: "device", name: "Phone", id: "P1" }, { kind: "emulator" }, {}, null, "", 0, "pixel", ["a"], { kind: null, name: ["a", "b"], id: {} }]),
  };
  if (chance(12)) delete body[pick(Object.keys(body))];
  return body;
};
const content = () => {
  if (chance(8)) return pick(["Error: no build at /p/Builds/ios: run unity_build_player first.", "", "Error:   ", "tool not found", "```json\n{oops}\n```", "```json\n[1]\n```", "Error: " + "w".repeat(700)]);
  const block = "```json" + pick(["\n", "  \n", "\n\n"]) + JSON.stringify(report()) + "\n```";
  return pick(["PLAYER\n\n", "", "```json\n{\"installed\":1,\"launched\":true}\n```\n", "```json\nnot\n```\n"]) + block + pick(["", "\nafter"]);
};
const answer = () => (chance(14)
  ? { throws: pick(["spawn adb ENOENT", "a\u0000\nb", "q".repeat(500)]) }
  : { content: content(), ...(chance(2) ? { receipt: "r1" } : {}), ...(chance(12) ? { unavailable: chance(2) } : {}), ...(chance(5) ? { note: pick(["the named device was not listed", ""]) } : {}) });
const REFUSALS = ["EVIDENCE_MISSING", "SOURCE_DIRTY", "ARTIFACT_MISMATCH", "RUN_UNKNOWN"] as const;
const decision = () => {
  switch (pick([0, 1, 1, 1, 1, 2, 3])) {
    case 0: return null;
    case 2:
    case 3: return { admitted: false, refusal: pick(REFUSALS), detail: pick(["invented", "", "d".repeat(700)]) };
    default: return { admitted: true, ...(chance(10) ? {} : { payload: chance(5) ? { ok: pick([true, false]), stillRunning: pick([true, false, null]) } : { ok: true, stillRunning: true } }) };
  }
};
const built = () => ({
  ran: true, ...(chance(8) ? {} : { ok: !chance(5) }), ...(chance(6) ? {} : { artifactPath: pick(["<root>/project/Builds/ios-simulator", "/p/ios-sim", ""]) }),
  ...(chance(2) ? { receipt: "b1" } : {}), ...(chance(3) ? { reasons: many(2, () => pick([...LOG, "too old."])) } : {}), ...(chance(3) ? { detail: pick(["no scenes", ""]) } : {}),
});
const source = () => {
  switch (int(8)) {
    case 0: return null;
    case 1: return { unavailable: pick(["unity_build_player offered here has no iosSdk option", ""]) };
    case 2: return { fails: pick(["editor busy", "m".repeat(400)]) };
    default: return { build: built() };
  }
};
const artifactList = () => pick([
  [{ platform: "ios", artifactPath: "<root>/project/Builds/ios" }],
  [{ platform: "ios", artifactPath: "<root>/project/Builds/ios", ...(chance(2) ? { chosenPlatform: true } : {}) }],
  [{ platform: "android", artifactPath: "/b/Game.apk", ...(chance(2) ? { chosenPlatform: true } : {}) }, { platform: "ios", artifactPath: "<root>/project/Builds/ios", ...(chance(3) ? { simulatorSdk: true } : {}) }],
  [],
]);
async function staged(i: number): Promise<void> {
  const dir = join(root, `s${dirs++}`);
  mkdirSync(dir);
  mkdirSync(join(dir, "project/Recordings"), { recursive: true });
  build(STAGE_FILES, dir);
  const input = {
    files: STAGE_FILES, namesADevice: chance(2), artifacts: artifactList(), answers: [answer(), answer(), answer(), answer()],
    source: source(), decisions: [decision(), decision(), decision(), decision()], ticketFails: chance(12) ? { at: int(3), message: "the ledger is closed" } : null,
  };
  if (chance(2)) {
    // A refusal by the simulator, so that the export is asked for.
    input.answers[0] = { content: "```json\n" + JSON.stringify({ ok: false, installed: false, launched: false, reasons: ["this build is for the Device SDK."], target: { kind: "simulator", name: "iPhone 16", id: "ABCD" } }) + "\n```" };
    input.artifacts = [{ platform: "ios", artifactPath: "<root>/project/Builds/ios" }];
  }
  let installs = 0;
  let tickets = 0;
  events = [];
  const installer = {
    namesADevice: input.namesADevice,
    install: async (projectRoot: string, artifactPath: string, platform: string, runId: string) => {
      events.push(["install", projectRoot, artifactPath, platform, runId]);
      const a = unmask(input.answers[installs++]!, dir) as { throws?: string; content: string };
      if (a.throws !== undefined) throw new Error(a.throws);
      return a;
    },
    ...(input.source === null ? {} : {
      simulatorExport: (projectRoot: string) => {
        events.push(["export", projectRoot]);
        const s = unmask(input.source!, dir) as { unavailable?: string; fails?: string; build?: unknown };
        if (s.unavailable !== undefined) return { unavailable: s.unavailable };
        return {
          build: async (runId: string) => {
            events.push(["build", runId]);
            if (s.fails !== undefined) throw new Error(s.fails);
            return s.build as never;
          },
        };
      },
    }),
  };
  await record.caseAsync(`stage ${i}`, "stage", [input], async () => {
    const runs = await runDeviceStage({
      projectRoot: join(dir, "project"),
      installer: installer as never,
      artifacts: unmask(input.artifacts, dir) as never,
      ticketed: async (binding, work, onDecision) => {
        const at = tickets++;
        events.push(["ticket", plain(binding)]);
        if (input.ticketFails?.at === at) throw new Error(input.ticketFails.message);
        const got = await work(`run-${at}`);
        events.push(["ran", got.receipt ?? null]);
        const d = input.decisions[at]!;
        if (d !== null) {
          onDecision((d.admitted
            ? { admitted: true, recordSha256: "a".repeat(64), record: { ...("payload" in d ? { payload: d.payload } : {}) } }
            : d) as never);
        }
        return got.value;
      },
    });
    return plain(mask({ runs, events }, dir));
  });
  rmSync(dir, { recursive: true, force: true });
}
for (let i = 0; i < 260; i++) await staged(i);

rmSync(root, { recursive: true, force: true });
record.write();
