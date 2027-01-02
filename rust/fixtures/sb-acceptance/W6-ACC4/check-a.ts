// The checker's cases for project-identity.ts, negative-controls.ts, playthrough-worst-perf.ts and
// evidence-ledger.ts: line ends and marks, settings that are folders, ties and odd numbers, names
// whose order differs between UTF-8 and UTF-16. Everything is invented. SB_SEED draws other inputs.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { artifactDigest, artifactDigestAsync, artifactManifest, playerLayoutRoot } from "../../../../src/campaign/evidence-ledger.js";
import { describeNegativeControls, runNegativeControls } from "../../../../src/campaign/negative-controls.js";
import { identityAnswersSpec, readProjectIdentity, specOrientation } from "../../../../src/campaign/project-identity.js";
import { withWorstPerf } from "../../../../src/campaign/playthrough-worst-perf.js";
import { defaultBuiltAsSpecifiedIo } from "../../../../src/agents/autonomy/built-as-specified.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC4 (evidence, identity, controls, checker)");
const rand = random(Number(process.env.SB_SEED ?? 31415));
const times = (n: number) => n * (process.env.SB_SEED === undefined ? 1 : 10);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const present = (o: Record<string, unknown>) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));

// ---- identity -------------------------------------------------------------------------------------
const VALUES = ["Harbor Works", "\u00a0Harbor\u00a0", "\ufeff'x'\ufeff", "''", "'\"", "\"'a'\"", "' a '", "{} ", "'{}'", "{ }", "a\u2029b", "a\u0085b", "\u0000", "😀", "\u200b", "'", "# c", "a:b: c", "\\u0041", "null", "~"];
const ENDS = ["\n", "\r\n", "\r", "\u2028", "\u2029", "\n\n", "\n \n", "\n\t\n"];
const FIELDS = ["companyName", "productName", "defaultScreenOrientation", "applicationIdentifier", "CompanyName", "xcompanyName", "companyName "];
const GAPS = ["", " ", "\t", "  ", "\u00a0", "\ufeff", "- "];
const line = () => {
  const f = pick(FIELDS);
  return `${pick(GAPS)}${f}:${pick(GAPS)}${f === "defaultScreenOrientation" ? pick(["0", "1", "4", "1\u00a0", "'1'", "１", "01", "+1", "1.", "1e0", "0b1", "Infinity", "-0", "5"]) : f === "applicationIdentifier" ? pick(["", " ", "{}", "\u00a0"]) : pick(VALUES)}`;
};
const child = () => `${pick(["    ", "\t", " ", "\u00a0 ", ""])}${pick(["Android", "iPhone", "10", "2", "a b", "ä", "__proto__", "constructor", "-1", "Android"])}:${pick(GAPS)}${pick(VALUES)}`;
for (let i = 0; i < times(60); i++) {
  let text = pick(["", "\ufeff", "PlayerSettings:\n"]);
  for (let n = int(9); n > 0; n--) text += (chance(2) ? line() : `  applicationIdentifier:${pick(["", " "])}\n${Array.from({ length: int(4) }, child).join(pick(ENDS))}`) + pick(ENDS);
  record.case(`read ${i}`, "read", [{ text }], () => readProjectIdentity("/p", () => text));
  const identity = present({ read: true, companyName: pick([undefined, "", "c"]), productName: pick([undefined, "p"]), bundleIds: pick([{}, { Android: "" }, { Android: "x" }, { 7: "a" }]), orientation: pick([undefined, "portrait", "landscape", "auto"]) });
  const gdd = pick(["PORTRAIT\nonly", "land\u00adscape", "portrait/landscape", "Landscape-only; never portrait", "éportrait", "portraité", "_portrait_", "portrait2", "landscape😀", "LANDſCAPE", "portrait\u0000"]);
  const handheld = chance(2);
  record.case(`judge ${i}`, "judge", [identity, gdd, handheld], () => ({ asks: specOrientation(gdd) ?? null, verdict: identityAnswersSpec(identity as never, gdd, handheld) }));
}

