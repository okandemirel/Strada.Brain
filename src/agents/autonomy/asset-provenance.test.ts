/**
 * A generator's stand-in is read back as one: the generators told the model
 * the delivery gate would mark primitives and synthesized clips, and it did not.
 */
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { asksForFlatArt, assessBuiltAsSpecified, assessBuiltAsSpecifiedAsync, measureAudioClip } from "./built-as-specified.js";
import { MeshGenerateTool } from "../tools/unity/mesh-generate.js";
import { AudioGenerateTool } from "../tools/unity/audio-generate.js";
import type { ToolContext } from "../tools/tool.interface.js";

let root: string;
let ctx: ToolContext;
beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "asset-provenance-"));
  ctx = { projectPath: root, workingDirectory: root, readOnly: false } as ToolContext;
  put("ProjectSettings/EditorBuildSettings.asset", "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n");
  put("Assets/Scenes/Main.unity", "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Kiln\n--- !u!23 &2\nMeshRenderer:\n  m_Materials:\n  - {fileID: 2100000, guid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, type: 2}\n");
  put("Assets/Art/Clay.mat", "Material:\n", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
});
afterEach(() => rmSync(root, { recursive: true, force: true }));

function put(rel: string, body: string, guid?: string): void {
  const abs = join(root, rel);
  mkdirSync(dirname(abs), { recursive: true });
  writeFileSync(abs, body);
  if (guid) writeFileSync(`${abs}.meta`, `fileFormatVersion: 2\nguid: ${guid}\n`);
}

async function primitives(...names: string[]): Promise<void> {
  const tool = new MeshGenerateTool({ localAvailable: () => false });
  for (const name of names) {
    const r = await tool.execute({ name, shape: "sphere" }, ctx);
    expect(r.isError, String(r.content)).toBeFalsy();
  }
}
/** What an image-to-3D lift or a purchased package writes: geometry, no generator mark. */
const REAL_OBJ = "# exported\no Kiln\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
const meshPath = (name: string) => `Assets/Art/Generated/Meshes/${name}.obj`;

describe("analytic meshes are placeholder art at delivery", () => {
  it("refuses a project whose models are all primitives, from both measurements", async () => {
    await primitives("Kiln", "Bellows", "Crucible");

    const report = assessBuiltAsSpecified(root);

    expect(report.artInventory.proceduralModels).toBe(3);
    expect(report.refusal).toContain("placeholder art: 3 of 3 models are analytic primitives");
    expect(report.refusal).toContain("assets-local-setup");
    // Three primitives a 2D project never used have a way out too.
    expect(report.refusal).toContain("A primitive nothing uses: delete it with its .meta.");
    expect(report.disclosures.join("\n")).toContain("3 of the 3 models are PLACEHOLDER primitives");
    expect((await assessBuiltAsSpecifiedAsync(root)).refusal).toBe(report.refusal);
  });

  it("accepts real models written over the primitives, under the same names", async () => {
    await primitives("Kiln", "Bellows", "Crucible");
    for (const name of ["Kiln", "Bellows", "Crucible"]) writeFileSync(join(root, meshPath(name)), REAL_OBJ);

    const report = assessBuiltAsSpecified(root);

    expect(report.artInventory.proceduralModels).toBeUndefined();
    expect(report.refusal).toBeUndefined();
  });

  it("discloses one primitive among real models without refusing", async () => {
    await primitives("Marble");
    for (const name of ["Kiln", "Bellows", "Crucible", "Anvil"]) put(meshPath(name), REAL_OBJ, name.padEnd(32, "c"));

    const report = assessBuiltAsSpecified(root);

    expect(report.refusal).toBeUndefined();
    expect(report.disclosures.join("\n")).toContain("1 of the 5 models are PLACEHOLDER primitives");
  });

  it("accepts primitives a document asked for", async () => {
    await primitives("Kiln", "Bellows", "Crucible");

    const report = assessBuiltAsSpecified(root, undefined, { artDirection: "A minimalist geometric look: plain solids." });

    expect(report.refusal).toBeUndefined();
  });
});

