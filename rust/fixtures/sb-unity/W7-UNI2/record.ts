// Records the original of W7-UNI2 at its public surface. A world is a list of files and `$T` stands
// for its folder. A case keeps what was returned or thrown, what reached the runner, the spawn or
// the console, and every file of the world afterwards. A GUID no input file held is written as
// `<guid>`. SB_SEED draws held-out inputs.
import { spawnSync } from "node:child_process";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { encodePng, finishGrid, isPngNamed, readsAsReport, spriteMeta, SpriteGenerateTool, splitSpriteTarget, styleNotesForPrompt, defaultNegative, findSameStemPlaceholder } from "../../../../src/agents/tools/unity/sprite-generate.js";
import { outsideAssetsError, unusableSpriteReason } from "../../../../src/agents/tools/unity/generated-asset-guard.js";
import { keptArtRefusal, stampProcedural } from "../../../../src/agents/tools/unity/procedural-overwrite.js";
import { adoptDownloadedWeights, LocalModelRunner, meshBytesAreUsable, modelSubprocessEnv, modelWeightsPresent, servedWeightsRevision } from "../../../../src/assets-local/local-model-runner.js";
import { catalogForDevice, defaultModelFor, getModelSpec, installedModelFor, LOCAL_MODEL_CATALOG, supportedModels } from "../../../../src/assets-local/model-catalog.js";
import { pinFor, readWeightsLock, recordWeightsPin } from "../../../../src/assets-local/weights-lock.js";
import { runAssetsLocalSetup } from "../../../../src/core/assets-local-setup.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

pin({ now: 1_790_000_000_000 });
// One disk thread: the calls of a path check come back in the order they were asked, also on a
// loaded machine. The pool is sized when Node starts, so the recording runs again in a child.
if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const child = spawnSync(process.execPath, [...process.execArgv, process.argv[1]!], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(child.status ?? 1);
}
const record = recorder("sb-unity/W7-UNI2");
const heldOut = process.env.SB_SEED !== undefined;
const seed = Number(process.env.SB_SEED ?? 8282);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (p: number) => rand() < p;
let caseNo = 0;
const next = (label: string) => `${label} #${caseNo++}`;
const require = createRequire(import.meta.url);

// ---- worlds ----------------------------------------------------------------------------------------
type Entry = [string, string]; // path, hex of its bytes; a path ending in "/" is a folder
const hex = (text: string | Uint8Array) => Buffer.from(text).toString("hex");
const OLD = new Date(1_700_000_000_000);
function build(world: Entry[]): string {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "uni2-")));
  for (const [rel, content] of world) {
    const target = join(root, rel);
    if (rel.endsWith("/")) {
      mkdirSync(target, { recursive: true });
      continue;
    }
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, Buffer.from(content, "hex"));
    utimesSync(target, OLD, OLD);
  }
  return root;
}
const GUID = /[0-9a-f]{32}/g;
function masker(root: string, world: Entry[]) {
  const known = new Set(world.flatMap(([, content]) => Buffer.from(content, "hex").toString("latin1").match(GUID) ?? []));
  const text = (value: string) => value.replaceAll(root, "$T").replace(GUID, (g) => (known.has(g) ? g : "<guid>"));
  const content = (value: string) =>
    text(value).replace(/guid ([0-9a-f]{8})…/g, (all, head: string) => ([...known].some((g) => g.startsWith(head)) ? all : "guid <guid8>…"));
  return { text, content };
}
function tree(root: string, mask: (text: string) => string, rel = ""): unknown[] {
  const out: unknown[] = [];
  for (const name of readdirSync(join(root, rel)).sort()) {
    const at = rel ? `${rel}/${name}` : name;
    const stat = lstatSync(join(root, at));
    if (stat.isDirectory()) {
      out.push([`${at}/`], ...tree(root, mask, at));
    } else {
      const bytes = readFileSync(join(root, at));
      if (/\.png$/.test(name) || bytes.includes(0)) out.push([at, "hex", bytes.toString("hex")]);
      else if (/\.py$/.test(name)) out.push([at, "py", bytes.length]);
      else out.push([at, "text", mask(bytes.toString("utf8"))]);
    }
  }
  return out;
}

// ---- pictures --------------------------------------------------------------------------------------
/** A square picture: flat, speckled (almost all clear), or a filled disc of two tones. */
function picture(kind: "flat" | "specks" | "art", tone: number, size = 24): Buffer {
  const rgba = new Uint8Array(size * size * 4);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const at = (y * size + x) * 4;
      const inside = (x - size / 2) ** 2 + (y - size / 2) ** 2 < (size / 2.5) ** 2;
      if (kind === "flat") rgba.set([tone, tone, tone, 255], at);
      else if (kind === "specks") rgba.set(x === 3 && y === 3 ? [tone, 0, 0, 255] : [0, 0, 0, 0], at);
      else if (inside) rgba.set([(tone + x * 9) % 256, (y * 11) % 256, (x * y) % 256, 255], at);
    }
  }
  return encodePng(size, size, rgba);
}
const BLOBS: Record<string, Buffer> = {
  art1: picture("art", 40),
  art2: picture("art", 120),
  art3: picture("art", 200),
  flat: picture("flat", 90),
  specks: picture("specks", 255),
  junk: Buffer.from("not a png"),
  empty: Buffer.alloc(0),
};
const META = (guid: string) => spriteMeta(guid);

