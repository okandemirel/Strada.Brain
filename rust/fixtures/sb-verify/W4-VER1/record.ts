// Records the original of sb-verify at its public surface. Worlds are built step by step, `$T` stands for
// the world's folder, and every file gets its own modification time. SB_SEED draws held-out inputs.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { crc32, deflateSync } from "node:zlib";
import { asksForFlatArt, asksForPrimitiveArt } from "../../../../src/agents/autonomy/art-direction.js";
import { markSynthesizedWav, measureAudioBytes } from "../../../../src/agents/autonomy/asset-provenance.js";
import { parseBatchOperations, parseChainOperations } from "../../../../src/agents/autonomy/batch-write-gate.js";
import {
  assessBuiltAsSpecified, assessBuiltAsSpecifiedAsync, classifyPngBytes, decodePngRgba, defaultBuiltAsSpecifiedIo,
  describeSceneComposition, isScaffoldingScene, measurePngContent, parseUnityDocuments, pngChunksFit, readPngDimensions,
} from "../../../../src/agents/autonomy/built-as-specified.js";
import { describeDimensionality } from "../../../../src/agents/autonomy/gdd-dimensionality.js";
import { audioCuesNamed, asksForSoundAnywhere, deniesSoundAnywhere, describeMedia } from "../../../../src/agents/autonomy/gdd-media.js";
import { describeProjectInventory, readProjectInventory } from "../../../../src/agents/autonomy/project-inventory.js";
import { matchProjectScopedAllowlist } from "../../../../src/agents/autonomy/project-shell-allowlist.js";
import { assessFrameworkBypass, assessSceneWiring, assessUnregisteredServices, assessViewLayer } from "../../../../src/agents/autonomy/scene-wiring.js";
import { assessSpecScope, assessSpecScopeOfText, elementCodeTokens, extractScheduledElements, findDesignDoc, scheduleLooksPresent } from "../../../../src/agents/autonomy/spec-scope.js";
import { againstTotals, emptyLedger, judgeWrite, ownedContent, ruleOn, type Judged, type Ledger } from "../../../../src/agents/write-judge.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-verify/W4-VER1");
const seed = Number(process.env.SB_SEED ?? 4101);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));
const soup = (words: readonly string[], most: number, join = " ") => some(words, most).join(join);
const b64 = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64");

// ---- batches -------------------------------------------------------------------------------------
const tools = ["file_write", "file_delete", "batch_execute", "git_push", "file_read", ""];
const operation = () =>
  pick<unknown>([
    { tool: pick(tools), input: { path: pick(["a", "b/c", "${x}", "{{y}}"]) } },
    { name: pick(tools), args: { path: "$z" } }, { tool_name: pick(tools), arguments: {} },
    { tool: pick(tools) }, { input: {} }, "text", null, 7, [], { tool: 4, input: [] },
    { tool: pick(tools), params: { a: [{ b: "{{ c }}" }] } },
  ]);
for (let i = 0; i < 60; i++) {
  const key = pick(["operations", "steps", "commands", "calls", "ops"]);
  const input = pick<Record<string, unknown>>([{ [key]: some([1, 2, 3], 4).map(operation) }, { [key]: "x" }, {}, { [key]: [] }]);
  const write = (t: string) => t.startsWith("file_") && t !== "file_read";
  record.case(`batch-${i}`, "batch", [input, false], () => parseBatchOperations(input));
  record.case(`batch-w-${i}`, "batch", [input, true], () => parseBatchOperations(input, { dispatches: write }));
}
const steps = () =>
  pick<unknown>([
    { tool: pick(tools), input: { path: pick(["a", "${x}", "$prev.out", "{{y}}"]) }, unresolved: [] },
    { tool: pick(tools), input: {}, unresolved: ["path"] }, { tool: "", input: {}, unresolved: [] },
  ]);
for (let i = 0; i < 40; i++) {
  const planned = some([1, 2, 3], 3).map(steps) as never[];
  record.case(`chain-${i}`, "chain", [planned], () =>
    parseChainOperations(planned, {
      isWrite: (t: string) => t.startsWith("file_") && t !== "file_read",
      dispatches: (t: string) => t === "batch_execute",
    }));
}

