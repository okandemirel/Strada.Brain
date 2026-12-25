import { spawnSync } from "node:child_process";
// Records what reads and writes the disk: worlds built step by step, what each call returned and
// threw, what it logged and what it left on disk. `$T` stands for the world's folder.
// The glob gives files in the order its directory reads finish. With one libuv thread that is the order
// they were asked for, which sb_js::glob defines. The recorder's environment is scrubbed and the pool's
// size is read once, so the script starts itself again with it.
if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(again.status ?? 1);
}
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, truncateSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { DotnetProjectPresence, hasDotnetProjectFile } from "../../../../src/agents/dotnet-project-presence.js";
import { generateFolderMetaContent, generateMetaContent, metaPathFor, shouldGenerateMeta, writeImporterMeta, type AssetImporter } from "../../../../src/agents/tools/unity/meta-file-utils.js";
import { analyzeProject, formatQualityReport } from "../../../../src/intelligence/code-quality.js";
import { checkSafeToDelete, extractGuid, GUID_SCAN_FILE_TYPES, scanGuidReferences } from "../../../../src/intelligence/unity-guid-resolver.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { csharp, int, pick, seed } from "./gen.js";

const record = recorder("sb-codeintel/W3-CI1/fs");
createLogger("debug", join(tmpdir(), "w3.log"));

type Step = [string, ...unknown[]];

/** Every text of a value with `from` replaced. */
const mapped = (v: unknown, change: (s: string) => string): unknown =>
  typeof v === "string" ? change(v)
    : Array.isArray(v) ? v.map((x) => mapped(x, change))
      : v !== null && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [mapped(k, change) as string, mapped(x, change)]))
        : v;