// ---- pure ------------------------------------------------------------------------------------------
const WORDS = ["Door", "signpost", "Spice Jar", "Ab_c-1", "9lives", "", "x".repeat(41), "x".repeat(42), "Kapı", "a.b", "CON", "tree"];
const DIRS = ["Assets/Art/Generated", "Assets", "assets/x/", "Art", "Assets\\Modules\\A", "Assets/Art//", "../out", "Assetsx", "/abs"];
const NAMES = [...WORDS, " Door.PNG ", "Sub/Door", "Assets/M/Art/Door.png", "a\\b\\Door", "../Door", "./Door", "/Door/", "x/../y", "assets", "Assets/", "//a//Door.png", "Door.png.png", "\u00a0Door\u3000"];
for (let i = 0; i < 40; i++) {
  const name = heldOut ? [pick(DIRS), pick(WORDS), pick(["", ".png", ".Png", "/"])].join(pick(["/", "\\", "//", ""])) : (NAMES[i] ?? `${pick(DIRS)}/${pick(WORDS)}`);
  const dir = pick(DIRS);
  record.case(next("split"), "split", { name, dir }, () => splitSpriteTarget(name, dir));
}
for (const [file, name] of [["/a/Door.png", "Door"], ["a\\b\\Door.png", "Door"], ["Door.PNG", "Door"], ["/a/XDoor.png", "Door"], ["Door", "Door"], ["/a/.png", ""]] as const) {
  record.case(next("named"), "named", { file, name }, () => isPngNamed(file, name));
}
const SENTENCES = [
  "Warm evening light.", "See https://example.invalid/x for it.", "Saved to Art/door.png.", "Use spriteMeta here.", "Keep snake_case out.", "Coverage is 40 % now.", "Done 3 / 4.",
  "Wrote 12 sprites.", "Colour #222222 rules.", "Soft ✓ shapes.", "todo: more.", "Flat shading, bold outline.", "Rounded forms!", "Is it cosy?", "A 1-bit look.", "Muted palette of 2 tones.",
];
for (let i = 0; i < 24; i++) {
  const sentence = heldOut ? `${pick(SENTENCES)} ${pick(SENTENCES)}` : (SENTENCES[i] ?? `${pick(SENTENCES)} ${pick(SENTENCES)}`);
  record.case(next("report"), "report", { sentence }, () => readsAsReport(sentence));
}
for (let i = 0; i < 20; i++) {
  const parts = Array.from({ length: int(8) }, () => pick(SENTENCES));
  const notes = i === 0 ? "" : i === 1 ? "a|b" : i === 2 ? `${"long words go on and on ".repeat(8)}🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲🌲.` : parts.join(pick([" ", "  ", "\n"])) + (chance(0.4) ? ` | ${pick(SENTENCES)}` : "");
  record.case(next("notes"), "notes", { notes }, () => styleNotesForPrompt(notes));
}
const MESHES = ["", "v 1 2 3\nv 0 0 0\nv 1 1 1\nf 1 2 3\n", "v 1 2 3\n", "f 1 2 3\n", "# nothing\n", "v .5 -1. +2e-3\r\nf -1/2/3 -2//1 3/4\r\n", "v 1 2\nf 1 2 3\n", "glTF012345678901", "glTF", "Kaydara FBX Binary  \u0000", "kaydara", " v 1 2 3\nf 1 2 3"];
for (let i = 0; i < 30; i++) {
  const text = heldOut ? Array.from({ length: int(4) }, () => pick(MESHES)).join(pick(["", "\n"])) : (MESHES[i] ?? pick(MESHES) + pick(MESHES));
  const path = `/x/m.${pick(["obj", "OBJ", "glb", "GLB", "fbx", "ply"])}`;
  record.case(next("mesh"), "mesh", { path, bytes: hex(Buffer.from(text, "latin1")) }, () => meshBytesAreUsable(path, Buffer.from(text, "latin1")));
}
const SHA = ["a".repeat(40), "b".repeat(40), "0123456789abcdef0123456789abcdef01234567", "A".repeat(40), "abc"];
for (let i = 0; i < 16; i++) {
  const stdout = Array.from({ length: int(5) }, () => pick([`REVISION ${pick(SHA)}`, `REVISION ${pick(SHA)}  `, "REVISION", "fetched", ` REVISION ${SHA[0]}`, `REVISION ${SHA[1]} x`, ""])).join(pick(["\n", "\r\n"]));
  record.case(next("served"), "served", { stdout }, () => servedWeightsRevision(stdout));
}
const ENV_KEYS = ["PATH", "Path", "HOME", "HF_TOKEN", "HF_HOME", "PIP_INDEX_URL", "PYTORCH_X", "XDG_CACHE_HOME", "CUDA_VISIBLE_DEVICES", "SSL_CERT_FILE", "PYTHONPATH", "PYTHONUTF8", "OPENAI_API_KEY", "STRADA_SHELL_ENV_PASSTHROUGH", "SYSTEMROOT", "SystemRoot", "LANG", "MY_SECRET", "7", "LC_ALL", "hf_lower"];
for (let i = 0; i < 16; i++) {
  const source = ENV_KEYS.filter(() => chance(0.5)).map((key): [string, string] => [key, key === "STRADA_SHELL_ENV_PASSTHROUGH" ? "MY_SECRET" : `v${int(9)}`]);
  const overrides = chance(0.5) ? { HF_HOME: "/w", PYTHONPATH: "/r" } : {};
  const platform = pick(["linux", "darwin", "win32"] as const);
  record.case(next("env"), "env", { source, overrides, platform }, () => Object.entries(modelSubprocessEnv(Object.fromEntries(source), overrides, platform)));
}

// ---- catalog ---------------------------------------------------------------------------------------
for (const [ram, apple] of [[0, true], [7, true], [8, true], [16, true], [23, true], [24, true], [64, true], [64, false]] as const) {
  const device = { totalRamGb: ram, appleSilicon: apple };
  const installed = LOCAL_MODEL_CATALOG.map((m) => m.id).filter(() => chance(0.5));
  record.case(next("catalog"), "catalog", { ram, apple, installed }, () => ({
    supported: supportedModels(device).map((m) => m.id),
    catalog: catalogForDevice(device).map((m) => [m.id, m.supported]),
    default: ["text-to-image", "image-to-3d"].map((k) => defaultModelFor(k as never, device)?.id ?? null),
    installed: ["text-to-image", "image-to-3d"].map((k) => installedModelFor(k as never, (id) => installed.includes(id), device)?.id ?? null),
  }));
}
record.case("catalog entries", "specs", {}, () => JSON.stringify(LOCAL_MODEL_CATALOG));