// ---- shell allowlist -----------------------------------------------------------------------------
const programs = ["ls", "cat", "grep", "rg", "find", "head", "tail", "wc", "mkdir", "dotnet", "git", "echo", "sed", "pwd", "tree", "stat", "file", "du", "diff", "sort", "uniq", "cd", "rm", "cp", "mv"];
const words = ["-l", "-r", "-n", "-la", "--color", "-name", "*.cs", "-exec", "-delete", "-i", "src", "../x", "/p/a", "/p/b c", "/s/a", "/etc/passwd", "~", "$HOME", "$(pwd)", "${PWD}", "`pwd`", "|", "&&", ";", ">", "2>&1", "\"a b\"", "'/p/q'", "build", "test", "restore", "--os", "linux", "-c", "Debug", "-o", "out", "--output=/tmp/o", "log", "status", "diff", "show", "-C", "..", ".", "a/../..", "-f", "--files-from=/x", "é"];
for (let i = 0; i < 500; i++) {
  const command = `${pick(programs)} ${soup(words, 4)}${int(5) === 0 ? ` | ${pick(programs)} ${soup(words, 2)}` : ""}`;
  const project = pick(["/p", "/p/", "/q/r", undefined]);
  const source = pick([undefined, "/s", "/p"]);
  const cwd = pick(["", "/p", "/p/a", "/s/a", "/etc", "rel", "/p/.."]);
  if (i % 9 === 0 && project === undefined) continue;
  record.case(`allow-${i}`, "allow", [command, project ?? null, source ?? null, cwd], () => matchProjectScopedAllowlist(command, project, source, cwd));
}

// ---- texts ---------------------------------------------------------------------------------------
const art = ["flat", "art", "style", "primitive", "primitives", "shapes", "cubes", "only", "no", "not", "avoid", "never", "textures", "sprites", "minimalist", "geometric", "low-poly", "without", "\n", ".", ",", "pixel", "vector", "solid colours", "intentionally", "İ"];
const media = ["music", "sound", "audio", "SFX", "silent", "no", "without", "sound effects", "particles", "animation", "screen shake", "soundtrack", "the game is playable", "muted", "jingle", "click", "explosion", "chime", "cue", "3D", "2.5D", "2D", "isometric", "perspective camera", "orthographic", "first-person", "voxel", "model", "\n", ".", ":", "-", "|", "plays a", "on", "ambient", "footsteps", "😀", "…"];
for (let i = 0; i < 150; i++) {
  const text = soup(art, 14);
  record.case(`art-${i}`, "art", [text], () => [asksForFlatArt(text), asksForPrimitiveArt(text)]);
  const doc = soup(media, 60);
  record.case(`media-text-${i}`, "mediaText", [doc], () => [deniesSoundAnywhere(doc), asksForSoundAnywhere(doc), audioCuesNamed(doc)]);
}
const yaml = ["--- !u!1 &7", "--- !u!212 &8", "--- !u!1001 &-9", "---", "GameObject:", "SpriteRenderer:", "  m_Enabled: 1", "  m_Enabled: 0", "Camera:", "  m_Sprite: {fileID: 21300000, guid: aaaabbbbccccddddeeeeffff00001111, type: 3}", "%YAML 1.1", "", "  x", "MonoBehaviour:", "PrefabInstance:", "\r"];
for (let i = 0; i < 80; i++) {
  const text = soup(yaml, 14, "\n");
  record.case(`yaml-${i}`, "yaml", [text], () => parseUnityDocuments(text).map((d) => ({ className: d.className, lines: d.lines, fileId: d.fileId ?? null })));
}
const scenePaths = ["Assets", "Tests", "Editor", "tests", "InitTestScene", "Scenes", "a", "0e93", "-", ".unity", "/", "X"];
for (let i = 0; i < 80; i++) {
  const path = soup(scenePaths, 7, pick(["", "/"]));
  record.case(`scaffold-${i}`, "scaffold", [path], () => isScaffoldingScene(path));
}
const rows = ["| Level | Unlocks |", "|---|---|", "| 1 | Ice Block |", "| 2 | TNT, Rope Bridge |", "| 3 | - |", "| 10+ | `Spring` pad |", "Level Unlock 1 Ice 2 Fire Wall 3 Magnet", "## Unlock schedule", "| Wave | New element |", "| 4 | Portal (blue) |", "text", "", "1. Level 5: Cannon", "| Seviye | Yeni |", "| 5 | Buz Küpü |", "Level | New mechanic", "5 | Wind Zone", "6 – Laser Gate"];
for (let i = 0; i < 150; i++) {
  const doc = soup(rows, 12, "\n");
  const out: { partial?: boolean } = {};
  record.case(`sched-${i}`, "schedule", [doc], () => [extractScheduledElements(doc, out), out.partial ?? false, scheduleLooksPresent(doc)]);
  const corpus = soup(["class IceBlock {}", "// TNT", "\"Rope Bridge\"", "SpringPad", "enum E { Portal, Cannon }", "fire_wall", "wind", "LaserGate"], 4, "\n");
  record.case(`scope-text-${i}`, "scopeText", [doc, corpus], () => assessSpecScopeOfText("/nope", doc, null, () => ["/nope/Assets/A.cs"], () => {
    if (corpus === "") throw new Error("unreadable");
    return corpus;
  }));
}
for (const name of ["Ice Block", "TNT", "Rope-Bridge (blue)", "`Spring` pad", "Buz Küpü", "İnce Ağ", "a b c d", "", "x", "The Wall of Fire", ...Array.from({ length: 30 }, () => soup(["Ice", "of", "TNT", "-", "2", "Gate", "the", "ß", "block", "+", "/"], 5))]) {
  record.case(`tokens-${int(1e9)}`, "tokens", [name], () => elementCodeTokens(name));
}

