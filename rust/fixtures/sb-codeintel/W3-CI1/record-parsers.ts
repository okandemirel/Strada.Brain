// Records the parsers, the readers of C# source, the quality analyzer of one file and the three
// symbol extractors. Deep inputs are written as their parts.
import { declaresCsTest, isVendorPath, stripCsComments } from "../../../../src/agents/autonomy/csharp-source.js";
import { analyzeFile, formatQualityReport } from "../../../../src/intelligence/code-quality.js";
import { flattenTypes, getDependencies, getInjectedDependencies, parseDeep } from "../../../../src/intelligence/csharp-deep-parser.js";
import { parseCSharpFile, stripGenericArgs } from "../../../../src/intelligence/csharp-parser.js";
import { tokenize } from "../../../../src/intelligence/csharp-tokenizer.js";
import { getExtractorFor } from "../../../../src/vault/symbol-extractor/index.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { csharp, int, markdown, seed, typescript } from "./gen.js";

const record = recorder("sb-codeintel/W3-CI1/parsers");

/** `[before, open, n, after, close]` stands for before + open×n + after + close×n. */
type Deep = [string, string, number, string, string];
const expand = (d: Deep): string => d[0] + d[1].repeat(d[2]) + d[3] + d[4].repeat(d[2]);

/** The left-out members of the regex parser's result are not part of the port. */
const fileInfo = (content: string, path: string) => {
  const { usings: _u, fields: _f, ...kept } = parseCSharpFile(content, path);
  return kept;
};
const analyze = (content: string, path: string) => analyzeFile(content, path);
const extract = (lang: "csharp" | "typescript" | "markdown", path: string, content: string) =>
  getExtractorFor(lang)!.extract({ path, content, lang });

const hand = [
  "", "\n", "class A { }", "class A : , B {}", "class A : <T>, B {}", "class A : IFoo,\n{",
  "public class A { public A(I x) {} }", "public class A { public A(I x, int y) {} }",
  "public class A { public A(Iß x, IFoo y, iBar z) {} }", "class A<T, U> : Base<T>, IThing where T : class {",
  "public readonly partial struct S : IComponent { public string Name; public List<int> Items; }",
  "[Test]\npublic void T() {}", "[Timeout(1000), Test]", "// [Test]", 'var s = "[Test]";', "[TestCase(new[] { 1 })]",
  "[Category(\"x\"), NUnit.Framework.TestAttribute]", "retry:// TODO\nx", 'string sep = "//"; // c',
  "a /* b", '$"{ $"{ 1 }" }"', "@$\"{x}\"\"\"", "'", "\"\\", "using A;\nusing static B.C;\nusing D = E.F;\nnamespace N;\nclass C {}",
  "class A { void M() { catch (Exception e) {} } int x = 37; const int K = 99; }",
  "enum E : byte { A = 1 << 2, B, [X] C }", "interface I<T> { event Action E; T Get(); int P { get; } { } }",
  "class K { [Inject] private IBus? _bus; [Inject] List<IFoo> x; K(IBus a, ILogger<K> b, Ix c, int d) {} }",
  "class A { [Foo(\"😀\", a😀b)] void M() {} }", "class A { List<😀> x; a<b c; (int) y; (int, int) z; }",
  "class A { ref int M(ref int a, out readonly Foo b) => a; ref ref x; }",
  "class GameModuleConfig : ModuleConfig { void R() {" + " AddSystem<X>();".repeat(12) + " } }",
  "class Big {" + " void M(int a, int b, int c, int d, int e, int f) {\n" + "x();\n".repeat(60) + "}".repeat(1) +
    Array.from({ length: 25 }, (_, i) => ` int f${i}; void g${i}() {}`).join("") + " Big(A a,B b,C c,D d,E e,F f,G g){} }",
  "interface IFat {" + Array.from({ length: 12 }, (_, i) => ` void M${i}();`).join("") + " }",
  "class lower : A, B, C, D {} class FooService {} class BarService : IBar {} class S : SystemBase {}",
  "struct C : IComponent { string a; object b; Action c; Func<int> d; Array e; int f; }",
];
// Constructors at the start of a line, which is where the regex parser finds them.
const ctor = (parameters: string) => `public class A : B\n{\n    public A(${parameters})\n    {\n    }\n}\n`;
for (const p of ["", "I x", "I x, int y", "int y, I x", "I", "IFoo a, Ilogger b, ILogger<A> c, I_ d, I2 e, Iß f, Ié g", "IFoo a,, IBar b", "IFoo a = null, ref IBar b",
  "Dictionary<IKey, IValue> map", "I\u00a0x", "IFoo\n\ta,\n\tIBar\u2028b", "I😀 x", "IFoo[] a, I? b", "Foo(IBar) x", "Ix a"]) {
  hand.push(ctor(p));
}
const inputs = [...hand, ...Array.from({ length: seed === 1 ? 260 : 1500 }, csharp)];
const slim = seed !== 1;