describe("a finished game is not refused for its primitives", () => {
  it.each([
    "Low-poly 3D art built from simple primitive shapes.",
    "Every object is a simple primitive. The ball is a plain sphere, the walls are plain boxes.",
    "Low-poly 3D look built from basic cubes and spheres.",
    "Blocky voxel style: everything is made of cubes.",
    "Hyper-casual clean look, simple 3D shapes with flat colors.",
  ])("accepts primitives the design asked for: %s", async (artDirection) => {
    await primitives("Kiln", "Bellows", "Crucible");

    expect(assessBuiltAsSpecified(root, undefined, { artDirection }).refusal).toBeUndefined();
  });

  it.each([
    "Hand-painted watercolour 2D art.",
    "Never use primitive shapes: every prop is a detailed sculpted model.",
    "Simple cubes are not acceptable as final art.",
    "Replace all basic shapes with detailed models before release.",
    "Primitive village huts, richly textured and hand sculpted.",
  ])("still refuses primitives the design did not ask for: %s", async (artDirection) => {
    await primitives("Kiln", "Bellows", "Crucible");

    expect(assessBuiltAsSpecified(root, undefined, { artDirection }).refusal).toContain("placeholder art");
  });

  it("reads the plural \"flat colors\" as a request for flat art", () => {
    expect(asksForFlatArt("Clean look with flat colors.")).toBe(true);
    expect(asksForFlatArt("No flat colors anywhere.")).toBe(false);
  });

  const realSprites = (count: number): void => {
    for (let i = 0; i < count; i++) put(`Assets/Art/Sprites/Tile${i}.jpg`, `painted ${i}`, `${i}`.padStart(32, "d"));
  };

  it("leaves unused primitives in a sprite game to the disclosures", async () => {
    await primitives("Kiln", "Bellows", "Crucible");
    realSprites(8);

    const report = assessBuiltAsSpecified(root);

    expect(report.refusal).toBeUndefined();
    expect(report.disclosures.join("\n")).toContain("3 of the 3 models are PLACEHOLDER primitives");
    expect((await assessBuiltAsSpecifiedAsync(root)).refusal).toBeUndefined();
  });

  it("refuses primitives a shipped scene shows, however many sprites there are", async () => {
    await primitives("Kiln", "Bellows", "Crucible");
    realSprites(8);
    const guid = /guid: ([0-9a-f]{32})/.exec(readFileSync(join(root, `${meshPath("Kiln")}.meta`), "utf8"))![1]!;
    const scene = join(root, "Assets/Scenes/Main.unity");
    writeFileSync(scene, `${readFileSync(scene, "utf8")}--- !u!33 &3\nMeshFilter:\n  m_Mesh: {fileID: 4300000, guid: ${guid}, type: 3}\n`);

    expect(assessBuiltAsSpecified(root).refusal).toContain("placeholder art");
  });
});

describe("synthesized audio is labelled", () => {
  it("is counted and disclosed, and refuses nothing", async () => {
    await new AudioGenerateTool().execute({ name: "KilnDoor", preset: "thump" }, ctx);
    await new AudioGenerateTool().execute({ name: "KilnTheme", kind: "music", seconds: 4 }, ctx);
    put("Assets/Audio/Bell.ogg", "recorded");

    const report = assessBuiltAsSpecified(root);

    expect(report.artInventory).toMatchObject({ audio: 3, synthesizedAudio: 2, synthesizedMusic: 1 });
    expect(report.disclosures.join("\n")).toContain("2 of the 3 audio clips are PROCEDURAL synthesis by unity_generate_audio (1 music loop(s), 1 cue(s))");
    expect(report.refusal).toBeUndefined();
    expect((await assessBuiltAsSpecifiedAsync(root)).artInventory).toEqual(report.artInventory);
  });

  it("leaves the clip a valid WAV whose size header and duration agree", async () => {
    await new AudioGenerateTool().execute({ name: "KilnDoor", preset: "chirp" }, ctx);
    const file = join(root, "Assets/Audio/Generated/KilnDoor.wav");
    const bytes = readFileSync(file);

    expect(bytes.readUInt32LE(4)).toBe(bytes.length - 8);
    expect(measureAudioClip(file)).toMatchObject({ synthesis: "sfx", seconds: expect.closeTo(0.12, 2) });
  });
});
