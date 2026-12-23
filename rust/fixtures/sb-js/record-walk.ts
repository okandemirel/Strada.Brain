// `glob` over an invented tree, with the options the app passes. The tree is part of the fixture:
// the replay builds it again.
//
// The order of the answer depends on which directory read finishes first, so the recording runs
// with one I/O thread: reads then finish in the order they were asked for.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, resolve, isAbsolute } from "node:path";

if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, process.argv[1]!], {
    stdio: "inherit",
    env: { ...process.env, UV_THREADPOOL_SIZE: "1" },
  });
  process.exit(again.status ?? 1);
}
const { glob } = await import("glob");
const { recorder, random } = await import("../../crates/sb-replay/node/recorder.mjs");

const record = recorder("sb-js walk");
const next = random(Number(process.env.SB_SEED ?? 47));
const pick = <T>(list: T[]): T => list[Math.floor(next() * list.length)]!;

const files = [
  "Assets/Scripts/Player.cs", "Assets/Scripts/enemy.CS", "Assets/Scripts/.hidden.cs",
  "Assets/Scripts/Game.asmdef", "Assets/.dot/inner.cs", "Assets/Examples/Demo/Ex.cs",
  "Assets/Samples/S.cs", "Assets/Prefabs/a.prefab", "Assets/Scenes/Main.unity",
  "Assets/Tests/T.cs", "Library/cache.cs", "library2/x.cs", "Temp/t.cs", "obj/o.cs", "bin/b.cs",
  "node_modules/m/index.js", "node_modules/m/src/x.ts", "dir.cs/in.cs", "docs/readme.md",
  "docs/a.MD", "src/a.ts", "src/a.test.ts", "src/b.spec.ts", "src/lib/c.ts", "Packages/x.asmdef",
  "é.cs", "ß.cs", "Ünity/Ölü.cs", "日本/ファイル.cs", "x y/z z.cs", "Tools/tool.cs", "UPPER/LOWER.cs",
  "a", "b", "ab", "A1", "a10", "a2", "_u", "-d", "~t", "{b}", "[c]", "d*e", "q?r", "p(q)", "@s",
  "+t", "!n", "#h", ".env.example", ".config/c.json", "dist/out.ts",
  "deep/1/2/3/4/5/6/7/8/9/10/11/12/13/14/15/16/17/18/19/20/21/22/f.cs", "deep/1/2/g.cs",
];
const dirs = ["empty", "Assets/Empty", "loop"];
const links = [
  ["Assets/Scripts", "link_dir"],
  ["docs/readme.md", "link_file"],
  ["nowhere", "broken"],
  ["..", "loop/up"],
  ["../docs", "Assets/linked_docs"],
  ["../Library", "Assets/linked_library"],
  ["../src", "docs/linked_src"],
];

// One level down, so that a pattern climbing with `..` finds nothing it did not make.
const base = realpathSync(mkdtempSync(join(tmpdir(), "walk-")));
const root = join(base, "tree");
mkdirSync(root);
for (const file of files) {
  mkdirSync(join(root, file, ".."), { recursive: true });
  writeFileSync(join(root, file), "");
}
for (const dir of dirs) mkdirSync(join(root, dir), { recursive: true });
for (const [to, at] of links) symlinkSync(to!, join(root, at!));
record.case("tree", "tree", [files, dirs, links], () => true);

const UNITY = ["**/node_modules/**", "**/Library/**", "**/Temp/**", "**/obj/**", "**/bin/**"];
const ignores: (string[] | "outside" | null)[] = [
  null, null, null, UNITY, ["**/node_modules/**", "**/Library/**", "**/Temp/**"],
  ["**/Tests/**", "Tools/**", "**/bin/**", "**/obj/**"],
  ["**/Tests/**", "**/bin/**", "**/obj/**", "**/Samples/**"],
  ["**/node_modules/**", "**/dist/**", "**/*.test.ts", "**/*.spec.ts"],
  ["**/Library/**", "**/Temp/**", "**/node_modules/**", "**/.git/**", "**/dist/**", "**/build/**"],
  "outside", "outside", ["Assets/**"], ["**/*.cs"], ["Assets"], ["**/Scripts"], ["link_dir/**"],
  ["<root>/docs/**"], ["./bin/**"], ["ASSETS/**"], ["*"], ["**"], ["a*", "**/.*"],
];

