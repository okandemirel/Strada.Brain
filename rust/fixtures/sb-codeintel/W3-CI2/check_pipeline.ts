// Hand-written worlds for `pipeline.ts`: git that fails in its own ways, caches of odd shapes,
// manifests that do not store, listeners that change the list, and paths that overlap.
const cls = (name: string, base = "SystemBase") => `namespace Strada.Core.ECS { public class ${name} : ${base} {} }\n`;
const NONE = { core: null, modules: null, mcp: null };
const DAY = 86_400_000;
const FALLBACK = { gitFallbackEnabled: true };
const cache = { "cache/core/A.cs": cls("Cached"), "cache/core/package.json": '{"version":"0.1"}' };
const hook = (text: string) => ({ "repos/hook": `if [ "$1" = clone ]; then\n${text}\nfi\n` });

const worlds = [
  { name: "no git at all", files: { ...cache }, deps: NONE, config: FALLBACK, noGit: true, steps: [["boot"], ["age", "cache/core", 2 * DAY], ["boot"]] },
  { name: "a clone that makes nothing", files: hook("exit 0"), deps: NONE, config: FALLBACK, steps: [["boot"]] },
  { name: "a clone cut off", files: { ...cache, ...hook('mkdir -p "$6"; echo half > "$6/A.cs"; echo "fatal: early EOF" >&2; echo "second line" >&2; exit 7') }, deps: NONE, config: FALLBACK, steps: [["age", "cache/core", 2 * DAY], ["boot"], ["dump"]] },
  { name: "a clone that is killed", files: hook("kill -9 $$"), deps: NONE, config: FALLBACK, steps: [["boot"]] },
  { name: "a silent failure", files: hook("exit 3"), deps: NONE, config: FALLBACK, steps: [["boot"]] },
  { name: "output that is not UTF-8", files: hook("printf 'caf\\351\\n\\n' >&2; exit 1"), deps: NONE, config: FALLBACK, steps: [["boot"]] },
  { name: "more output than is kept", files: hook("head -c 1100000 /dev/zero | tr '\\0' x; exit 0"), deps: NONE, config: FALLBACK, steps: [["boot"]] },
  { name: "a cache that is a file", files: { "cache/core": "x", "cache/modules": "x", "repos/Strada.Modules/M.cs": cls("Mod") }, deps: NONE, config: FALLBACK, steps: [["boot"], ["age", "cache/modules", 2 * DAY], ["boot"]] },
  { name: "a cache folder that cannot be made", files: { cache: "x" }, deps: NONE, config: FALLBACK, steps: [["boot"]] },
  { name: "a cache folder that is a loop", files: { cache: "->cache" }, deps: NONE, config: FALLBACK, steps: [["boot"]] },
  { name: "a cache that is a link", files: { "elsewhere/A.cs": cls("Linked"), "cache/core": "->../elsewhere", "cache/mcp": "->../nowhere", "repos/Strada.Core/B.cs": cls("Fresh") }, deps: NONE, config: FALLBACK, steps: [["boot"], ["age", "elsewhere", 2 * DAY], ["boot"], ["write", "elsewhere/still", "x"]] },
  { name: "a cache from tomorrow, and no age", files: { ...cache, "repos/Strada.Core/B.cs": cls("Fresh") }, deps: NONE, config: { ...FALLBACK, gitCacheMaxAgeMs: 0 }, steps: [["boot"]] },
  { name: "empty paths", files: {}, deps: { core: "", modules: "", mcp: "" }, steps: [["boot"], ["sync", "core"], ["event", "x"], ["watch"], ["stop"], ["sync", ""], ["sync", "Core"]] },
  { name: "manifests that do not store", files: { "core/A.cs": cls("A"), "core/package.json": '{"version":true}', "modules/M.cs": cls("M"), "modules/package.json": '{"version":[1,2]}', "mcp/src/a.ts": "export class A {}", "mcp/package.json": '{"version":["4"]}' }, deps: { core: "$T/core", modules: "$T/modules", mcp: "$T/mcp" }, steps: [["boot"], ["boot"], ["event", "$T/core/A.cs"], ["event", "$T/modules/M.cs"], ["flush"], ["dump"]] },
  { name: "a version that is a number", files: { "core/A.cs": cls("A"), "core/package.json": '{"version":2}', "core/.githash": "f\u00e9dcba98765432\n" }, deps: { ...NONE, core: "$T/core" }, steps: [["boot"], ["boot"], ["write", "core/package.json", '{"version":2.5}'], ["boot"], ["boot"], ["write", "core/package.json", '{"version":"2.5"}'], ["boot"], ["boot"], ["dump"]] },
  { name: "odd heads", files: { "core/A.cs": cls("A"), "core/.githash": "\n", "modules/A.cs": cls("A"), "modules/.githash": "\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}xyz", "mcp/src/a.ts": "", "mcp/.githash": "short" }, deps: { core: "$T/core", modules: "$T/modules", mcp: "$T/mcp" }, steps: [["boot"], ["boot"], ["write", "core/.githash", "now"], ["boot"], ["remove", "mcp/.githash"], ["boot"], ["dump"]] },
  { name: "sources that are left out", files: { "core/A.cs": cls("A"), "core/Gone.cs": "->nowhere", "core/Big.cs": `*${1024 * 1024}*class Big {}\n//`, "core/Dir.cs/x": "", "mcp/src/gone.ts": "->nowhere" }, deps: { ...NONE, core: "$T/core", mcp: "$T/mcp" }, steps: [["boot"], ["sync", "core"], ["sync", "mcp"]] },
  { name: "paths that overlap", files: { "s/A.cs": cls("A"), "s2/src/tool.ts": 'name: "t"' }, deps: { core: "$T/s", modules: "$T/s", mcp: "$T/s2" }, steps: [["event", "$T/s2/src/tool.ts"], ["flush"], ["event", "$T/S/A.cs"], ["flush"], ["boot"], ["dump"], ["remove", "s"], ["event", "$T/s/A.cs"], ["event", "$T/s2/x"], ["flush"], ["sync", "modules"], ["dump"]] },
  { name: "everything drifts", files: { ...Object.fromEntries(Array.from({ length: 12 }, (_, i) => [`core/F${i}.cs`, `namespace N${i} { [A${i}] public class C${i}<T> { } public interface I${i} { } }`])), "mcp/src/tools/a.ts": 'name: "a"', "mcp/src/resource/b.ts": 'name: "b"; uri: "u"' }, deps: { ...NONE, core: "$T/core", mcp: "$T/mcp" }, steps: [["boot"], ["remove", "core/F0.cs"], ["boot"], ["remove", "core/F1.cs"], ["write", "core/New.cs", "namespace N1 { public class New { } public class A1Attribute { } }"], ["boot"], ...Array.from({ length: 10 }, (_, i) => ["remove", `core/F${i + 2}.cs`]), ["remove", "mcp/src/tools/a.ts"], ["remove", "mcp/src/resource/b.ts"], ["boot"]] },
  { name: "one listener twice", files: { "core/A.cs": cls("A") }, deps: { ...NONE, core: "$T/core" }, steps: [["listen", "boom"], ["listen", "a"], ["unlisten", "a"], ["unlisten", "a"], ["listen", "a"], ["boot"], ["remove", "core"], ["sync", "core"], ["boot"], ["stop"], ["sync", "core"]] },
];

(globalThis as any).checkWorlds = worlds;
await import("./pipeline.js");