// ---- weights lock ----------------------------------------------------------------------------------
const PIN = (weightsRef: string, revision: string, extra = {}) => ({ weightsRef, revision, recordedAt: "2026-01-02T03:04:05.000Z", ...extra });
const LOCKS = [
  undefined, "", "{}", "[]", "null", "{", "{\"a\":1}", "{\"a\":{}}",
  JSON.stringify({ sd15: PIN("x/y", SHA[0]!) }),
  JSON.stringify({ sd15: PIN("x/y", SHA[0]!, { origin: "disk", more: 1 }), other: PIN("z", SHA[1]!) }),
  JSON.stringify({ sd15: PIN("x/y", "main") }),
  JSON.stringify({ sd15: { revision: SHA[0] } }),
  JSON.stringify({ constructor: PIN("x/y", SHA[0]!), "2": PIN("x/y", SHA[1]!), b: PIN("x/y", SHA[2]!) }),
];
for (let i = 0; i < LOCKS.length + 6; i++) {
  const text = LOCKS[i] ?? pick(LOCKS);
  const id = pick(["sd15", "other", "new", "constructor", "1", "__proto__"]);
  const weightsRef = pick(["x/y", "z"]);
  const revision = pick([SHA[2]!, SHA[2]!, "main"]);
  const keep = chance(0.5);
  const world: Entry[] = text === undefined ? [] : [["models.lock.json", hex(text)]];
  record.case(next("lock"), "lock", { world, id, weightsRef, revision, keep }, () => {
    const root = build(world);
    const lock = join(root, "models.lock.json");
    const masked = (value: unknown) => JSON.parse(JSON.stringify(value ?? null).replaceAll(root, "$T"));
    const read = masked(readWeightsLock(lock));
    const got = read.ok ? (pinFor(readWeightsLock(lock).ok ? (readWeightsLock(lock) as never as { pins: never }).pins : ({} as never), id, weightsRef) ?? null) : null;
    let wrote: unknown;
    try {
      wrote = recordWeightsPin(lock, id, { weightsRef, revision, recordedAt: "2026-02-03T04:05:06.007Z", origin: "download" }, { keepExisting: keep }) ?? null;
    } catch (error) {
      wrote = String((error as Error).message).replaceAll(root, "$T");
    }
    return { read: read.ok ? true : read.detail, pin: got, wrote, tree: tree(root, (t) => t) };
  });
}

// ---- sprites: the tool -----------------------------------------------------------------------------
type Draw = { ok: boolean; detail: string; write?: string; throws?: string };
type Script = { installed: boolean | string[]; draws: Draw[]; batch: boolean; batches?: { ok: boolean; detail: string; writes: (string | null)[]; kept?: number[]; throws?: string }[] };
function fakeRunner(root: string, script: Script, calls: unknown[]) {
  let at = 0;
  let batchAt = 0;
  const rel = (p: string) => p.replaceAll(root, "$T");
  const put = (path: string, blob: string) => {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, BLOBS[blob]!);
  };
  const runner: Record<string, unknown> = {
    isModelInstalled: (id: string) => (calls.push(["installed", id]), Array.isArray(script.installed) ? script.installed.includes(id) : script.installed),
    textToImage: async (spec: { id: string }, prompt: string, out: string, opts: Record<string, unknown>) => {
      calls.push(["t2i", spec.id, prompt, rel(out), opts["negative"], opts["size"], opts["removeBackground"], opts["seed"] ?? null]);
      const draw = script.draws[Math.min(at++, script.draws.length - 1)]!;
      if (draw.write) put(out, draw.write);
      if (draw.throws) throw new Error(draw.throws);
      return { ok: draw.ok, detail: draw.detail };
    },
    imageToMesh: async () => ({ ok: false, detail: "" }),
  };
  if (script.batch) {
    runner["textToImageBatch"] = async (spec: { id: string }, jobs: { prompt: string; out: string; negative?: string; seed?: number }[], opts: Record<string, unknown>) => {
      calls.push(["batch", spec.id, jobs.map((j) => [j.prompt, rel(j.out), j.negative ?? null, j.seed ?? null]), opts["negative"], opts["size"], opts["removeBackground"]]);
      const plan = script.batches![Math.min(batchAt++, script.batches!.length - 1)]!;
      const written: string[] = [];
      jobs.forEach((job, i) => {
        const blob = plan.writes[i % plan.writes.length];
        if (blob) {
          put(job.out, blob);
          written.push(job.out);
        }
      });
      if (plan.throws) throw new Error(plan.throws);
      return { ok: plan.ok, detail: plan.detail, written, missing: [], keptBackground: (plan.kept ?? []).flatMap((i) => (jobs[i] ? [jobs[i]!.out] : [])) };
    };
  }
  return runner as never;
}
const STYLE = (family: string, notes: string, palette: string[] = ["#112233", "#abcdef", "#ff8800"], shading = "glossy", width = 1) =>
  JSON.stringify({ family, pipeline: "sprite-native", proportions: { headRatio: 0.4 }, palette, outline: { width, color: "#000000" }, shading, references: [], notes });
async function toolCase(label: string, world: Entry[], input: Record<string, unknown>, config: { available: boolean; script?: Script; spec?: string | null; readOnly?: boolean; random?: number }) {
  await record.caseAsync(next(label), "tool", { world, input, ...config }, async () => {
    const root = build(world);
    const calls: unknown[] = [];
    const script = config.script ?? { installed: true, draws: [{ ok: true, detail: "ok", write: "art1" }], batch: false };
    const tool = new SpriteGenerateTool({
      localAvailable: (kind) => (calls.push(["available", kind]), config.available),
      runner: fakeRunner(root, script, calls),
      ...(config.spec === undefined
        ? { device: { totalRamGb: 16, appleSilicon: true } }
        : { specFor: (kind: string, id?: string) => (calls.push(["specFor", kind, id ?? null]), config.spec === null ? undefined : getModelSpec(config.spec!)) }),
    });
    const before = Math.random;
    Math.random = () => config.random ?? 0.25;
    const mask = masker(root, world);
    let result: unknown;
    try {
      const out = await tool.execute(input, { projectPath: root, workingDirectory: root, readOnly: config.readOnly ?? false } as never);
      result = { content: mask.content(String(out.content)), isError: out.isError ?? null };
    } catch (error) {
      result = { thrown: mask.text(String((error as Error).message)), name: (error as Error).name };
    } finally {
      Math.random = before;
    }
    return { result, calls: JSON.parse(mask.text(JSON.stringify(calls))), tree: tree(root, mask.text) };
  });
}