for (const [i, content] of inputs.entries()) {
  const n = `${i}`;
  if (i % 3 === 0) record.case(`tokens-${n}`, "tokenize", content, () => tokenize(content));
  record.case(`deep-${n}`, "parseDeep", content, () => parseDeep(content, "a/B.cs"));
  record.case(`regex-${n}`, "parseCSharpFile", content, () => fileInfo(content, "a/B.cs"));
  record.case(`strip-${n}`, "strip", [content, i % 2 === 0], () => stripCsComments(content, { blankStrings: i % 2 === 0 }));
  record.case(`test-${n}`, "declaresCsTest", content, () => declaresCsTest(content));
  if (slim || i % 2 === 0 || i < hand.length) {
    record.case(`quality-${n}`, "analyzeFile", content, () => analyze(content, "a/B.cs"));
  }
  if (i % 5 === 0 || i < hand.length) {
    record.case(`query-${n}`, "query", content, () => {
      const types = flattenTypes(parseDeep(content, "q"));
      return types.map((t) => [t.name, t.kind === "class" || t.kind === "struct" ? [getDependencies(t), getInjectedDependencies(t)] : null]);
    });
  }
  await record.caseAsync(`cs-${n}`, "extract", ["csharp", "A/B.cs", content], () => extract("csharp", "A/B.cs", content));
}

const cs = [
  "namespace N.M { /// <summary>d</summary>\n// x\n/// more\npublic class C<T> : B<T>, IC { public C(int a = 1) {} public void S(string s = \"a,b\", int n = 0) { x.Y(); Z<int>(); (a)(); new Q().R(); }\n public void S(params int[] v) {} void S<T,U>(this T t, ref  List<int , string> l, in (int a, int b) p, scoped ref int q) {} } }",
  "namespace F;\nstruct S { void M() { } }\ninterface I { int P(); }\nrecord R(int a);\nenum E { A }\nclass O { class Inner { void H() {} } }",
  "using System;\nusing static A.B;\nusing C = D.E;\nglobal using F;\nclass A {}",
  "class A { void M([Attr(\"x\")] out int[,] a, params string?[]? b, int /* c */ d) { f(g(h())); base.M(); } }",
  "x".repeat(5110) + '"😀"; class A { string s = "' + "a".repeat(5000) + '😀"; void 😀M() {} }',
  "class A { string s = \"" + "a".repeat(5119 - 22) + "😀\"; void M() { N(); } }",
  "a<".repeat(30),
];
for (const [i, content] of cs.entries()) {
  await record.caseAsync(`cs-hand-${i}`, "extract", ["csharp", "A/B.cs", content], () => extract("csharp", "A/B.cs", content));
  record.case(`deep-hand-cs-${i}`, "parseDeep", content, () => parseDeep(content, "a/B.cs"));
}
for (let i = 0; i < (seed === 1 ? 120 : 700); i += 1) {
  const content = typescript();
  await record.caseAsync(`ts-${i}`, "extract", ["typescript", "s/a.ts", content], () => extract("typescript", "s/a.ts", content));
}
for (let i = 0; i < (seed === 1 ? 100 : 700); i += 1) {
  const content = markdown();
  const path = i % 3 === 0 ? "n.md" : "d/e/n.md";
  await record.caseAsync(`md-${i}`, "extract", ["markdown", path, content], () => extract("markdown", path, content));
}

for (const path of ["Assets/Plugins/x.cs", "a\\Assets\\plugins\\x.cs", "assets/Packages/a.cs", "Assets/Library/a.cs", "Packages/a.cs",
  "packages/a.cs", "x/Library/PackageCache/y.cs", "Library/a.cs", "MyPackages/a.cs", "Assets/a.cs", "", "p/aſſets/Plugins/a", "x/ASSETS/PLUGINS/y"]) {
  record.case(`vendor-${path}`, "isVendorPath", path, () => isVendorPath(path));
}
for (const t of ["A<B>", "A<B<C>>", "<>", "a<<>", ">>", "<a", "A<B>,C<D>?"]) {
  record.case(`generic-${t}`, "stripGenericArgs", t, () => stripGenericArgs(t));
}

