import { describe, it, expect, beforeEach, afterEach } from "vitest";
import { mkdtempSync, rmSync, readFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { SpriteGenerateTool, encodePng, isPngNamed, SPRITE_SHAPES, spriteMeta } from "./sprite-generate.js";
import type { ToolContext } from "../tool.interface.js";

function makeContext(projectPath: string, readOnly = false): ToolContext {
  return {
    projectPath,
    workingDirectory: projectPath,
    readOnly,
  } as ToolContext;
}

/** Read width/height back out of the PNG IHDR. */
function pngSize(buf: Buffer): { width: number; height: number } {
  return { width: buf.readUInt32BE(16), height: buf.readUInt32BE(20) };
}

describe("encodePng", () => {
  it("produces a valid PNG with the right dimensions", () => {
    const size = 8;
    const rgba = new Uint8Array(size * size * 4).fill(255);
    const png = encodePng(size, size, rgba);
    expect(png.subarray(0, 8)).toEqual(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]));
    expect(pngSize(png)).toEqual({ width: 8, height: 8 });
    expect(png.includes(Buffer.from("IDAT"))).toBe(true);
    expect(png.includes(Buffer.from("IEND"))).toBe(true);
  });

  it("rejects a mismatched buffer", () => {
    expect(() => encodePng(4, 4, new Uint8Array(10))).toThrow(/mismatch/);
  });
});

