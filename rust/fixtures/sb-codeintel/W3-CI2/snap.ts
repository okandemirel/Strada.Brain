// Invented snapshots in the form `snapshot_json` holds them, drawn from a seed.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";
import { STRADA_API } from "../../../../src/agents/context/strada-api-reference.js";

export const seed = Number(process.env.SB_SEED ?? 1);
export const rand = random(seed);
export const int = (n: number) => Math.floor(rand() * n);
export const pick = <T>(list: readonly T[]) => list[int(list.length)]!;
export const some = <T>(list: readonly T[], max: number) => Array.from({ length: int(max + 1) }, () => pick(list));

const api = STRADA_API;
export const NAMESPACES = [...Object.values(api.namespaces), "Game.Extra", "Game.Ünit", "A", "Z.a", "z.A", "10", "2", ""];
export const CLASSES = [
  ...api.baseClasses.systems, ...api.baseClasses.burstSystemVariants, ...api.baseClasses.patterns,
  "Controller", "View<TModel>", "ViewRegistry", "StradaLog", "FooAttribute", "BarAttribute<T>",
  ...Object.values(api.systemAttributes).map((v) => `${/\w+/.exec(v)![0]}Attribute`),
  "Ω", "a", "B", "BurstSystemBase", "Line\nAttribute<x", "Attribute",
];
export const ATTRS = [
  ...Object.values(api.systemAttributes).map((v) => /\w+/.exec(v)![0]),
  "Obsolete", "FooAttribute", "Gen<int>", "StradaSystemAttribute", "Attribute", "X\n<y\nz", "Bar",
];
export const IFACES = ["IComponent", "IPoolable", "ITickable", "ILoopRunner", "IService", "IFoo<T>", "I\u{1F600}"];
export const TOOLS = ["strada_create_module", "strada_scaffold_x", "unity_build", "read_file", "strada_create_", "é"];

export function snapshot(packageId = pick(["core", "modules", "mcp", "user"])) {
  const rich = int(4) > 0;
  const n = rich ? 8 : 1;
  return {
    packageId,
    packageName: pick(["Strada.Core", "Strada.Modules", "Strada.MCP", "Mine"]),
    version: pick([null, "1.0.0", "2.3.4-pre", "0"]),
    gitHash: pick([null, "0123456789abcdef0123", "ff"]),
    namespaces: some(NAMESPACES, n + 4),
    baseClasses: Object.fromEntries(some(CLASSES, 3).map((k) => [k, some(CLASSES, 3)])),
    attributes: Object.fromEntries(some(CLASSES, 4).map((k) => [k, some(ATTRS, 3)])),
    interfaces: some(IFACES, n).map((name) => ({ name, namespace: pick(NAMESPACES), methods: some(["Run", "Stop", "Tick"], 2) })),
    enums: some(["Phase", "Kind", "Mode"], 3).map((name) => ({ name, namespace: pick(NAMESPACES), values: some(["A", "B", "C", "D"], 12) })),
    classes: some(CLASSES, n * 3).map((name) => ({ name, namespace: pick(NAMESPACES), baseTypes: some(CLASSES, 2), isAbstract: int(3) === 0 })),
    structs: some(["Pos", "Vel", "Hp"], n).map((name) => ({ name, namespace: pick(NAMESPACES), baseTypes: some(IFACES, 1) })),
    exportedFunctions: some(["f", "g"], 2).map((name) => ({ name, module: "src/a", signature: `${name}()` })),
    tools: some(TOOLS, n).map((name) => ({ name, description: pick(["", "does it"]), inputSchemaKeys: some(["a", "moduleName"], 2) })),
    resources: some(["res1", "res2", "res3"], 3).map((name) => ({ name, uri: `strada://${name}`, description: pick(["", "a resource"]) })),
    prompts: some(["p1", "p2"], 2).map((name) => ({ name, description: pick(["", "a prompt"]) })),
    extractedAt: 1_700_000_000_000 + int(1000),
    sourcePath: pick(["/invented/core", "/invented/other"]),
    sourceOrigin: pick(["local", "git-clone", "cached", "unattributed"]),
    sourceLanguage: pick(["csharp", "csharp", "typescript"]),
    fileCount: int(400),
  };
}

/** The object the original's functions take. */
export function live(s: ReturnType<typeof snapshot>): any {
  return { ...s, baseClasses: new Map(Object.entries(s.baseClasses)), attributes: new Map(Object.entries(s.attributes)), extractedAt: new Date(s.extractedAt) };
}
