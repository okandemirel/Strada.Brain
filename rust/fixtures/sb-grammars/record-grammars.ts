// Records the trees `src/vault/symbol-extractor/tree-sitter-loader.ts` gives: of invented C# and
// TypeScript, whole, broken and huge, of those it gives up on for want of memory, and of every
// TypeScript and C# file of the repository. Also what the two grammars hold and the character
// classes their scanners call.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-grammars/record-grammars.ts \
//     rust/fixtures/sb-grammars/grammars.json
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  loadLanguageParser,
  type TreeSitterLang,
  withParsedTree,
} from "../../../src/vault/symbol-extractor/tree-sitter-loader.js";
import { wasmCtype } from "../../crates/sb-grammars/scripts/wasm-ctype.mjs";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const require = createRequire(import.meta.url);
const record = recorder("sb-grammars/trees");
const rand = random(Number(process.env.SB_SEED ?? 20261223));
const below = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[below(items.length)]!;
const sha = (text: string): string => createHash("sha256").update(text).digest("hex");
const LANGS = ["csharp", "typescript"] as const;

type Parts = [string, number][];
const expand = (parts: Parts): string => parts.map(([text, times]) => text.repeat(times)).join("");

// A process of `parseAlone`: one parse, printed.
if (process.env.SB_ALONE !== undefined) {
  const [lang, parts] = JSON.parse(process.env.SB_ALONE) as [TreeSitterLang, Parts];
  const outcome = await tree(lang, expand(parts), 0).then(
    (ok) => ({ ok }),
    (error: Error) => ({ err: { name: error.name, message: error.message } }),
  );
  process.stdout.write(JSON.stringify(outcome));
  process.exit(0);
}

// ── what was recorded with ───────────────────────────────────────────────────
record.case("packages", "packages", [], () =>
  Object.fromEntries(
    ["web-tree-sitter", "tree-sitter-c-sharp", "tree-sitter-typescript"].map((name) => {
      const entry = require.resolve(name === "web-tree-sitter" ? name : `${name}/package.json`);
      return [name, JSON.parse(readFileSync(join(dirname(entry), "package.json"), "utf8")).version];
    }),
  ),
);

// ── the grammars themselves ──────────────────────────────────────────────────
for (const lang of LANGS) {
  const parser = await loadLanguageParser(lang);
  const language = parser.language!;
  record.case(`language ${lang}`, "language", [lang], () => ({
    abi: language.abiVersion,
    states: language.stateCount,
    kinds: Array.from({ length: language.nodeTypeCount }, (_, id) => [
      language.nodeTypeForId(id),
      language.nodeTypeIsNamed(id),
      language.nodeTypeIsVisible(id),
    ]),
    fields: Array.from({ length: language.fieldCount }, (_, i) => language.fieldNameForId(i + 1)),
  }));
  parser.delete();
}
for (const [name, ranges] of Object.entries(wasmCtype())) {
  record.case(`ctype ${name}`, "ctype", [name], () => ranges);
}

// ── trees ────────────────────────────────────────────────────────────────────
/** One line a node, in preorder; the replay writes the same from the native tree. */
async function tree(lang: TreeSitterLang, source: string, keep: number) {
  return withParsedTree(lang, source, (root) => {
    const hash = createHash("sha256");
    const lines: string[] = [];
    let batch = "";
    let nodes = 0;
    let depth = 0;
    const cursor = root!.walk();
    for (;;) {
      const node = cursor.currentNode;
      const flags =
        (cursor.nodeIsNamed ? 1 : 0) |
        (cursor.nodeIsMissing ? 2 : 0) |
        (node.isExtra ? 4 : 0) |
        (node.isError ? 8 : 0) |
        (node.hasError ? 16 : 0);
      const start = cursor.startPosition;
      const end = cursor.endPosition;
      const line =
        `${depth} ${cursor.currentFieldName ?? "-"} ${cursor.nodeTypeId} ${JSON.stringify(cursor.nodeType)} ${flags} ` +
        `${cursor.startIndex} ${cursor.endIndex} ${start.row}:${start.column} ${end.row}:${end.column}`;
      nodes += 1;
      batch += `${line}\n`;
      if (batch.length > 1 << 16) {
        hash.update(batch);
        batch = "";
      }
      if (nodes <= keep) lines.push(line);
      if (cursor.gotoFirstChild()) {
        depth += 1;
        continue;
      }
      while (!cursor.gotoNextSibling()) {
        if (!cursor.gotoParent()) {
          cursor.delete();
          hash.update(batch);
          return {
            nodes,
            hasError: root!.hasError,
            sha256: hash.digest("hex"),
            ...(nodes <= keep ? { lines } : {}),
          };
        }
        depth -= 1;
      }
    }
  });
}

