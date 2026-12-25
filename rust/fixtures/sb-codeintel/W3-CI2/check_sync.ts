// Hand-written worlds for `sync.ts`: git that fails in its own ways, odd manifests, thresholds.
const cls = (name: string, base = "SystemBase") => `namespace Strada.Core.ECS { public class ${name} : ${base} {} public interface IComponent {} }\n`;
const run = (o: Record<string, unknown>) => ["run", { corePath: "", dryRun: false, apply: false, ...o }];
const hook = (text: string) => ({ "repos/hook": text });
const clone = (text: string) => hook(`if [ "$1" = clone ]; then\n${text}\nfi\n`);
const DAY = 86_400_000;
const CACHED = "home/framework-cache/modules";
const cached = { [`${CACHED}/M.cs`]: cls("Mod"), [`${CACHED}/.git/x`]: "", [`${CACHED}/.githash`]: "abc" };
const fallback = run({ packageFilter: "modules", gitFallback: true });

const worlds = [
  ...[["exit 0", "makes nothing"], ['mkdir -p "$6"; echo "fatal: early EOF" >&2; exit 7', "is cut off"], ["kill -9 $$", "is killed"], ["exit 3", "fails in silence"], ["printf 'caf\\351\\n\\n' >&2; echo out; exit 1", "is not UTF-8"], ["head -c 1100000 /dev/zero | tr '\\0' x >&2; exit 1", "writes too much"]]
    .flatMap(([text, name]) => [
      { name: `a clone that ${name}`, files: { "work/x": "", ...clone(text!) }, steps: [fallback, ["list", "home/framework-cache"]] },
      { name: `a refresh that ${name}`, files: { "work/x": "", ...cached, ...clone(text!) }, steps: [fallback, ["age", CACHED, 2 * DAY], fallback, ["list", "home/framework-cache"]] },
    ]),
  { name: "a home that is a file", files: { "work/x": "", home: "x" }, steps: [fallback] },
  { name: "a cache that is a file", files: { "work/x": "", "home/framework-cache/modules": "x", "repos/Strada.Modules/M.cs": cls("New") }, steps: [fallback, ["list", CACHED]] },
  { name: "a cache with no head", files: { "work/x": "", ...cached, "repos/Strada.Modules/M.cs": cls("New"), ...hook('if [ "$1" = -C ]; then exit 1; fi\n') }, steps: [fallback, fallback] },
  { name: "odd manifests", files: { "work/x": "", "Strada.Core/package.json": '{"version":[1,[null,"a"],{"b":1}]}', "Strada.Core/A.cs": cls("A"), "Strada.Modules/package.json": '{"version":true}', "Strada.Modules/M.cs": `[X] class M {} ${cls("N")}`, "Strada.MCP/package.json": '{"version":{"toString":1}}', "Strada.MCP/src/a.ts": "export class A {}" }, steps: [
    run({ syncAll: true }), run({ syncAll: true, json: true }), run({ packageFilter: "modules" }), run({ packageFilter: "mcp" }), run({ corePath: "../Strada.Core" }), run({ corePath: "$T/Strada.Core/", json: true })] },
  { name: "all of the reference", files: { "work/x": "", "Strada.Core/A.cs": "public class Nothing {}" }, steps: [run({ packageFilter: "core", maxDriftScore: 100 }), run({ packageFilter: "core", json: true, corePath: "" }), run({ corePath: "$T/Strada.Core", failOnWarnings: true, maxDriftScore: -1 }), run({ packageFilter: "Core" }), run({ packageFilter: "user" }), run({ syncAll: true, packageFilter: "nothing" })] },
  { name: "env paths that are files or relative", files: { "work/here/A.cs": cls("A"), "work/file": "x", "Strada.MCP/src/a.ts": "" }, env: { STRADA_CORE_PATH: "here/../here/", STRADA_MODULES_PATH: "file", STRADA_MCP_PATH: " " }, steps: [run({ syncAll: true, maxDriftScore: 0 }), run({ corePath: "file/x" }), run({ corePath: "" })] },
  { name: "names outside ASCII", files: { "work/x": "", "\u00fcr\u{1F600}n/A.cs": "namespace \u00dc { class \u00c9 { } interface I\u0131 { } }" }, env: { STRADA_MODULES_PATH: "$T/\u00fcr\u{1F600}n" }, steps: [run({ packageFilter: "modules" }), run({ packageFilter: "modules", json: true }), run({ corePath: "$T/\u00fcr\u{1F600}n" })] },
];

(globalThis as any).checkWorlds = worlds;
await import("./sync.js");
