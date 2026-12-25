// Hand-written worlds for `world.ts`: unusual sources, manifests, stored rows and list lengths.
const hex = (text: string, ...tail: number[]) => `hex:${Buffer.concat([Buffer.from(text), Buffer.from(tail)]).toString("hex")}`;
const many = (n: number, make: (i: number) => string) => Array.from({ length: n }, (_, i) => make(i));

/** Extracts, stores and reads one package. */
const round = (pkg: string, dir: string, at: number, version: unknown = null): unknown[][] => [
  ["extract", pkg, dir, "local"], ["stamp", at], ["store", "projectA"], ["needs", pkg, version, null, null, `$T/${dir}`],
  ["needs", pkg, version, null, null, null], ["latest", pkg, null], ["latest", pkg, `$T/${dir}`], ["meta", pkg], ["sourceMeta", pkg, `$T/${dir}`],
];

const csharp: Record<string, string> = {
  "core/A.cs": `namespace Strada.One;
[Serializable, StradaSystem("a<b>")] public partial class Shared<T> : Base<Dictionary<string, List<int>>>, IFoo where T : class, new() { public string S = "}{"; }
public abstract class @event : global::System.Object { }
public class constructor : toString { [Inject] int a; }
public class __proto__ : __proto__<int> { }
[A][B(typeof(C<>))] public class __proto__ { }
[Obsolete] public class hasOwnProperty : __proto__ { }
`,
  "core/B.cs": `namespace Strada.One { [Other] public partial class Shared : Base { } namespace Inner { public class Deep : Base<int> { public class Deeper : Base<int, string> { } } } }
namespace \u{10400}.Deseret { class D { } }
namespace Strada . Two { public class Shared : Base<> { } public class Nul : Base<string?>[] { } }
class Outside : Base < int > { }
`,
  "core/C.cs": "\ufeffusing System;\r\nnamespace Üñí.Ｗide\r\n{\r\n\t// class Hidden : Base {}\r\n\t/* class Hidden2 */\r\n#if X\r\n\tpublic class Çağ<TÖ> : Ｂase { }\r\n#else\r\n\tpublic class Çağ : Other { }\r\n#endif\r\n\tpublic enum Kınd : byte { A = 1 << 2, B = A | 4, [Flag] C, D = 'x', }\r\n}",
  "core/D.cs": `public interface IOdd<in T, out U> : IDisposable, IFoo<T> { event Action Changed; int this[int i] { get; set; } T Get<X>(X x) where X : struct; static abstract int Z(); void IFoo.Run(); (int a, string b) Pair(); int P => 3; }
public record Rec(int A, string B) : BaseRec(A); public record struct Point(int X); public readonly ref struct Span2<T> : IBuf<T> { public T this[int i] => default; }
public delegate void Handler<T>(T value); public enum Empty { } public enum : int { } struct { } class { }
public static class Ext { public static void Do(this int x) => throw null; }
class Broken : Base<int { void M( { } `,
  "core/E.cs": hex("namespace Bytes { public class Caf", 0xe9) .concat(Buffer.from(" : Base { } public class Next : B").toString("hex"), "f09f98", Buffer.from(" { } }").toString("hex")),
  "core/F.cs": "",
  "core/G.cs": "   \r\n\t",
  "core/H.cs": 'class S { string a = $"{x} }} class No {{"; string b = @"c:\\"; string c = """class No2 { "raw" }"""; char d = \'"\'; char e = \'\\\'\'; } class After : Base<List<List<int>>> { }',
  "core/I.cs/J.cs": "class InFolder : Base { }",
  "core/.hidden/K.cs": "class Hidden { }",
  "core/.L.cs": "class Dot { }",
  "core/a/Tests/N.cs": "class InTests { }",
  "core/a/Tools/O.cs": "class DeepTools { }",
  "core/linked": "->a",
  "core/Q\u{1F600}.cs": "namespace Z { class Smile { } } namespace \uff21.Wide { class W { } } namespace Z { interface Again { void A(); void A(int b); } }",
};