// ---- PNG and WAV ---------------------------------------------------------------------------------
const chunk = (type: string, data: Uint8Array, badCrc = false) => {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, "latin1");
  const tail = Buffer.alloc(4);
  tail.writeUInt32BE((crc32(Buffer.concat([head.subarray(4), data])) ^ (badCrc ? 1 : 0)) >>> 0, 0);
  return Buffer.concat([head, data, tail]);
};
const png = () => {
  const width = pick([1, 2, 8, 17, 64]);
  const height = pick([1, 2, 8, 33]);
  const depth = pick([8, 8, 8, 16, 1]);
  const colour = pick([6, 2, 0, 3, 4]);
  const channels = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 }[colour]!;
  const stride = Math.ceil((width * channels * depth) / 8);
  const flavour = int(4);
  const raw = Buffer.alloc((stride + 1) * height + pick([0, 0, 0, 1, -1]));
  for (let y = 0; y < height; y++) {
    const at = y * (stride + 1);
    if (at < raw.length) raw[at] = pick([0, 1, 2, 3, 4, 0, 0, 5]);
    for (let x = 1; x <= stride && at + x < raw.length; x++) raw[at + x] = flavour === 0 ? 7 : flavour === 1 ? int(256) : flavour === 2 ? (x >> 3) * 60 : int(3) * 100;
  }
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head[8] = depth;
  head[9] = colour;
  head[12] = int(8) === 0 ? 1 : 0;
  let data = deflateSync(raw);
  const damage = int(8);
  if (damage === 0) data = data.subarray(0, data.length - 1 - int(5));
  if (damage === 1) data = Buffer.concat([data.subarray(0, data.length - 1), Buffer.from([data[data.length - 1]! ^ 1])]);
  if (damage === 2) data = Buffer.concat([data, Buffer.from([1, 2, 3])]);
  let whole = Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", head),
    ...(colour === 3 ? [chunk("PLTE", Buffer.from([0, 0, 0, 255, 0, 0, 0, 255, 0]))] : []),
    ...(int(4) === 0 ? [chunk("tRNS", Buffer.from([0, 128]))] : []),
    chunk("IDAT", data.subarray(0, data.length >> 1), int(10) === 0), chunk("IDAT", data.subarray(data.length >> 1)), chunk("IEND", Buffer.alloc(0)),
  ]);
  if (int(8) === 0) whole = whole.subarray(0, int(whole.length));
  return whole;
};
for (let i = 0; i < 300; i++) {
  const bytes = png();
  record.case(`png-${i}`, "png", [b64(bytes)], () => {
    const decoded = decodePngRgba(bytes);
    return [readPngDimensions(bytes), decoded && { width: decoded.width, height: decoded.height, rgba: b64(decoded.rgba) }, measurePngContent(bytes), pngChunksFit(bytes), classifyPngBytes(bytes)];
  });
}
for (let i = 0; i < 60; i++) {
  const head = Buffer.alloc(13);
  const dim = () => pick([0, 1, 2, 4095, 4096, 4097, 65_536, 0x7fffffff, 0xffffffff]);
  head.writeUInt32BE(dim(), 0);
  head.writeUInt32BE(dim(), 4);
  head[8] = pick([8, 16, 0]);
  head[9] = pick([6, 2, 0, 3, 7]);
  const bytes = Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", head),
    chunk("IDAT", deflateSync(Buffer.alloc(pick([0, 5, 4097 * 4 + 1])))), chunk("IEND", Buffer.alloc(0)),
  ]);
  record.case(`png-size-${i}`, "png", [b64(bytes)], () => {
    const decoded = decodePngRgba(bytes);
    return [readPngDimensions(bytes), decoded && { width: decoded.width, height: decoded.height, rgba: b64(decoded.rgba) }, measurePngContent(bytes), pngChunksFit(bytes), classifyPngBytes(bytes)];
  });
}
const wav = () => {
  const rate = pick([0, 8000, 44100]);
  const data = Buffer.from(Array.from({ length: pick([0, 1, 40, 401]) }, () => int(256)));
  const fmt = Buffer.alloc(16);
  fmt.writeUInt16LE(1, 0);
  fmt.writeUInt16LE(1, 2);
  fmt.writeUInt32LE(rate, 4);
  fmt.writeUInt32LE(rate * 2, 8);
  fmt.writeUInt16LE(2, 12);
  fmt.writeUInt16LE(16, 14);
  const part = (id: string, body: Buffer, size = body.length) => {
    const head = Buffer.alloc(8);
    head.write(id, 0, "latin1");
    head.writeUInt32LE(size, 4);
    return Buffer.concat([head, body, Buffer.alloc(body.length % 2)]);
  };
  const body = Buffer.concat([Buffer.from("WAVE"), part("fmt ", fmt.subarray(0, pick([16, 16, 8]))), ...(int(3) === 0 ? [part("LIST", Buffer.from("INFOISFT\x04\0\0\0abc\0", "latin1"))] : []), part("data", data, pick([data.length, data.length, data.length + 9]))]);
  const whole = part("RIFF", body);
  return int(6) === 0 ? whole.subarray(0, int(whole.length)) : whole;
};
for (let i = 0; i < 80; i++) {
  const bytes = wav();
  const kind = pick(["music", "sfx"]);
  record.case(`wav-${i}`, "wav", [b64(bytes), kind], () => {
    const marked = markSynthesizedWav(bytes, kind as never);
    return [measureAudioBytes(bytes), b64(marked), measureAudioBytes(marked)];
  });
}