const BASE: Entry[] = [["Assets/", ""]];
const G1 = "0123456789abcdef0123456789abcdef";
const art = (dir: string, name: string, blob: string, guid = G1): Entry[] => [[`${dir}/${name}.png`, hex(BLOBS[blob]!)], [`${dir}/${name}.png.meta`, hex(META(guid))]];
const gen = "Assets/Art/Generated";
const shapes = ["circle", "square", "rounded", "diamond", "triangle", "ring", "star", "arrow", "capsule", "creature"];
// The procedural path: every shape, the aliases, what a plain object inherits, sizes and colours.
for (const shape of [...shapes, "sphere", "cone", "organic", "rounded-box", "cylinder", "blob", "constructor", "toString", "__proto__", "hasOwnProperty", ""]) {
  await toolCase("shape", BASE, { name: pick(["Door", "Coin", "Tree"]), shape, size: pick([16, 24, 32]) }, { available: false });
}
for (const size of [undefined, null, 0, 15.5, 16, 17.5, 64, 256, 1000, "48", "0x20", "big", true, [40], [1, 2], {}, -3]) {
  await toolCase("size", BASE, size === undefined ? { name: "Gem" } : { name: "Gem", size }, { available: false });
}
for (const name of ["Door", "SpiceJar", "player_hero", "a", "Zed-9", "StoneBridge", "RingOfKeys", "StarCoin", "CrateBox"]) {
  await toolCase("name", BASE, { name: heldOut ? `${name}${int(999)}` : name, size: pick([20, 33, 48]) }, { available: false });
}
for (const color of ["#ff8800", "00ff00", " #010203 ", "#abc", "red", "", null, 123456]) {
  await toolCase("color", BASE, { name: "Orb", size: 16, color, accent: pick(["#000000", "", "zzz", "#123456"]) }, { available: false });
}
for (const [family, shading, width] of [["pixel", "flat", 0], ["toon-casual", "glossy", 2], ["realistic", "unlit", 1]] as const) {
  const world: Entry[] = [...BASE, ["style.json", hex(STYLE(family, "Muted tones. See a/b for more.", undefined, shading, width))]];
  for (const name of ["Door", "Coin", "Lamp"]) await toolCase("styled", world, { name, size: 24, shape: pick(shapes) }, { available: false });
}
for (const name of ["", "9x", "a b", "Kapı", "../Door", null, 7, ["a", "b"], {}, { toString: 1 }]) {
  await toolCase("bad name", BASE, { name }, { available: false });
}
for (const path of ["Assets", "Assets/Deep/er", "Art", "../x", "Assets/../x", "Assets/..", "/etc", "Assets\\Win\\", null, 5]) {
  await toolCase("path", BASE, { name: "Flag", path, size: 16 }, { available: false });
}
await toolCase("read only", BASE, { name: "Door" }, { available: false, readOnly: true });
await toolCase("provider", BASE, { name: "Door", provider: "cloud" }, { available: false });
await toolCase("provider", BASE, { name: "Door", provider: null }, { available: true });
await toolCase("refused", BASE, { name: "Door", provider: "procedural" }, { available: true });
await toolCase("accepted", BASE, { name: "Door", provider: "procedural", acceptPlaceholder: true, size: 16 }, { available: true });
await toolCase("accepted", BASE, { name: "Door", provider: "procedural", acceptPlaceholder: "true" }, { available: true });
// Over what is already there.
for (const blob of ["art1", "flat", "junk", "empty"]) {
  await toolCase("over", [...art(gen, "Door", blob)], { name: "Door", size: 16 }, { available: false });
}
await toolCase("authored meta", [[`${gen}/Door.png.meta`, hex(META(G1).replace("spritePixelsToUnits: 100", "spritePixelsToUnits: 32"))]], { name: "Door", size: 16 }, { available: false });
await toolCase("foreign meta", [[`${gen}/Door.png.meta`, hex(`fileFormatVersion: 2\nguid: ${G1}\nDefaultImporter:\n`)]], { name: "Door", size: 16 }, { available: false });
// A bare name that means a placeholder elsewhere.
await toolCase("redirect", art("Assets/Modules/A/Art", "Door", "flat"), { name: "Door", size: 16 }, { available: false });
await toolCase("redirect many", [...art("Assets/A", "Door", "flat"), ...art("Assets/B", "Door", "specks", "f".repeat(32))], { name: "Door" }, { available: false });
await toolCase("redirect art", art("Assets/Modules/A/Art", "Door", "art1"), { name: "Door", size: 16 }, { available: false });
await toolCase("sub name", BASE, { name: "Modules/B/Door.png", size: 16 }, { available: false });

// A profile the schema refuses says nothing.
await toolCase("refused style", [...BASE, ["style.json", hex(STYLE("pixel", "Muted.", ["nope"]))]], { name: "Door", size: 24 }, { available: false });
for (const shape of ["arrow", "star", "ring"]) {
  await toolCase("outlined", [...BASE, ["style.json", hex(STYLE("painterly", "", ["#3366cc"], "glossy", 3))]], { name: "Sign", size: 32, shape }, { available: false });
}

// The local path.
const draws: Draw[][] = [
  [{ ok: true, detail: "ok", write: "art1" }],
  [{ ok: true, detail: "x (background kept: the cut-out was empty)", write: "art2" }],
  [{ ok: false, detail: "out of memory " + "y".repeat(200) }],
  [{ ok: true, detail: "ok" }],
  [{ ok: true, detail: "ok", write: "flat" }, { ok: true, detail: "ok", write: "art1" }],
  [{ ok: true, detail: "ok", write: "specks" }, { ok: true, detail: "ok", write: "flat" }],
  [{ ok: true, detail: "ok", write: "junk" }, { ok: false, detail: "died" }],
  [{ ok: true, detail: "ok", write: "art1", throws: "spawn EPIPE" }],
];
for (const [i, plan] of draws.entries()) {
  for (const provider of [undefined, "local"]) {
    const world = i % 2 === 0 ? art(gen, "Door", "art3") : BASE;
    await toolCase("local", world, provider ? { name: "Door", provider, seed: 7.9 } : { name: "Door", size: 16 }, { available: true, script: { installed: true, draws: plan, batch: false }, spec: "sd15" });
  }
}
await toolCase("same bytes", art(gen, "Door", "art1"), { name: "Door" }, { available: true, script: { installed: true, draws: [{ ok: true, detail: "ok", write: "art1" }], batch: false }, spec: "sd15" });
await toolCase("no spec", BASE, { name: "Door" }, { available: true, spec: null });
await toolCase("not installed", BASE, { name: "Door", provider: "local", model: "sdxl" }, { available: true, script: { installed: false, draws: [], batch: false }, spec: "sdxl" });
for (const model of [undefined, "sd15", "flux-schnell", "triposr", "nope", ""]) {
  await toolCase("device", BASE, { name: "Door", provider: "local", ...(model === undefined ? {} : { model }) }, { available: true, script: { installed: ["sdxl", "sd15"], draws: draws[0]!, batch: false } });
}
for (const [family, notes] of [["realistic", "Overcast light."], ["pixel", ""], ["lowpoly", "Soft edges."], ["painterly", "Warm. 40 % done."], ["toon-casual", "Bold | status"], ["voxel", "Odd."]]) {
  const world: Entry[] = [...BASE, ["style.json", hex(STYLE(family!, notes!))]];
  await toolCase("prompted", world, { name: "StoneBridge", keepBackground: chance(0.5) }, { available: true, spec: "sd15" });
  for (const keep of [true, false]) {
    await record.caseAsync(next("negative"), "negative", { world, keep }, () => defaultNegative(build(world), keep));
  }
}
await toolCase("own words", BASE, { name: "Door", prompt: "a red door", negative: null }, { available: true, spec: "sd15" });
await toolCase("outside", BASE, { name: "Door", path: "Assets/../../x", provider: "local" }, { available: true, spec: "sd15" });