const ts: Record<string, string> = {
  "mcp/src/tools/quotes.ts": `export class Quotes {}\nconst filename: "wrong" ; const x = { name: "it's", description: 'say "hi" now' , properties : { "a-b": 1, path : z.string(), url: "http://x" } };`,
  "mcp/src/toolbox.ts": "export abstract class No {}\nexport default class No2 {}\nexport class \u00a0Yes$1 extends B {}\nexport  class\nSplit {}\nexport class Été {} export class aÉ {}",
  "mcp/src/a.tool.ts": "class T { name = 'multi\nline'; description = \"\"; }\nexport interface IA<T> {} export interface\n\nIB {}",
  "mcp/src/fn.ts": "export function plain() {}\nexport async  function later (a: string, b = (1)) {}\nexport function generic<T>(a: T) {}\nexport function cb(f: (x: number) => void, y: 2) {}\nexport function* gen() {}\nexport function multi(\n  a: string,\n  b: number,\n): void {}\nexport function open(",
  "mcp/src/x/resources/r1.ts": "export const r = { uri: 'strada://\u{1F600}/é', name: \"r\u{1F600}\", };",
  "mcp/src/x/resource.d.ts": 'const a = { uri: "u", name: "n", description: "d1" }; const b = { name: "n2", description: "d2" };',
  "mcp/src/x/resource-nouri.ts": 'const a = { name: "n" };',
  "mcp/src/prompts.ts": 'const p = { description: `tick`, name: "p1" }; const q = { description = "assign" };',
  "mcp/src/prompt-tool-resource.ts": 'let name = "all"; let uri = "all://"; let description: "typed";  schema = { properties: {} , x: { properties: { k1: { inner: 1 }, k2: 2 } } }',
  "mcp/src/\u{10400}/s.ts": "export class S {}",
  "mcp/src/\uff21/t.ts": "export class T {}",
  "mcp/src/Tool/u.ts": 'const x = { name: "upper-folder" };',
  "mcp/src/b.ts.ts": "export class DoubleExtension {}",
  "mcp/src/.ts": "export class OnlyExtension {}",
  "mcp/src/v.test.ts": "export class Tested {}",
  "mcp/src/w.tsx": "export class Tsx {}",
  "mcp/src/dist/y.ts": "export class Dist {}",
  "mcp/src/bytes-tool.ts": hex('const x = { name: "caf', 0xe9, 0x22) + Buffer.from(', description: "ok" };').toString("hex"),
  "mcp/lib/z.ts": "export class Lib {}",
  "mcp/src/empty-tool.ts": "",
  "mcp/src/bom-tool.ts": '\ufeffname: "bom"',
};

const VERSIONS: [string, unknown][] = [
  ['\ufeff{"version":"1.0"}', "1.0"], ['{"version":true}', true], ['{"version":["3.1"]}', "3.1"], ['{"version":[["x"]]}', null], ['{"version":[]}', null], ['{"version":[1,2]}', null],
  ['{"version":{}}', null], ['{"version":{"a":1}}', null], ['{"version":1.50}', 1.5], ['{"version":1e21}', 1e21], ['{"version":-0}', null], ['{"version":3}', 3], ['{"version":" "}', " "],
  ['{"version":"a","version":"b"}', "b"], ['{"version":"\\ud800x"}', "x"], ['"text"', null], ["[1]", null], ['{"version":"1.0",}', null], ['{"version":"l\u00edne\\n2"}', "l\u00edne\n2"], ['{"Version":"9"}', null],
  ['{"__proto__":{"version":"9"}}', "9"], [' {"version":"0"} ', "0"], ["", null], ['{"version":[null]}', null], ['{"version":"v\u0000"}', null], ['{"version":"v\\u0000z"}', "v\u0000z"],
  ["->nowhere.json", null], [hex('{"version":"1.', 0xff, 0x22, 0x7d), "1.\ufffd"],
];

const HASHES = ["", "\n\n", "\u00a0abc\ufeff\n", "a\nb\n", hex("abc", 0xff, 0x0a), "0".repeat(400)];

const INSERT = `INSERT OR REPLACE INTO framework_snapshots VALUES (?, 'n', NULL, NULL, ?, ?, ?, ?, 'csharp', ?, 1)`;
const row = (pkg: string, json: unknown, at: number, path = "/p", origin = "git-clone", files: unknown = 7) => ["sql", INSERT, [pkg, typeof json === "string" ? json : JSON.stringify(json), at, path, origin, files]];