// ---- the judge's rules ---------------------------------------------------------------------------
const kinds = ["unkept-delete", "unkept-overwrite", "large-change", "push", "history", "outward", "directory-delete", "outside-project", "unrecognised"] as const;
const names = (n: number) => Array.from({ length: n }, (_, i) => `f${i}`);
for (let i = 0; i < 200; i++) {
  const judged: Judged = {
    findings: some([1, 2, 3, 4], 4).map(() => ({ kind: pick(kinds), reason: pick(["r", "s", "t"]), paths: names(pick([0, 1, 3, 4, 6, 25])) })),
    changed: names(pick([0, 1, 49, 51, 101, 160])), deleted: names(pick([0, 14, 16, 41, 121])), created: [], owned: [], totals: { files: pick([0, 151, 401]), deleted: pick([0, 41, 121]) },
  };
  const ledger: Ledger = { ...emptyLedger(), changed: names(pick([0, 30, 200])), deleted: names(pick([0, 10, 39])), windows: pick([0, 0, 1, 3]), trusted: pick([{}, { "unkept-delete": 2 }, { "unkept-overwrite": 4, "large-change": 1 }]) };
  const closed = pick([undefined, "no", ""]);
  const yes = pick([0, 2, 3, 9, 10, 11]);
  record.case(`totals-${i}`, "totals", [judged, ledger], () => againstTotals(judged, ledger));
  record.case(`rule-${i}`, "rule", [judged, closed ?? null, ledger, yes], () => ruleOn(judged, { ...(closed === undefined ? {} : { closed }), ledger }, () => yes));
}