// Batches.
const items = [{ name: "Door" }, { name: "Coin", prompt: "a coin" }, { path: "Assets/Art/Other/Lamp.png" }, { file: "Tree" }, { name: "  ", target: "Jar" }];
const odd = [null, "Door", 5, [], { name: "9bad" }, { name: "" }, {}];
for (const batch of [[], Array.from({ length: 13 }, (_, i) => ({ name: `S${i}` })), odd, [...odd, ...items.slice(0, 2)], [{ name: "Door" }, { name: "Door" }, { name: "Coin" }, { name: "Coin" }], [{ name: "Door", path: "x" }], [{ name: "Art/Door" }]]) {
  await toolCase("batch shape", BASE, { batch }, { available: false });
}
await toolCase("batch procedural", [...art("Assets/Modules/A/Art", "Coin", "flat"), ...art(gen, "Lamp", "art1")], { batch: items, size: 16 }, { available: false });
await toolCase("batch refused", BASE, { batch: items.slice(0, 2), provider: "procedural" }, { available: true });
await toolCase("batch all fail", BASE, { batch: items.slice(0, 2), color: "nope" }, { available: false });
await toolCase("batch many", [...art("Assets/A", "Coin", "flat"), ...art("Assets/B", "Coin", "specks", "f".repeat(32))], { batch: items }, { available: false });
const plans: NonNullable<Script["batches"]>[] = [
  [{ ok: true, detail: "3 written", writes: ["art1", "art2", "art3"] }],
  [{ ok: false, detail: "1 of 3 " + "z".repeat(300), writes: ["art1", null, "flat"] }, { ok: true, detail: "", writes: [null] }],
  [{ ok: true, detail: "", writes: ["art1"] }, { ok: true, detail: "", writes: ["art2", "art3"], kept: [0] }],
  [{ ok: true, detail: "", writes: ["art1"], kept: [0, 1] }, { ok: true, detail: "", writes: ["art1"] }],
  [{ ok: true, detail: "", writes: ["specks", "art2"] }, { ok: true, detail: "", writes: ["flat"] }],
  [{ ok: true, detail: "", writes: ["art1", "art2"], throws: "killed" }],
  [{ ok: true, detail: "", writes: [null] }],
];
for (const [i, batches] of plans.entries()) {
  const world = i % 2 === 0 ? [...art(gen, "Coin", "art3"), ...BASE] : BASE;
  await toolCase("batch run", world, { batch: items.slice(0, 3), ...(chance(0.5) ? { keepBackground: true } : {}) }, { available: true, script: { installed: true, draws: [], batch: true, batches }, spec: "sd15", random: rand() });
}
const singles: Draw[][] = [
  [{ ok: true, detail: "ok", write: "art1" }, { ok: true, detail: "ok (background kept)", write: "art2" }, { ok: false, detail: "no" + "q".repeat(200) }],
  [{ ok: true, detail: "ok", write: "art1" }],
  [{ ok: true, detail: "ok", write: "flat" }, { ok: true, detail: "ok", write: "art2" }, { ok: true, detail: "ok", write: "art3" }, { ok: true, detail: "background kept", write: "art1" }],
  [{ ok: true, detail: "ok", write: "art1", throws: "boom" }],
];
for (const plan of singles) {
  await toolCase("batch one by one", [...art(gen, "Door", "art3")], { batch: items.slice(0, 3), negative: "n" }, { available: true, script: { installed: true, draws: plan, batch: false }, spec: "sd15", random: rand() });
}
await toolCase("batch outside", BASE, { batch: [{ name: "Door" }], path: "Assets/.." }, { available: true, spec: "sd15" });
await toolCase("batch no spec", BASE, { batch: [{ name: "Door" }] }, { available: true, spec: null });
await toolCase("batch not installed", BASE, { batch: [{ name: "Door" }] }, { available: true, script: { installed: false, draws: [], batch: true }, spec: "sd15" });
record.case("blobs", "blobs", {}, () => Object.fromEntries(Object.entries(BLOBS).map(([k, v]) => [k, v.toString("hex")])));

// ---- guard and stamp -------------------------------------------------------------------------------
for (const blob of Object.keys(BLOBS)) {
  record.case(next("unusable"), "unusable", { blob }, () => unusableSpriteReason(join(build([["a.png", hex(BLOBS[blob]!)]]), "a.png")) ?? null);
  record.case(next("kept"), "kept", { blob }, () => {
    const root = build([["a.png", hex(BLOBS[blob]!)]]);
    return keptArtRefusal(join(root, "a.png"), "Assets/a.png") ?? null;
  });
}
record.case("stamp", "stamp", { png: hex(BLOBS["art1"]!) }, () => stampProcedural(BLOBS["art1"]!).toString("hex"));
for (const rel of ["Assets/a.png", "Assets", "Assets/../a.png", "a.png", "Assets/x/../y.png", "Assets2/a.png", "Assets/..a.png"]) {
  record.case(next("outside"), "outside", { rel }, () => {
    const root = build(BASE);
    return outsideAssetsError(root, join(root, rel), "asked")?.replaceAll(root, "$T") ?? null;
  });
}

// ---- the runner over a fake spawn ------------------------------------------------------------------
type Reply = { code: number; stdout?: string; stderr?: string; writes?: Entry[]; throws?: string };
type Act =
  | ["installed", string]
  | ["present", string]
  | ["adopt"]
  | ["install", string]
  | ["image", string, Record<string, unknown>]
  | ["batch", string, string[], Record<string, unknown>]
  | ["mesh", string, string]
  | ["rmbg"];