const cls = (name: string, namespace = "N", isAbstract = false, baseTypes: string[] = []) => ({ name, namespace, baseTypes, isAbstract });
const lists = (n: number) => ({
  namespaces: many(n, (i) => `Ns.${i}`),
  classes: [...many(n, (i) => cls(`Abs${i}`, "A", true)), ...many(n, (i) => cls(`One${i}`, "Same")), ...many(n, (i) => cls(`Each${i}`, `Ns${i}`, false, i % 2 ? ["Base<T>", "IX"] : []))],
  interfaces: many(n, (i) => ({ name: `I${i}`, namespace: "N", methods: many(i % 3, (k) => `M${k}`) })),
  enums: many(n, (i) => ({ name: `E${i}`, namespace: "N", values: many(i % 10, (k) => `V${k}`) })),
  structs: many(n, (i) => ({ name: `S${i}`, namespace: "", baseTypes: [] })),
  tools: many(n, (i) => ({ name: `${["strada_create_", "strada_scaffold", "Strada_create_", "x\nstrada_create_"][i % 4]}${i}`, description: "d", inputSchemaKeys: [] })),
  resources: many(n % 7, (i) => ({ name: `r${i}`, uri: "u", description: "\u{1F600}" })),
  prompts: many(n % 5, (i) => ({ name: `p${i}`, description: "" })),
});
const SORTED = ["", "_a", "-a", "a-b", "ab", "aB", "Ab", "AB", "a.b", "a b", "\u00e4", "z", "Z", "\u0130", "\u0131", "i", "I", "10", "9", "\u4e2d", "\u3042", "\u00df", "ss", "\u0041\u030a", "\u00c5", "\u{1F600}", "$", "`", "\t", "\u200b", "\u00ad", "a\u0000", "co-op", "coop", "\u0107", "ch", "\ufb01", "fi"];