// ---- worst performance ----------------------------------------------------------------------------
const NUMS = [0, 1, 1, 30, 30.000000000000004, 1e21, 0.1, 5e-324, -1];
for (let i = 0; i < times(50); i++) {
  const perf = () => present({ medium: pick(["editor", "player", ""]), bootSeconds: pick([undefined, ...NUMS]), playSeconds: pick(NUMS), playFrames: pick(NUMS), avgFps: pick([undefined, ...NUMS]), worstFrameMs: pick([undefined, ...NUMS]) });
  const round = () => present({ found: chance(6) ? false : true, scene: pick(["a", "b"]), perf: chance(5) ? undefined : perf(), sessions: chance(3) ? undefined : Array.from({ length: int(5) }, () => present({ index: pick([undefined, 1, 1, 2, 1.5]), outcome: pick(["Won", "Lost"]), seconds: pick(NUMS) })) });
  const last = round();
  const rounds = Array.from({ length: int(6) }, () => (chance(4) ? last : round()));
  record.case(`perf ${i}`, "perf", [last, rounds], () => {
    const out: any = withWorstPerf(last as never, rounds as never);
    const p = out.perf;
    return present({
      found: out.found, scene: out.scene,
      perf: p && present({ medium: p.medium, bootSeconds: p.bootSeconds, playSeconds: p.playSeconds, playFrames: p.playFrames, avgFps: p.avgFps, worstFrameMs: p.worstFrameMs }),
      sessions: out.sessions?.map((s: any) => present({ index: s.index, outcome: s.outcome, seconds: s.seconds })),
    });
  });
}

// ---- worlds on disk -------------------------------------------------------------------------------
type World = { files: [string, string][]; links: [string, string][] };
function build(world: World): string {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "acc4c-")));
  for (const [rel, body] of world.files) {
    try {
      mkdirSync(dirname(join(root, rel)), { recursive: true });
      writeFileSync(join(root, rel), body);
    } catch { /* a name already taken: the replay does the same */ }
  }
  for (const [rel, to] of world.links) {
    try {
      mkdirSync(dirname(join(root, rel)), { recursive: true });
      symlinkSync(join(root, to), join(root, rel));
    } catch { /* taken */ }
  }
  return root;
}
// The root as the JSON writes it: a `\` of Windows is escaped there.
const masked = (root: string, value: unknown) => JSON.parse(JSON.stringify(value ?? null).split(JSON.stringify(root).slice(1, -1)).join("$T"));
const HEADER = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const PREFAB = "--- !u!1001 &1001\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {fileID: 100100000, guid: 11111111111111111111111111111111, type: 3}\n";
for (let i = 0; i < times(40); i++) {
  const files: [string, string][] = [];
  const eol = pick(["\n", "\n", "\r\n"]);
  const scene = () => (HEADER + pick(["", PREFAB, PREFAB + PREFAB]) + pick(["", "--- !u!212 &212\nSpriteRenderer:\n  m_Enabled: 1\n  m_Sprite: {fileID: 0}\n"])).replace(/\n/g, eol);
  for (const name of ["B", "a", "Ü"]) if (!chance(3)) files.push([`Assets/Scenes/${name}.unity`, scene()]);
  if (chance(6)) files.push(["Assets/Scenes/Folder.unity/inside.txt", "x"]);
  if (!chance(3)) files.push(["Assets/Scripts/S.cs", pick(["public class LampService : ILampService { }", "class LampService{}\nclass TideService{}", "\ufeffpublic class LampService { }", "", "// class LampService"])]);
  if (!chance(3)) files.push(["Assets/Scripts/C.cs", pick(["class C : ModuleConfig { void R() { b.RegisterService<ILampService, LampService>(); } }", "b.RegisterService<LampService>();b.RegisterService<TideService>();", "// b.RegisterService<LampService>();", "b.RegisterService<\n  LampService\n>();"])]);
  const settings = pick(["folder", "folder", "text", "none", "empty"]);
  if (settings === "folder") files.push(["ProjectSettings/ProjectSettings.asset/inside", "x"]);
  if (settings === "empty") files.push(["ProjectSettings/ProjectSettings.asset", ""]);
  if (settings === "text") files.push(["ProjectSettings/ProjectSettings.asset", `\ufeffPlayerSettings:${eol}  companyName: ${pick(VALUES)}${eol}  productName: p${eol}  defaultScreenOrientation: 1${eol}  applicationIdentifier:${eol}    Android: com.x.y${eol}`]);
  const scenes = pick(["folder", "text", "text", "none"]);
  if (scenes === "folder") files.push(["ProjectSettings/EditorBuildSettings.asset/inside", "x"]);
  if (scenes === "text") files.push(["ProjectSettings/EditorBuildSettings.asset", ["EditorBuildSettings:", "  m_Scenes:", ...["B", "a", "none"].flatMap((n) => [`  - enabled: ${pick([1, 1, 0])}`, `    path: Assets/Scenes/${n}.unity`])].join(eol)]);
  const world: World = { files, links: [] };
  const root = build(world);
  const gdd = pick([undefined, "", "An Android game, portrait only.", "landscape"]);
  const handheld = !chance(3);
  const calls: string[] = [];
  const base = defaultBuiltAsSpecifiedIo;
  const io = {
    ...base,
    listFiles: (dir: string, matches?: (f: string) => boolean) => { calls.push(`list ${dir}`); return base.listFiles(dir, matches); },
    readFile: (p: string) => { calls.push(`read ${p}`); return base.readFile(p); },
    exists: (p: string) => { calls.push(`exists ${p}`); return base.exists(p); },
  };
  record.case(`controls ${i}`, "controls", [world, gdd ?? null, handheld], () => {
    const controls = runNegativeControls(root, gdd, handheld, io);
    return masked(root, { controls, lines: describeNegativeControls(controls), calls });
  });
  rmSync(root, { recursive: true, force: true });
}