const WEIGHTS = (ref: string) => `weights/hub/models--${ref.replace("/", "--")}`;
function snapshot(id: string, revision: string, main = true): Entry[] {
  const spec = getModelSpec(id)!;
  const files = spec.weightFiles?.length ? spec.weightFiles : ["model.safetensors"];
  return [
    ...files.map((f): Entry => [`${WEIGHTS(spec.weightsRef)}/snapshots/${revision}/${f}`, hex("w")]),
    ...(main ? [[`${WEIGHTS(spec.weightsRef)}/refs/main`, hex(`${revision}\n`)] as Entry] : []),
  ];
}
const venv: Entry[] = [["venv/bin/python3", hex("#!")]];
const installedModel = (id: string): Entry[] => [...venv, [`.installed-${id}`, hex("x\n")], ...snapshot(id, SHA[0]!), ...(getModelSpec(id)!.installMethod === "repo" ? [[`src/${id}/run.py`, hex("#")] as Entry] : [])];
async function runnerCase(label: string, world: Entry[], acts: Act[], replies: Reply[]) {
  await record.caseAsync(next(label), "runner", { world, acts, replies }, async () => {
    const root = build(world);
    process.env["STRADA_ASSETS_LOCAL_ROOT"] = root;
    const keep = process.env["PATH"];
    const calls: unknown[] = [];
    let at = 0;
    const mask = (value: string) =>
      value
        .replaceAll(root, "$T")
        .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, (at) => (at.startsWith("2026-01-02") ? at : "<now>"))
        .replace(/[^"\s]*strada-txt2img-[^"\s]*\.json/g, "$TMP/jobs.json");
    const runner = new LocalModelRunner(async (cmd, args, opts) => {
      const jobs = args.indexOf("--jobs");
      calls.push([mask(cmd), args.map(mask), opts.timeoutMs, mask(opts.env?.["HF_HOME"] ?? ""), mask(opts.env?.["PYTHONPATH"] ?? ""), jobs >= 0 ? mask(readFileSync(args[jobs + 1]!, "utf8")) : null]);
      const reply = replies[Math.min(at++, replies.length - 1)] ?? { code: 0 };
      for (const [rel, content] of reply.writes ?? []) {
        mkdirSync(dirname(join(root, rel)), { recursive: true });
        writeFileSync(join(root, rel), Buffer.from(content, "hex"));
      }
      if (reply.throws) throw new Error(reply.throws.replaceAll("$T", root));
      return { code: reply.code, stdout: reply.stdout ?? "", stderr: reply.stderr ?? "" };
    });
    const results: unknown[] = [];
    const lines: string[] = [];
    const onProgress = (line: string) => lines.push(mask(line));
    for (const act of acts) {
      try {
        let out: unknown;
        if (act[0] === "installed") out = runner.isModelInstalled(act[1]);
        else if (act[0] === "present") out = modelWeightsPresent(getModelSpec(act[1])!);
        else if (act[0] === "adopt") out = adoptDownloadedWeights();
        else if (act[0] === "install") out = await runner.install(getModelSpec(act[1])!, onProgress);
        else if (act[0] === "image") out = await runner.textToImage(getModelSpec(act[1])!, "a \"door\"\n-x", join(root, "out/a.png"), { ...act[2], onProgress });
        else if (act[0] === "batch") out = await runner.textToImageBatch(getModelSpec(act[1])!, act[2].map((o, i) => ({ prompt: `p${i} \ud800`, out: join(root, o), ...(i ? { seed: i, negative: "n" } : {}) })), { ...act[3], onProgress });
        else if (act[0] === "mesh") out = await runner.imageToMesh(getModelSpec(act[1])!, join(root, "in.png"), join(root, act[2]));
        else out = await runner.ensureBackgroundRemoval(undefined, onProgress);
        results.push(JSON.parse(mask(JSON.stringify(out ?? null))));
      } catch (error) {
        results.push({ thrown: mask(String((error as Error).message)) });
      }
    }
    process.env["PATH"] = keep;
    delete process.env["STRADA_ASSETS_LOCAL_ROOT"];
    const stable = (text: string) => mask(text);
    const files = (tree(root, stable) as string[][]).filter(([path]) => !path!.startsWith(".rmbg-ready"));
    return { results, calls, lines, tree: files };
  });
}