// `fold` marks what only a file system that ignores case answers this way.
const patterns: (string | string[])[] = [
  "**/*.cs", "**/*.asmdef", "**/*.prefab", "**/*.unity", "**/*.md", "src/**/*.ts",
  "{**/Examples/**/*.cs,**/Samples/**/*.cs}", ["**/*.cs", "**/*.asmdef", "**/*.md"],
  ["**/*.ts", "**/*.ts"], ["Assets/**", "Assets/Scripts/*"], "**/*", "**", "*", "*/*", "*/*.cs",
  "**/.*", "**/.*/**", ".config/*", "Assets/**", "Assets/*", "Assets/.dot/*", "link_dir",
  "link_dir/**", "link_dir/*.cs", "**/link_dir/*", "link_file", "broken", "**/broken", "loop/**",
  "loop/up/*", "loop/up/**/*.md", "**/up/*", "Assets/linked_docs/**", "Assets/linked_docs/*",
  "**/linked_docs/*.md", "Assets/**/*.md", "**/linked_src/**/*.ts", "docs/**", "**/Scripts/*.cs",
  "{Assets,docs}/**/*.{cs,md}", "Assets/Scripts/Player.cs", "Assets/Scripts/Missing.cs",
  "assets/scripts/player.cs", "ASSETS/**/*.CS", "assets/**/*.cs", "Assets/SCRIPTS/*", "**/*.CS",
  "**/player.cs", "**/dir.cs", "**/dir.cs/**", "dir.cs/", "dir.cs", "**/", "*/", "Assets/**/",
  "Assets/../docs/*", "Assets/**/..", "**/../*.md", "**/..", "..", ".", "", "./**/*.md", "./a",
  "<root>/Assets/**/*.cs", "<root>/**/*.md", "<root>", "<root>/a", "<root>/missing/*", "missing/**",
  "deep/**/*.cs", "deep/**", "?", "??", "[a-z]*", "**/[!.]*.cs", "**/*.test.ts", "d\\*e", "d*e",
  "q\\?r", "[[]c]", "\\{b\\}", "{b}", "p(q)", "@s", "+t", "!n", "#h", "é.cs", "**/é.cs", "é.*",
  "ß.cs", "SS.cs", "ünity/*", "**/ölü.cs", "日本/*", "x y/*", "a/**", "a/", "a/*", "**/a", "{a,b,ab}",
  "a{1..2}*", "**/*.{cs,shader,compute,hlsl,cginc,json,xml,yaml}", "**/LOWER.cs", "upper/lower.cs",
  "Assets/**/Demo/*.cs", "**/Examples/**", "**/node_modules/**/*.ts", "node_modules/**",
];
const folded = new Set([
  "assets/scripts/player.cs", "assets/**/*.cs", "Assets/SCRIPTS/*", "SS.cs", "ünity/*", "upper/lower.cs",
]);

const names = [
  "Assets", "assets", "Scripts", "docs", "src", "lib", "link_dir", "loop", "up", "deep", "1", "2",
  "node_modules", "m", ".dot", ".config", "dir.cs", "linked_docs", "linked_library", "Player.cs",
  "*", "*", "*", "**", "**", "**", "*.cs", "*.ts", "*.md", "?", "a*", "{Assets,src}", "[A-Z]*", "..", ".",
];
const drawn = () =>
  Array.from({ length: 1 + Math.floor(next() * 4) }, () => pick(names)).join("/") +
  (next() < 0.08 ? "/" : "");

const outside = (base: string) => {
  const out = (p: { fullpath(): string }) => {
    const rel = relative(base, resolve(base, p.fullpath()));
    return rel === ".." || rel.startsWith("../") || isAbsolute(rel);
  };
  return { ignored: out, childrenIgnored: out };
};

let n = 0;
async function run(pattern: string | string[], cwd: string, set: Record<string, unknown>, tree = "") {
  const platform = set.platform as string;
  const name = `walk ${n++} ${JSON.stringify(pattern)}`;
  const fold = tree !== "" || folded.has(pattern as string) || cwd === "assets";
  await record.caseAsync(name, "glob", [pattern, cwd, set, fold, ...(tree ? [tree] : [])], async () => {
    const top = tree ? join(base, tree) : root;
    const at = isAbsolute(cwd) ? cwd : join(top, cwd);
    const real = (s: string) => s.replace("<root>", top);
    const list = (Array.isArray(pattern) ? pattern : [pattern]).map(real);
    const ignore = set.ignore as string[] | "outside" | null;
    const options: Record<string, unknown> = {
      cwd: at,
      absolute: set.absolute as boolean,
      nodir: set.nodir as boolean,
      noext: true,
      ...(set.maxDepth === null ? {} : { maxDepth: set.maxDepth }),
      ...(ignore === null ? {} : { ignore: ignore === "outside" ? outside(at) : ignore.map(real) }),
      ...(platform === "darwin" ? {} : { platform }),
    };
    if (!options.absolute) delete options.absolute;
    const found = (await glob(typeof pattern === "string" ? list[0]! : list, options)) as string[];
    return found.map((path) => path.replace(top, "<root>").replace(base, "<base>"));
  });
}