describe("SpriteGenerateTool", () => {
  let dir: string;
  const tool = new SpriteGenerateTool({ localAvailable: () => false });

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "sprite-gen-"));
    mkdirSync(join(dir, "Assets"), { recursive: true });
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  it("writes a PNG and a sprite .meta under Assets/", async () => {
    const result = await tool.execute(
      { name: "Signpost", shape: "arrow", color: "#ff5500" },
      makeContext(dir),
    );
    expect(result.isError).toBeFalsy();

    const pngPath = join(dir, "Assets", "Art", "Generated", "Signpost.png");
    expect(existsSync(pngPath)).toBe(true);
    const png = readFileSync(pngPath);
    expect(png.subarray(0, 4)).toEqual(Buffer.from([0x89, 0x50, 0x4e, 0x47]));
    expect(pngSize(png)).toEqual({ width: 64, height: 64 });

    const meta = readFileSync(`${pngPath}.meta`, "utf8");
    expect(meta).toContain("textureType: 8");
    expect(meta).toContain("spriteMode: 1");
    expect(meta).toMatch(/guid: [0-9a-f]{32}/);
  });

  it("is deterministic in shape/colour when only a name is given", async () => {
    const r1 = await tool.execute({ name: "DateBasket" }, makeContext(dir));
    const png1 = readFileSync(join(dir, "Assets", "Art", "Generated", "DateBasket.png"));
    const r2 = await tool.execute({ name: "DateBasket" }, makeContext(dir));
    const png2 = readFileSync(join(dir, "Assets", "Art", "Generated", "DateBasket.png"));
    expect(r1.isError).toBeFalsy();
    expect(r2.isError).toBeFalsy();
    // Same name → same shape, same palette, byte-identical render.
    // (The .meta guid intentionally differs per write.)
    expect(png1.equals(png2)).toBe(true);
    expect(String(r1.content)).toContain("shape triangle");
  });

  it("refuses names that would escape or collide weirdly", async () => {
    for (const bad of ["../evil", "", "1startsWithDigit", "sp ace", "Goods/../../evil"]) {
      const result = await tool.execute({ name: bad }, makeContext(dir));
      expect(result.isError, `name ${bad}`).toBe(true);
    }
  });

  it("a name carrying a directory, a whole Assets/ path, or a .png suffix lands where it says (measured 2026-09-09: a 'Folder/Name' tail lost a turn)", async () => {
    const a = await tool.execute({ name: "Goods/Saddlebag", path: "Assets/Art" }, makeContext(dir));
    expect(a.isError, String(a.content)).toBeFalsy();
    expect(existsSync(join(dir, "Assets/Art/Goods/Saddlebag.png"))).toBe(true);
    const b = await tool.execute({ name: "Assets/Art/Generated/SpiceJar.png" }, makeContext(dir));
    expect(b.isError, String(b.content)).toBeFalsy();
    expect(existsSync(join(dir, "Assets/Art/Generated/SpiceJar.png"))).toBe(true);
    const c = await tool.execute({ path: "Assets/Art/Generated", batch: [{ name: "SaltBlock.png" }, { name: "Charts/Compass" }] }, makeContext(dir));
    expect(c.isError, String(c.content)).toBeFalsy();
    expect(existsSync(join(dir, "Assets/Art/Generated/SaltBlock.png"))).toBe(true);
    expect(existsSync(join(dir, "Assets/Art/Generated/Charts/Compass.png"))).toBe(true);
  });

  it("a bare name that names an existing placeholder elsewhere under Assets/ overwrites THAT placeholder (measured 2026-09-09 19:24: new files landed beside the placeholders they were meant to replace, which stayed untouched)", async () => {
    const flat = new Uint8Array(16 * 16 * 4).fill(200);
    const placeholder = join(dir, "Assets/Art/Props/Waystone.png");
    mkdirSync(join(dir, "Assets/Art/Props"), { recursive: true });
    writeFileSync(placeholder, encodePng(16, 16, flat));
    const before = readFileSync(placeholder);

    const result = await tool.execute({ name: "Waystone", acceptPlaceholder: true }, makeContext(dir));
    expect(result.isError, String(result.content)).toBeFalsy();
    expect(String(result.content)).toContain("Redirected to Assets/Art/Props/Waystone.png");
    expect(existsSync(join(dir, "Assets/Art/Generated/Waystone.png"))).toBe(false);
    expect(readFileSync(placeholder).equals(before)).toBe(false);

    // Two placeholders with the stem: refused with both paths, nothing written.
    const second = join(dir, "Assets/Art/Other/Waystone.png");
    mkdirSync(join(dir, "Assets/Art/Other"), { recursive: true });
    writeFileSync(second, encodePng(16, 16, flat));
    const ambiguous = await tool.execute({ name: "Waystone", acceptPlaceholder: true }, makeContext(dir));
    expect(ambiguous.isError).toBe(true);
    expect(String(ambiguous.content)).toContain("Assets/Art/Other/Waystone.png");
    expect(existsSync(join(dir, "Assets/Art/Generated/Waystone.png"))).toBe(false);

    // Batch items are redirected the same way.
    rmSync(second);
    const batch = await tool.execute({ batch: [{ name: "Waystone" }, { name: "Fresh" }], acceptPlaceholder: true }, makeContext(dir));
    expect(batch.isError, String(batch.content)).toBeFalsy();
    expect(existsSync(join(dir, "Assets/Art/Generated/Waystone.png"))).toBe(false);
    expect(existsSync(join(dir, "Assets/Art/Generated/Fresh.png"))).toBe(true);
  });

  it("finds the same-stem placeholder in a native Windows path too", () => {
    // The walk lists C:\...\Waystone.png on Windows; a "/<name>.png"
    // suffix never matched it, so the redirect above never happened there.
    expect(isPngNamed("C:\\Game\\Assets\\Art\\Props\\Waystone.png", "Waystone")).toBe(true);
    expect(isPngNamed("/game/Assets/Art/Props/Waystone.png", "Waystone")).toBe(true);
    expect(isPngNamed("C:\\Game\\Assets\\Art\\OldWaystone.png", "Waystone")).toBe(false);
    expect(isPngNamed("C:\\Game\\Assets\\Waystone.png\\Other.png", "Waystone")).toBe(false);
  });

  it("a batch item may name its target as path/file, and one malformed item does not cost the rest their turn (measured 2026-09-09 21:21)", async () => {
    const r = await tool.execute({ batch: [{ path: "Assets/Art/Generated/SaltBlock.png" }, { name: "" }, { file: "Charts/Compass" }], acceptPlaceholder: true }, makeContext(dir));
    expect(r.isError, String(r.content)).toBeFalsy();
    expect(existsSync(join(dir, "Assets/Art/Generated/SaltBlock.png"))).toBe(true);
    expect(existsSync(join(dir, "Assets/Art/Generated/Charts/Compass.png"))).toBe(true);
    expect(String(r.content)).toContain("1 item(s) skipped");
    const none = await tool.execute({ batch: [{ name: "" }, { name: "1bad" }] }, makeContext(dir));
    expect(none.isError).toBe(true);
    expect(String(none.content)).toContain("no usable batch item");
  });

  it("refuses output outside Assets/", async () => {
    const result = await tool.execute({ name: "Signpost", path: "SomewhereElse" }, makeContext(dir));
    expect(result.isError).toBe(true);
    expect(String(result.content)).toContain("Assets");
  });

  it("honours read-only mode", async () => {
    const result = await tool.execute({ name: "Signpost" }, makeContext(dir, true));
    expect(result.isError).toBe(true);
  });

  it("clamps size and rejects bad colours", async () => {
    const tooBig = await tool.execute({ name: "Big", size: 4096 }, makeContext(dir));
    expect(tooBig.isError).toBeFalsy();
    const png = readFileSync(join(dir, "Assets", "Art", "Generated", "Big.png"));
    expect(pngSize(png).width).toBe(256);

    const badColor = await tool.execute({ name: "Bad", color: "red" }, makeContext(dir));
    expect(badColor.isError).toBe(true);
  });

  it("every shape renders some non-transparent pixels", async () => {
    for (const shape of SPRITE_SHAPES) {
      const name = `Shape_${shape}`;
      const result = await tool.execute({ name, shape, size: 32 }, makeContext(dir));
      expect(result.isError, shape).toBeFalsy();
      const png = readFileSync(join(dir, "Assets", "Art", "Generated", `${name}.png`));
      // A degenerate (all-transparent) render would deflate to a tiny file.
      expect(png.length, shape).toBeGreaterThan(120);
    }
  });

  it("accepts a custom output dir under Assets/", async () => {
    mkdirSync(join(dir, "Assets", "Modules", "CampModule", "Sprites"), { recursive: true });
    // Pre-create the meta-less dir chain the way a module would.
    writeFileSync(join(dir, "Assets", "Modules", "CampModule", "Sprites", "keep.txt"), "x");
    const result = await tool.execute(
      { name: "TentFlap", path: "Assets/Modules/CampModule/Sprites" },
      makeContext(dir),
    );
    expect(result.isError).toBeFalsy();
    expect(existsSync(join(dir, "Assets", "Modules", "CampModule", "Sprites", "TentFlap.png"))).toBe(true);
  });
});