const ids = LOCAL_MODEL_CATALOG.map((m) => m.id);
const ok: Reply = { code: 0 };
const bad = (stderr = "E".repeat(700), stdout = ""): Reply => ({ code: 1, stderr, stdout });
const served = (sha: string): Reply => ({ code: 0, stdout: `REVISION ${sha}\n` });
for (const id of ids) {
  await runnerCase("readiness", installedModel(id), [["installed", id], ["present", id]], []);
  await runnerCase("readiness", [...installedModel(id).filter(([p]) => !p.startsWith(".installed"))], [["installed", id], ["present", id]], []);
  await runnerCase("readiness", [...installedModel(id), [`${WEIGHTS(getModelSpec(id)!.weightsRef)}/snapshots/${SHA[0]}/x.incomplete`, ""]], [["installed", id]], []);
}
await runnerCase("readiness", [], [["installed", "sd15"], ["installed", "nope"], ["adopt"]], []);
await runnerCase("adopt", [...snapshot("sd15", SHA[0]!), ...snapshot("sdxl", SHA[1]!, false), ...snapshot("flux-schnell", "local", false)], [["adopt"], ["adopt"]], []);
await runnerCase("adopt", [...snapshot("sd15", SHA[0]!, false), ...snapshot("sd15", SHA[1]!, false), [`${WEIGHTS(getModelSpec("sdxl")!.weightsRef)}/snapshots/${SHA[0]}/readme.md`, hex("r")]], [["adopt"]], []);
await runnerCase("adopt locked", [["models.lock.json", hex("{")], ...snapshot("sd15", SHA[0]!)], [["adopt"], ["installed", "sd15"], ["present", "sd15"]], []);
for (const id of ["sd15", "sdxl"]) {
  const got = snapshot(id, SHA[0]!);
  await runnerCase("install", [], [["install", id], ["installed", id]], [{ code: 0, writes: venv }, ok, ok, { ...served(SHA[0]!), writes: got }]);
  await runnerCase("install", [], [["install", id]], [bad()]);
  await runnerCase("install", venv, [["install", id]], [bad()]);
  await runnerCase("install", venv, [["install", id]], [ok, bad()]);
  await runnerCase("install", venv, [["install", id]], [ok, ok, bad("", "from stdout " + "o".repeat(500))]);
  await runnerCase("install", venv, [["install", id]], [ok, ok, { code: 0, stdout: `REVISION ${SHA[0]}\nREVISION ${SHA[1]}\n` }]);
  await runnerCase("install", venv, [["install", id]], [ok, ok, ok]);
  await runnerCase("install", [...venv, ["models.lock.json", hex(JSON.stringify({ [id]: PIN(getModelSpec(id)!.weightsRef, SHA[1]!) }))]], [["install", id]], [ok, ok, served(SHA[0]!)]);
  await runnerCase("install", [...venv, ["models.lock.json", hex("nope")]], [["install", id]], [ok, ok, served(SHA[0]!)]);
  await runnerCase("install", venv, [["install", id]], [{ code: 0, throws: "EACCES $T/venv" }]);
}
const repo = getModelSpec("triposr")!;
const clone: Entry[] = [["src/triposr/requirements.txt", hex("torch\nTorchMCubes\nxatlas==1\neinops\n")], ["src/triposr/tsr/models/isosurface.py", hex("from torchmcubes import marching_cubes\n")], ["src/triposr/tsr/bake_texture.py", hex("import numpy\nimport xatlas\n")]];
const head = (sha: string): Reply => ({ code: 0, stdout: `${sha}\n` });
const commit = repo.repoCommit ?? SHA[2]!;
await runnerCase("repo", venv, [["install", "triposr"]], [ok, ok, ok, { code: 0, writes: clone }, head(commit), ok, ok, { ...served(SHA[0]!), writes: snapshot("triposr", SHA[0]!) }]);
await runnerCase("repo", venv, [["install", "triposr"]], [ok, ok, bad()]);
await runnerCase("repo", venv, [["install", "triposr"]], [ok, ok, ok, ok, head(SHA[3]!)]);
await runnerCase("repo", venv, [["install", "triposr"]], [ok, ok, ok, ok, head("")]);
await runnerCase("repo", [...venv, ...clone], [["install", "triposr"]], [ok, { code: -1, stderr: "killed" }]);
await runnerCase("repo", [...venv, ...clone], [["install", "triposr"]], [ok, head(commit), bad(), bad()]);
await runnerCase("repo", [...venv, ...clone], [["install", "triposr"]], [ok, head(commit), ok, bad()]);
await runnerCase("repo", [...venv, ...clone], [["install", "triposr"]], [ok, head(commit), ok, ok, bad("")]);
await runnerCase("repo", [...venv, ...clone], [["install", "triposr"]], [ok, bad(), bad("x")]);

const sd = installedModel("sd15");
const drew = (path: string): Entry[] => [[path, hex(BLOBS["art1"]!)]];
await runnerCase("image", venv, [["image", "sd15", {}]], []);
await runnerCase("image", sd, [["image", "sd15", {}]], [{ code: 0, writes: drew("out/a.png") }]);
await runnerCase("image", sd, [["image", "sd15", { size: 256, steps: 3, seed: 5, negative: "-n", removeBackground: true }]], [ok, { code: 0, stdout: "KEPT-BG /a b coverage=0.0\n", writes: drew("out/a.png") }]);
await runnerCase("image", sd, [["image", "sd15", { removeBackground: true }], ["image", "sd15", { removeBackground: true }]], [bad(), ok, bad("still\nbroken")]);
await runnerCase("image", sd, [["image", "sd15", { removeBackground: true }], ["rmbg"]], [bad(), bad("  no network  ")]);
await runnerCase("image", sd, [["rmbg"], ["rmbg"]], [ok]);
await runnerCase("image", sd, [["image", "sd15", {}]], [ok]);
await runnerCase("image", sd, [["image", "sd15", {}]], [bad("", "s".repeat(600))]);
await runnerCase("image", sd, [["image", "sd15", {}]], [{ code: 0, throws: "spawn failed" }]);
await runnerCase("image", [...installedModel("flux-schnell")], [["image", "flux-schnell", {}]], [ok]);
await runnerCase("image", [...installedModel("sdxl")], [["image", "sdxl", {}]], [ok]);
await runnerCase("batch", venv, [["batch", "sd15", ["o/a.png"], {}]], []);
await runnerCase("batch", sd, [["batch", "sd15", [], {}]], []);
await runnerCase("batch", sd, [["batch", "sd15", ["o/a.png", "o/b.png"], {}]], [{ code: 0, writes: [...drew("o/a.png"), ...drew("o/b.png")] }]);
await runnerCase("batch", [...sd, ...drew("o/a.png")], [["batch", "sd15", ["o/a.png", "o/b.png"], {}]], [{ code: 0, stdout: "KEPT-BG $x coverage=1\nnoise KEPT-BG y coverage=2\nKEPT-BG  coverage=3\n", writes: drew("o/b.png") }]);
await runnerCase("batch", sd, [["batch", "sd15", ["o/a.png"], { removeBackground: true }]], [bad(), bad()]);
await runnerCase("batch", sd, [["batch", "sd15", ["o/a.png"], {}]], [{ code: 0, throws: "gone" }]);
const tri = installedModel("triposr");
const mesh = (text: string): Reply => ({ code: 0, writes: [["m.staging.obj", hex(text)]] });
await runnerCase("mesh", venv, [["mesh", "triposr", "m.obj"]], []);
await runnerCase("mesh", tri, [["mesh", "triposr", "m.obj"]], [mesh("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n")]);
await runnerCase("mesh", tri, [["mesh", "triposr", "m.obj"]], [mesh("v 0 0 0\n")]);
await runnerCase("mesh", tri, [["mesh", "triposr", "m.obj"]], [mesh("")]);
await runnerCase("mesh", tri, [["mesh", "triposr", "m.obj"]], [bad()]);
await runnerCase("mesh", tri, [["mesh", "triposr", "m.obj"]], [ok]);
await runnerCase("mesh", [...tri, ["models.lock.json", hex(JSON.stringify({ triposr: PIN(repo.weightsRef, SHA[1]!) }))]], [["mesh", "triposr", "m.obj"]], [ok]);