// ---- worlds --------------------------------------------------------------------------------------
// A `git` on PATH that writes down where and how it was called, then does the real work.
const bin = realpathSync(mkdtempSync(join(tmpdir(), "bin-")));
const gitLog = join(bin, "log");
const realGit = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();
writeFileSync(join(bin, "git"), `#!/bin/sh\nprintf '%s|%s\\n' "$(pwd -P)" "$*" >> "\${0%/*}/log"\nexec "${realGit}" "$@"\n`, { mode: 0o755 });
process.env.PATH = `${bin}:${process.env.PATH}`;

type Step = [string, ...unknown[]];
type Call = [string, ...unknown[]];

async function world(name: string, build: Step[], calls: Call[]): Promise<void> {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "w-")));
  const at = (p: string) => p.replaceAll("$T", root);
  // The evidence fields the port leaves out (W4-34) are written and never read.
  const unread = new Set(["unresolvedPrefabGuids", "audioClipsBound"]);
  const mask = (v: unknown) =>
    JSON.parse(JSON.stringify(v ?? null, (key, value: unknown) => (unread.has(key) ? undefined : value)).replaceAll(root, "$T")) as unknown;
  const seen: unknown[] = [];
  try {
    let tick = 0;
    for (const [op, ...a] of build) {
      const [p, q] = a as string[];
      const put = (body: string | Buffer) => {
        const file = join(root, p!);
        mkdirSync(dirname(file), { recursive: true });
        writeFileSync(file, body);
        const time = new Date(1_700_000_000_000 + ++tick * 1000);
        utimesSync(file, time, time);
      };
      if (op === "file") put(q!);
      else if (op === "b64") put(Buffer.from(q!, "base64"));
      else if (op === "dir") mkdirSync(join(root, p!), { recursive: true });
      else if (op === "link") { mkdirSync(dirname(join(root, q!)), { recursive: true }); symlinkSync(at(p!), join(root, q!)); }
      else execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...(a as string[])], { cwd: root, stdio: "ignore" });
    }
    let bad: string | undefined;
    for (const [op, ...a] of calls) {
      if (op === "fail") {
        bad = a[0] as string;
        continue;
      }
      const log: unknown[] = [];
      const io = {
        ...defaultBuiltAsSpecifiedIo,
        listFiles: (dir: string, match?: (f: string) => boolean) => { log.push(["list", dir]); return defaultBuiltAsSpecifiedIo.listFiles(dir, match); },
        readFile: (path: string) => { log.push(["read", path]); if (bad !== undefined && path.includes(bad)) throw new Error("unreadable"); return defaultBuiltAsSpecifiedIo.readFile(path); },
        exists: (path: string) => { log.push(["exists", path]); return defaultBuiltAsSpecifiedIo.exists(path); },
      };
      const [x, y] = a as [never, never];
      const full = (report: ReturnType<typeof assessBuiltAsSpecified>, gdd: string | undefined) => ({
        report, compositions: report.scenes.map(describeSceneComposition), media: describeMedia(gdd, report), dimension: describeDimensionality(gdd, report),
      });
      try {
        let out: unknown;
        if (op === "built") out = full(assessBuiltAsSpecified(root, io, x), y ?? undefined);
        else if (op === "builtDefault") out = full(assessBuiltAsSpecified(root, undefined, x), y ?? undefined);
        else if (op === "builtAsync") out = full(await assessBuiltAsSpecifiedAsync(root, x), y ?? undefined);
        else if (op === "wiring") out = assessSceneWiring(root, io);
        else if (op === "view") out = assessViewLayer(root, io);
        else if (op === "services") out = assessUnregisteredServices(root, io);
        else if (op === "bypass") out = assessFrameworkBypass(root, io);
        else if (op === "inventory") out = [readProjectInventory(root, io), describeProjectInventory(root, io)];
        else if (op === "findDoc") out = findDesignDoc(root);
        else if (op === "specScope") out = assessSpecScope(root, x === null ? undefined : at(x));
        else if (op === "judge") {
          const [operations, context, ledger] = JSON.parse(at(JSON.stringify(a))) as [never, never, Ledger];
          writeFileSync(gitLog, "");
          const judged = await judgeWrite(operations, context, ledger);
          out = [judged, await ownedContent(judged)];
          log.push(...readFileSync(gitLog, "utf8").split("\n").filter(Boolean));
        } else throw new Error(op);
        seen.push(mask({ ok: out ?? null, log }));
      } catch (error) {
        seen.push(mask({ err: [(error as Error).name, (error as Error).message], log }));
      }
    }
    record.case(name, "world", [build, calls], () => seen);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const guid = (n: number) => String(n).padStart(2, "0").repeat(16);