/** An input as `[[text, times], ...]`, so that a huge one takes a line of the fixture. */
let count = 0;
async function parse(lang: TreeSitterLang, name: string, parts: string | Parts, keep = 0) {
  const list: Parts = typeof parts === "string" ? [[parts, 1]] : parts;
  const source = expand(list);
  count += 1;
  await record.caseAsync(`${count} ${lang} ${name}`, "parse", [lang, list], () => tree(lang, source, keep));
}
const byHand = async (lang: TreeSitterLang, sources: string[]) => {
  for (const source of sources) await parse(lang, "by hand", source, 150);
};

// Invented: a beekeeping game.
const CSHARP = [
  "using System;\nusing System.Collections.Generic;\nusing static System.Math;\nusing Grid = Apiary.Core.HexGrid;\n",
  "namespace Apiary.Hive { public sealed class Frame : IFrame, IDisposable { public void Dispose() { } } }",
  "namespace Apiary.Hive;\n\n/// <summary>A comb.</summary>\npublic partial struct Comb<T> where T : struct, ICell { public T[] Cells; }",
  "public record Bee(string Name, int Age = 0) : Insect(Name);\npublic record struct Drone(int Id);\n",
  "public enum Season : byte { Spring = 1, Summer, Autumn = Spring << 2, Winter }\n",
  "public interface IForager { event System.Action<int> Returned; int Range { get; init; } ref readonly int Peek(); }",
  'class A { void M() { var s = $"nectar {count,8:F2} of {{max}} {(full ? "yes" : "no")}"; } }',
  'class A { string P = @"C:\\hive\\""quoted""\n second line"; string Q = $@"{Name}\\{{x}}"; string R = @$"{Name}"; }',
  'class A { string J = """\n    { "bees": 1 }\n    """; string K = $$"""\n    { "bees": {{Count}} }\n    """; string E = ""; string F = $""; }',
  'class A { string N = $"outer {$"inner {$@"deep {x}"} "} "; string U = "utf8"u8.ToString(); char C = \'\\u0041\'; }',
  "class A {\n#if UNITY_EDITOR && !DEBUG\n  int x;\n#elif WEB\n  int y;\n#else\n  int z;\n#endif\n#region r\n#pragma warning disable 0649\n#endregion\n}",
  "class A { [Inject] private readonly IHiveService _hive; [Header(\"Tuning\"), Range(0, 10)] public float Smoke = 1.5f; }",
  "class A { public static A operator +(A l, A r) => l; public static implicit operator int(A a) => 0; public int this[int i] { get => i; set { } } ~A() { } }",
  "class A { async Task<List<int>> M<TKey>(params TKey[] keys) { await foreach (var k in Read()) { yield return k; } return keys?.Length ?? 0; } }",
  "class A { object M(object o) => o switch { int n when n > 3 => n, Bee { Age: > 2, Name: var name } => name, [1, .., var last] => last, not null => o, _ => null }; }",
  "class A { void M() { var q = from b in bees where b.Age > 1 orderby b.Name descending group b by b.Age into g select new { g.Key, N = g.Count() }; } }",
  "class A { void M() { (int x, var y) = (1, 2); using var f = Open(); lock (gate) checked { x++; } unsafe { fixed (byte* p = data) { *p = 0; } } goto done; done: ; } }",
  "class A { void M() { Func<int, int> f = static x => x * x; var g = delegate(int i) { return i; }; int Local(ref int v) => v++; try { } catch (Exception e) when (e is not null) { throw; } finally { } } }",
  "public class Hive : MonoBehaviour\n{\n    [SerializeField] private int _frames = 10;\n\n    private void Awake()\n    {\n        GetComponent<Renderer>().enabled = _frames > 0;\n    }\n}\n",
  "global using Apiary;\nfile static class Extensions { public static int Twice(this int x) => x * 2; }\nvar x = 1;\nConsole.WriteLine(x.Twice());\n",
  "class A { required int? X { get; set; } = default!; List<int> L = [1, 2, ..rest]; A() : base() { } A(int x) : this() { } }",
  "// only a comment\n/* and a block */\n",
  "/// <summary>\n/// Smokes the hive.\n/// </summary>\npublic void Smoke(string reason = \"a,b<c\", int n = 0) { }",
];
const TYPESCRIPT = [
  'import { Hive, type Frame as F } from "./hive.js";\nimport * as path from \'node:path\';\nimport def, { named } from "x";\nexport * from "./comb.js";\n',
  "export abstract class Keeper<T extends Bee = Drone> implements Forager { #smoke = 0; private readonly frames?: T[]; static { init(); } abstract walk(): void; }",
  "export interface Forager { range: number; fly(to: Point): Promise<void>; readonly [key: string]: unknown; new (x: number): Forager }",
  "export async function* harvest(this: Hive, ...rest: number[]): AsyncGenerator<string> { for await (const r of rest) yield* r?.toString() ?? ''; }",
  "type Keys<T> = { [K in keyof T]-?: T[K] extends infer U ? U : never };\ntype Path = `frame/${number}/${'a' | 'b'}`;\nconst x = y as const satisfies Z;\n",
  "const re = /a[/]b\\/c/gi; const div = a / b / c; let t = `x ${y ? `z ${w}` : '}'} $ { \\` `;\n",
  "enum Season { Spring = 1, Summer }\ndeclare module 'm' { export const v: unique symbol; }\nnamespace N.M { export let a!: number }\n",
  "@Injectable()\nclass A { @Input() name: string; constructor(@Inject(T) private t: T) {} get v() { return this.t!; } set v(x) {} }",
  "a\n(b)\nc\n[d]\ne\n`f`\ng\n++h\ni\n--j\nk\n!l\nm\n!= n\no\nin p\nq\ninstanceof r\ns\ninstanceoft\nu\nindex\n",
  "const a = b ? .5 : c?.d ?? e?.[0]; function f(x?: number, y ?: string, z? , w?) {} let q = r ?\n.3 : 1\n",
  "<!-- html comment\nlet a = 1\n--> closing\nlet b = 2\n",
  "const el = <div a={1}>text {x} &amp;</div>;\nexport const v = <T,>(x: T) => x;\nconst c = <Type>value;\n",
  "label: for (;;) { switch (x) { case 1: break label; default: continue; } }\nif (a) b(); else if (c) { d(); } else e()\n",
  "function f(a: string): void\nfunction f(a: number): void\nfunction f(a: any) {}\nclass A { m(): void\n  m(x?: number) {} }\n",
  "let o = { a, b: 1, [c]: 2, ...d, get e() { return 1 }, async *f() {} };\nlet { a: g = 2, ...h } = o;\n",
  "export default class {}\nexport = x;\nimport y = require('y');\nexport as namespace Z;\n",
];
await byHand("csharp", CSHARP);
await byHand("typescript", TYPESCRIPT);