const worlds = [
  { name: "odd C#", files: csharp, steps: [...round("core", "core", 1000), ...round("modules", "core", 2000), ["prompt", null, null], ["schema", null], ["dump"]] },
  { name: "odd TypeScript", files: ts, steps: [...round("mcp", "mcp", 1000), ["prompt", null, null], ["dump"]] },
  ...VERSIONS.map(([manifest, version], i) => ({
    name: `manifest ${i}`, files: { "core/A.cs": "class A {}", "core/package.json": manifest, ...(i % 2 ? { "core/.githash": HASHES[i % HASHES.length]! } : {}) },
    steps: [...round("core", "core", 1000, version), ["prompt", null, ["projectA", { core: "$T/core" }]], ["dump"]],
  })),
  { name: "a manifest that is a folder", files: { "core/package.json/x": "", "core/A.cs": "class A {}" }, steps: round("core", "core", 1) },
  { name: "sources that are not folders", files: { file: "x", "real/A.cs": "class A {}", link: "->real", loop: "->loop" }, steps: [["extract", "core", "file", "local"], ["extract", "core", "link", "local"], ["extract", "core", "loop", "local"], ["extract", "mcp", "none/x", "local"], ["extract", "mcp", "file/x", "local"], ["extract", "core", "real/../real/", "local"]] },
  ...[3, 4, 9, 20, 21, 31, 41, 61].map((n) => ({
    name: `lists of ${n}`, files: {}, steps: [
      row("core", lists(n), 1), row("modules", { ...lists(n), version: "2" }, 2), row("mcp", lists(n), 3), ["prompt", 1e9, null], ["prompt", 6000, null], ["prompt", 1, null],
      row("mcp", lists(n), 3, "/p", "local"), ["prompt", null, null], ["prompt", null, ["projectA", { mcp: "/p" }]], ["prompt", null, ["(unattributed)", {}]]],
  })),
  { name: "the exact cap", files: {}, steps: [row("core", { namespaces: many(4, (i) => `\u{1F600}${i}`) }, 1), ...many(12, (i) => String(i)).map((_, i) => ["prompt", 105 + i, null])] },
  { name: "order of namespaces", files: {}, steps: [row("core", { classes: SORTED.map((n, i) => cls(`C${i}`, n)), namespaces: SORTED }, 1), ["prompt", 1e9, null], ["schema", null]] },
  { name: "schema names", files: {}, steps: [
    row("core", { namespaces: ["A.10", "b.2", "x.__proto__", "I\u0130.\u0130X", "\u0391\u03a3", "Foo.", "", "Foo.Bar", "z.BAR", "constructor", "a.\u{10400}"], classes: [cls("BurstSystemX", "", true), cls("SystemBase"), cls("MySystemBase", "", true), cls("SystemBase<T>", "", true), cls("BurstSystem<T>"), cls("Xburst<", "", true), cls("Controller<A>B<C>"), cls("Controller<A\n>"), cls("View<>"), cls("Model")], interfaces: [{ name: "icomponent", namespace: "", methods: [] }, { name: "IComponent", namespace: "", methods: [] }] }, 1), ["schema", null],
    row("core", { classes: [cls("SystemBase"), cls("Unknown")], namespaces: [] }, 2), ["schema", null], ["schema", ["p", { core: "/p" }]], ["schema", ["p", { core: "/q" }]], ["schema", ["p", {}]]] },
  { name: "stored text that does not read", files: {}, steps: ["", "{", "null", "[]", "5", '"abc"', "true", "{}", '{"version":7,"gitHash":[1]}', '{"namespaces":null,"baseClasses":null,"version":null}', "undefined", '{"a":1}x', "\ufeff{}", "{'a':1}", '{"a":\n\n tru}', "[1,2,", '{"version":"\\x"}'].flatMap((json, i) => [row("core", json, 100 + i), ["latest", "core", null], ["prompt", null, null], ["schema", null], ["project", "core", "p", {}], ["project", "core", "p", { core: "/p" }]]) },
  { name: "bindings and pointers", files: { "a/A.cs": "class A {}", "b/B.cs": "class B {}" }, steps: [
    ["extract", "core", "a", "local"], ["stamp", 10], ["store", "(unattributed)"], ["project", "core", "p", { core: "$T/a" }], ["store", "p"], ["project", "core", "(unattributed)", { core: "$T/a" }], ["project", "core", "", { core: "" }],
    ["extract", "core", "b", "git-clone"], ["stamp", 11], ["store", null], ["store", "p"], ["project", "core", "p", { core: "$T/a" }], ["latest", "core", null], ["latest", "core", ""], ["livePath", "core"], ["dump"],
    ["delete", "core", "$T/a"], ["livePath", "core"], ["meta", "core"], ["dump"], ["delete", "core", "$T/b"], ["delete", "core", "$T/b"], ["dump"],
    ["extract", "core", "a", "local"], ["stamp", 0], ["store", ""], ["needs", "core", null, null, null, "$T/a"], ["needs", "core", "1", "2", "3", "$T/a"], ["stamp", 5], ["store", "p"], ["prune", 1.5], ["dump"], ["prune", 1], ["prune", -1], ["prune", 0], ["dump"], ["livePath", "core"], ["latest", "core", null]] },
  { name: "rows the store did not write", files: { "a/A.cs": "class A {}" }, steps: [
    ["extract", "core", "a", "local"], ["stamp", 10], ["store", "p"], ["sql", "UPDATE framework_source_metadata SET last_sync_at = NULL", []], ["needs", "core", null, null, null, "$T/a"], ["sourceMeta", "core", "$T/a"],
    ["sql", "UPDATE framework_metadata SET last_content_hash = NULL, last_version = 5, last_git_hash = ''", []], ["needs", "core", "5", null, null, null], ["needs", "core", 5, null, null, null], ["needs", "core", "5", "x", null, null], ["needs", "core", "5", null, "h", null], ["needs", "core", null, "x", "", null], ["meta", "core"],
    ["sql", "UPDATE framework_live_source SET source_path = ''", []], ["livePath", "core"], ["latest", "core", null], ["delete", "core", ""], ["livePath", "core"], ["latest", "core", null],
    ["sql", "UPDATE framework_snapshots SET source_origin = 'elsewhere', source_language = '', extracted_at = 2.5", []], ["latest", "core", null], ["prompt", null, null], ["project", "core", "none", {}],
    ["sql", "UPDATE framework_project_source SET source_origin = 'odd'", []], ["project", "core", "p", { core: "$T/a" }], ["prompt", null, ["p", { core: "$T/a" }]], ["dump"]] },
  ...([["object", { version: { a: 1 } }], ["number", { version: 1.5 }], ["five", 5], ["null", null], ["list", []], ["text", "\"x\""]] as [string, any][]).map(([name, json]) => ({
    name: `stored JSON: ${name}`, files: {}, steps: [row("core", json?.version ? { packageName: "P", namespaces: ["N"], ...json } : json, 5, "/p", "local"), ["latest", "core", null], ["prompt", null, null], ["schema", null]],
  })),
  { name: "a store that is closed", files: { "a/A.cs": "class A {}" }, steps: [["extract", "core", "a", "local"], ["stamp", 10], ["store", "p"], ["close"], ["store", "p"], ["latest", "core", null], ["latest", "core", "/x"], ["project", "core", "p", {}], ["livePath", "core"], ["meta", "core"], ["sourceMeta", "core", "/x"], ["needs", "core", null, null, null, null], ["prune", 1], ["delete", "core", "$T/a"], ["prompt", null, null], ["schema", null], ["close"]] },
  { name: "databases that do not open", files: { file: "x", garbage: "x".repeat(5000), empty: "", "folder/x": "", link: "->folder" }, steps: ["file/k.db", "garbage", "empty", "folder", "new/deep/k.db", "link/k.db", "folder/../folder/k2.db"].map((p) => ["open", `$T/${p}`]) },
];

(globalThis as any).checkWorlds = worlds;
await import("./world.js");