// ---- the setup command -----------------------------------------------------------------------------
const os = require("node:os") as { totalmem: () => number };
const lines = require("node:readline/promises") as { createInterface: unknown };
const bin = realpathSync(mkdtempSync(join(tmpdir(), "uni2-bin-")));
writeFileSync(join(bin, "python3"), "#!/bin/sh\necho 'no venv here' >&2\nexit 1\n");
chmodSync(join(bin, "python3"), 0o755);
async function setupCase(world: Entry[], ram: number, apple: boolean, options: Record<string, unknown>, answer: string | null) {
  await record.caseAsync(next("setup"), "setup", { world, ram, apple, options, answer }, async () => {
    const root = build(world);
    process.env["STRADA_ASSETS_LOCAL_ROOT"] = root;
    const [totalmem, platform, arch, make, log, error, path] = [os.totalmem, process.platform, process.arch, lines.createInterface, console.log, console.error, process.env["PATH"]];
    const said: unknown[] = [];
    os.totalmem = () => ram * 1024 ** 3;
    Object.defineProperty(process, "platform", { value: apple ? "darwin" : "linux", configurable: true });
    Object.defineProperty(process, "arch", { value: apple ? "arm64" : "x64", configurable: true });
    lines.createInterface = () => ({ question: async (prompt: string) => (said.push(["ask", prompt]), answer ?? ""), close: () => {} });
    syncBuiltinESMExports();
    console.log = (line: string) => void said.push(["log", line.replaceAll(root, "$T")]);
    console.error = (line: string) => void said.push(["error", line.replaceAll(root, "$T")]);
    process.env["PATH"] = `${bin}:${path}`;
    let code: number;
    try {
      code = await runAssetsLocalSetup(options);
    } finally {
      os.totalmem = totalmem;
      Object.defineProperty(process, "platform", { value: platform, configurable: true });
      Object.defineProperty(process, "arch", { value: arch, configurable: true });
      lines.createInterface = make;
      syncBuiltinESMExports();
      console.log = log;
      console.error = error;
      process.env["PATH"] = path;
      delete process.env["STRADA_ASSETS_LOCAL_ROOT"];
    }
    return { code, said };
  });
}
if (existsSync(join(bin, "python3"))) {
  await setupCase([], 16, false, {}, null);
  await setupCase([], 4, true, {}, null);
  await setupCase([], 16, true, { nonInteractive: true }, null);
  await setupCase(installedModel("sd15"), 64, true, { nonInteractive: true }, null);
  await setupCase([], 16, true, { model: "nope" }, null);
  await setupCase([], 8, true, { model: "flux-schnell" }, null);
  await setupCase([], 16, true, { model: "sd15" }, null);
  await setupCase([], 16, true, { allSupported: true }, null);
  for (const answer of ["", "  ", "1", " 2 ", "0", "99", "sd15", "SD15", "1.0", "99999999999999999999"]) await setupCase([], 16, true, {}, answer);
}

// ---- calls that overlap ----------------------------------------------------------------------------
// Several tool calls started together over one log of what reaches their runners: the order in it is
// the order their path checks came back in. Each is a world of its own. A case is kept only where
// five runs of the original agree; elsewhere the order is the disk's.
type Job = { world: Entry[]; input: Record<string, unknown>; available: boolean; script?: Script; spec?: string };
const drawn: Script = { installed: true, draws: [{ ok: true, detail: "ok", write: "art1" }], batch: false };
const batched: Script = { installed: true, draws: [], batch: true, batches: [{ ok: true, detail: "", writes: ["art1", "art2"] }] };
const JOBS: Job[] = [
  { world: BASE, input: { name: "Door" }, available: true, spec: "sd15", script: drawn },
  { world: BASE, input: { name: "Coin", path: "Assets/New/Deeper" }, available: true, spec: "sd15", script: drawn },
  { world: [["Assets/Art/Generated/", ""]], input: { name: "Lamp" }, available: true, spec: "sd15", script: drawn },
  { world: art(gen, "Door", "art3"), input: { name: "Door" }, available: true, spec: "sd15", script: drawn },
  { world: art("Assets/Modules/A/Art", "Door", "flat"), input: { name: "Door", size: 16 }, available: true, spec: "sd15", script: drawn },
  { world: BASE, input: { batch: [{ name: "Door" }, { name: "Coin" }] }, available: true, spec: "sd15", script: batched },
  { world: BASE, input: { batch: [{ name: "Jar" }, { name: "Tree", path: "Assets/X/Y" }] }, available: true, spec: "sd15", script: drawn },
  { world: BASE, input: { name: "Tree", size: 16 }, available: false },
];
async function together(jobs: Job[]) {
  const calls: unknown[] = [];
  const before = Math.random;
  Math.random = () => 0.25;
  const set = jobs.map((job, i) => {
    const root = build(job.world);
    const log = { push: (call: unknown[]) => calls.push([i, ...(JSON.parse(JSON.stringify(call).replaceAll(root, "$T")) as unknown[])]) } as unknown as unknown[];
    const tool = new SpriteGenerateTool({
      localAvailable: (kind) => (log.push(["available", kind]), job.available),
      runner: fakeRunner(root, job.script ?? drawn, log),
      ...(job.spec === undefined ? { device: { totalRamGb: 16, appleSilicon: true } } : { specFor: () => getModelSpec(job.spec!) }),
    });
    return { tool, root };
  });
  try {
    await Promise.all(set.map(async ({ tool, root }, i) => {
      const out = await tool.execute(jobs[i]!.input, { projectPath: root, workingDirectory: root, readOnly: false } as never);
      calls.push([i, "done", out.isError ?? null]);
    }));
  } finally {
    Math.random = before;
  }
  return calls;
}
const overlapping = new Set<string>();
for (let i = 0; i < 200 && overlapping.size < (heldOut ? 40 : 60); i++) {
  const picked = Array.from({ length: 2 + int(3) }, () => int(JOBS.length));
  const jobs = picked.map((at) => JOBS[at]!);
  const first = JSON.stringify(await together(jobs));
  let same = true;
  for (let again = 0; again < 4 && same; again++) same = JSON.stringify(await together(jobs)) === first;
  if (!same || overlapping.has(picked.join())) continue;
  overlapping.add(picked.join());
  await record.caseAsync(next("overlap"), "overlap", { jobs }, async () => JSON.parse(first));
}

record.write();
