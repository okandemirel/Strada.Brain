// Records the originals of evidence-ledger, project-identity, negative-controls and
// playthrough-worst-perf at their public surface. `$T` stands for a world's folder.
// SB_SEED draws held-out inputs.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  EvidenceLedger, artifactDigest, artifactDigestAsync, artifactManifest, describeLedgerRow, playerLayoutRoot,
} from "../../../../src/campaign/evidence-ledger.js";
import { describeNegativeControls, runNegativeControls } from "../../../../src/campaign/negative-controls.js";
import { identityAnswersSpec, readProjectIdentity, specOrientation } from "../../../../src/campaign/project-identity.js";
import { withWorstPerf } from "../../../../src/campaign/playthrough-worst-perf.js";
import { defaultBuiltAsSpecifiedIo } from "../../../../src/agents/autonomy/built-as-specified.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC4 (evidence, identity, controls)");
const seed = Number(process.env.SB_SEED ?? 6401);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (one: number) => int(one) === 0;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));
const present = (o: Record<string, unknown>) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));

// ---- project identity ----------------------------------------------------------------------------
const values = ["Harbor Works", "DefaultCompany", "", "{}", "'q'", "\"q\"", " x ", "ü😀", "$1", "a: b", "'", "\ufeffz\u00a0"];
const codes = ["0", "1", "2", "3", "4", "9", "-0", " 1 ", "0x2", "1.0", "", "four", "'4'", "1e0"];
const keys = ["Android", "iPhone", "Standalone", "7", "10", "__proto__", "a.b", "tvOS", "Android"];
const fieldLines = () => [
  `  companyName: ${pick(values)}`, `  productName: ${pick(values)}`, `  defaultScreenOrientation: ${pick(codes)}`,
  `companyName:${pick(values)}`, `  companyName:\t${pick(values)}`, `  applicationIdentifier: {}`, "  applicationIdentifier:",
  `    ${pick(keys)}: ${pick(values)}`, `    ${pick(keys)}:${pick(values)}`, "  m_Other: 1", "", "    nested line",
  `\t${pick(keys)}: com.x.y`, "  applicationIdentifier:  ",
];
const settingsText = () => Array.from({ length: int(12) }, () => pick(fieldLines())).join(pick(["\n", "\n", "\r\n", "\u2028"]));
const gdds = [undefined, "", "Portrait only.", "LANDSCAPE play", "portrait and landscape", "portraits", "a raft",
  "portrait-first", "PortraIT.", "landscape_mode", "Portrait\u017f", "ſportrait", "the portraıt"];
for (let i = 0; i < 260; i++) {
  const text = settingsText();
  const fail = chance(25) ? "EACCES: nope" : undefined;
  record.case(`identity-read-${i}`, "read", [fail === undefined ? { text } : { fail }], () =>
    readProjectIdentity("/p", () => { if (fail !== undefined) throw new Error(fail); return text; }));
}
for (let i = 0; i < 220; i++) {
  const identity = present({
    read: !chance(12),
    why: chance(2) ? undefined : "no file",
    companyName: chance(3) ? undefined : pick(["Harbor Works", ""]),
    productName: chance(3) ? undefined : "Harbor Light",
    bundleIds: pick([{}, { Android: "com.x.y" }, { 7: "a", Android: "b" }]),
    orientation: pick([undefined, "portrait", "landscape", "auto"]),
  });
  const gdd = pick(gdds);
  const handheld = chance(2);
  record.case(`identity-judge-${i}`, "judge", [identity, gdd ?? null, handheld], () => ({
    asks: specOrientation(gdd) ?? null,
    verdict: identityAnswersSpec(identity as never, gdd, handheld),
  }));
}