const meta = (n: number) => `fileFormatVersion: 2\nguid: ${guid(n)}\n`;
const ref = (n: number, id = 21300000) => `{fileID: ${id}, guid: ${guid(n)}, type: 3}`;
const HEADER = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const builtin = "0000000000000000e000000000000000";
const documents = () => [
  `--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: ${int(2)}\n`,
  `--- !u!1001 &${1000 + int(50)}\nPrefabInstance:\n  m_SourcePrefab: ${ref(10 + int(4), 100100000)}\n`,
  `--- !u!1 &${int(9)}\nGameObject:\n  m_Name: N${int(9)}\n  m_IsActive: ${int(2)}\n`,
  `--- !u!4 &${20 + int(9)}\nTransform:\n  m_GameObject: {fileID: ${int(9)}}\n  m_Father: {fileID: ${pick([0, 20, 21, 22])}}\n`,
  `--- !u!212 &${30 + int(9)}\nSpriteRenderer:\n  m_GameObject: {fileID: ${int(9)}}\n  m_Enabled: ${pick([1, 1, 0])}\n  m_Sprite: ${pick([ref(20), ref(21), "{fileID: 0}", `{fileID: 10, guid: ${builtin}, type: 0}`, ref(99)])}\n  m_Color: {r: 1, g: 1, b: 1, a: ${pick([1, 0])}}\n`,
  `--- !u!33 &${40 + int(9)}\nMeshFilter:\n  m_GameObject: {fileID: ${int(9)}}\n  m_Mesh: ${pick([ref(22, 4300000), ref(23, 4300000), `{fileID: 10202, guid: ${builtin}, type: 0}`])}\n`,
  `--- !u!23 &${50 + int(9)}\nMeshRenderer:\n  m_GameObject: {fileID: ${int(9)}}\n  m_Enabled: ${pick([1, 0])}\n  m_Materials:\n  - ${pick([ref(24, 2100000), `{fileID: 10303, guid: ${builtin}, type: 0}`])}\n`,
  `--- !u!114 &81\nMonoBehaviour:\n  _gameConfig: ${pick(["{fileID: 0}", ref(32, 11400000)])}\n`,
  `--- !u!82 &${60 + int(9)}\nAudioSource:\n  m_Enabled: 1\n  m_audioClip: ${pick([ref(25), ref(26), "{fileID: 0}"])}\n  m_PlayOnAwake: ${int(2)}\n  Loop: ${int(2)}\n`,
  `--- !u!224 &${70 + int(9)}\nRectTransform:\n  m_GameObject: {fileID: ${int(9)}}\n--- !u!114 &80\nMonoBehaviour:\n  m_Script: {fileID: 11500000, guid: ${pick(["fe87c0e1cc204ed48ad3b37840f39efc", guid(30)])}, type: 3}\n  m_Sprite: ${ref(pick([20, 27]))}\n  _clip: ${ref(25)}\n`,
  `--- !u!${pick([95, 111, 198, 120, 96, 137, 328])} &${90 + int(9)}\n${pick(["Animator", "Animation", "ParticleSystem", "LineRenderer", "TrailRenderer", "SkinnedMeshRenderer", "VideoPlayer"])}:\n  m_Enabled: 1\n`,
];
const scene = () => HEADER + Array.from({ length: int(9) }, () => pick(documents())).join("");
const scripts = [
  "public class A : MonoBehaviour { void Start(){ GameObject.CreatePrimitive(PrimitiveType.Cube); } }",
  "public class ScoreService { public void Add() { Debug.Log(\"new GameObject\"); } } // CreatePrimitive",
  "public class BoardModuleConfig : ModuleConfig { protected override void Configure(IModuleBuilder b) { b.RegisterService<IScoreService, ScoreService>(); } }",
  "public class V : EntityView { void Update(){ var x = FindObjectOfType<Camera>(); Instantiate(x); PlayerPrefs.SetInt(\"a\",1); } }",
  "static class S { public static S Instance; void F(){ new GameObject(\"q\").AddComponent<SpriteRenderer>(); Sprite.Create(null, default, default); var t = new Texture2D(1,1); } }",
  "public abstract class BaseModuleConfig : ModuleConfig {}",
  "class LevelService : ILevelService { void F(){ Resources.Load<Sprite>(\"x\"); SceneManager.LoadScene(1); StartCoroutine(G()); } }",
];
const smallPng = () => b64(png());
for (let w = 0; w < 40; w++) {
  const build: Step[] = [["dir", "Assets"]];
  const has = (n = 2) => int(n) !== 0;
  const asset = (path: string, step: "file" | "b64", body: string, n?: number) => {
    build.push([step, path, body]);
    if (n !== undefined && has(6)) build.push(["file", `${path}.meta`, meta(n)]);
  };
  if (has(8)) {
    const listed = ["Assets/Scenes/Entry.unity", "Assets/Scenes/Two.unity", "Assets/Tests/T.unity", "Assets/Scenes/Gone.unity"].slice(0, 1 + int(4));
    build.push(["file", "ProjectSettings/EditorBuildSettings.asset", `EditorBuildSettings:\n  m_Scenes:\n${listed.map((p, i) => `  - enabled: ${pick([1, 1, 1, 0])}\n    path: ${p}\n    guid: ${guid(40 + i)}\n`).join("")}`]);
  }
  if (has(8)) asset("Assets/Scenes/Entry.unity", "file", scene(), 1);
  if (has()) asset("Assets/Scenes/Two.unity", "file", scene(), 2);
  if (has()) asset("Assets/Tests/T.unity", "file", scene(), 3);
  for (let n = 10; n < 14; n++) if (has()) asset(`Assets/Prefabs/P${n}.prefab`, "file", scene(), n);
  if (has()) asset("Assets/Art/a.png", "b64", smallPng(), 20);
  if (has()) asset("Assets/Art/b.png", "b64", smallPng(), 21);
  if (has()) asset("Assets/Art/c.png", "b64", smallPng(), 27);
  if (has()) asset("Assets/Models/m.fbx", "file", "binary", 22);
  if (has()) asset("Assets/Models/proc.obj", "file", pick(["# generated by unity_generate_mesh\nv 0 0 0\n", "v 0 0 0\n", "#"]), 23);
  if (has()) asset("Assets/Art/mat.mat", "file", `${HEADER}--- !u!21 &2100000\nMaterial:\n  _MainTex: ${ref(pick([20, 21]))}\n`, 24);
  if (has()) asset("Assets/Audio/s.wav", "b64", b64(int(2) ? wav() : markSynthesizedWav(wav(), "sfx" as never)), 25);
  if (has()) asset("Assets/Audio/t.wav", "b64", b64(wav()), 26);
  if (has()) asset("Assets/Settings/Roster.asset", "file", `${HEADER}--- !u!114 &11400000\nMonoBehaviour:\n  a: ${ref(10 + int(4))}\n  b: ${ref(20)}\n`, 30);
  if (has()) asset("Assets/Modules/Board/BoardModuleConfig.asset", "file", `${HEADER}--- !u!114 &11400000\nMonoBehaviour:\n  m_Script: ${ref(31)}\n`, 32);
  if (has(5)) asset("Assets/Video/v.mp4", "file", "v", 33);
  for (let n = 0; n < 6; n++) if (has(3)) asset(`Assets/${pick(["Scripts", "Modules/Board", "Editor", "Tests", "Plugins"])}/${["A", "ScoreService", "BoardModuleConfig", "V", "S", "LevelService"][n]}.cs`, "file", scripts[n === 5 ? 6 : n]!, n === 2 ? 31 : 50 + n);
  if (has()) build.push(["file", pick(["GDD.md", "Docs/design.md", "Assets/Docs/GameDesign.md", "README.md"]), `# Game\n${soup(media, 30)}\n${soup(rows, 8, "\n")}\n`]);
  if (has()) asset(`Assets/${pick(["Modules/Base", "Tests"])}/BaseModuleConfig.cs`, "file", scripts[5]!, 60);
  if (has(10)) build.push(["link", "$T/Assets/Art", "Assets/Linked"]);
  const gdd = pick([undefined, "", soup(media, 40)]);
  const runtime = pick([undefined, { worldRenderers: int(3), spriteRenderers: int(2), meshRenderers: int(2), sprites: some(["a", "Knob"], 2), meshes: some(["Cube", "m"], 2), primitiveMeshes: int(2), audioSources: int(2), audioPlaying: int(2) }]);
  const opts = { ...(runtime ? { runtime } : {}), ...(has() ? { artDirection: soup(art, 8) } : {}), ...(has(6) ? {} : { walkBudget: int(8) }) };
  await world(`world-${w}`, build, [
    ["built", opts, gdd ?? null], ["builtDefault", opts, gdd ?? null], ["builtAsync", opts, gdd ?? null],
    ["wiring"], ["view"], ["services"], ["bypass"], ["inventory"], ["findDoc"], ["specScope", null], ["specScope", pick(["$T/GDD.md", "$T/nope.md", "$T/Docs/design.md"])],
    ["fail", pick([".meta", ".prefab", ".unity", ".cs", ".asset", "EditorBuildSettings.asset"])],
    ["built", opts, gdd ?? null], ["wiring"], ["view"], ["services"], ["bypass"], ["inventory"],
  ]);
}
await world("world-wired", [
  ["file", "Assets/Scenes/Main.unity", `${HEADER}${documents()[0]}--- !u!114 &81\nMonoBehaviour:\n  _gameConfig: ${ref(32, 11400000)}\n`],
  ["file", "Assets/Modules/Board/BoardModuleConfig.cs", scripts[2]!], ["file", "Assets/Modules/Board/BoardModuleConfig.cs.meta", meta(31)],
  ["file", "Assets/Modules/Board/Board.asset", `${HEADER}--- !u!114 &11400000\nMonoBehaviour:\n  m_Script: ${ref(31)}\n`],
], [["wiring"], ["view"], ["inventory"]]);
await world("world-empty", [], [["built", {}, null], ["builtAsync", {}, null], ["wiring"], ["view"], ["services"], ["bypass"], ["inventory"], ["findDoc"], ["specScope", null]]);