// Text that is not a program.
const ODD = [
  "", " ", "\n\n\n", "\uFEFF", "\uFEFFclass A { }\n", "class A {\r\n    int x;\r\n}\r\n", "class A {\r int x;\r}",
  "class A { int x; }\0 class B { }", "\0", "class A { string s = \"\0\"; }", "\u0001\u0002\u007f\u0085\u00a0",
  "class 蜂 { int héllo = 1; string 𠀀 = \"🐝\"; }", "class A { int a𠀀b; }", "class A { } // 🐝 \ud800 \udfff",
  "class A { int a\ud800b; }", "class A { string s = \"\udc00\"; }", "\ud83d", "let \udc1d = 1;",
  "class A {", "class A { void M() {", "}}}}", "((((((((", "class", "namespace", "namespace X", '"', "'", "`", "/*", "//",
  'class A { string s = "unterminated', 'class A { string s = @"unterminated\n\n', 'class A { string s = """\n raw',
  'class A { string s = $"{', 'class A { string s = $"a {b', 'class A { string s = $$"""\n {{ a }', 'class A { char c = \'',
  'class A { string s = """"""; }', 'class A { string s = """a""""; }', "#if\n", "#if X\nclass A {", "#endif\n#else\n",
  "<<<<<<< HEAD\nint a;\n=======\nint b;\n>>>>>>> other\n", "{\"json\": [1, 2, null]}", "# Markdown\n\n- item\n",
  "def f(x):\n    return x\n", "@@@ $$$ ### ^^^ ~~~ \\\\\\", "class A { void M() { x = a < b > (c); y = (T)-1; z = a ? [1] : b?[1]; } }",
];
for (const source of ODD) {
  await parse("csharp", "odd", source, 150);
  await parse("typescript", "odd", source, 150);
}