const plain = { absolute: false, nodir: false, maxDepth: null, ignore: null, platform: "darwin" };
// Each pattern as `search` asks, as the analyzers ask, and bare.
for (const pattern of patterns) {
  await run(pattern, "", plain);
  await run(pattern, "", { ...plain, nodir: true, maxDepth: 20, ignore: "outside" });
  await run(pattern, "", { ...plain, absolute: true, ignore: UNITY });
  await run(pattern, "", { ...plain, platform: "linux", ignore: pick(ignores) });
}
const cwds = ["", "", "Assets", "Assets/Scripts", "link_dir", "loop/up", "assets", "missing", "a", "docs", "deep/1/2"];
for (let i = 0; i < 900; i++) {
  const pattern = next() < 0.5 ? pick(patterns) : drawn();
  const cwd = pick(cwds);
  // Nothing may walk out of the tree unless the walk is confined to it.
  const escapes = JSON.stringify(pattern).includes("..");
  await run(pattern, cwd, {
    absolute: next() < 0.2,
    nodir: next() < 0.4,
    maxDepth: escapes || next() < 0.3 ? pick([0, 1, 2, 3, 20]) : null,
    ignore: escapes ? "outside" : pick(ignores),
    platform: next() < 0.25 ? "linux" : "darwin",
  });
}
// `/**` is a whole disk; confined, it is nothing.
await run("/**", "", { ...plain, ignore: "outside" });

// A second tree, for patterns that spell a name otherwise than the disk does: a file system that
// folds case and normal form opens it either way, and the walk learns the real name only when the
// parent is listed. Some of the names (ss for ß) it folds and lower-casing does not.
const spelled = [
  "\u00df/x", "\u00df/\u03c2", "Assets/a.cs", "Assets/sub/b.cs", "Src/a.ts", "k/a.cs",
  "\u00c9/x.cs", "caf\u00e9/a.cs", "Docs/Sub/d.md", "top.cs", "\u00df/d/e",
];
mkdirSync(join(base, "spell"));
for (const file of spelled) {
  mkdirSync(join(base, "spell", file, ".."), { recursive: true });
  writeFileSync(join(base, "spell", file), "");
}
record.case("tree spell", "tree", [spelled, [], [], "spell"], () => true);

const respelled: (string | string[])[] = [
  ["*/q", "SS/*"], "{*/q,SS/*}", ["SS/*"], ["SS/*", "**"], ["*/q", "SS/x"], ["*", "SS"], ["SS", "*"],
  ["SS/*", "*/*"], ["ss/\u03a3", "*/q"], "{assets/*.cs,*}", "{SRC/*,*}", ["K/*", "**"], ["\u212a/*", "**"],
  ["\u00e9/*", "**"], "{cafe\u0301/*,*}", "{assets,*}", "{*,assets}", ["assets", "**"], ["assets/**", "*"],
  "{assets/**,*}", ["assets/sub/*.cs", "*/*"], ["ASSETS/SUB", "**"], ["docs/sub/*.md", "**"],
  "{DOCS/SUB/*,*/*,*}", ["assets/*.cs", "Assets/**"], ["Assets/**", "assets/*.cs"], ["assets/a.cs", "*/*"],
  ["assets/A.CS", "assets/*"], ["assets/missing", "**"], ["src/**/*.ts", "*"], ["assets/*", "SRC", "*"],
  ["a*", "<root>/Assets", "Assets"], ["<root>/Assets", "Assets"], ["Assets", "<root>/Assets"],
  ["<root>/Assets/a.cs", "Assets/*"], ["<root>/assets/*.cs", "*"], ["<root>/assets/*.cs", "<root>/*"],
  // A name asked for only after the listing of its parent is, climbing over from another walk:
  // the `lstat` is still made, and keeps the pattern's spelling.
  ["SS/*/e", "*/q"], ["SS/*/E", "*/q"], ["Assets/*/../../Src/A.TS", "Src/**"],
  ["Assets/*/../../Src/A.TS", "Src/*.md"], ["Assets/*/../../SS/x", "*/q"], ["Assets/*/../../k/A.CS", "K/*"],
  ["Assets/*/../../SS/d/e", "Src/*", "*/q"], ["Assets/**/../Src/A.TS", "Src/**"],
  ["Assets/**/../k/A.CS", "K/**"], ["Assets/**/../SS/d/E", "SS/**"],
  // `**/..` with one part after it is what `minimatch` leaves climbing.
  "Assets/**/../TOP.CS", ["Assets/**/../TOP.CS", "*"], "assets/**/../SRC",
];
const spellSets = [
  plain,
  { ...plain, nodir: true },
  { ...plain, absolute: true },
  { ...plain, ignore: ["nothing"] },
  { ...plain, nodir: true, maxDepth: 20, ignore: "outside" },
  { ...plain, ignore: ["assets/**", "SRC/*"] },
];
for (const pattern of respelled) {
  for (const set of spellSets) await run(pattern, "", set, "spell");
}
const spellings = [
  "assets", "Assets", "ASSETS", "SS", "\u00df", "ss", "src", "Src", "k", "K", "\u00e9", "\u00c9",
  "cafe\u0301", "caf\u00e9", "docs", "Docs", "sub", "SUB", "*", "*", "*", "**", "**", "*.cs",
  "x", "\u03c2", "\u03a3", "a.cs", "A.CS", "d.md", "top.cs", "..", ".", "d", "e", "E",
];
const respell = () =>
  Array.from({ length: 1 + Math.floor(next() * 3) }, () => pick(spellings)).join("/");