// Sizes: the limit is in code units.
for (const [label, spec] of [["at", ["", "a", 1024 * 1024, "", ""]], ["over", ["", "a", 1024 * 1024 + 1, "", ""]], ["astral", ["", "😀", 524289, "", ""]]] as [string, Deep][]) {
  record.case(`size-${label}`, "size", spec, () => {
    const content = expand(spec);
    const ast = parseDeep(content, "big.cs");
    const info = fileInfo(content, "big.cs");
    return [ast.notParsed ?? null, info.classes.length];
  });
  record.case(`size-analyze-${label}`, "analyzeBig", spec, () => analyze(expand(spec), "big.cs").score);
}

// Deep inputs, far from where the stack ends on either side.
const deep: [string, Deep, number[]][] = [
  ["classes", ["", "class A{", 0, "", "}"], [1, 500, 1500, 20000, 100000]],
  ["structs", ["", "struct A{", 0, "", "}"], [500, 1500, 20000]],
  ["namespaces", ["", "namespace N{", 0, "class A{}", "}"], [500, 2000, 30000]],
  ["interfaces", ["", "interface I{", 0, "", "}"], [500, 20000]],
  ["refs", ["class A{ void M(", "ref ", 0, "int x){} }", ""], [500, 4000, 40000]],
  ["tuples", ["class A{ ", "(", 0, "int x; }", ""], [500, 3000, 40000]],
  ["pairs", ["class A{ ", "(", 0, "int x; }", ", int)"], [500, 3000, 40000]],
  // Different recursions on the one stack, and the members of a nested namespace spread on it.
  ["class-struct", ["", "class A{struct B{", 0, "", "}}"], [500, 2200]],
  ["namespace-class", ["namespace N{".repeat(2000), "class A{", 0, "", ""], [300, 2300]],
  ["spread", ["namespace N{namespace M{", "enum a ", 0, "", ""], [60000, 140000]],
  ["spread-deep", ["namespace N{".repeat(1500), "enum a ", 0, "", ""], [30000, 100000]],
  ["generics", ["class A{ ", "L<", 0, "int", ">"], [500, 2000]],
  ["braces", ["class A{ void M() ", "{", 0, "", "}"], [500, 100000]],
];
for (const [label, spec, sizes] of deep) {
  for (const n of sizes) {
    const at: Deep = [spec[0], spec[1], n, spec[3], spec[4]];
    record.case(`depth-${label}-${n}`, "depth", at, () => {
      const types = flattenTypes(parseDeep(expand(at), "d.cs"));
      return types.length;
    });
    record.case(`depth-analyze-${label}-${n}`, "depthAnalyze", at, () => {
      const report = analyze(expand(at), "d.cs");
      return [report.score, report.issues.length, report.metrics.classCount];
    });
  }
}
for (const n of [100, 2000, 20000]) {
  const at: Deep = ["", '$"{', n, "1", '}"'];
  record.case(`depth-strip-${n}`, "depthStrip", at, () => stripCsComments(expand(at)).length);
  record.case(`depth-test-${n}`, "depthTest", at, () => declaresCsTest(expand(at)));
}
for (const n of [100, 1500, 20000]) {
  const at: Deep = ["class O{}\n", "{", n, "class I{}", "}"];
  await record.caseAsync(`depth-cs-${n}`, "depthExtract", ["csharp", at], async () => (await extract("csharp", "d.cs", expand(at))).symbols.length);
  const ts: Deep = ["", "f(", n, "1", ")"];
  await record.caseAsync(`depth-ts-${n}`, "depthExtract", ["typescript", ts], async () => (await extract("typescript", "d.ts", expand(ts))).edges.length);
}

// The report as text, from reports made of parts.
const text = () => `t${int(1000)}`;
for (let i = 0; i < 40; i += 1) {
  const issue = () => ({ severity: ["error", "warning", "info"][int(3)]!, category: "naming", rule: "r", message: text(), filePath: text(), line: int(99),
    ...(int(2) === 0 ? { suggestion: int(4) === 0 ? "" : text() } : {}) });
  const report = {
    overallScore: int(4) === 0 ? null : int(101),
    fileReports: [],
    summary: {
      totalFiles: int(50), totalIssues: 0, errorCount: int(9), warningCount: int(9), infoCount: int(9),
      categoryBreakdown: Object.fromEntries(["naming", "complexity", "architecture"].slice(0, int(4)).map((c) => [c, int(9)])),
      worstFiles: Array.from({ length: int(3) }, () => ({ filePath: text(), score: int(101) })),
      skippedFiles: Array.from({ length: int(3) === 0 ? 11 + int(3) : int(3) }, () => ({ filePath: text(), reason: text() })),
    },
    topIssues: Array.from({ length: int(14) }, issue),
  };
  record.case(`format-${i}`, "format", report, () => formatQualityReport(report as never));
}
record.write();