// Every class the scanners ask about, at the places they ask: before an inserted semicolon, a
// ternary and a raw or interpolated string, and after `in` and `instanceof`.
const POINTS = [
  0x09, 0x0b, 0x0c, 0x1c, 0x20, 0x85, 0xa0, 0xaa, 0xb5, 0xe9, 0x2b0, 0x345, 0x660, 0x1680, 0x180e, 0x2000, 0x2007, 0x200b,
  0x2028, 0x2029, 0x202f, 0x205f, 0x2160, 0x3000, 0x3041, 0x4e00, 0xfeff, 0xff10, 0xff21, 0x1d400, 0x20000, 0xe0041,
];
for (const point of POINTS) {
  const c = String.fromCodePoint(point);
  const hex = point.toString(16);
  for (const [at, source] of [
    ["asi", `let a = 1${c}\nlet b = 2\n`],
    ["asi after newline", `let a = b\n${c}(c)\n`],
    ["in", `a\nin${c}b\n`],
    ["instanceof", `a\ninstanceof${c}B\n`],
    ["brace", `type F = ({a}${c}: {a: number}) => void\nlet x = {y: 1\n}${c}\n`],
    ["ternary", `let a = b ?${c}.5 : 1; let d = e ?${c}: f\n`],
    ["jsx", `<a>\n${c}\n</a>\n`],
    ["html", `${c}<!-- x\nlet a\n`],
  ]) {
    await parse("typescript", `U+${hex} ${at}`, source!);
  }
  await parse("csharp", `U+${hex} raw`, `class A { string s =${c}"""\n x\n """; }`);
  await parse("csharp", `U+${hex} interpolated`, `class A { string s =${c}$"a {b${c}} c"; }`);
}

// The lexer is fed 5119 units at a time: what straddles the end of a chunk.
for (const [lang, prefix, suffix] of [
  ["csharp", "class A { int ", "; }"],
  ["typescript", "let ", " = 1;"],
] as const) {
  for (let at = 5115; at <= 5122; at++) {
    for (const [what, text] of [
      ["astral identifier", "a𠀀b"],
      ["astral pair", "𝐚𝐛"],
      ["crlf", "a\r\nb"],
      ["word", "while_long_identifier"],
    ] as const) {
      await parse(lang, `chunk ${what} at ${at}`, [[prefix, 1], [" ", at - prefix.length - 1], [text, 1], [suffix, 1]]);
    }
  }
  await parse(lang, "chunk astral string", [[prefix, 1], ['x = "', 1], ["🐝", 8000], ['"', 1], [suffix, 1]]);
  await parse(lang, "chunk astral comment", [["/*", 1], ["🐝𠀀", 6000], ["*/ ", 1], [prefix, 1], ["x", 1], [suffix, 1]]);
  for (const lead of [0, 1]) {
    await parse(lang, `astral identifiers ${lead}`, [[" ", lead], [`${prefix}𝐚𝐛𝐜𝐝𝐞𝐟${suffix}\n`, 900]]);
  }
}

