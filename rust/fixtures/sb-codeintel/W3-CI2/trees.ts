// Invented source trees of the three packages, and the steps run on them.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

let rand = random(Number(process.env.SB_SEED ?? 41));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]) => list[int(list.length)]!;
const some = <T>(n: number, make: (i: number) => T) => Array.from({ length: n }, (_, i) => make(i));

const NAMES = ["Health", "Move", "Spawn", "Score", "Audio", "Input", "Loot", "Zeta", "éclair", "Ωmega"] as const;
const NS = ["Strada.Core.ECS", "Strada.Core.DI", "Strada.Core.Patterns", "Strada.Core.Communication", "Strada.Core.Pooling", "Strada.Modules.Screen", "strada.lower", "Other"] as const;
const BASES = ["SystemBase", "JobSystemBase", "BurstSystemBase<T1>", "BurstSystem<T1, T2>", "SystemGroup", "Controller<TView>", "View", "Model", "Service", "Mediator<T>", "IComponent", "MonoBehaviour", "ModuleConfig", "Pooled"] as const;
const ATTRS = ["StradaSystem", "UpdatePhase", "AutoRegister", "Inject", "ExecuteBefore", "Serializable"] as const;

function type(i: number): string {
  const name = `${pick(NAMES)}${pick(["", "System", "Service", "View", "Config"])}${i}`;
  const generics = int(5) === 0 ? "<T1, T2>" : "";
  const attrs = int(4) === 0 ? `[${pick(ATTRS)}${int(2) === 0 ? "(1)" : ""}]\n` : "";
  switch (int(8)) {
    case 0: return `${attrs}public interface I${name}${generics} { void Run(); int Count(string a); bool Ready { get; } }`;
    case 1: return `public enum ${name}Kind { None, ${pick(NAMES)}, ${pick(NAMES)}2 = 4 }`;
    case 2: return `${attrs}public struct ${name}${generics} : ${pick(["IComponent", "IEquatable<T1>", "IDisposable"])} { public int Value; }`;
    default: {
      const base = int(4) === 0 ? "" : ` : ${pick(BASES)}${int(3) === 0 ? ", IDisposable" : ""}`;
      return `${attrs}public ${pick(["", "abstract ", "sealed ", "static "])}class ${name}${generics}${base} { public void Tick() {} }`;
    }
  }
}

function csharp(): string {
  const body = some(1 + int(4), type).join("\n");
  return int(6) === 0 ? body : `using System;\nnamespace ${pick(NS)}\n{\n${body}\n}\n`;
}

function csharpTree(dir: string, count: number): Record<string, string> {
  const files: Record<string, string> = {};
  some(count, (i) => (files[`${dir}/${pick(["Runtime", "Runtime/ECS", "Editor", "Tests", "Tools", "bin", "obj", "Samples", "."])}/F${i}.cs`.replace("/./", "/")] = csharp()));
  return files;
}

function mcpTree(dir: string, count: number): Record<string, string> {
  const files: Record<string, string> = {};
  some(count, (i) => {
    const folder = pick(["src/tools", "src/resources", "src/prompts", "src", "src/util", "dist", "src/node_modules/x"]);
    const stem = pick(["f", "tool", "resource", "prompt"]) + i + pick(["", "", "", ".test", ".spec"]);
    const parts = [
      int(2) === 0 ? `export class ${pick(NAMES)}Tool${i} {}` : "",
      int(2) === 0 ? `export interface ${pick(NAMES)}Options${i} { a: string }` : "",
      int(2) === 0 ? `export ${pick(["", "async "])}function run${i}(a: string, b = 1) {}` : "",
      int(3) > 0 ? `const def = { name: ${pick(['"unity_', "'strada_"])}${pick(NAMES)}${pick(['"', "'"])}, ${int(3) > 0 ? `description: "Does ${pick(NAMES)} work",` : ""} ${int(2) === 0 ? 'uri: "strada://thing",' : ""} };` : "",
      int(2) === 0 ? "const schema = { properties: { path: z.string(), depth: z.number(), deep: { a: 1 } } };" : "",
    ];
    files[`${dir}/${folder}/${stem}.ts`] = parts.join("\n");
  });
  return files;
}

const manifest = () => pick(['{"version":"1.2.3"}', '{"version":"2.0.0-beta.1"}', '{"name":"x"}', "{broken", '{"version":""}', '{"version":7}', "null", '{"version":"1.2.3"}']);

export function worlds(seed?: number) {
  if (seed !== undefined) rand = random(seed);
  const out: { name: string; files: Record<string, string>; steps: unknown[][] }[] = [];
  for (let w = 0; w < 14; w++) {
    const files: Record<string, string> = {
      ...csharpTree("core", 3 + int(w % 5 === 4 ? 40 : 10)),
      ...csharpTree("core2", 2 + int(4)),
      ...csharpTree("modules", 1 + int(8)),
      ...mcpTree("mcp", 3 + int(10)),
    };
    for (const dir of ["core", "core2", "modules", "mcp"]) {
      if (int(4) > 0) files[`${dir}/package.json`] = manifest();
      if (int(2) === 0) files[`${dir}/.githash`] = `  ${int(1e9).toString(16)}abc\n`;
    }
    if (w === 3) files["core/Runtime/Gone.cs"] = "->nowhere.cs";
    const steps: unknown[][] = [["prompt", null, null], ["schema", null]];
    let time = 1_000_000_000_000;
    const PATHS = { core: "$T/core", modules: "$T/modules", mcp: "$T/mcp" };
    const extracts: [string, string, string][] = [
      ["core", "core", "local"], ["modules", "modules", pick(["local", "git-clone"])], ["mcp", "mcp", pick(["local", "git-clone"])],
      ["core", "core2", pick(["git-clone", "cached"])], ["core", "core", "local"],
    ];
    for (const [pkg, dir, origin] of extracts) {
      if (int(8) === 0) continue;
      steps.push(["extract", pkg, dir, origin], ["stamp", (time += 1000)]);
      steps.push(["needs", pkg, pick([null, "1.2.3", "9"]), pick([null, "abc"]), pick([null, "zz"]), pick([null, `$T/${dir}`])]);
      steps.push(["store", pick([null, "projectA", "projectB"])]);
      steps.push(["needs", pkg, pick([null, "1.2.3", "9"]), pick([null, "abc"]), null, pick([null, `$T/${dir}`])]);
      steps.push(["latest", pkg, pick([null, `$T/${dir}`])], ["livePath", pkg]);
    }
    for (const pkg of ["core", "modules", "mcp"]) {
      steps.push(["meta", pkg], ["sourceMeta", pkg, `$T/${pkg}`]);
      for (const project of ["projectA", "projectB"]) steps.push(["project", pkg, project, pick([PATHS, {}, { core: "$T/core2" }, { core: "$T/none" }])]);
    }
    steps.push(["prompt", null, null], ["prompt", null, ["projectA", PATHS]], ["prompt", pick([2000, 3000, 500]), ["projectB", {}]], ["prompt", pick([100, 2500]), null]);
    steps.push(["schema", null], ["schema", ["projectA", pick([PATHS, {}])]], ["dump"]);
    steps.push(["prune", pick([1, 0, 5])], ["dump"], ["delete", "core", "$T/core"], ["livePath", "core"], ["latest", "core", null], ["dump"]);
    out.push({ name: `world ${w}`, files, steps });
  }
  return out;
}
