// The checker's own calls of the vault and Obsidian tools: vaults made by the factory, note
// paths that climb, turn or name a manifest, links between folders, near misses of ids.
//
//   SB_SEED=<seed>[:<calls>] draws others.
import { pin, random, recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { run, type Entry, type Scenario, type VaultSpec } from "../vault/world.js";

pin({ now: 1_700_000_000_000 });
const [seed, count] = (process.env.SB_SEED ?? "3301:90").split(":").map(Number);
const next = random(seed!);
const below = (n: number): number => Math.floor(next() * n);
const pick = <T>(all: readonly T[]): T => all[below(all.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(all: readonly T[], most: number): T[] => Array.from({ length: below(most + 1) }, () => pick(all));

const MANIFEST = "{\n  \"dependencies\": {\n    \"com.strada.core\": \"file:Submodules/Strada.Core\",\n    \"com.unity.ugui\": \"2.0.0\"\n  }\n}\n";
const FILES: Entry[] = [
  { path: "Packages/manifest.json", text: MANIFEST }, { path: "Packages/Submodules/Strada.Core/package.json", text: "{\"name\":\"com.strada.core\"}" },
  { path: "Packages/com.strada.mcp/package.json", text: "{\"name\":\"com.strada.mcp\"}" }, { path: ".strada/knowledge/k.md", text: "k" }, { path: "sub/Packages/manifest.json", text: "not json" },
  { path: "sub/n.md", text: "n" }, { path: "alias", link: "$T/sub" }, { path: "frame", link: "Packages/Submodules/Strada.Core" }, { path: "../lease/Packages/manifest.json", text: MANIFEST },
  { path: "../twin", link: "$T" }, { path: "../other/x.md", text: "x" }, { path: "..more/x.md", text: "x" }, { path: "dangling", link: "nowhere" },
];
const PATHS = [
  "a.md", "notes/a b.md", "./a.md", "notes/../a.md", "../lease/b.md", "../../b.md", "Packages/manifest.json", "packages/Manifest.JSON", "./Packages//manifest.json", "Packages\\manifest.json", "Packages/Submodules/Strada.Core/a.md",
  "packages/submodules/strada.core/a.md", "Packages/com.strada.mcp/a.md", "Packages/Submodules", "alias/a.md", "frame/a.md", "$T/a.md", "/a.md", "C:\\a.md", " ", ".", "..", "..x/a.md", "a\nb.md", "sub/Packages/manifest.json", "../manifest.json", "Submodules/Strada.Core/x.md",
];
const CONTENTS = [
  "# a", MANIFEST, MANIFEST.replace("2.0.0", "2.0.1"), MANIFEST.replace("file:Submodules/Strada.Core", "1.0.0"), "{}", "{\"dependencies\":{}}", "{\"dependencies\":[]}", "[", "null", " ", MANIFEST.replace("com.strada.core", "com.strada.\\u0063ore"),
];
const ROOTS = ["$T", "$T", "$T/", "$B/twin", "$T/alias", "$T/sub", "$T/Packages", "$T/frame", "$T/Packages/com.strada.mcp", "$T/.strada/knowledge", "$T/..more", "$B/lease", "$B/other", "$B", "$T/dangling", "$T/sub/../sub", "$B/gone"];
const IDS = ["unity:abc", "unity:ab", "Unity:ABC", "self:abc", "knowledge:k", "obsidian:notes", "obsidian:n2", "framework:x", "plain", "a:b:c"];
const ASKED = [...IDS, "abc", "ab", "ABC", "b:c", "c", "k", " unity:abc ", "unity:", ":", "Main", "main", "notes", "toString", "", "  ", "x".repeat(300), "a\nb", "é", 7, null, ["abc"]];
const QUERIES = ["player", "Player spawn", "p", "  ", "", "\u{1F600}", "a\nb", "x".repeat(700), "n1", "PLAYER", "ﬁ İ ß", 3, null, ["player"]];

const slow = () => (chance(0.3) ? { delay: below(4) } : {});
const works = (p = 0.15): any => (chance(p) ? { err: pick(["boom", "", "SQLITE_BUSY: x", "at $B/x"]), ...slow() } : slow());
const NUMBERS = [0, 1, 0.5, -0.5, 0.0049999, 1e-7, 1e21, 0.1 + 0.2, 1.005, 12345.678];
const hit = () => ({
  path: pick(["a.cs", "sub/b.md", "Player.cs", "é.cs", "z.md"]), startLine: pick([0, 1, 10]), endLine: pick([1, 12, 400]), content: pick(["", "x", "a\nb\r\nc", "`````\n", "x".repeat(pick([199, 200, 201, 1200])), "\u{1F600}".repeat(130), "class Player {}", " player "]),
  ...(chance(0.7) ? { tokenCount: pick([0, 1, 10, 50, 0.5]) } : {}), fts: pick([null, ...NUMBERS]), hnsw: pick([null, ...NUMBERS]), rrf: pick(NUMBERS),
});
const graphNode = (i: number) => ({ id: `n${i}`, ...(chance(0.8) ? { file: pick(["Player.cs", "a.cs", "sub/player/x.cs", ""]) } : {}), ...(chance(0.7) ? { text: pick(["Player", "player spawn", "", "**x**\nclass", "x".repeat(200)]) } : {}), type: pick(["file", "text", "group"]) });
const vault = (id: string): VaultSpec => {
  const size = pick([0, 1, 4, 12, 30]);
  const kind = id.startsWith("obsidian") ? "obsidian" : pick(["unity-project", "unity-project", "knowledge", "self", "framework"]);
  return {
    id, kind, root: pick(ROOTS), ...(chance(0.25) ? { name: pick(["Main", "abc", "notes", "unity:abc"]) } : {}),
    query: chance(0.12) ? works(1) : { hits: Array.from({ length: below(7) }, hit), ...(chance(0.3) ? { truncated: true } : {}), ...slow() },
    stats: chance(0.1) ? works(1) : { fileCount: below(9), chunkCount: below(99), dbBytes: pick([0, 1023, 1024, 1048576, 1572864, 1e13]) },
    sync: chance(0.1) ? works(1) : { changed: below(3), failed: below(3), durationMs: pick([0, 12, 3.5]), ...slow() },
    init: works(), ...(chance(0.6) ? { startWatch: works() } : {}), ...(chance(0.6) ? { reindex: works(0.3) } : {}), ...(chance(0.6) ? { regen: works(0.3) } : {}), ...(chance(0.85) ? { write: works() } : {}),
    ...(chance(0.9) ? { canvas: chance(0.08) ? works(1) : { value: chance(0.1) ? pick([null, {}, { nodes: null }, { edges: [] }, "x"]) : { nodes: Array.from({ length: size }, (_, i) => graphNode(i)), edges: Array.from({ length: size * 2 }, (_, i) => ({ id: `e${i}`, fromNode: `n${below(size + 1)}`, toNode: `n${below(size + 1)}`, ...(chance(0.3) ? { label: "calls" } : {}) })) }, ...slow() } } : {}),
    ...(kind === "obsidian" ? { append: chance(0.2) ? works(1) : { reindexed: chance(0.6), ...(chance(0.5) ? { reindexError: pick(["", "locked\nx"]) } : {}), ...slow() },
      search: chance(0.2) ? works(1) : { value: Array.from({ length: pick([0, 1, 3, 25]) }, () => ({ filename: pick(["a.md", "b/c.md"]), score: pick([...NUMBERS, null]), matches: Array.from({ length: below(6) }, () => pick(["m", "x\ny", "x".repeat(400), "", { context: "c" }])) })) } } : {}),
  };
};

const inputFor = (tool: string): Record<string, unknown> => {
  const id = (p: number) => (chance(p) ? { vaultId: pick(ASKED) } : {});
  switch (tool) {
    case "vault_search": return { query: pick(QUERIES), ...id(0.3), ...(chance(0.4) ? { topK: pick([0, 1, 2, 5, 50, 51, 1e9, -1, "3", 2.5, null]) } : {}), ...(chance(0.4) ? { budgetTokens: pick([0, 1, 10, 60, 1e9, -5, "9", 9.5]) } : {}),
      ...(chance(0.4) ? { mode: pick(["fts", "semantic", "hybrid", "", null]) } : {}), ...(chance(0.3) ? { langFilter: pick([["csharp"], [], "csharp", [1, "md"], [""]]) } : {}), ...(chance(0.3) ? { pathGlob: pick(["**/*.cs", "", 5]) } : {}), ...(chance(0.3) ? { focusFiles: pick([["a.cs"], [], "a.cs", [null, "b"]]) } : {}) };
    case "vault_graph_explore": return { query: pick(QUERIES), ...id(0.3) };
    case "vault_init": return chance(0.35) ? id(1) : { [pick(["rootPath", "path"])]: pick(["$T", "$B/twin", "$T/alias", "$T/sub/../..", " $T/sub ", "$T/gone", "$T/sub/n.md", "sub", "$T/..more", "$B/other", 5]), ...(chance(0.2) ? { path: "$T/sub" } : {}) };
    case "vault_write_note": return { path: chance(0.95) ? pick(PATHS) : pick([5, "", null]), content: chance(0.95) ? pick(CONTENTS) : pick(["", 5]), ...id(0.4) };
    case "obsidian_append": return { path: chance(0.95) ? pick(PATHS) : 5, content: chance(0.95) ? pick(CONTENTS) : "", ...(chance(0.5) ? { heading: pick(["Log", "## Log", " ", "", "#", "a\nb", 5]) } : {}), ...id(0.3) };
    case "obsidian_search": return { query: pick(QUERIES), ...id(0.3) };
    default: return id(0.7);
  }
};

const TOOLS = ["vault_search", "vault_graph_explore", "vault_init", "vault_init", "vault_status", "vault_sync", "vault_write_note", "vault_write_note", "vault_write_note", "obsidian_append", "obsidian_search"];
const record = recorder("sb-tools/W6-TOOL2/check/vaults");
for (let i = 0; i < count!; i += 1) {
  const tool = pick(TOOLS);
  const input = inputFor(tool);
  const vaults = [...new Set(some(IDS, 5))].map(vault);
  for (const one of vaults) {
    // The fake vault writes where it is told: only plain names are let through to the disk.
    if (one.write && !/^(a|notes\/a b)\.md$/.test(String(input.path))) one.write = { err: "not written" };
    if (one.write && one.root === "$T/dangling") one.write = { err: "not written" };
  }
  const scenario: Scenario = {
    tool, input, vaults, files: FILES, ticks: tool !== "vault_write_note" && tool !== "vault_init",
    ...(tool === "vault_init" && chance(0.9) ? { factory: { ...(chance(0.7) ? { allowed: pick([["$T"], ["$B/twin"], ["$T/sub", "$B/lease"], [], ["$B"], ["$T/gone"], [""]]) } : {}), ...(chance(0.15) ? { err: "no vault" } : {}), vault: { ...vault(pick(["unity:new", "unity:abc"])), root: "$T" } } } : {}),
    ...(chance(0.6) ? { context: { ...(chance(0.05) ? { readOnly: true } : {}), ...(chance(0.05) ? { noRegistry: true } : {}), ...(chance(0.6) ? { project: pick(["$B/lease", "$T/sub", "$B/twin", "$T/", "", "$T/alias"]) } : {}), ...(chance(0.5) ? { source: pick(["$T", "$B/twin", "", "$T/sub", "$B/other"]) } : {}) } } : {}),
  };
  if (vaults.length > 0 && chance(0.3)) scenario.states = { [pick(vaults).id]: pick(["indexing", "ready", "failed: x", ""]) };
  await record.caseAsync(`${tool} ${i}`, "call", scenario, () => run(scenario));
}
record.write();
