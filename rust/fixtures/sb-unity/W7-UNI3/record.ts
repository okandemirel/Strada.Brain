// Records the original of W7-UNI3 at its public surface. A world is a list of files; `$T` stands for
// its folder, which is also HOME. A case keeps what came back or was thrown, what reached the runner,
// the fetch or the spawn, and every file of the world afterwards. A GUID or file id no input held is
// written `<guid>` or `<fid>`. SB_SEED draws held-out inputs.
import { createHash } from "node:crypto";
import { chmodSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { MeshGenerateTool } from "../../../../src/agents/tools/unity/mesh-generate.js";
import { AudioGenerateTool } from "../../../../src/agents/tools/unity/audio-generate.js";
import { UnityDeliveryMeasureTool } from "../../../../src/agents/tools/unity/delivery-measure.js";
import { resolveUnityCliPath } from "../../../../src/agents/tools/unity/unity-cli-path.js";
import { BindSpriteTool, PlacePrefabTool, spriteNameTable, yamlScalar, yamlString } from "../../../../src/agents/tools/unity/scene-binding.js";
import { buildRenderScript, PrerenderFramesTool, resolvePrerenderStyle } from "../../../../src/agents/tools/unity/prerender-frames.js";
import { createUnityAssetStoreClient, UnityAssetStoreClient } from "../../../../src/agents/tools/unity/asset-store-cloud.js";
import { markDownloaded, MyAssetsCloudTool } from "../../../../src/agents/tools/unity/my-assets-cloud-tool.js";
import { editorVersion, installedEditorVersions, runUnityLink } from "../../../../src/agents/tools/unity/unity-link-runner.js";
import { getModelSpec } from "../../../../src/assets-local/model-catalog.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const NOW = 1_790_000_000_000;
pin({ now: NOW });
// One app home: the one under HOME, which each case points at its world.
delete process.env["STRADA_HOME"];
const record = recorder("sb-unity/W7-UNI3");
const heldOut = process.env.SB_SEED !== undefined;
const rand = random(Number(process.env.SB_SEED ?? 7373));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (p: number) => rand() < p;
let caseNo = 0;
const next = (label: string) => `${label} #${caseNo++}`;

// ---- worlds ----------------------------------------------------------------------------------------
type Entry = [string, string]; // path, its text (or "hex:..."); a path ending in "/" is a folder
const OLD = new Date(1_700_000_000_000);
const bytesOf = (content: string) => (content.startsWith("hex:") ? Buffer.from(content.slice(4), "hex") : Buffer.from(content));
function build(world: Entry[]): string {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "uni3-")));
  for (const [rel, content] of world) {
    const target = join(root, rel);
    if (rel.endsWith("/")) {
      mkdirSync(target, { recursive: true });
      continue;
    }
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, bytesOf(content.replaceAll("$T", root)));
    utimesSync(target, OLD, OLD);
  }
  return root;
}
function masker(root: string, world: Entry[]) {
  const given = world.map(([, c]) => c).join("\n");
  return (value: string) =>
    value
      .replace(/\/[^"\\ ]*mesh-local-[A-Za-z0-9]{6}/g, "<tmp>")
      .replaceAll(root, "$T")
      .replace(/[0-9a-f]{32}/g, (g) => (given.includes(g) ? g : "<guid>"))
      .replace(/guid ([0-9a-f]{8})…/g, (all, head: string) => (given.includes(head) ? all : "guid <guid8>…"))
      .replace(/\d{15,19}/g, (n) => (given.includes(n) ? n : "<fid>"))
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<date>");
}
function tree(root: string, mask: (text: string) => string, rel = ""): unknown[] {
  const out: unknown[] = [];
  for (const name of readdirSync(join(root, rel)).sort()) {
    const at = rel ? `${rel}/${name}` : name;
    const stat = lstatSync(join(root, at));
    if (stat.isDirectory()) {
      out.push([`${at}/`], ...tree(root, mask, at));
      continue;
    }
    const bytes = readFileSync(join(root, at));
    const binary = /\.(png|wav|unitypackage)$/i.test(name) || bytes.includes(0);
    const text = binary ? "" : mask(bytes.toString("utf8"));
    if (binary) out.push([at, "sha", bytes.length, createHash("sha256").update(bytes).digest("hex")]);
    else if (text.length > 1500) out.push([at, "textsha", text.length, createHash("sha256").update(text).digest("hex")]);
    else out.push([at, "text", text]);
  }
  return out;
}
const context = (root: string, readOnly = false) => ({ projectPath: root, workingDirectory: root, readOnly }) as never;
async function outcome(mask: (text: string) => string, run: () => Promise<{ content: unknown; isError?: boolean }>) {
  try {
    const out = await run();
    return { content: mask(String(out.content)), isError: out.isError ?? null };
  } catch (error) {
    return { thrown: mask(String((error as Error).message)), name: (error as Error).name };
  }
}
async function toolCase(op: string, label: string, world: Entry[], input: Record<string, unknown>, tool: (root: string, calls: unknown[]) => { execute: (i: Record<string, unknown>, c: never) => Promise<{ content: unknown; isError?: boolean }> }, extra: Record<string, unknown> = {}) {
  await record.caseAsync(next(label), op, { world, input, ...extra }, async () => {
    const root = build(world);
    process.env["HOME"] = root;
    const calls: unknown[] = [];
    const mask = masker(root, world);
    const result = await outcome(mask, () => tool(root, calls).execute(input, context(root, extra["readOnly"] === true)));
    return { result, calls: JSON.parse(mask(JSON.stringify(calls))), tree: tree(root, mask) };
  });
}

// ---- the CLI path ----------------------------------------------------------------------------------
for (const [env, home] of [[{}, "/home/ci"], [{ STRADA_UNITY_CLI: "/opt/u" }, "/home/ci"], [{ STRADA_UNITY_CLI: "  " }, "/h/"], [{ STRADA_UNITY_CLI: " /x y " }, "/h"], [{ STRADA_UNITY_CLI: "" }, ""]] as const) {
  record.case(next("cli"), "cli", { env, home }, () => resolveUnityCliPath(env as never, home));
}

// ---- mesh ------------------------------------------------------------------------------------------
type Lift = { available: boolean; installed: boolean; draw?: boolean; mesh?: string; meshOk?: boolean };
function meshTool(lift: Lift) {
  return (root: string, calls: unknown[]) =>
    new MeshGenerateTool({
      localAvailable: (kind) => (calls.push(["available", kind]), lift.available),
      specFor: (kind: string, id?: string) => (calls.push(["specFor", kind, id ?? null]), lift.installed ? getModelSpec(kind === "image-to-3d" ? "triposr" : "sd15") : undefined),
      runner: {
        isModelInstalled: () => lift.installed,
        textToImage: async (spec: { id: string }, prompt: string, out: string, opts: Record<string, unknown>) => {
          calls.push(["t2i", spec.id, prompt, out, opts["negative"] ?? null, opts["size"] ?? null, opts["removeBackground"] ?? null]);
          if (lift.draw !== false) writeFileSync(out, "concept");
          return { ok: lift.draw !== false, detail: lift.draw === false ? "no memory" : "ok" };
        },
        imageToMesh: async (spec: { id: string }, image: string, out: string) => {
          calls.push(["i2m", spec.id, image, out]);
          if (lift.mesh !== undefined) writeFileSync(out, lift.mesh);
          return { ok: lift.meshOk !== false, detail: lift.meshOk === false ? "out of memory ".repeat(20) : "ok" };
        },
      } as never,
    });
}
const NONE: Lift = { available: false, installed: false };
const BASE: Entry[] = [["Assets/", ""]];
const SHAPES = ["sphere", "cylinder", "cone", "capsule", "rounded-box", "box", "cube", "ball", "pill", "tube", "rounded", "organic", "torus", "constructor", "", "__proto__"];
for (const shape of SHAPES) {
  await toolCase("mesh", "shape", BASE, { name: "Rock", shape, size: pick([0.5, 1, 2]), detail: pick([4, 6, 9]) }, meshTool(NONE), { lift: NONE });
}
for (let i = 0; i < 24; i++) {
  const input: Record<string, unknown> = { name: pick(["Rock", "Tree_2", "Jar-a"]), shape: pick(["sphere", "cylinder", "cone", "capsule", "rounded-box"]) };
  input["size"] = heldOut ? rand() * 12 - 1 : pick([undefined, null, 0, -1, 0.001, 0.05, 3.7, 10, 11, "2", "x", Infinity]);
  input["detail"] = heldOut ? rand() * 70 - 3 : pick([undefined, null, 0, 3, 5.6, 16, 33, 64, 200, "7", "y"]);
  input["roundness"] = heldOut ? rand() * 2 - 0.5 : pick([undefined, 0, 0.1, 0.4, 1, 2, -1, "0.25"]);
  if (chance(0.4)) input["widthScale"] = pick([0.5, 1.3, 9, -2, "x"]);
  await toolCase("mesh", "params", BASE, input, meshTool(NONE), { lift: NONE });
}
for (let i = 0; i < 14; i++) {
  const n = 1 + int(3);
  const fields: unknown[] = Array.from({ length: n }, () => ({ center: [rand() - 0.5, rand(), rand() - 0.5], radius: 0.2 + rand() * 0.5, ...(chance(0.4) ? { strength: rand() * 2 - 0.5 } : {}) }));
  if (!heldOut && i === 0) fields.length = 0;
  if (!heldOut && i === 1) fields.push(null);
  if (!heldOut && i === 2) fields.splice(0, n, { center: "no", radius: "x" });
  if (!heldOut && i === 3) fields.splice(0, n, { center: [0, 0, 0], radius: 0.001, strength: 0.0001 });
  const input: Record<string, unknown> = { name: "Blob", shape: "organic", fields, detail: pick([6, 10, 14]), size: pick([1, 2.5]) };
  if (chance(0.3)) input["iso"] = pick([0.2, 0.9, "z", -1, 50]);
  if (!heldOut && i === 4) input["fields"] = "none";
  await toolCase("mesh", "organic", BASE, input, meshTool(NONE), { lift: NONE });
}
for (const name of ["", "9x", "a b", "Kapı", "../Door", null, 7, ["a"], { toString: 1 }]) {
  await toolCase("mesh", "bad name", BASE, { name, shape: "sphere" }, meshTool(NONE), { lift: NONE });
}
for (const path of ["Assets", "Assets/Deep/er/", "Art", "../x", "Assets/../x", "/etc", "Assets\\Win\\", null]) {
  await toolCase("mesh", "path", BASE, { name: "Rock", shape: "sphere", detail: 4, path }, meshTool(NONE), { lift: NONE });
}
await toolCase("mesh", "read only", BASE, { name: "Rock" }, meshTool(NONE), { lift: NONE, readOnly: true });
const OBJ = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
const lifts: Lift[] = [
  { available: true, installed: true, mesh: OBJ },
  { available: true, installed: true, meshOk: false },
  { available: true, installed: true },
  { available: true, installed: true, mesh: "junk" },
  { available: true, installed: true, draw: false },
  { available: true, installed: false },
  { available: false, installed: false },
];
for (const lift of lifts) {
  for (const input of [{}, { provider: "local" }, { provider: "procedural" }, { provider: "procedural", acceptPlaceholder: true }, { acceptPlaceholder: true }, { provider: "cloud" }] as Record<string, unknown>[]) {
    await toolCase("mesh", "provider", BASE, { name: "Barrel", shape: "cylinder", detail: 5, ...input }, meshTool(lift), { lift });
  }
}
await toolCase("mesh", "image", [...BASE, ["Assets/ref.png", "png"]], { name: "Barrel", image: "Assets/ref.png" }, meshTool(lifts[0]!), { lift: lifts[0] });
await toolCase("mesh", "image missing", BASE, { name: "Barrel", image: "Assets/no.png" }, meshTool(lifts[0]!), { lift: lifts[0] });
await toolCase("mesh", "prompted", BASE, { name: "Barrel", prompt: "an oak barrel", model: "nope", model2d: "sd15" }, meshTool(lifts[0]!), { lift: lifts[0] });
await toolCase("mesh", "styled", [...BASE, ["style.json", JSON.stringify({ family: "lowpoly", pipeline: "3d", proportions: { headRatio: 0.4 }, palette: ["#112233"], outline: { width: 1, color: "#000000" }, shading: "flat", references: [], notes: "Soft." })]], { name: "Barrel" }, meshTool(lifts[0]!), { lift: lifts[0] });
await toolCase("mesh", "styled procedural", [...BASE, ["style.json", JSON.stringify({ family: "toon-casual", pipeline: "3d", proportions: { headRatio: 0.4 }, palette: ["#112233"], outline: { width: 1, color: "#000000" }, shading: "flat", references: [], notes: "" })]], { name: "Barrel", shape: "capsule", detail: 6 }, meshTool(NONE), { lift: NONE });
await toolCase("mesh", "over existing", [...BASE, ["Assets/Art/Generated/Meshes/Rock.obj", OBJ], ["Assets/Art/Generated/Meshes/Rock.obj.meta", "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nModelImporter:\n"]], { name: "Rock", shape: "sphere", detail: 4 }, meshTool(NONE), { lift: NONE });

// ---- audio -----------------------------------------------------------------------------------------
const audio = () => new AudioGenerateTool();
for (const preset of ["coin", "jump", "hit", "explosion", "laser", "powerup", "blip", "click", "win", "lose", "nope", undefined]) {
  await toolCase("audio", "sfx", BASE, { name: pick(["Ding", "Zap_2", "Pop"]), preset, ...(chance(0.5) ? { seed: pick([1, 7.9, -3, 4294967297, 1e20, "5", NaN]) } : {}) }, audio);
}
for (let i = 0; i < 12; i++) {
  const input: Record<string, unknown> = { name: pick(["Theme", "Menu", "Boss"]), kind: "music", seconds: heldOut ? 4 + rand() * 4 : pick([4, 5, 0, -1, "6", "x", null]) };
  if (chance(0.7)) input["bpm"] = pick([60, 133.3, 200, 500, 1, "x", "90"]);
  if (chance(0.7)) input["key"] = pick(["C", "f#", "Bb", "H", "", "g"]);
  if (chance(0.5)) input["mode"] = pick(["minor", "major", "dorian"]);
  if (chance(0.5)) input["seed"] = int(1000);
  await toolCase("audio", "music", BASE, input, audio);
}
for (const input of [{ name: "" }, { name: "9x" }, { name: "A", kind: "voice" }, { name: "A", path: "Art" }, { name: "A", path: "Assets/../x" }, { name: "A", path: "Assets\\Sfx\\" }, {}]) {
  await toolCase("audio", "refused", BASE, input, audio);
}
await toolCase("audio", "read only", BASE, { name: "A" }, audio, { readOnly: true });
await toolCase("audio", "over existing", [...BASE, ["Assets/Audio/Generated/A.wav.meta", "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nAudioImporter:\n"]], { name: "A" }, audio);

// ---- scene binding ---------------------------------------------------------------------------------
const PG = "a".repeat(32);
const SG = "b".repeat(32);
const HEAD = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const go = (id: number, name: string, comps: number[]) => `--- !u!1 &${id}\nGameObject:\n  serializedVersion: 6\n  m_Component:\n${comps.map((c) => `  - component: {fileID: ${c}}\n`).join("")}  m_Name: ${name}\n  m_IsActive: 1\n`;
const tr = (id: number, owner: number, father = 0, cls = 4) => `--- !u!${cls} &${id}\n${cls === 224 ? "RectTransform" : "Transform"}:\n  m_GameObject: {fileID: ${owner}}\n  m_Father: {fileID: ${father}}\n`;
const sr = (id: number, owner: number, sprite = `{fileID: 21300000, guid: ${"c".repeat(32)}, type: 3}`) => `--- !u!212 &${id}\nSpriteRenderer:\n  m_GameObject: {fileID: ${owner}}\n  m_Sprite: ${sprite}\n  m_WasSpriteAssigned: 0\n  m_Color: {r: 1, g: 1, b: 1, a: 1}\n`;
const roots = (list: string) => `--- !u!1660057539 &9223372036854775807\nSceneRoots:\n  m_ObjectHideFlags: 0\n  m_Roots:${list}\n`;
const PREFABS = [
  HEAD + go(100, "Windmill", [400]) + tr(400, 100),
  HEAD + go(100, "Barrel", [400, 212000]) + tr(400, 100) + sr(212000, 100),
  HEAD + go(100, '"Quoted \\"one\\""', [400]) + tr(400, 100, 0, 224),
  HEAD + go(100, "'It''s'", [400]) + tr(400, 100) + go(101, "Child", [401]) + tr(401, 101, 400),
  HEAD + go(100, "Variant", [400]) + tr(400, 100, 77),
  HEAD + tr(400, 999),
  (HEAD + go(100, "Crlf", [400]) + tr(400, 100)).replaceAll("\n", "\r\n"),
  HEAD + go(100, "Wrapped", [400, 2]) + tr(400, 100) + sr(2, 100, "{fileID: 21300000, guid: cccccccccccccccccccccccccccccccc,\n    type: 3}"),
  HEAD + "--- !u!1 &100\nGameObject:\n  m_Name: NoList\n" + tr(400, 100),
  "not yaml",
  "",
];
const SCENES = [
  HEAD + "--- !u!29 &1\nOcclusionCullingSettings:\n  m_ObjectHideFlags: 0\n" + go(500, "Main Camera", [501]) + tr(501, 500) + roots("\n  - {fileID: 501}"),
  HEAD + roots(" []"),
  HEAD + go(500, "Cam", [501]) + tr(501, 500),
  (HEAD + go(500, "Cam", [501]) + tr(501, 500) + roots("\n  - {fileID: 501}")).replaceAll("\n", "\r\n"),
  HEAD + roots(" {bad}"),
  HEAD + roots("\n  - {fileID: 501}").trimEnd(),
  "",
];
const table = (entries: [number, string][]) => `  internalIDToNameTable:\n${entries.map(([id, n]) => `  - first:\n      213: ${id}\n    second: ${n}\n`).join("")}  externalObjects: {}\n`;
const meta = (guid: string, names: string, type = 8, mode = 1) => `fileFormatVersion: 2\nguid: ${guid}\nTextureImporter:\n${names}  textureType: ${type}\n  spriteMode: ${mode}\n`;
const METAS = [
  meta(SG, "  internalIDToNameTable: []\n"),
  meta(SG, "", 0, 0),
  meta(SG, table([[21300002, "lamp_a"], [-5, "lamp_b"]]), 8, 2),
  meta(SG, table([[21300004, "'o''k'"]]), 0, 0),
  meta(SG, "  internalIDToNameTable:\n  - first: {213: 77}\n    second: one\n  - first:\n      114: 3\n    second: other\n", 8, 2),
  meta(SG, table([[1, "a"]])).replaceAll("\n", "\r\n"),
  `fileFormatVersion: 2\nguid: ${SG}\nDefaultImporter:\n`,
  "no guid here\n",
];
const BIND = (prefab: string, m: string, ext = "prefab"): Entry[] => [[`Assets/P.${ext}`, prefab], ["Assets/s.png", "png"], ["Assets/s.png.meta", m]];
for (const prefab of PREFABS) {
  await toolCase("bind", "prefab", BIND(prefab, METAS[0]!), { target: "Assets/P.prefab", sprite: "Assets/s.png" }, () => new BindSpriteTool());
}
for (const m of METAS) {
  await toolCase("bind", "meta", BIND(PREFABS[1]!, m), { target: "Assets\\P.prefab", sprite: "Assets/s.png", ...(chance(0.4) ? { spriteName: pick(["lamp_a", "lamp_b", "one", "o'k", "nope", ""]) } : {}) }, () => new BindSpriteTool());
}
for (const input of [{ objectName: "Child" }, { objectName: "Nope" }, { objectName: "" }, { objectName: 5 }, { addRenderer: false }, { addRenderer: "false" }, { spriteName: "lamp_b" }, { spriteName: "nope" }, { spriteName: 4 }]) {
  await toolCase("bind", "input", BIND(pick([PREFABS[0]!, PREFABS[3]!]), METAS[2]!), { target: "Assets/P.prefab", sprite: "Assets/s.png", ...input }, () => new BindSpriteTool());
}
for (let i = 0; i < 8; i++) {
  await toolCase("bind", "scene", BIND(pick(SCENES), pick(METAS), "unity"), { target: "Assets/P.unity", sprite: "Assets/s.png", ...(chance(0.3) ? { spriteName: "lamp_a" } : {}) }, () => new BindSpriteTool());
}
for (const input of [{ target: "Assets/P.mat", sprite: "Assets/s.png" }, { target: "Assets/P.prefab", sprite: "Assets/s.gif" }, { target: "Assets/no.prefab", sprite: "Assets/s.png" }, { target: "Assets/P.prefab", sprite: "Assets/no.png" }, { target: "../P.prefab", sprite: "Assets/s.png" }, { target: "Assets/P.PREFAB", sprite: "../s.png" }, {}, { target: null, sprite: 5 }]) {
  await toolCase("bind", "refused", BIND(PREFABS[0]!, METAS[0]!), input, () => new BindSpriteTool());
}
await toolCase("bind", "no meta", [["Assets/P.prefab", PREFABS[0]!], ["Assets/s.png", "png"]], { target: "Assets/P.prefab", sprite: "Assets/s.png" }, () => new BindSpriteTool());
await toolCase("bind", "read only", BASE, {}, () => new BindSpriteTool(), { readOnly: true });
const PLACE = (scene: string, prefab: string, m = `guid: ${PG}\n`): Entry[] => [["Assets/S.unity", scene], ["Assets/P.prefab", prefab], ["Assets/P.prefab.meta", m]];
const INPUTS = [{}, { name: "Other" }, { name: "" }, { name: "a: b # c " }, { name: 'q"u\\o' }, { name: "İz" }, { position: { x: 1.5, y: -2, z: 1e21 } }, { position: { x: "3", y: null } }, { position: "up" }, { position: 0 }, { position: { z: "n" } }, { name: 7 }];
for (const scene of SCENES) {
  await toolCase("place", "scene", PLACE(scene, PREFABS[0]!), { scene: "Assets/S.unity", prefab: "Assets/P.prefab" }, () => new PlacePrefabTool());
}
for (const input of INPUTS) {
  await toolCase("place", "input", PLACE(pick(SCENES.slice(0, 4)), pick([PREFABS[0]!, PREFABS[2]!, PREFABS[3]!])), { scene: "Assets/S.unity", prefab: "Assets/P.prefab", ...input }, () => new PlacePrefabTool());
}
for (const prefab of PREFABS.slice(1)) {
  await toolCase("place", "prefab", PLACE(SCENES[0]!, prefab), { scene: "Assets/S.unity", prefab: "Assets/P.prefab" }, () => new PlacePrefabTool());
}
for (const input of [{ scene: "Assets/S.prefab", prefab: "Assets/P.prefab" }, { scene: "Assets/S.unity", prefab: "Assets/P.unity" }, { scene: "Assets/no.unity", prefab: "Assets/P.prefab" }, { scene: "Assets/S.unity", prefab: "Assets/no.prefab" }, { scene: "/etc/x.unity", prefab: "Assets/P.prefab" }, { scene: "Assets/S.unity", prefab: "../P.prefab" }]) {
  await toolCase("place", "refused", PLACE(SCENES[0]!, PREFABS[0]!), input, () => new PlacePrefabTool());
}
await toolCase("place", "no guid", PLACE(SCENES[0]!, PREFABS[0]!, "nothing"), { scene: "Assets/S.unity", prefab: "Assets/P.prefab" }, () => new PlacePrefabTool());
await toolCase("place", "read only", BASE, {}, () => new PlacePrefabTool(), { readOnly: true });
for (const text of ["plain", '"a\\"b\\\\c"', "'x''y'", '"', "''", "", ' "s" ', "a\\b", "Ünı", "tail ", "-x", "a.b-c_d e"]) {
  record.case(next("yaml"), "yaml", { text }, () => [yamlScalar(text), yamlString(text)]);
}
for (const text of [...METAS, "  internalIDToNameTable: [ ]\r\n", "internalIDToNameTable:\n- first:\n    213: 1\n  second: a\nnext: 1\n  second: b\n", "  internalIDToNameTable:\n\n  -\n    213: 9\n    second:\n"]) {
  record.case(next("table"), "table", { text }, () => spriteNameTable(text));
}
for (const world of [BASE, PLACE(SCENES[0]!, PREFABS[1]!), [...BIND(PREFABS[1]!, METAS[0]!), ["Assets/S.unity", SCENES[0]!]] as Entry[], [["Assets/Art/a.png", "png"], ["Assets/Art/a.png.meta", METAS[0]!], ["Assets/m.obj", OBJ]] as Entry[]]) {
  for (const input of [{}, { listPlaceholders: false }]) {
    await toolCase("delivery", "delivery", world, input, () => new UnityDeliveryMeasureTool());
  }
}

// ---- prerender -------------------------------------------------------------------------------------
const PROFILE = () => ({
  ...(chance(0.6) ? { bodyColor: pick(["#5b6770", "abc", "", " #010203 "]) } : {}),
  ...(chance(0.6) ? { outlineWidth: pick([0, 0.5, 2, 7]) } : {}),
  ...(chance(0.6) ? { outlineColor: pick(["#2d3a4f", "nope", ""]) } : {}),
  ...(chance(0.6) ? { widthScale: pick([0.2, 0.9, 1, 1.4, 3]) } : {}),
  ...(chance(0.6) ? { headScale: pick([0.2, 1.05, 3]) } : {}),
  ...(chance(0.6) ? { shading: pick(["flat", "Glossy", "pbr-realistic", "unlit", "odd", ""]) } : {}),
});
for (let i = 0; i < 24; i++) {
  const input: Record<string, unknown> = {};
  if (chance(0.5)) input["outlineWidth"] = pick([0, 1.25, 9, -1, NaN]);
  if (chance(0.5)) input["widthScale"] = heldOut ? rand() * 2 : pick([0.1, 0.77, 1.14, 1.5, 2]);
  if (chance(0.5)) input["headScale"] = heldOut ? rand() * 2 : pick([0.1, 0.85, 1.09, 5]);
  if (chance(0.4)) input["bodyColor"] = pick(["#123456", "FEDCBA", "x", null, 4, ""]);
  if (chance(0.4)) input["outlineColor"] = pick(["#ffffff", null, "123"]);
  const profile = PROFILE();
  record.case(next("style"), "style", { input, profile }, () => {
    const style = resolvePrerenderStyle(input as never, profile);
    const script = buildRenderScript(style);
    return { style, script: createHash("sha256").update(script).digest("hex"), ...(i === 0 ? { whole: script } : {}) };
  });
}
// The editor and the reaper are stand-ins first on PATH.
const bin = realpathSync(mkdtempSync(join(tmpdir(), "uni3-bin-")));
writeFileSync(join(bin, "pkill"), '#!/bin/sh\necho "$@" >> "$HOME/pkill.log"\n');
chmodSync(join(bin, "pkill"), 0o755);
process.env["PATH"] = `${bin}${delimiter}${process.env["PATH"]}`;
const PNG = "hex:89504e470d0a1a0a0000000d49484452000000200000001008060000000000000000";
const UNITY = (body: string) => `#!/bin/sh\nH=$(dirname "$0")\nARGS="$4"\nOUT=$(printf '%s' "$ARGS" | sed -n 's/.*-outDir "\\([^"]*\\)".*/\\1/p')\nLOG=$(printf '%s' "$ARGS" | sed -n 's/.*-logFile "\\([^"]*\\)".*/\\1/p')\n${body}\n`;
const EDITORS: Record<string, string> = {
  ok: 'cp "$H/frame.png" "$OUT/frame_000.png"; cp "$H/frame.png" "$OUT/frame_045.png"; : > "$OUT/frame_090.png"; : > "$OUT/other.png"; echo STRADA-RENDER-OK > "$LOG"',
  fail: 'printf "x\\nSTRADA-RENDER-FAIL: no prefab at path\\ny\\n" > "$LOG"',
  compile: 'printf "Assets/a.cs(1,2): error CS0103: nope\\n" > "$LOG"',
  stale: ': > "$OUT/frame_000.png"; touch -t 202001010000 "$OUT/frame_000.png"; echo "STRADA-RENDER-FAIL: stale" > "$LOG"',
};
const prerenderWorld = (editor: string | undefined, extra: Entry[] = []): Entry[] => [["Assets/C.prefab", "yaml"], ["frame.png", PNG], ...(editor === undefined ? [] : ([["unity", UNITY(EDITORS[editor]!)]] as Entry[])), ...extra];
async function prerenderCase(label: string, editor: string | undefined, input: Record<string, unknown>, extra: Entry[] = [], readOnly = false, cli = "$T/unity") {
  const world = prerenderWorld(editor, extra);
  await record.caseAsync(next(label), "prerender", { world, input, readOnly, cli }, async () => {
    const root = build(world);
    process.env["HOME"] = root;
    if (editor !== undefined) chmodSync(join(root, "unity"), 0o755);
    process.env["STRADA_UNITY_CLI"] = cli.replaceAll("$T", root);
    const now = Date.now;
    Date.now = () => new Date().getTime();
    const mask = masker(root, world);
    const result = await outcome(mask, () => new PrerenderFramesTool().execute(input, context(root, readOnly)));
    Date.now = now;
    await new Promise((r) => setTimeout(r, 300));
    return { result, tree: tree(root, mask) };
  });
}
await prerenderCase("run", "ok", { prefab: "Assets/C.prefab" });
await prerenderCase("run kept", "ok", { prefab: " Assets/C.prefab ", outDir: "Assets/Out", widthScale: 1.2, headScale: null, outlineWidth: 1 }, [["Assets/Out/frame_000.png.meta", "fileFormatVersion: 2\nguid: 0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\nDefaultImporter:\n"]]);
await prerenderCase("run styled", "ok", { prefab: "Assets/C.prefab" }, [["style.json", JSON.stringify({ family: "toon-casual", pipeline: "3d", proportions: { headRatio: 0.4, widthScale: 1.2 }, palette: ["#112233"], outline: { width: 2, color: "#334455" }, shading: "glossy", references: [], notes: "" })]]);
await prerenderCase("render fail", "fail", { prefab: "Assets/C.prefab" });
await prerenderCase("compile fail", "compile", { prefab: "Assets/C.prefab" });
await prerenderCase("stale", "stale", { prefab: "Assets/C.prefab" });
await prerenderCase("unrunnable", undefined, { prefab: "Assets/C.prefab" }, [["unity", "not a program"]]);
await prerenderCase("no cli", undefined, { prefab: "Assets/C.prefab" });
await prerenderCase("read only", undefined, { prefab: "Assets/C.prefab" }, [], true);
for (const input of [{}, { prefab: "Assets/C.fbx" }, { prefab: "Assets/No.prefab" }, { prefab: "../C.prefab" }, { prefab: "Assets/C.prefab", outDir: "Elsewhere" }, { prefab: "Assets/C.prefab", outDir: "Assets/../.." }, { prefab: "Assets/C.prefab", outDir: null }]) {
  await prerenderCase("refused", undefined, input);
}

// ---- the Asset Store -------------------------------------------------------------------------------
const LINK = { refreshToken: "rt-1234567890", identityHost: "https://id.test", packagesHost: "https://pkg.test", clientSecret: "s e&c", linkedAt: 5, extra: true };
const HOME_LINK = ".strada/unity-asset-store.json";
type Reply = [number, string];
function fakeFetch(replies: Record<string, Reply[]>, calls: unknown[]) {
  const at: Record<string, number> = {};
  return async (url: string, init?: RequestInit) => {
    calls.push([url, init?.method ?? null, init?.headers && Object.keys(init.headers).length > 0 ? init.headers : null, init?.body ?? null]);
    const key = Object.keys(replies).find((k) => url.includes(k));
    if (key === undefined) throw new TypeError("fetch failed");
    const list = replies[key]!;
    at[key] = (at[key] ?? 0) + 1;
    const [status, body] = list[Math.min(at[key]!, list.length) - 1]!;
    return new Response(body, { status });
  };
}
const TOKEN: Reply = [200, JSON.stringify({ access_token: "at", expires_in: 3600 })];
const tokens: Reply[] = [TOKEN, [200, JSON.stringify({ access_token: "at", refresh_token: "rt-rotated-1234" })], [200, JSON.stringify({ access_token: "at", expires_in: "x" })], [200, "{}"], [200, "null"], [200, "not json"], [400, ""], [412, ""], [500, ""]];
const LISTS: Reply[] = [[200, "[]"], [200, JSON.stringify([{ productId: 1, title: "Brass Gear Pack", publisher: "Acme" }, { id: "2", displayName: "B", publisher: 3 }, { name: null }])], [200, JSON.stringify({ results: [{ id: 9 }] })], [200, "{}"], [200, '{"b":1,"2":2,"a":3}'], [200, "null"], [200, "5"], [200, '"abc"'], [200, "[null]"], [401, ""], [403, ""], [503, ""], [200, "<html>"]];
const INFOS: Reply[] = [
  [200, JSON.stringify({ result: { download: { url: "https://cdn.test/f", filename_safe_package_name: "Pack/One ", filename_safe_publisher_name: "P\\Q", filename_safe_category_name: "  " } } })],
  [200, JSON.stringify({ url: "https://pkg.test/signed", filename: "f.unitypackage" })],
  [200, JSON.stringify({ download: { url: "https://cdn.test/g" } })],
  [200, JSON.stringify({ result: null, download: { url: "" } })],
  [200, "{}"], [200, "null"], [401, ""], [403, ""], [500, ""],
];
const BODIES: Reply[] = [[200, "PKG"], [200, ""], [404, ""]];
const actions = ["search", "purchases", "download", "download-info"];
async function assetsCase(label: string, world: Entry[], input: Record<string, unknown>, replies: Record<string, Reply[]>, cached: string[] = []) {
  await toolCase("assets", label, world, input, (root, calls) => {
    const link = JSON.parse(readFileSync(join(root, HOME_LINK), "utf8"));
    const client = new UnityAssetStoreClient(link, fakeFetch(replies, calls));
    return new MyAssetsCloudTool(() => client, () => cached, () => join(root, "cache"));
  }, { replies, cached });
}
const linked: Entry[] = [[HOME_LINK, JSON.stringify(LINK)]];
for (const token of tokens) {
  await assetsCase("token", linked, { action: "purchases" }, { "oauth2/token": [token], purchases: [LISTS[1]!] });
}
for (const list of LISTS) {
  await assetsCase("purchases", linked, { action: "purchases", limit: pick([undefined, 0, -3, 500, 7.5, "9", "x"]), offset: pick([undefined, 0, -1, 4, "2"]) }, { "oauth2/token": [TOKEN], purchases: [list] }, ["Brass - Gear Pack", "b"]);
}
for (const hits of [[200, "{}"], [200, '{"results":[]}'], [200, JSON.stringify({ results: [{ id: 3, title: "T", publisher: "P", category: "c" }, { name: "N" }, {}] })], [200, '{"results":{}}'], [200, '{"results":[null]}'], [200, "null"], [500, ""]] as Reply[]) {
  await assetsCase("search", linked, { action: "search", query: pick([" gear & co ", "é", "x"]), limit: pick([undefined, 3, 99]) }, { "search/results": [hits] });
}
for (const info of INFOS) {
  await assetsCase("info", linked, { action: "download-info", productId: pick(["12", " a/b ?", 34]) }, { "oauth2/token": [TOKEN], "download-info": [info] });
}
for (const info of INFOS.slice(0, 5)) {
  await assetsCase("download", linked, { action: "download", productId: "77" }, { "oauth2/token": [TOKEN], "download-info": [info], "cdn.test": [pick(BODIES)], "pkg.test/signed": [BODIES[0]!] });
}
for (const body of BODIES) {
  await assetsCase("download body", linked, { action: "download", productId: "77" }, { "oauth2/token": [TOKEN], "download-info": [INFOS[0]!], "cdn.test": [body] });
}
for (const action of actions) {
  await assetsCase("empty", linked, { action, query: "  ", productId: null }, {});
}
await assetsCase("bad action", linked, { action: "drop" }, {});
await assetsCase("no action", linked, {}, {});
await assetsCase("network down", linked, { action: "purchases", offset: 3 }, {});
await assetsCase("offset empty", linked, { action: "purchases", offset: 3 }, { "oauth2/token": [TOKEN], purchases: [LISTS[0]!] });
await toolCase("assets-unlinked", "unlinked", BASE, { action: "search", query: "a" }, () => new MyAssetsCloudTool());
const LINKS = [undefined, "{", "null", "[]", "5", JSON.stringify(LINK), JSON.stringify({ ...LINK, refreshToken: "short" }), JSON.stringify({ ...LINK, identityHost: "http://x" }), JSON.stringify({ ...LINK, packagesHost: 4 }), JSON.stringify({ ...LINK, clientSecret: "" })];
for (const link of LINKS) {
  const world: Entry[] = link === undefined ? [] : [[HOME_LINK, link]];
  record.case(next("load"), "load", { world }, () => {
    process.env["HOME"] = build(world);
    createUnityAssetStoreClient(async () => new Response(""));
    return true;
  });
}
// A rotation is kept on disk.
for (const rotated of ["rt-rotated-1234", "short", "rt-1234567890"]) {
  await record.caseAsync(next("rotate"), "rotate", { world: linked, rotated }, async () => {
    const root = build(linked);
    process.env["HOME"] = root;
    const calls: unknown[] = [];
    const client = new UnityAssetStoreClient(JSON.parse(JSON.stringify(LINK)), fakeFetch({ "oauth2/token": [[200, JSON.stringify({ access_token: "at", refresh_token: rotated, expires_in: 1 })]], purchases: [LISTS[0]!] }, calls), true);
    await Promise.all([client.listPurchases(), client.listPurchases(1, 1)]);
    return { calls, tree: tree(root, masker(root, linked)) };
  });
}
for (let i = 0; i < 10; i++) {
  const titles = ["Brass Gear", "ARCADE - FREE Racing Car", "Cat", "Catapult Pack", "", "İSTANBUL", "gear"];
  const purchases = [0, 1, 2].map(() => ({ productId: "1", title: pick(titles), downloadedLocally: false }));
  const cached = [pick(titles), pick(titles).toUpperCase()];
  record.case(next("mark"), "mark", { purchases: purchases.map((p) => p.title), cached }, () => markDownloaded(purchases, cached).map((p) => p.downloadedLocally));
}

// ---- Unity Link ------------------------------------------------------------------------------------
type Link = { code?: string | null; hub?: boolean; token?: Reply; spawn?: "ok" | "enoent" | "exit" | "throws"; got?: boolean; log?: string; env?: Record<string, string>; scratch?: boolean; store?: boolean };
const HUB = { identityHost: "https://id.test", packagesHost: "https://pkg.test", clientSecret: "hub" };
async function linkCase(label: string, world: Entry[], opts: Record<string, unknown>, script: Link) {
  await record.caseAsync(next(label), "link", { world, opts, script }, async () => {
    const root = build(world);
    process.env["HOME"] = root;
    for (const key of ["UNITY_PROJECT_PATH", "STRADA_UNITY_PROJECT", "STRADA_UNITY_BIN", "STRADA_UNITY_CLI"]) delete process.env[key];
    for (const [key, value] of Object.entries(script.env ?? {})) process.env[key] = value.replaceAll("$T", root);
    const calls: unknown[] = [];
    const mask = masker(root, world);
    const realFetch = globalThis.fetch;
    globalThis.fetch = fakeFetch({ "oauth2/token": [script.token ?? [200, JSON.stringify({ refresh_token: "rt-fresh-1234567" })]] }, calls) as never;
    const given = Object.fromEntries(Object.entries(opts).map(([k, v]) => [k, typeof v === "string" ? v.replaceAll("$T", root) : v]));
    const result = await runUnityLink({
      ...given,
      spawnImpl: ((bin: string, args: string[], o: { timeout: number }, cb: (e: unknown) => void) => {
        calls.push(["spawn", bin, args, o.timeout]);
        if (script.spawn === "throws") throw new Error("spawn EMFILE");
        setImmediate(() => cb(script.spawn === "enoent" ? Object.assign(new Error(`spawn ${bin} ENOENT`), { code: "ENOENT" }) : script.spawn === "exit" ? Object.assign(new Error("Command failed"), { code: 2 }) : null));
        return { unref() {} };
      }) as never,
      waitForOutputImpl: async (path: string, timeoutMs: number) => {
        calls.push(["wait", path, timeoutMs]);
        if (script.log !== undefined) writeFileSync(join(dirname(path), "editor.log"), script.log);
        if (script.code !== undefined && script.code !== null) writeFileSync(path, script.code);
        return script.got !== false;
      },
      ...(script.hub === false ? {} : { hubCloudConfigImpl: () => HUB }),
    });
    globalThis.fetch = realFetch;
    return { result: JSON.parse(mask(JSON.stringify(result))), calls: JSON.parse(mask(JSON.stringify(calls))), tree: tree(root, (t) => mask(t).replace(/"linkedAt": \d+/g, '"linkedAt": <now>')) };
  });
}
const CODE = JSON.stringify({ code: "authcode-1234567890" });
const PATHS = { unityCli: "$T/cli", scratchDir: "$T/scratch", linkStorePath: "$T/store/link.json", editorsDir: "$T/editors" };
const EDITOR_DIRS: Entry[] = [["editors/2022.3.41f1/", ""], ["editors/6000.1.7f1/", ""], ["editors/6000.1.12f1/", ""], ["editors/readme", "x"]];
const linkWorld: Entry[] = [["cli", "#!/bin/sh\n"], ...EDITOR_DIRS];
await linkCase("flow", linkWorld, PATHS, { code: CODE });
await linkCase("flow timeout", linkWorld, { ...PATHS, timeoutMs: 5000 }, { code: CODE, spawn: "exit" });
for (const code of ['{"code":"short"}', "{}", "null", '{"code":5}', "{", ""]) await linkCase("code", linkWorld, PATHS, { code });
await linkCase("no output file", linkWorld, PATHS, {});
for (const token of [[500, "boom ".repeat(60)], [200, "{}"], [200, "null"], [200, '{"refresh_token":"x"}'], [200, "nope"]] as Reply[]) await linkCase("token", linkWorld, PATHS, { code: CODE, token });
await linkCase("abandoned", linkWorld, PATHS, { got: false });
await linkCase("failed", linkWorld, PATHS, { got: false, log: "a UNITY-LINK-START\nb\nc UNITY-LINK-FAIL: x\nUser is not logged in\nz UNITY-LINK-X\n" });
await linkCase("quiet log", linkWorld, PATHS, { got: false, log: "nothing\n" });
await linkCase("enoent", linkWorld, PATHS, { spawn: "enoent" });
await linkCase("spawn throws", linkWorld, PATHS, { spawn: "throws", code: CODE });
await linkCase("no hub", linkWorld, PATHS, { code: CODE, hub: false });
for (const hub of [{ identity: "https://i.test", asset_store_api: "https://p.test", packman_key: "k" }, { genesis_api_url: "https://g.test", asset_store_api: "https://p.test", packman_key: "k" }, { identity: null, genesis_api_url: "http://g", asset_store_api: "https://p.test", packman_key: "k" }, { identity: "https://i .test", asset_store_api: "https://p.test", packman_key: "k" }, { identity: "https://i.test", asset_store_api: "https://p.test", packman_key: "" }]) {
  await linkCase("hub file", [...linkWorld, ["Library/Application Support/UnityHub/cloudConfig.json", JSON.stringify(hub)]], PATHS, { code: CODE, hub: false });
}
await linkCase("no cli", linkWorld, { ...PATHS, unityCli: "$T/none" }, {});
await linkCase("bin only", [["ed", "x"]], { scratchDir: "$T/scratch", linkStorePath: "$T/l.json", unityBin: "$T/ed", editorsDir: "$T/editors" }, {});
await linkCase("bin missing", [], { scratchDir: "$T/scratch", unityBin: "$T/ed", editorsDir: "$T/editors" }, {});
await linkCase("no editor", [], { scratchDir: "$T/scratch", editorsDir: "$T/editors" }, {});
await linkCase("env bin", [], { scratchDir: "$T/scratch", editorsDir: "$T/editors" }, { env: { STRADA_UNITY_BIN: "$T/envbin" } });
await linkCase("project version", [...linkWorld, ["proj/ProjectSettings/ProjectVersion.txt", "m_EditorVersion: 2023.2.20f1\n"]], PATHS, { code: CODE, env: { UNITY_PROJECT_PATH: "$T/proj" } });
await linkCase("empty project var", linkWorld, PATHS, { code: CODE, env: { UNITY_PROJECT_PATH: "", STRADA_UNITY_PROJECT: "$T/proj" } });
await linkCase("no editors", [["cli", "x"]], PATHS, { code: CODE });
await linkCase("pinned kept", [...linkWorld, ["scratch/ProjectSettings/ProjectVersion.txt", "old\n"], ["scratch/link-result.json", "stale"]], PATHS, { got: false });
await linkCase("under test", linkWorld, { unityCli: "$T/cli", scratchDir: "$T/scratch" }, { env: { NODE_ENV: "test" } });
await linkCase("under test scratch", linkWorld, { unityCli: "$T/cli", linkStorePath: "$T/l.json" }, { env: { VITEST: "" } });
delete process.env["NODE_ENV"];
delete process.env["VITEST"];
await linkCase("home store", linkWorld, { unityCli: "$T/cli", editorsDir: "$T/editors" }, { code: CODE });
await linkCase("store is a folder", [...linkWorld, ["store/link.json/", ""]], PATHS, { code: CODE });
for (const names of [["1.2f3", "1.10f1", "x", "2"], ["6000.0.1f1", "6000.0.1", "6000.0.1b2"], []]) {
  const world: Entry[] = names.map((n): Entry => [`e/${n}/`, ""]);
  record.case(next("editors"), "editors", { world }, () => {
    const root = build(world);
    return [installedEditorVersions(join(root, "e")), editorVersion(join(root, "e")) ?? null];
  });
}

// ---- calls that overlap ----------------------------------------------------------------------------
// Two and three calls started together: what each answered, the order in which they reached the
// runner and ended, and the files they left. Only calls whose order the original repeats: between
// calls that ask the disk for as much as each other, the disk picks.
type Call = [string, Record<string, unknown>];
const DRAWS: Lift = { available: true, installed: true, mesh: OBJ };
async function overlapCase(label: string, world: Entry[], calls: Call[]) {
  await record.caseAsync(next(label), "overlap", { world, lift: DRAWS, calls }, async () => {
    const root = build(world);
    process.env["HOME"] = root;
    process.env["STRADA_UNITY_CLI"] = join(root, "unity");
    const log: unknown[] = [];
    const mask = masker(root, world);
    const results = await Promise.all(calls.map(async ([tool, input], i) => {
      const made = tool === "mesh" ? meshTool(DRAWS)(root, log)
        : tool === "audio" ? audio()
        : tool === "bind" ? new BindSpriteTool()
        : tool === "place" ? new PlacePrefabTool()
        : new PrerenderFramesTool();
      const result = await outcome(mask, () => made.execute(input as never, context(root)));
      log.push(["done", i]);
      return result;
    }));
    return { results, log: JSON.parse(mask(JSON.stringify(log))), tree: tree(root, mask) };
  });
}
const SHARED: Entry[] = [...BASE, ["Assets/ref.png", "png"], ["Assets/P.prefab", PREFABS[0]!], ["Assets/s.png", "png"], ["Assets/s.png.meta", METAS[0]!], ["Assets/S.unity", SCENES[0]!], ["Assets/P.prefab.meta", `guid: ${PG}\n`]];
const ball: Call = ["mesh", { name: "Ball", shape: "sphere", detail: 4, provider: "procedural", acceptPlaceholder: true }];
const drawnMesh: Call = ["mesh", { name: "Keg", image: "Assets/ref.png" }];
const prompted: Call = ["mesh", { name: "Vat", prompt: "a vat" }];
const deep: Call = ["mesh", { name: "Pot", shape: "cylinder", detail: 4, provider: "procedural", acceptPlaceholder: true, path: "Assets/Deep/er" }];
const ding: Call = ["audio", { name: "Ding", preset: "blip", seed: 7 }];
const bound: Call = ["bind", { target: "Assets/P.prefab", sprite: "Assets/s.png" }];
const placed: Call = ["place", { scene: "Assets/S.unity", prefab: "Assets/P.prefab" }];
const unseen: Call = ["prerender", { prefab: "Assets/no.prefab" }];
const outside: Call = ["prerender", { prefab: "../C.prefab" }];
const refused: Call = ["audio", { name: "A", path: "Assets/../x" }];
const together: Call[][] = [
  [drawnMesh, ding], [drawnMesh, ball], [prompted, deep], [unseen, ding], [ding, unseen], [unseen, ball], [refused, ding], [outside, ding], [refused, ball],
  [unseen, placed], [outside, placed], [refused, placed], [unseen, bound], [outside, bound], [drawnMesh, unseen], [prompted, unseen], [prompted, ding],
  [prompted, placed], [drawnMesh, placed], [drawnMesh, bound], [ball, placed], [ball, bound], [deep, placed],
  [ball, unseen, placed], [unseen, ding, drawnMesh], [outside, ball, drawnMesh], [refused, drawnMesh, ding], [prompted, unseen, refused],
  [drawnMesh, prompted, unseen], [refused, ding, outside], [drawnMesh, placed, unseen], [unseen, refused, prompted],
];
for (const calls of together) {
  await overlapCase(calls.length === 2 ? "overlap of two" : "overlap of three", SHARED, calls);
}

record.write();