// ---- worst performance ---------------------------------------------------------------------------
const num = () => pick([0, 1, 12.5, 30, 60, 900, -1]);
const perf = () => present({
  medium: pick(["editor", "player", ""]),
  bootSeconds: chance(3) ? undefined : num(),
  playSeconds: num(),
  playFrames: num(),
  avgFps: chance(3) ? undefined : num(),
  worstFrameMs: chance(3) ? undefined : num(),
});
const playSession = () => present({
  index: chance(6) ? undefined : pick([1, 2, 3, 4, 0, -1]),
  outcome: pick(["Won", "Lost"]),
  seconds: num(),
});
const round = () => present({
  found: true,
  scene: pick(["a", "b", undefined]),
  perf: chance(4) ? undefined : perf(),
  sessions: chance(3) ? undefined : some([0, 1, 2], 3).map(playSession),
});
const ordered = (p: Record<string, unknown>) => ({
  medium: p.medium, bootSeconds: p.bootSeconds, playSeconds: p.playSeconds, playFrames: p.playFrames, avgFps: p.avgFps, worstFrameMs: p.worstFrameMs,
});
for (let i = 0; i < 200; i++) {
  const last = round();
  const rounds = some([0, 1, 2, 3], 4).map(() => (chance(5) ? last : round()));
  record.case(`perf-${i}`, "perf", [last, rounds], () => {
    // The port's records keep no key order.
    const out = withWorstPerf(last as never, rounds as never) as unknown as Record<string, unknown>;
    return present({ found: out.found, scene: out.scene, perf: out.perf && present(ordered(out.perf as never)), sessions: (out.sessions as never[] | undefined)?.map((s) => present({ index: (s as any).index, outcome: (s as any).outcome, seconds: (s as any).seconds })) });
  });
}