// Huge, whole and broken.
const UNIT = `
    /// <summary>Frame.</summary>
    public sealed class Frame
    {
        private int _cells = 100;
        public string Describe(int n) { return $"frame {n}: {_cells} cells"; }
        public void Fill(float amount) { if (amount > 0f) { _cells -= (int)amount; } }
    }
`;
const TS_UNIT = `
/** Frame. */
export class Frame {
  private cells = 100
  describe(n: number): string { return \`frame \${n}: \${this.cells}\` }
  fill(amount: number) { if (amount > 0) { this.cells -= amount | 0 } }
}
`;
await parse("csharp", "huge file", [["namespace Apiary {", 1], [UNIT, 3000], ["}", 1]]);
await parse("csharp", "huge truncated", [["namespace Apiary {", 1], [UNIT, 1500], ["public class { void (", 1]]);
await parse("csharp", "huge unclosed", [["class A { void M() {", 600], [UNIT, 200]]);
await parse("csharp", "huge missing braces", [["namespace Apiary {", 1], [UNIT.replace("    }\n", "\n"), 800]]);
await parse("csharp", "huge line", [["class A { int x = 1", 1], [" + 1", 100_000], ["; }", 1]]);
await parse("csharp", "huge string", [['class A { string s = "', 1], ["x", 1_000_000], ['"; }', 1]]);
await parse("csharp", "huge interpolated", [['class A { string s = $"', 1], ["{a}{{", 40_000], ['"; }', 1]]);
await parse("csharp", "huge garbage", [["}{)( ;;= class <> \"q ", 4000]]);
await parse("csharp", "huge commas", [["class A { int[] a = {", 1], ["1,", 60_000], ["}; }", 1]]);
await parse("csharp", "deep namespaces", [["namespace A{", 6000], ["}", 6000]]);
await parse("csharp", "deep parentheses", [["class A { int x = ", 1], ["(", 20_000], ["1", 1], [")", 20_000], ["; }", 1]]);
await parse("csharp", "deep unclosed", [["class A { void M() { x = ", 1], ["f(", 20_000]]);
// The scanner cannot keep more than 255 open interpolations.
for (const depth of [1, 2, 50, 254, 255, 256, 257, 300, 600]) {
  await parse("csharp", `interpolation depth ${depth}`, [["class A { string s = ", 1], ['$"{', depth], ["x", 1], ['}"', depth], ["; }", 1]]);
  await parse("csharp", `raw interpolation depth ${depth}`, [['class A { string s = ', 1], ['$$"""\n{{', depth], ["x", 1]]);
}
// Counts the scanner keeps in a byte.
for (const n of [3, 4, 127, 128, 254, 255, 256, 257, 259, 512, 515]) {
  await parse("csharp", `raw quotes ${n}`, [["class A { string s = ", 1], ['"', n], ["\n x\n ", 1], ['"', n], ["; }", 1]]);
  await parse("csharp", `dollars ${n}`, [["class A { string s = ", 1], ["$", n], ['"""\n', 1], ["{", n], ["x", 1], ["}", n], ['\n"""; }', 1]]);
  await parse("csharp", `interpolated quotes ${n}`, [["class A { string s = $", 1], ['"', n], ["{x}", 1], ['"', n], ["; }", 1]]);
}
await parse("typescript", "huge file", [[TS_UNIT, 3000]]);
await parse("typescript", "huge truncated", [[TS_UNIT, 1500], ["export class { (", 1]]);
await parse("typescript", "huge unclosed", [["if (a) { f(`${", 600], [TS_UNIT, 200]]);
await parse("typescript", "huge line", [["let x = 1", 1], [" + 1", 100_000]]);
await parse("typescript", "huge string", [['let s = "', 1], ["x", 1_000_000], ['"', 1]]);
await parse("typescript", "huge template", [["let s = `", 1], ["${a} $ ", 30_000], ["`", 1]]);
await parse("typescript", "huge garbage", [["}{)( ;;= class <> `q ", 4000]]);
await parse("typescript", "no semicolons", [["a = b\n(c)\n[d]\n", 10_000]]);
await parse("typescript", "deep arrays", [["let a = ", 1], ["[", 20_000], ["]", 20_000]]);
await parse("typescript", "deep unclosed", [["f(", 20_000]]);