/**
 * Audit A5 / D56 (Codex #14): a regenerated sprite had its .meta rewritten
 * from the template — PPU 100, centre pivot, no slices — whatever a person
 * had set in the Inspector. Only the guid survived.
 */
describe("regeneration keeps an authored sprite .meta (audit A5 / D56)", () => {
  let dir: string;
  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "sprite-meta-keep-"));
    mkdirSync(join(dir, "Assets"), { recursive: true });
  });
  afterEach(() => rmSync(dir, { recursive: true, force: true }));

  const GUID = "abcdefabcdefabcdefabcdefabcdef12";
  /** The tool's own template with PPU 16, a bottom-left-ish pivot and two slices authored into it. */
  const authored = spriteMeta(GUID)
    .replace("spritePixelsToUnits: 100", "spritePixelsToUnits: 16")
    .replace("spritePivot: {x: 0.5, y: 0.5}", "spritePivot: {x: 0.25, y: 0}")
    .replace("    sprites: []", "    sprites:\n    - name: Hero_0\n      rect: {x: 0, y: 0, width: 32, height: 32}\n    - name: Hero_1\n      rect: {x: 32, y: 0, width: 32, height: 32}");
  const metaPath = (): string => join(dir, "Assets", "Art", "Generated", "Hero.png.meta");
  function expectAuthoredKept(): void {
    const meta = readFileSync(metaPath(), "utf8");
    expect(meta).toBe(authored);
    expect(meta).toContain("spritePixelsToUnits: 16");
    expect(meta).toContain("spritePivot: {x: 0.25, y: 0}");
    expect(meta).toContain("name: Hero_1");
    expect(meta).toContain(`guid: ${GUID}`);
  }

  it("procedural regeneration: PPU 16, the custom pivot and both slices survive", async () => {
    mkdirSync(join(dir, "Assets", "Art", "Generated"), { recursive: true });
    writeFileSync(metaPath(), authored, "utf8");
    const r = await new SpriteGenerateTool({ localAvailable: () => false }).execute({ name: "Hero" }, makeContext(dir));
    expect(r.isError).toBeFalsy();
    expectAuthoredKept();
  });

  it("local regeneration: the meta written before the draw is the authored one", async () => {
    mkdirSync(join(dir, "Assets", "Art", "Generated"), { recursive: true });
    writeFileSync(metaPath(), authored, "utf8");
    let metaAtDrawTime = "";
    const runner = {
      isModelInstalled: () => true,
      textToImage: async (_s: unknown, _p: string, out: string) => {
        metaAtDrawTime = readFileSync(`${out}.meta`, "utf8");
        // A 64² noise PNG so the draw is not judged blank.
        const rgba = new Uint8Array(64 * 64 * 4);
        let seed = 3;
        for (let i = 0; i < rgba.length; i++) { seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff; rgba[i] = i % 4 === 3 ? 255 : seed & 0xff; }
        writeFileSync(out, encodePng(64, 64, rgba));
        return { ok: true, detail: out };
      },
      imageToMesh: async () => ({ ok: false, detail: "unused" }),
    } as never;
    const specFor = () => ({ id: "sd15", kind: "text-to-image", label: "stub", weightsRef: "stub" }) as never;
    const r = await new SpriteGenerateTool({ localAvailable: () => true, runner, specFor }).execute({ name: "Hero", provider: "local" }, makeContext(dir));
    expect(String(r.content)).toContain("Sprite written by local diffusion");
    expect(metaAtDrawTime).toBe(authored);
    expectAuthoredKept();
  });

  it("a spriteMode 0 meta is regenerated as a usable Single sprite, the rest of it kept (Codex 2026-09-17)", async () => {
    mkdirSync(join(dir, "Assets", "Art", "Generated"), { recursive: true });
    const noSprite = spriteMeta(GUID).replace("spriteMode: 1", "spriteMode: 0").replace("spritePixelsToUnits: 100", "spritePixelsToUnits: 16");
    writeFileSync(metaPath(), noSprite, "utf8");
    const r = await new SpriteGenerateTool({ localAvailable: () => false }).execute({ name: "Hero" }, makeContext(dir));
    expect(r.isError).toBeFalsy();
    const meta = readFileSync(metaPath(), "utf8");
    expect(meta).toContain("spriteMode: 1");
    expect(meta).toContain("spritePixelsToUnits: 16");
    expect(meta).toContain(`guid: ${GUID}`);
    expect(String(r.content)).not.toContain("re-templated");
  });

  it("a sheet whose slices no longer fit the regenerated image gets the template, guid kept, and the output says so (Codex 2026-09-17)", async () => {
    mkdirSync(join(dir, "Assets", "Art", "Generated"), { recursive: true });
    const wide = authored.replace("rect: {x: 32, y: 0, width: 32, height: 32}", "rect: {x: 512, y: 0, width: 512, height: 512}");
    writeFileSync(metaPath(), wide, "utf8");
    const r = await new SpriteGenerateTool({ localAvailable: () => false }).execute({ name: "Hero", size: 64 }, makeContext(dir));
    expect(r.isError).toBeFalsy();
    expect(readFileSync(metaPath(), "utf8")).toBe(spriteMeta(GUID));
    expect(String(r.content)).toContain("re-templated (guid kept)");
    expect(String(r.content)).toContain("no longer fit the regenerated 64×64 image");
  });

  it("guard: a meta of the wrong importer type is replaced by the sprite template, guid kept", async () => {
    mkdirSync(join(dir, "Assets", "Art", "Generated"), { recursive: true });
    writeFileSync(metaPath(), `fileFormatVersion: 2\nguid: ${GUID}\nDefaultImporter:\n  externalObjects: {}\n`, "utf8");
    const r = await new SpriteGenerateTool({ localAvailable: () => false }).execute({ name: "Hero" }, makeContext(dir));
    expect(r.isError).toBeFalsy();
    expect(readFileSync(metaPath(), "utf8")).toBe(spriteMeta(GUID));
  });
});