for (let i = 0; i < 600; i++) {
  const many = Array.from({ length: 1 + Math.floor(next() * 3) }, respell);
  const escapes = many.some((pattern) => pattern.includes(".."));
  await run(many, pick(["", "", "", "assets", "DOCS"]), {
    absolute: next() < 0.2,
    nodir: next() < 0.3,
    maxDepth: escapes || next() < 0.2 ? pick([1, 2, 3, 20]) : null,
    ignore: escapes ? "outside" : pick([null, null, null, ["nothing"], ["assets/**"], ["**/a.cs"], ["SS/*"]]),
    platform: "darwin",
  }, "spell");
}
// A child of the file system root that is not above the walk is named from that root.
for (const ignore of [null, ["**/dev"], ["*/dev"], ["../**/dev"]]) {
  await run("/dev", "", { ...plain, ignore });
}
// Walked from the root itself, the root keeps its own name and its children are named from it.
for (const pattern of [".", "de?", "dev", "./dev"]) {
  for (const ignore of [null, ["dev"], ["/dev"], ["**/dev"]]) await run(pattern, "/", { ...plain, ignore });
}
// The globbing `rag/file-pattern.test.ts` holds its filter against: its tree, its patterns, and
// the pair of patterns it makes of each. The filter itself belongs to its unit.
const filtered = [
  "Assets/Scripts/Combat/Damage.cs", "Assets/Scripts/UI/Hud.cs", "Assets/Hud.cs", "Assets/UI/Hud.cs",
  "Packages/Core/Runtime/Bus.cs", "Assets/Shaders/Toon.shader", "Damage.cs", "Assets/.hidden/Secret.cs",
  ".github/workflows/ci.yml", "Assets/Scripts/Combat/Sub/Deep.cs", "Assets/{a}.cs", "Assets/.env",
];
mkdirSync(join(base, "pattern"));
for (const file of filtered) {
  mkdirSync(join(base, "pattern", file, ".."), { recursive: true });
  writeFileSync(join(base, "pattern", file), "");
}
record.case("tree pattern", "tree", [filtered, [], [], "pattern"], () => true);
for (const pattern of [
  "**/Combat/**", "Assets/**/*.cs", "Assets/Scripts/Combat", "Assets/Scripts/Combat/",
  "**/*.cs", "*.cs", "Assets/*/Hud.cs", "**/*.{cs,shader}", "{Assets,Packages}/**/*.cs",
  "Assets/Scripts/[CU]*/**", "Assets/Scripts/[!C]*/*.cs", "Assets/Scripts/[A-D]*/*", "**/Dam?ge.cs",
  "**/*Damage*", "Assets/**/Combat/*.cs", "./Assets/**", "**", "**/.hidden/**", "**/.*",
  "Assets/Scripts/Combat/Damage.cs", "**/combat/**", "ASSETS/**/*.CS", "**/ui/*", "Assets/{Scripts/UI,Shaders}",
  "**/{a}.cs", "#*", "!Assets/**",
]) {
  const whole = pattern.replace(/\/+$/, "").replace(/(\/\*\*)+$/, "") || pattern;
  await run([whole, `${whole}/**`], "", { ...plain, nodir: true }, "pattern");
}
rmSync(base, { recursive: true, force: true });
record.write();