// Broken at random: programs cut, spliced and sprinkled.
const SPLINTERS = [
  "{", "}", "(", ")", "[", "]", "<", ">", ";", ",", ".", ":", "?", "=", "=>", '"', "'", "`", "$", '$"', '@"', '"""', "{{", "}}",
  "/*", "*/", "//", "\n", "\r\n", " ", "\t", "\\", "#", "#if X", "#endif", "class ", "if", "else", "new ", "in", "is ", "as ",
  "await ", "yield ", "where ", "ref ", "?.", "??", "::", "...", "..", "&&", "++", "--", "<!--", "-->", "🐝", "𠀀", "é", "\u00a0", "\u2028",
  "\u3000", "\ud800", "\udc00", "\0", "\uFEFF", "0x", "1.5e+", "@", "~", "${", "record ", "namespace ", "operator ",
];
function mutate(source: string, other: string): string {
  let text = source;
  for (let edits = 1 + below(6); edits > 0; edits--) {
    const at = below(text.length + 1);
    const span = 1 + below(20);
    switch (below(6)) {
      case 0: text = text.slice(0, at) + pick(SPLINTERS) + text.slice(at); break;
      case 1: text = text.slice(0, at) + text.slice(at + span); break;
      case 2: text = text.slice(0, at) + text.slice(at, at + span) + text.slice(at); break;
      case 3: text = text.slice(0, at) + pick(SPLINTERS) + text.slice(at + 1); break;
      case 4: text = text.slice(0, at) + other.slice(below(other.length), below(other.length) + 60) + text.slice(at); break;
      default: text = below(2) ? text.slice(0, at) : text.slice(at);
    }
  }
  return text;
}
for (const [lang, programs, times] of [["csharp", CSHARP, 900], ["typescript", TYPESCRIPT, 500]] as const) {
  for (let i = 0; i < times; i++) {
    const source = below(8) === 0 ? mutate(pick(programs) + pick(programs), pick(programs)) : mutate(pick(programs), pick(programs));
    await parse(lang, "mutated", source);
  }
  for (let i = 0; i < 100; i++) {
    const source = Array.from({ length: 1 + below(60) }, () => pick(SPLINTERS)).join("");
    await parse(lang, "splinters", source);
  }
}

// Chunk ends past the first.
for (const [lang, prefix, suffix] of [
  ["csharp", "class A { int ", "; }"],
  ["typescript", "let ", " = 1;"],
] as const) {
  for (const chunk of [2, 3]) {
    for (let at = chunk * 5119 - 2; at <= chunk * 5119 + 1; at++) {
      for (const [what, text] of [["astral identifier", "a𠀀b"], ["astral pair", "𝐚𝐛"]] as const) {
        await parse(lang, `chunk ${what} at ${at}`, [[prefix, 1], [" ", at - prefix.length - 1], [text, 1], [suffix, 1]]);
      }
    }
  }
}