const judgeTools = ["file_write", "file_edit", "file_delete", "file_rename", "file_delete_directory", "vault_write_note", "git_push", "git_reset", "git_stash", "git_branch", "git_commit", "shell_exec", "browser_automation", "unity_delete_asset", "unity_x", "other_tool", "x_publish", "create_skill", "batch_execute"];
const paths = ["kept.txt", "dirty.txt", "new.txt", "meta.asset", "dir", "../out.txt", "$T/src/kept.txt", "$T/run/dirty.txt", "linked/kept.txt", "", "  ", "dir/untracked", "nowhere/new", "v1.2", "Player"];
for (let w = 0; w < 60; w++) {
  const build: Step[] = [
    ["file", "run/kept.txt", "k"], ["file", "run/dirty.txt", "d"], ["file", "run/meta.asset", "m"], ["file", "run/meta.asset.meta", "mm"], ["file", "run/dir/untracked", "u"],
    ["file", "src/kept.txt", "k"], ["file", "out.txt", "o"], ["link", "$T/run", "run/linked"],
    ["git", "init", "-q"], ["git", "add", "run/kept.txt", "run/dirty.txt", "run/meta.asset"], ["git", "commit", "-qm", "c"], ["file", "run/dirty.txt", "changed"],
  ];
  const calls: Call[] = [];
  for (let c = 0; c < 4; c++) {
    const operations = Array.from({ length: 1 + int(3) }, () => ({
      tool: pick(judgeTools),
      input: {
        path: pick(paths), ...(int(2) ? { old_path: pick(paths), new_path: pick(paths) } : {}), ...(int(3) === 0 ? { target: pick(paths) } : {}),
        action: pick(["", "push", "pop", "drop", "list", "delete", "create", "click", "open"]),
        command: pick(["ls", "git push", "git reset --hard", "npm publish", "git -C x clean -fd", "echo git push", "curl -X POST http://127.0.0.1:1"]),
      },
    }));
    const root = pick(["$T/run", "$T/run", "$T/src", "$T/run/linked"]);
    const ledger: Ledger = { ...emptyLedger(), created: pick([[], ["dirty.txt"]]), own: pick([{}, { "dirty.txt": createHash("sha256").update("changed").digest("hex") }]), changed: pick([[], names(50)]) };
    calls.push(["judge", operations, { root, sourceRoot: pick(["$T/src", root]) }, ledger]);
  }
  await world(`judge-${w}`, build, calls);
}

rmSync(bin, { recursive: true, force: true });
record.write();