async function world(steps: Step[]): Promise<unknown[]> {
  const root = mkdtempSync(join(tmpdir(), "w-"));
  const real = realpathSync(root);
  const at = (p: string) => p.replaceAll("$T", root);
  // Guids the steps wrote; any other one was minted by a call.
  const written = new Set(JSON.stringify(steps).match(/[0-9a-fA-F]{32}/g)?.map((g) => g.toLowerCase()) ?? []);
  const mask = (s: string) => s.replaceAll(real, "$T").replaceAll(root, "$T").replace(/[0-9a-f]{32}/g, (g) => (written.has(g) ? g : "<minted>"));
  const seen: unknown[] = [];
  const presences = new Map<string, DotnetProjectPresence>();
  const logs = () => {
    const all = getLogRingBuffer();
    const fresh = all.slice(logged).map((e) => [e.level, e.message, e.meta ?? null]);
    logged = all.length;
    return fresh;
  };
  let logged = getLogRingBuffer().length;
  const call = async (run: () => unknown) => {
    try {
      seen.push(mapped({ ok: (await run()) ?? null, log: logs() }, mask));
    } catch (error) {
      const e = error as Error;
      seen.push(mapped({ err: [e.name, e.message], log: logs() }, mask));
    }
  };
  try {
    for (const [op, ...a] of steps) {
      const s = a as string[];
      switch (op) {
        case "file": mkdirSync(dirname(join(root, s[0]!)), { recursive: true }); writeFileSync(join(root, s[0]!), a[1] as string); break;
        case "bytes": mkdirSync(dirname(join(root, s[0]!)), { recursive: true }); writeFileSync(join(root, s[0]!), Buffer.from(a[1] as number[])); break;
        case "sparse": writeFileSync(join(root, s[0]!), s[2] ?? ""); truncateSync(join(root, s[0]!), a[1] as number); break;
        case "cwd": process.chdir(at(s[0]!)); break;
        case "dir": mkdirSync(join(root, s[0]!), { recursive: true }); break;
        case "link": mkdirSync(dirname(join(root, s[1]!)), { recursive: true }); symlinkSync(at(s[0]!), join(root, s[1]!)); break;
        case "meta": await call(() => shouldGenerateMeta(at(s[0]!), at(s[1]!))); break;
        case "writeMeta": {
          const image = a[2] as { width: number; height: number } | null;
          const template = (guid: string) => `fileFormatVersion: 2\nguid: ${guid}\n${s[1]}:\n  textureType: 8\n  spriteMode: 1\n`;
          await call(() => writeImporterMeta(at(s[0]!), s[1] as AssetImporter, template, image ? { image } : {}));
          await call(() => readFileSync(at(s[0]!), "utf8"));
          break;
        }
        case "dotnet": await call(() => hasDotnetProjectFile(at(s[0]!))); break;
        case "presence": {
          const p = presences.get(s[0]!) ?? new DotnetProjectPresence(at(s[0]!));
          presences.set(s[0]!, p);
          await call(() => p.check());
          break;
        }
        case "remove": rmSync(join(root, s[0]!), { recursive: true, force: true }); break;
        case "guid": await call(() => extractGuid(at(s[0]!))); break;
        case "scan": await call(() => scanGuidReferences(at(s[0]!), s[1]!, a[2] as number, a[3] as number)); break;
        case "safe": await call(() => checkSafeToDelete(at(s[0]!), s[1]!)); break;
        case "analyze": await call(async () => {
          const report = await analyzeProject(at(s[0]!));
          return [report, formatQualityReport(report)];
        }); break;
        default: throw new Error(op);
      }
    }
    return seen;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const G = "0123456789abcdef0123456789abcdef";
const H = "fedcba9876543210fedcba9876543210";
const meta = (guid: string) => `fileFormatVersion: 2\nguid: ${guid}\n`;
const sprite = (mode: string, rects: string[]) => `fileFormatVersion: 2\r\nguid: ${G.toUpperCase()}\r\nTextureImporter:\r\n  textureType: 0\r\n  spritePixelsToUnits: 64\r\n  spriteMode: ${mode}\r\n  spriteSheet:\r\n${rects.map((r) => `      rect: {x: ${r}}\r\n`).join("")}`;
const texture = (body: string) => `guid: ${G}\nTextureImporter:\n${body}`;
const rect = "0, y: 0, width: 32, height: 32";

const scenarios: [string, Step[]][] = [
  ["meta-paths", [
    ["dir", "p/Assets/Sub"], ["dir", "p/ProjectSettings"], ["dir", "out"], ["link", "$T/p", "alias"], ["link", "$T/out", "p/Assets/Out"],
    ...["$T/p/Assets/a.cs", "$T/p/Assets/a.meta", "$T/p/Assets", "$T/p", "$T/p/Assets/Sub/new/deep/file.prefab", "$T/p/ProjectSettings/x.asset",
      "$T/p/Assets/Library/a", "$T/p/Assets/Temp", "$T/p/Assets/xLibrary/a", "$T/p/Assets/obj/a", "$T/p/Assets/Builds/a", "$T/p/Assets/Logs/a",
      "$T/p/Assets/../x.cs", "$T/p/Assets/..hidden", "$T/out/x", "$T/alias/Assets/b.cs", "$T/p/Assets/Out/x", "", "$T/p/Assets/a.cs/", "$T//p/./Assets//a"]
      .flatMap((f): Step[] => [["meta", f, "$T/p"], ["meta", f, "$T/alias"]]),
    ["meta", "$T/p/Assets/a", "$T/missing"], ["meta", "$T/missing/Assets/a", "$T/missing/"], ["meta", "$T/p/Assets/a", ""],
  ]],
  ["meta-write", [
    ["writeMeta", "$T/new.png.meta", "TextureImporter", null],
    ["writeMeta", "$T/new.png.meta", "TextureImporter", null],
    ["writeMeta", "$T/new.png.meta", "ModelImporter", null],
    ["file", "plain.meta", meta(H)], ["writeMeta", "$T/plain.meta", "AudioImporter", null],
    ["file", "bare.meta", texture("  other: 1\n")], ["writeMeta", "$T/bare.meta", "TextureImporter", null],
    ["file", "s0.meta", sprite("0", [])], ["writeMeta", "$T/s0.meta", "TextureImporter", null],
    ["file", "s2.meta", sprite("0", [rect])], ["writeMeta", "$T/s2.meta", "TextureImporter", { width: 32, height: 32 }],
    ["file", "s3.meta", sprite("2", [rect, "10, y: 1.5, width: 30, height: 8", "-1, y: 0, width: 1, height: 1", "1.2.3, y: 0, width: 999, height: 1"])],
    ["writeMeta", "$T/s3.meta", "TextureImporter", { width: 32, height: 32.5 }],
    ["file", "s4.meta", sprite("2", [rect])], ["writeMeta", "$T/s4.meta", "TextureImporter", { width: 1e21, height: 0 }],
    ["file", "kept.meta", texture("  textureType: 8\n  spriteMode: 2  \n")], ["writeMeta", "$T/kept.meta", "TextureImporter", null],
    ["file", "noguid.meta", "TextureImporter:\n  textureType: 1\n  spriteMode: 1\n"], ["writeMeta", "$T/noguid.meta", "TextureImporter", null],
    ["file", "other.meta", `guid: ${H}\n  TextureImporter:\n`], ["writeMeta", "$T/other.meta", "TextureImporter", null],
    ["bytes", "bad.meta", [...Buffer.from(texture("  textureType: 1\n  spriteMode: 1\n  name: ")), 0xff, 0xfe, 0xc3]], ["writeMeta", "$T/bad.meta", "TextureImporter", null],
    ["writeMeta", "$T/no/such.meta", "ModelImporter", null],
    ["dir", "folder.meta"], ["writeMeta", "$T/folder.meta", "ModelImporter", null],
  ]],
  ["dotnet", [
    ["dotnet", "$T"], ["dotnet", "$T/missing"], ["presence", "$T"], ["file", "a.txt", ""], ["presence", "$T"],
    ["file", "Game.csproj", ""], ["presence", "$T"], ["dotnet", "$T"], ["remove", "Game.csproj"], ["presence", "$T"], ["dotnet", "$T"],
    ["dir", "s/x.sln"], ["dotnet", "$T/s"], ["file", "u/sub/y.sln", ""], ["dotnet", "$T/u"], ["dotnet", "$T/a.txt"], ["file", "c/A.CSPROJ", ""], ["dotnet", "$T/c"],
  ]],
  ["guid", [
    ["file", "p/Assets/t.png", "x"], ["file", "p/Assets/t.png.meta", meta(G)],
    ["guid", "$T/p/Assets/t.png.meta"], ["guid", "$T/p/Assets/t.png"], ["guid", "$T/none"], ["guid", "$T/p"],
    ["safe", "$T/p", "Assets/t.png"], ["safe", "$T/p", "Assets/none.png"],
    ["file", "p/Assets/a.prefab", `m: {guid: ${G}, type: 2}\nx ${G.toUpperCase()} y guid=${G}\n${G}a a${G} ${G}${G}\n"GUID:${G}"\r\n`],
    ["safe", "$T/p", "Assets/t.png"], ["safe", "$T/p", "Assets\\t.png"],
    ["file", "p/Assets/many.unity", `guid: ${G}\n`.repeat(8)], ["safe", "$T/p", "Assets/t.png"],
    ["scan", "$T/p", G, 25, 3], ["scan", "$T/p", G, 25, 0], ["scan", "$T/p", G.toUpperCase(), 25, 100], ["scan", "$T/p", "", 25, 100],
  ]],
  ["guid-roots", [
    ["file", "p/Assets/t", ""], ["file", "p/Assets/t.meta", meta(G)],
    ["file", "p/ProjectSettings/EditorBuildSettings.asset", `guid: ${G}\n`], ["file", "p/Packages/local/x.ASMDEF", `GUID:${G}\n`],
    ["file", "p/Packages/local/x.txt", G], ["file", "p/Other/y.prefab", G], ["file", "p/Assets/Library/z.prefab", G], ["file", "p/Assets/a/obj/z.prefab", G],
    ["file", "p/Assets/c.overrideController", G], ["file", "p/Assets/.prefab", G], ["file", "p/Assets/a.b/x.mat", G],
    ["safe", "$T/p", "Assets/t"],
    ["file", "q/sub/Assets/t", ""], ["file", "q/t", ""], ["file", "q/t.meta", meta(G)], ["safe", "$T/q", "t"],
    ["file", "r/Assets", "a file"], ["file", "r/t.meta", meta(G)], ["safe", "$T/r", "t"],
    ["scan", "$T/missing", G, 25, 100], ["scan", "$T/q/t", G, 25, 100], ["scan", "$T/" + "n".repeat(300), G, 25, 100],
  ]],
  ["guid-depth", [
    ["file", "p/Assets/t.meta", meta(G)],
    ["file", `p/Assets/${"d/".repeat(25)}ok.mat`, G], ["file", `p/Assets/${"d/".repeat(26)}deep.mat`, G],
    ...Array.from({ length: 7 }, (_, i): Step => ["dir", `p/Assets/e${i}/${"d/".repeat(26)}`]),
    ["safe", "$T/p", "Assets/t"], ["scan", "$T/p", G, 1, 100], ["scan", "$T/p", G, 0, 100],
    ["remove", "p/Assets/d"], ["safe", "$T/p", "Assets/t"],
  ]],
  ["guid-links", [
    ["file", "p/Assets/t.meta", meta(G)], ["file", "p/Shared/x.prefab", G], ["file", "outside/y.prefab", G], ["file", "p/Shared/one.mat", G],
    ["link", "$T/p/Shared", "p/Assets/Shared"], ["link", "$T/p/Assets", "p/Assets/Loop"], ["safe", "$T/p", "Assets/t"],
    ["link", "$T/outside", "p/Assets/Out"], ["link", "$T/outside/y.prefab", "p/Assets/y.prefab"], ["link", "$T/outside/y.prefab", "p/Assets/y.txt"],
    ["link", "$T/nowhere", "p/Assets/dangling"], ["link", "$T/p/Assets/self", "p/Assets/self"], ["link", "$T/p/Shared/one.mat", "p/Assets/z.mat"],
    ["link", "$T/p", "p/Assets/up"], ["safe", "$T/p", "Assets/t"],
    ["link", "$T/p", "alias"], ["safe", "$T/alias", "Assets/t"],
    ["link", "$T/outside", "q/Assets"], ["file", "q/t.meta", meta(G)], ["safe", "$T/q", "t"],
  ]],
  ["analyze", [
    ["analyze", "$T/missing"], ["dir", "p"], ["analyze", "$T/p"],
    ["file", "p/b/B.cs", "public class bService { private int X = 37; void M() { try {} catch {} } }"],
    ["file", "p/a.cs", "struct C : IComponent { string s; object o; }"], ["file", "p/Clean.cs", "class Ok { }"],
    ["file", "p/z/y/Deep.cs", "class A{".repeat(4000)], ["file", "p/Huge.cs", "a".repeat(1024 * 1024 + 1)], ["dir", "p/Folder.cs"],
    ["file", "p/Library/L.cs", "class lib {}"], ["file", "p/Temp/T.cs", "class t {}"], ["file", "p/x/obj/O.cs", "class o {}"], ["file", "p/bin/N.cs", "class n {}"],
    ["file", "p/node_modules/N.cs", "class n {}"], ["file", "p/.hidden/H.cs", "class h {}"], ["file", "p/.H.cs", "class h {}"],
    ["link", "$T/nowhere", "p/dangling.cs"], ["bytes", "p/bytes.cs", [99, 108, 97, 115, 115, 32, 0xff, 123, 125]],
    ["analyze", "$T/p"], ["analyze", "$T/p/"],
    ["file", "q/only/Huge.cs", "a".repeat(1024 * 1024 + 1)], ["analyze", "$T/q"],
  ]],
];

// Files with a size and no blocks, over what Node reads.
scenarios.push(["sizes", [
  ["file", "p/Assets/t.meta", meta(G)], ["sparse", "p/Assets/big.asset", 2 ** 31], ["safe", "$T/p", "Assets/t"], ["guid", "$T/p/Assets/big.asset"],
  ["dir", "q"], ["sparse", "q/Limit.cs", 2 ** 31], ["sparse", "q/Over.cs", 3e9], ["analyze", "$T/q"],
  ["sparse", "big.meta", 3e9], ["writeMeta", "$T/big.meta", "ModelImporter", null],
]]);
// What reads the .meta counts bytes: the second one is under the limit in units.
scenarios.push(["meta-sizes", ["", "\u00e9".repeat(100)].flatMap((more): Step[] => [
  ["sparse", "big.meta", 0x1fffffe8, `${meta(G)}ModelImporter:\n${more}`], ["writeMeta", "$T/big.meta", "ModelImporter", null],
])]);
scenarios.push(["nul", [
  ["dir", "p/Assets"], ["scan", "$T/p\0", G, 25, 100], ["analyze", "$T/p\0"], ["analyze", "$T/q/../p\0x'/"],
  ["meta", "$T/p/Assets/\0/a", "$T/p"], ["dotnet", "$T/p\0"], ["guid", "$T/p\0"], ["writeMeta", "$T/p\0", "ModelImporter", null],
]]);
scenarios.push(["relative", [
  ["file", "p/Assets/t.meta", meta(G)], ["file", "p/Assets/a.mat", G], ["file", "p/a.cs", "class a {}"], ["file", "p/A.sln", ""], ["cwd", "$T/p"],
  ["analyze", "."], ["analyze", ""], ["analyze", "../p/"], ["safe", ".", "Assets/t"], ["scan", "", G, 25, 100], ["dotnet", "."],
  ["meta", "Assets/x", "."], ["meta", "Assets/x", "$T/p"], ["meta", "x", "."], ["cwd", "/"],
]]);

// Its result is the system's own: the glob ignores case on macOS and not on Linux.
scenarios.push(["linux-analyze-extension-case", [["file", "p/c.CS", "class c {}"], ["analyze", "$T/p"]]]);

// Random projects.
for (let i = 0; i < (seed === 1 ? 12 : 120); i += 1) {
  const steps: Step[] = [["dir", "p"]];
  for (let f = int(14); f >= 0; f -= 1) {
    steps.push(["file", `p/${pick(["", "a/", "A1/b/", "z/", "Assets/"])}${pick(["f", "G", "_h", "é"])}${f}.cs`, csharp()]);
  }
  steps.push(["analyze", "$T/p"]);
  scenarios.push([`random-analyze-${i}`, steps]);

  const guidSteps: Step[] = [["file", "p/Assets/t.meta", meta(G)]];
  const roots = ["p/Assets/", "p/Packages/q/", "p/ProjectSettings/", "p/Assets/s/u/", "p/x/", "p/Assets/obj/"];
  for (let f = int(10); f >= 0; f -= 1) {
    const line = () => pick([G, G.toUpperCase(), H, `guid: ${G}`, `${G}0`, `x${G}x`, "text", "é" + G, "İ" + G]);
    guidSteps.push(["file", `${pick(roots)}${f}${pick([".prefab", ".asset", ".txt", ".uss", "", ".MAT"])}`, Array.from({ length: int(5) }, () => `${line()} ${line()}`).join(pick(["\n", "\r\n"]))]);
  }
  guidSteps.push(["safe", "$T/p", "Assets/t"], ["scan", "$T/p", G, int(4), int(8)]);
  scenarios.push([`random-guid-${i}`, guidSteps]);
}

for (const [name, steps] of scenarios) {
  await record.caseAsync(name, "world", steps, () => world(steps));
}
for (const ext of [".cs", "cs", "CS", ".Shader", "cginc", ".hlsl", "", ".", "..cs", ".asmdef", "İ", ".meta"]) {
  record.case(`content-${ext}`, "content", ext, () => generateMetaContent(G, ext));
}
record.case("folder", "folder", "g", () => generateFolderMetaContent("g"));
record.case("metaPathFor", "metaPath", "a/b.cs", () => metaPathFor("a/b.cs"));
record.case("types", "types", null, () => [...GUID_SCAN_FILE_TYPES]);
record.write();