// The parse table: for every state, where each symbol leads and which may come next.
// The parse table has a column for each symbol and none for an alias, so an alias of the last
// large state reads whatever lies after the table: those cells are not recorded.
function pastTheTable(lang: TreeSitterLang): [number, number] {
  const [name, src] = lang === "csharp" ? ["tree-sitter-c-sharp", "src"] : ["tree-sitter-typescript", "typescript/src"];
  const source = readFileSync(join(dirname(require.resolve(`${name}/package.json`)), src, "parser.c"), "utf8");
  const count = (name: string): number => Number(new RegExp(`^#define ${name} (\\d+)$`, "m").exec(source)![1]);
  return [count("LARGE_STATE_COUNT") - 1, count("SYMBOL_COUNT")];
}

for (const lang of LANGS) {
  const parser = await loadLanguageParser(lang);
  const language = parser.language!;
  const [lastLarge, columns] = pastTheTable(lang);
  record.case(`transitions ${lang}`, "transitions", [lang], () => {
    const hash = createHash("sha256");
    for (let state = 0; state < language.stateCount; state++) {
      let line = `${state}:`;
      for (let symbol = 0; symbol < language.nodeTypeCount; symbol++) {
        line += state === lastLarge && symbol >= columns ? " -" : ` ${language.nextState(state, symbol)}`;
      }
      line += " |";
      const next = language.lookaheadIterator(state)!;
      // The iterator yields names; the id beside each is what is compared.
      for (const _ of next) line += ` ${next.currentTypeId}`;
      next.delete();
      hash.update(`${line}\n`);
    }
    return { sha256: hash.digest("hex") };
  });
  parser.delete();
}

// What needs more memory than the WebAssembly heap has, and what only just does not. An abort
// leaves that heap unusable for large inputs, so each is parsed by a process of its own.
async function parseAlone(lang: TreeSitterLang, name: string, parts: Parts) {
  count += 1;
  await record.caseAsync(`${count} ${lang} ${name}`, "parse", [lang, parts], () => {
    const out = execFileSync(process.execPath, [...process.execArgv, fileURLToPath(import.meta.url)], {
      env: { ...process.env, SB_ALONE: JSON.stringify([lang, parts]) },
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    });
    const outcome = JSON.parse(out) as { ok?: unknown; err?: { name: string; message: string } };
    if (outcome.err) throw Object.assign(new Error(outcome.err.message), { name: outcome.err.name });
    return outcome.ok;
  });
}
// Parsed: about 0.7 GiB of the 2.
await parseAlone("csharp", "generics left open, odd end", [["a<", 3000], ["a", 1]]);
// Parsed: about 1.8 GiB.
await parseAlone("csharp", "generics left open", [["a<", 12_500]]);
// Parsed, though the port counts 2.3 GiB for it: what holds native pointers is larger here.
await parseAlone("csharp", "tuples left open, 2 MiB", [["(a,", 699_050], ["(a", 1]]);
// Refused.
for (const pairs of [15_000, 25_000, 1_048_576]) {
  await parseAlone("csharp", "too many generics left open", [["a<", pairs]]);
}
await parseAlone("csharp", "too many element starts", [["<a ", 10_000]]);
await parseAlone("typescript", "too many generics left open", [["a<b,c<", 8_000]]);
await parseAlone("typescript", "too many type arguments left open", [["a<a,", 12_000]]);
// The next parse of the port, after a refused one.
await parse("csharp", "after a refused one", "class A { void M() { x = a < b; } }", 150);

// The repository's own TypeScript; `.tsx` files too, which the original parses with this grammar.
// The C# files it tracks are invented test projects.
const files = execFileSync("git", ["ls-files", "-z", "--", "*.ts", "*.tsx", "*.cs", ":!rust"], { encoding: "utf8", maxBuffer: 1 << 26 })
  .split("\0")
  .filter(Boolean);
for (const path of files) {
  const source = readFileSync(path, "utf8");
  const lang = path.endsWith(".cs") ? "csharp" : "typescript";
  await record.caseAsync(`file ${path}`, "file", [path, sha(source)], () => tree(lang, source, 0));
}

record.write();