describe("the procedural path never draws over art that is not a stand-in", () => {
  let dir: string;
  const tool = new SpriteGenerateTool({ localAvailable: () => false });
  const target = () => join(dir, "Assets", "Art", "Generated", "Gate.png");

  /** A sprite no placeholder rule would call flat: every pixel its own colour. */
  function drawn(size = 32): Buffer {
    const rgba = new Uint8Array(size * size * 4);
    for (let i = 0; i < size * size; i++) rgba.set([(i * 7) % 256, (i * 13) % 256, (i * 29) % 256, 255], i * 4);
    return encodePng(size, size, rgba);
  }

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "sprite-keep-"));
    mkdirSync(join(dir, "Assets", "Art", "Generated"), { recursive: true });
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  it.each([
    ["no provider", { name: "Gate" }],
    ["provider procedural", { name: "Gate", provider: "procedural", acceptPlaceholder: true }],
    ["a batch item", { batch: [{ name: "Gate" }] }],
  ])("keeps the drawn sprite and its .meta with %s", async (_label, input) => {
    const art = drawn();
    writeFileSync(target(), art);
    const meta = spriteMeta("0123456789abcdef0123456789abcdef");
    writeFileSync(`${target()}.meta`, meta);

    const result = await tool.execute(input, makeContext(dir));

    expect(readFileSync(target()).equals(art)).toBe(true);
    expect(readFileSync(`${target()}.meta`, "utf8")).toBe(meta);
    expect(String(result.content)).toContain("KEPT");
  });

  it("keeps a file it cannot read as a PNG", async () => {
    writeFileSync(target(), "not a png");
    const result = await tool.execute({ name: "Gate" }, makeContext(dir));
    expect(result.isError).toBe(true);
    expect(readFileSync(target(), "utf8")).toBe("not a png");
  });

  // Small renders are mostly edge pixels, so the pixel rule calls them art.
  it("still redraws its own small shape, and keeps it once it has been painted over", async () => {
    const own = { name: "Gate", size: 16, shape: "star" };
    expect((await tool.execute(own, makeContext(dir))).isError).toBeFalsy();
    const redrawn = await tool.execute({ ...own, color: "#112233" }, makeContext(dir));
    expect(redrawn.isError, String(redrawn.content)).toBeFalsy();

    const painted = drawn(16);
    writeFileSync(target(), painted);
    expect((await tool.execute(own, makeContext(dir))).isError).toBe(true);
    expect(readFileSync(target()).equals(painted)).toBe(true);
  });
});