const ARTIFACTS = ["p/Game.exe", "p/game.x86_64", "p/Game.v1.2.exe", "p/.Game", "p/G ame.apk", "p/Ünï😀.exe", "p/Game.aab", "p/Game.app", "p/index.html", "p/sub/../Game.exe", "p/"];
const BESIDE = ["p/Game_Data/a", "p/Game_Data/\u{10000}", "p/Game_Data/\uffff", "p/Game_Data/a/", "p/Game_Data/a b", "p/Game.v1.2_Data/x", "p/Game.v1_Data/x", "p/Ünï😀_Data/x", "p/.Game_Data/x", "p/UnityPlayer.dll/inside", "p/baselib.dll", "p/D3D12/D3D12Core.dll", "p/Game_BackUpThisFolder_ButDontShipItWithYourGame/x", "p/Game_BurstDebugInformation_DoNotShip/x", "p/Game.app/Contents/a", "p/Build/x.data", "p/lib_burst_generated.so"];
for (let i = 0; i < times(60); i++) {
  const path = pick(ARTIFACTS);
  const files: [string, string][] = chance(8) || path.endsWith("/") || path.endsWith(".app") ? [] : [[path, pick(["", "x", "é😀"])]];
  for (const rel of BESIDE) if (!rel.endsWith("/") && chance(3)) files.push([rel, pick(["", "y"])]);
  if (chance(2)) {
    const listed = [...files.map(([rel]) => rel.replace(/^p\//, "")), ...(chance(3) ? [pick(["Game_Data", "Game_Data/", "game_data/a", "./Game.exe", "Game.exe", "sub/../Game.exe", " Game.exe", "\u0000", "", "..", "a/.."])] : [])];
    const text = JSON.stringify({ ...(chance(5) ? { extra: 1 } : {}), version: "strada-manifest-v1", files: chance(4) ? listed.reverse() : listed });
    files.push([`${path.replace(/\/$/, "")}.strada-artifact.json`, chance(8) ? pick([`${text}\n`, ` ${text}`, text.replace("{", "{\"files\":[],"), text.slice(1)]) : text]);
  }
  const world: World = { files, links: chance(5) ? [["p/Game_Data/link", "p/Game_Data"]] : chance(6) ? [["p/baselib.dll", "nowhere"]] : [] };
  const root = build(world);
  const at = join(root, path);
  const digest = artifactDigest(at) ?? null;
  const again = (await artifactDigestAsync(at)) ?? null;
  const manifest = artifactManifest(at);
  record.case(`artifact ${i}`, "artifact", [world, path], () => ({ digest, again, manifest: manifest ? [...manifest.files] : null, layout: masked(root, playerLayoutRoot(at)) }));
  rmSync(root, { recursive: true, force: true });
}
record.write();