// ---- artifacts -----------------------------------------------------------------------------------
type World = { files: [string, string][]; links: [string, string][] };
function build(world: World): string {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "acc4-")));
  for (const [rel, body] of world.files) {
    const at = join(root, rel);
    try {
      mkdirSync(dirname(at), { recursive: true });
      writeFileSync(at, body);
    } catch { /* a name already taken by a folder: the replay does the same */ }
  }
  for (const [rel, to] of world.links) {
    try {
      mkdirSync(dirname(join(root, rel)), { recursive: true });
      symlinkSync(join(root, to), join(root, rel));
    } catch { /* taken */ }
  }
  return root;
}
// No two names here differ only by case: the worlds are built again on a file system that folds it.
const artifacts = ["p/Game.x86_64", "p/Game.exe", "p/Game.apk", "p/index.html", "p/Game.app", "p", "p/Game", "p/none"];
const beside = [
  "p/Game_Data/level0", "p/Game_Data/level1", "p/Game_Data/sub/deep", "p/Other_DATA/x", "p/UnityPlayer.dll", "p/UnityPlayer.so",
  "p/GameAssembly.so", "p/lib.dylib", "p/UnityCrashHandler64.exe", "p/MonoBleedingEdge/etc/config", "p/Plugins/native.so",
  "p/StreamingAssets/s.bin", "p/Build/game.wasm", "p/TemplateData/style.css", "p/readme.txt", "p/player.log",
  "p/Game.main.obb", "p/Game.patch.obb", "p/Game2.main.obb", "p/Game.app/Contents/MacOS/Game", "p/Game.app/Contents/Info.plist",
  "p/ü/😀.bin", "p/\ue000.bin", "elsewhere/other.bin", "p/Game_Data/\uff21", "p/Game_Data/\u{1f600}",
];
const bodies = ["", "a", "level one", "the executable", "x".repeat(70)];
function artifactWorld(): { world: World; path: string } {
  const path = pick(artifacts);
  const files: [string, string][] = [];
  if (!["p", "p/Game.app", "p/none"].includes(path) && !chance(10)) files.push([path, pick(bodies)]);
  for (const rel of beside) if (chance(pick([3, 5, 9]))) files.push([rel, pick(bodies)]);
  const links: [string, string][] = [];
  if (chance(5)) links.push(["p/escape.bin", "elsewhere/other.bin"]);
  if (chance(8)) links.push(["p/linked_Data", "elsewhere"]);
  if (!chance(3)) {
    const base = dirname(path);
    const under = (rel: string) => (base === "." ? rel : rel.startsWith(`${base}/`) ? rel.slice(base.length + 1) : `../${rel}`);
    const all = [...files.map(([rel]) => rel), ...links.map(([rel]) => rel)].filter((r) => r.startsWith(base === "." ? "" : `${base}/`)).map(under);
    let listed: unknown[] = chance(2) ? all : all.filter(() => !chance(4));
    if (chance(8)) listed = [...listed, pick(["missing.bin", "../x", "/etc", "C:\\x", "", "a..b", "./Game.exe", "escape.bin", "Game_Data"])];
    if (chance(12)) listed = [...listed, pick([1, null, "\ud800"])];
    if (chance(6)) listed = listed.map((f) => (typeof f === "string" ? f.replace(/\//g, "\\") : f));
    if (chance(8)) listed = listed.map((f) => `./${String(f)}`);
    let text = JSON.stringify({ version: pick(["strada-manifest-v1", "strada-manifest-v1", "strada-manifest-v1", "v0", 1]), files: listed });
    if (chance(20)) text = pick(["{not json", "null", "[]", "3", `\ufeff${text}`, JSON.stringify({ version: "strada-manifest-v1", files: "x" })]);
    files.push([`${path}.strada-artifact.json`, text]);
  }
  return { world: { files, links }, path };
}
const masked = (root: string, value: unknown) => JSON.parse(JSON.stringify(value ?? null).split(root).join("$T"));
for (let i = 0; i < 420; i++) {
  const { world, path } = artifactWorld();
  const root = build(world);
  const at = join(root, path);
  const digest = artifactDigest(at) ?? null;
  const again = (await artifactDigestAsync(at)) ?? null;
  const manifest = artifactManifest(at);
  record.case(`artifact-${i}`, "artifact", [world, path], () => ({
    digest, again, manifest: manifest ? [...manifest.files] : null, layout: masked(root, playerLayoutRoot(at)),
  }));
  rmSync(root, { recursive: true, force: true });
}

// A data folder nested a long way down.
{
  const world: World = { files: [["p/Game.x86_64", "the executable"], [`p/Game_Data/${"a/".repeat(200)}f`, "bottom"]], links: [] };
  const root = build(world);
  const at = join(root, "p/Game.x86_64");
  const digest = artifactDigest(at) ?? null;
  const again = (await artifactDigestAsync(at)) ?? null;
  record.case("artifact-deep", "artifact", [world, "p/Game.x86_64"], () => ({ digest, again, manifest: null, layout: masked(root, playerLayoutRoot(at)) }));
  rmSync(root, { recursive: true, force: true });
}

// ---- negative controls ---------------------------------------------------------------------------
const HEADER = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const CAMERA = "--- !u!20 &20\nCamera:\n  m_Enabled: 1\n";
const PREFAB = "--- !u!1001 &1001\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {fileID: 100100000, guid: 11111111111111111111111111111111, type: 3}\n";
const SPRITE = "--- !u!212 &212\nSpriteRenderer:\n  m_Enabled: 1\n  m_Sprite: {fileID: 21300000, guid: 22222222222222222222222222222222, type: 3}\n";
const build_ = (enabled: number) => `%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: ${enabled}\n    path: Assets/Scenes/Harbor.unity\n`;
function controlWorld(): World {
  const files: [string, string][] = [];
  if (!chance(12)) {
    if (!chance(6)) files.push(["Assets/Scenes/Harbor.unity", HEADER + CAMERA + (chance(3) ? "" : PREFAB) + (chance(3) ? SPRITE : "")]);
    if (!chance(3)) files.push(["Assets/Modules/H/Scripts/BeamService.cs", "public class BeamService : IBeamService { }"]);
    if (chance(3)) files.push(["Assets/Modules/H/Scripts/TideService.cs", "public sealed class TideService { }"]);
    if (!chance(3)) files.push(["Assets/Modules/H/Scripts/HConfig.cs",
      pick(["public class HConfig : ModuleConfig {\n  void C(IContainerBuilder b) { b.RegisterService<IBeamService, BeamService>(); }\n}",
        "public class HConfig : ModuleConfig { }", "class C { void R() { c.RegisterController <TideService>(); c.RegisterService<BeamService>(); } }"])]);
    if (chance(3)) files.push(["Assets/Prefabs/Thing.prefab", `${HEADER}--- !u!1 &1\nGameObject:\n  m_Name: Thing\n`]);
  }
  // Art behind the placed prefab: what removing the instances takes away.
  if (!chance(3)) {
    files.push(["Assets/Prefabs/Boat.prefab", `${HEADER}--- !u!1 &1\nGameObject:\n  m_Name: Boat\n${SPRITE}`]);
    files.push(["Assets/Prefabs/Boat.prefab.meta", "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\n"]);
    files.push(["Assets/Art/boat.png", "png"]);
    files.push(["Assets/Art/boat.png.meta", `fileFormatVersion: 2\nguid: 22222222222222222222222222222222\n${chance(2) ? "TextureImporter:\n  textureType: 8\n" : ""}`]);
  }
  if (!chance(4)) files.push(["ProjectSettings/EditorBuildSettings.asset", build_(chance(5) ? 0 : 1)]);
  if (!chance(5)) files.push(["ProjectSettings/ProjectSettings.asset", ["PlayerSettings:",
    `  companyName: ${pick(["Harbor Works", "DefaultCompany", ""])}`, "  productName: Harbor Light",
    `  defaultScreenOrientation: ${pick(["1", "3", "4", "9"])}`,
    pick(["  applicationIdentifier:\n    Android: com.harborworks.harborlight", "  applicationIdentifier: {}"])].join(pick(["\n", "\r\n"]))]);
  return { files, links: [] };
}
for (let i = 0; i < 90; i++) {
  const world = controlWorld();
  const root = build(world);
  const gdd = pick([undefined, "Windows only.", "An Android game, portrait only.", "landscape handheld"]);
  const handheld = !chance(3);
  const calls: string[] = [];
  const base = defaultBuiltAsSpecifiedIo;
  const io = {
    ...base,
    listFiles: (dir: string, matches?: (f: string) => boolean) => { calls.push(`list ${dir}`); return base.listFiles(dir, matches); },
    readFile: (p: string) => { calls.push(`read ${p}`); return base.readFile(p); },
    exists: (p: string) => { calls.push(`exists ${p}`); return base.exists(p); },
  };
  record.case(`controls-${i}`, "controls", [world, gdd ?? null, handheld], () => {
    const controls = runNegativeControls(root, gdd, handheld, io);
    return masked(root, { controls, lines: describeNegativeControls(controls), calls });
  });
  rmSync(root, { recursive: true, force: true });
}

// ---- the ledger ----------------------------------------------------------------------------------
const NOW = 1_800_000_000_000;
Date.now = () => NOW;
const ids = ["r1-0000-aaaa", "r2😀😀😀😀", "r3", "", "abcdefg😀xyz"];
const text = () => pick(["", "x", "c1", "m1", "ü", "a'b", "\ud800", "0", " "]);
const ticket = () => ({
  issuedAt: pick([1, 2, 3, 2.5, 1e12]),
  binding: present({
    campaignId: pick(["c1", "c1", "c2"]), generation: pick([0, 1, 2.5]), milestoneId: pick(["m1", "m1", "m2"]), attemptId: text(),
    runId: pick(ids), kind: pick(["compile", "playthrough", "player-build"]),
    medium: pick(["compiler", "editor", ["player", "device"], []]),
    revision: text(), dirty: chance(3), target: chance(2) ? undefined : pick(["Android", "", "iOS😀"]),
    artifactSha256: chance(2) ? undefined : "ab".repeat(32),
  }),
  requestedSessions: pick([undefined, "all", [1, 2], []]),
});
const receipt = () => pick([null, "", "{}", "{\"a\":1}", "\ud800x", "😀".repeat(3), { repeat: pick([262144, 262145]), ch: "y" }, { repeat: 131073, ch: "😀" }]);
const decision = () => pick([
  { admitted: true },
  { admitted: false, refusal: "EVIDENCE_MISSING", detail: "none" },
  { admitted: false, refusal: "RUN_CONFLICT", detail: `${"d".repeat(pick([0, 499, 500, 600]))}😀 ` },
  { admitted: false, refusal: "KIND_MISMATCH", detail: `${"e".repeat(499)}😀tail` },
  { admitted: false, refusal: "SOURCE_DIRTY", detail: "  " },
]);
for (let i = 0; i < 70; i++) {
  const ops: any[] = [{ issue: ticket() }, { issue: ticket() }, ...Array.from({ length: 3 + int(9) }, () => {
    const k = int(10);
    if (k < 4) return { issue: ticket() };
    if (k < 8) return { settle: { runId: pick([...ids, "nobody"]), bytes: receipt(), decision: decision() } };
    return { list: { campaignId: pick(["c1", "c2"]), milestoneId: pick(["m1", "m2"]) } };
  })];
  const settled = ops.filter((op) => op.settle);
  if (settled.length > 0) ops.push(pick(settled), pick(settled));
  ops.push({ list: { campaignId: "c1", milestoneId: "m1" } });
  const dir = mkdtempSync(join(tmpdir(), "acc4-ledger-"));
  const ledger = new EvidenceLedger(join(dir, "sub", "evidence.db"));
  record.case(`ledger-${i}`, "ledger", [ops], () => ops.map((op) => {
    if ("issue" in op) { ledger.issue(op.issue as never); return null; }
    if ("settle" in op) {
      const b = op.settle!.bytes as string | null | { repeat: number; ch: string };
      const bytes = b === null ? undefined : typeof b === "string" ? b : b.ch.repeat(b.repeat);
      return ledger.settle(op.settle!.runId, bytes, op.settle!.decision as never);
    }
    const rows = ledger.forMilestone(op.list!.campaignId, op.list!.milestoneId);
    return rows.map((row) => ({ row, says: describeLedgerRow(row) }));
  }));
  ledger.close();
  rmSync(dir, { recursive: true, force: true });
}

record.write();
