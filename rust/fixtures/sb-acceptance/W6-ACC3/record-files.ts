// Records the originals of acceptance-files and acceptance-constructs at their public surface:
// the pure readers and renderers, and the calls that change a project's tree, each with the whole
// tree before and after. Every input is invented. SB_SEED draws held-out inputs.
import { createHash } from "node:crypto";
import { chmodSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { constructsNamedBy } from "../../../../src/campaign/acceptance-constructs.js";
import * as A from "../../../../src/campaign/acceptance-files.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const heldOut = process.env.SB_SEED !== undefined;
const record = recorder("sb-acceptance/W6-ACC3 (files)");
const rand = random(Number(process.env.SB_SEED ?? 8301));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const many = <T>(most: number, make: () => T): T[] => Array.from({ length: int(most + 1) }, make);
const maybe = <T>(value: () => T, odds = 2): T | undefined => (int(odds) === 0 ? value() : undefined);
const present = <T extends object>(o: T): T => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined)) as T;
const plain = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
let n = 0;
const call = (op: string, input: unknown[], run: () => unknown) => record.case(`${op}-${n++}`, op, input, () => plain(run()));

// ---- C# soup --------------------------------------------------------------------------------------
const bits = [
  "a", "b", "x", "Lit", "Foo", "Game", "Strada", "Core", "Höhe", "Fırın", "𝒳y", "İ", "_", "_x", "var", "dynamic", "nint", "int", "bool", "string", "new", "return", "if", "else", "switch", "enum", "class", "struct", "record", "delegate", "where", "from", "join", "let", "into", "select", "in", "is", "not", "and", "or", "case", "out", "static", "async", "await", "yield", "break", "catch", "typeof", "nameof", "default", "null", "true", "namespace", "global", "this", "when", "with",
  "toString", "constructor", "valueOf", "__proto__", "hasOwnProperty", "ToString", "Equals", "Range", "Empty", "Boot", "Frames", "Until", "Driver", "Service", "TapScreen", "TapViewport", "Press", "Drag", "BootSeconds",
  "(", "(", ")", ")", "{", "{", "}", "}", "[", "]", "<", "<", ">", ">", ";", ";", ",", ",", ".", ".", "=", "=>", "=>", "::", "?.", "?", "??", "??=", ":", "==", "!=", "<=", ">=", "&&", "||", "<<", ">>", "->", "++", "--", "+", "-", "*", "/", "%", "&", "|", "^", "!", "~", "@", "$", "#", "\\",
  "\"", "\"", "'", "\"s\"", "'c'", "'\\''", "\"a\\\"b\"", "$\"", "@\"", "$@\"", "@$\"", "\"\"", "\"\"\"", "{{", "}}", ":F2", "//", "/*", "*/", "@class", "@var", "@Strada", "\\u0041", "\\u0073", "\\U0001D4B3", "\\U00110000", "\\uD800", "\\u00AD", "\\u12", "\u00ad", "\u200b", "\u200d", "\ufeff", "\u00a0", "\u2028", "\u2029", "\u0085", "\ud83d", "\udca1", "😀", "\u180e", "\u3000",
  "1", "2.5", "1e-5", "1E+3", "0x1F", "0b10", "3f", "7UL", "１", "1_000", ".5", "#if X", "#endif", "#else", "  #region r",
];
const gaps = ["", " ", " ", " ", "\n", "\t", "\r\n", "\r"];
const soup = (most: number) => many(most, () => pick(bits) + pick(gaps)).join("");
const names = ["a", "x", "Lit", "hull", "Höhe", "𝒳y", "Vector2", "Is", "Assert", "Time", "Corner", "Shapes", "var", "nint", "@class", "toString", "constructor", "__proto__", "valueOf"];
const roots = ["global::Game.IShapes", "Service<global::Game.IShapes>()", "global::Strada.Core.Sync.EntityView", "global::Strada.Modules.Screens.Stack.Current", "Driver"];
const expr = (d = 0): string =>
  d > 2
    ? pick([...names, "1", "2.5", "1e-5", "\"s\"", "'c'", "true", "null", "default", "int.MaxValue", "global::System.Int32.MinValue", "global::UnityEngine.Mathf.PI", "Mathf.PI"])
    : pick([
        () => pick(names), () => `${pick(roots)}.${pick(names)}`, () => `${expr(d + 1)} ${pick(["+", "-", "*", "/", "==", "!=", "<", ">", "<=", "&&", "||", "??", "<<", "&", "|", "^", "%", ">="])} ${expr(d + 1)}`,
        () => `(${expr(d + 1)})`, () => `${pick(["!", "~", "-", "+", "- -"])}${expr(d + 1)}`, () => `(${pick(["int", "global::System.Int64", "float[]", "double?", "List<int>"])})${pick(["", " "])}${expr(d + 1)}`,
        () => `typeof(${pick(roots)}).${pick(["GetFields()", "GetInterfaces()", "Name", "GetMethods().Length", "IsAssignableFrom(x)"])}`, () => `${expr(d + 1)}.${pick(["GetType()", "GetProperties()", "Count(c => c.Dry)", "Length"])}`,
        () => `nameof(${pick(names)})`, () => `"a b".Length`, () => `$"v {${expr(d + 1)}:F2} {{x}}"`, () => `@"line ""q"" \\ end"`, () => `new[] { ${expr(d + 1)}, ${expr(d + 1)} }`, () => `${expr(d + 1)} ? ${expr(d + 1)} : ${expr(d + 1)}`,
        () => `${pick(names)}(${expr(d + 1)})`, () => `1e${pick(["-", "+", ""])}${int(9)} ${pick(["+", "-"])} ${expr(d + 1)}`, () => `Service<global::Game.Modules.Harbor.IRepo<global::Game.Ship>>().Count`,
      ])();
const statement = (): string =>
  pick([
    () => `var ${pick(names)} = ${expr()};`, () => `${pick(["int", "global::Game.Hull", "PlaythroughView", "List<int>", "int?", "int[]", "nint"])} ${pick(names)} = ${expr()};`,
    () => `global::NUnit.Framework.${pick(["Assert", "CollectionAssert", "StringAssert", "Assert"])}.${pick(["That", "AreEqual", "IsTrue", "Fail", "Throws", "Multiple", "Contains", "Greater", "toString", "constructor", "__proto__", "valueOf", "Custom", "IsInstanceOf<global::Game.X<int>>"])}(${many(3, () => expr()).join(", ")});`,
    () => `yield return ${pick(["Frames(2)", "Boot()", "Until(() => Driver.IsSessionActive, timeoutSeconds: 5f)", "TapViewport(0.5f, 0.5f)", "StartSessionForSetup(1)", "Press(\"space\")", "null"])};`,
    () => `${pick(["TapScreen(p)", "Frames(1)", "Drag(a, b)", "x.Frames(1)", "Seconds (2)"])};`, () => `foreach (var ${pick(names)} in ${expr()}) { }`, () => `if (${expr()} is ${pick(["global::Game.C", "Corner"])} ${pick(names)}) { }`,
    () => `var (${pick(names)}, ${pick(names)}) = ${expr()};`, () => `bool ${pick(names)}<${pick(["T", "U"])}>(T t, int ${pick(names)}) => ${expr()};`, () => `var q = from c in ${expr()} where c.Dry select c.Load;`,
    () => `enum E { ${pick(names)}, ${pick(names)} = 2 }`, () => `var k = ${expr()} switch { global::Game.S.A => "a", _ => "b" };`, () => `${pick(names)}.TryGet(out var ${pick(names)});`, () => `F((${pick(names)}, int ${pick(names)}) => 1);`,
    () => `// ${soup(4).replace(/[\r\n]/g, " ")}`, () => `/* ${soup(5)} */`, () => pick(["Assert.Pass();", "try { } catch { }", "#if X", "#endif", "global::System.IO.File.Delete(\"a\");", "new Process();", "global::System.Diagnostics.Process.Start(\"x\");", "[Ignore(\"x\")]", "yield break;", "Service<global::Game.D>().Act ();", "var d = Service<global::Strada.Core.Play.IPlaythroughDriver>();", "typeof(global::Game.X).GetMethods().First().Invoke(null, null);", "global::UnityEngine.Application.Quit();", "global::UnityEditor.X.Y();", "LogAssert.ignoreFailingMessages = true;", "var s = \"[strada-acceptance:no-boot] x\";", "int observed = 1;", "yield return StartSession(1);", "Assume.That(1);", "Warn.If(true);", "throw new global::NUnit.Framework.IgnoreException(\"l\");"]),
    () => soup(8),
  ])();
const body = () => many(6, statement).join(pick(["\n", "\n", " ", "\r\n", "\u2028"]));
const fixedSources = [
  "", "\"", "'", "@\"", "$\"", "$\"{", "$\"{a:", "$\"{a:F2", "/*", "//", "'ab\n", "\"ab\n", "$@\"{{}}\"", "$\"}\"", "$\"{(a ? b : c)}\"", "$\"{x::y}\"", "$\"{new[] { 1 }}\"", "$\"{$\"{$\"{Foo}\"}\"}\"", "a\\", "\"a\\", "var 𝒳 = 1; 𝒳 = 2; 😀", "int? a; b ? c : d;", "x is Point(1, 2)", "List<int> y = new List<int>();", "A<B<C>> d;", "toString x = 1; (toString)", "(a, constructor) => a", "var (a, b) = (1, 2);", "enum E { X, Y = 1, Z }", "F(name: 1) { M = 2, N: 3 }", "#if A\nFoo\n#endif\n  # if B\n",
];
const sources = [...(heldOut ? [] : fixedSources), ...Array.from({ length: 220 }, () => (int(2) ? soup(30) : body()))];
for (const s of sources) {
  const opts = present({ allowed: maybe(() => [...A.ACCEPTANCE_HARNESS_MEMBERS]), varAllowed: maybe(() => true), calls: maybe(() => ["ToString", "Range", "Lit", "Foo"]) });
  call("unrooted", [s, opts], () => A.unrootedNames(s, opts));
}

// ---- rows, checks, lint, render -------------------------------------------------------------------
const texts = ["The hull floods.", "Coyote time is 0.14–0.22 s.", "Speed \"max\" is 5\\s\nline two Assert.Pass(); line three", "a\r\n\r\nb\rc\u0085d\u2029e  ", "bidi \u202e x \u2066y\u2069 \u0001 \t tail \t", "Höhe 𝒳 😀 \ud83d alone \udca1", "", "   ", "\n"];
const numbers = [0, -0, 1, 2, 0.1, 0.14, 0.22, 4.5, 1e21, 1e-7, -3, NaN, Infinity, -Infinity, 100];
const bounds = () =>
  int(2)
    ? { kind: "exact", value: pick(numbers), tolerance: pick(numbers) }
    : present({ kind: "range", lo: maybe(() => pick(numbers)), hi: maybe(() => pick(numbers)), loExclusive: maybe(() => int(2) === 0), hiExclusive: maybe(() => int(2) === 0) });
const rids = ["req-007-a1b2c3d4e5f6", "req-010-abcdef000001", "req-010-abcdef000002", "req-1-AB", "REQ-12-0F", "odd row", "req-007-", "𝒳", "req-1234-" + "f".repeat(40)];
const row = () => {
  const start = pick([0, 10, 10, 300]);
  return present({ rid: pick(rids), text: pick(texts), kind: pick(["rule", "constant", "range", "input", "flow"]), bounds: maybe(bounds), span: { start, end: start + 5 } });
};
const checkFor = (rid: string, numeric: boolean) => {
  const observe = () => pick([() => expr(), () => `${expr()} // ${pick(["seconds", "a) b", ""])}`, () => `${expr()}\n    .Value /* raw */`, () => "Count(\"a//b\")", () => `  \n  ${expr()}\n\n`, () => soup(10), () => ` ${expr()};`, () => `${expr()}, ${expr()}`])();
  return present({
    rid: int(9) ? rid : pick(rids),
    setup: maybe(() => pick([body(), "", "  \n ", "int Is = 3;", "\t\tif (x)\n\t\t{\n\t\t}\n"]), 3),
    act: maybe(body, numeric ? 12 : 3),
    observe: maybe(observe, numeric ? 1 : 12),
    body: maybe(body, numeric ? 12 : 1),
  });
};
const asRow = (r: ReturnType<typeof row>) => ({ encoded: r.text, section: "s", line: 1, source: "extracted", ownership: [], status: "open", checks: [], gddSha256: "f".repeat(64), gddRevision: 1, ...r }) as never;
const isNumeric = (r: ReturnType<typeof row>) => (r.kind === "constant" || r.kind === "range") && r.bounds !== undefined;
for (let i = 0; i < 260; i++) {
  const r = row();
  const c = checkFor(r.rid, isNumeric(r));
  call("lint", [r, c], () => A.lintAcceptanceBody(asRow(r), c));
  call("facts", [r, c], () => ({ asserts: A.systemAssertsRow(asRow(r)), sha: A.checkBodySha(c), constructs: constructsNamedBy(c) }));
}
const milestones = ["m1", "m5-tb1", "m5_tb1", "M5", "m3", "3m", "", "--", "Höhe", "a b", "m1\u2028x\u0085y", "m\"q\\", "x\t\u0001y"];
for (let i = 0; i < 220; i++) {
  const mid = pick(milestones);
  const tests = many(3, () => {
    const r = row();
    if (int(4)) r.rid = `req-0${int(30)}-${"abcdef012345".slice(0, 6 + int(6))}`;
    const numeric = isNumeric(r);
    const c = int(3) ? present({ rid: r.rid, observe: numeric ? pick([expr(), `${expr()} // c`, "a\n.b // t", "x /* y */"]) : undefined, setup: maybe(body, 4), act: numeric ? undefined : maybe(body, 4), body: numeric ? undefined : body() }) : checkFor(r.rid, numeric);
    return { row: r, check: c };
  });
  call("render", [mid, tests], () => A.renderAcceptanceFile(mid, tests.map((t) => ({ row: asRow(t.row), check: t.check }))));
}
for (const mid of [...milestones, ...many(20, () => soup(3))]) call("ident", [mid], () => [A.acceptanceIdent(mid), A.acceptanceFilePath(mid), A.acceptanceGuid(mid)]);
for (const m of ["[strada-acceptance:no-scene] x", "a [strada-acceptance:no-boot]\n[strada-acceptance:no-driver]", "[strada-acceptance:no-service]", "[strada-acceptance:no-input-route] y", "[strada-acceptance:made-up]", "[strada-acceptance:x] [strada-acceptance:no-boot]", "Expected: True", "", "\ud83d[strada-acceptance:no-boot]"]) call("fault", [m], () => A.harnessFaultOf(m));
for (let i = 0; i < 20; i++) {
  const refs = many(5, () => pick(["Strada.Core", "Game.A", "Höhe", "a\"b\\c", "\ud83d", "x\ny", "😀"]));
  call("asmdef", [refs], () => A.renderAcceptanceAsmdef(refs));
}
if (!heldOut) {
  call("constants", [], () => [A.ACCEPTANCE_ASSEMBLY_NAME, A.ACCEPTANCE_ASMDEF_PATH, A.ACCEPTANCE_FIXTURE_PATH, A.ACCEPTANCE_TEST_TIMEOUT_MS, A.MAX_ACCEPTANCE_BODY_LINES, A.HARNESS_FAULT_CODES, A.ACCEPTANCE_HARNESS_MEMBERS, A.ACCEPTANCE_FIXTURE_SOURCE]);
  for (const route of [undefined, "input-system", "event-system", "none"]) {
    const injection = route === undefined ? undefined : { route, inputSystemPackage: true, ugui: false, detail: `detail of ${route} with $& {input}` };
    call("doc", [injection ?? null], () => A.harnessApiDoc(injection as never));
  }
}
const deep = (d: number) => `${'$"{'.repeat(d)}x${'}"'.repeat(d)}`;
call("unrooted", [deep(40), {}], () => A.unrootedNames(deep(40)));

// ---- project trees --------------------------------------------------------------------------------
type Step = Record<string, unknown> & { op: string };
const FIXTURE = A.ACCEPTANCE_FIXTURE_SOURCE;
const DIR = "Assets/StradaAcceptance";
const manifest = () => pick([
  JSON.stringify({ dependencies: { "com.strada.core": "file:x" } }), JSON.stringify({ dependencies: { "com.strada.core": "1", "com.unity.inputsystem": "1", "com.unity.ugui": "2" } }), JSON.stringify({ dependencies: { "com.unity.inputsystem": "1" } }), JSON.stringify({ dependencies: { "com.unity.ugui": "1" } }), "\ufeff" + JSON.stringify({ dependencies: { "com.strada.core": "1" } }), "{", "null", "[]", JSON.stringify({ dependencies: null }), JSON.stringify({ dependencies: ["com.strada.core"] }), JSON.stringify({ dependencies: {} }),
]);
const settings = () => pick(["activeInputHandler: 0", "PlayerSettings:\n  activeInputHandler: 1\n", "  activeInputHandler: 2  \n", "  activeInputHandler: 7\n", "x: 1\n", "\n\n  activeInputHandler:\n 1\n", "activeInputHandler: 1 # c"]);
const asmdefText = () => {
  if (int(12) === 0) return pick(["{", "", "[]", "3", "\"s\"", "true", "{\"name\": 3}", "{\"name\": \"  \"}", "\ufeff{\"name\":\"Game.Bom\"}"]);
  return JSON.stringify(present({
    name: pick(["Game.A", "Game.B", "Game.B", " Game.C ", "Strada.Core", "Strada.Core.Editor", "Strada.Coreish", "Strada.Acceptance", "Game.Tests", "Game.test.X", "Game.Editor", "Höhe.Game", "𝒳", "\ud83dx", "game.a"]),
    references: maybe(() => pick([[], ["Strada.Core"], ["UnityEditor.TestRunner"], ["GUID:27619889b8ba8c24980f49ee34dbb44a"], "x", [1, "UnityEngine.TestRunner"]])),
    includePlatforms: maybe(() => pick([[], ["Editor"], ["Android"], ["Android", "Editor"]]), 3), excludePlatforms: maybe(() => pick([[], ["Editor"], ["iOS"]]), 4),
    defineConstraints: maybe(() => pick([[], ["UNITY_INCLUDE_TESTS"], ["X"]]), 5), precompiledReferences: maybe(() => pick([["NUnit.Framework.DLL"], ["a.dll"], ["İ.dll"]]), 5), optionalUnityReferences: maybe(() => ["TestAssemblies"], 8),
  }));
};
const csTexts = [
  "namespace Strada.Acceptance.M1 { public class A { } }", "namespace Strada.Acceptance;\nclass X {}", "// namespace Strada.Acceptance\nnamespace Game { }", "[Fixture(TestName = \"Strada.Acceptance.M1.X\")] public class N { }", "// \"Strada.Acceptance.M1\"\nclass M { }", "class M { string s = @\"\"\"Strada . Acceptance .\"; }", "namespace @Strada.@Acceptance.M1 { }", "namespace Str\\u0061da.Acceptance { }", "namespace Stra\u00adda.Acceptance { }", "namespace Strada\u200b.Acc\u200deptance { }", "namespace Strada { namespace Acceptance { } }", "namespace Strada { class Q { } }\nnamespace Acceptance { }", "namespace Strada\u00adGame { }",
  "public class var { }", "namespace Strada { public struct d\u00adynamic { } }", "namespace G { public record \\u006Eint(int V); }", "namespace G { public class Variant { int var = 0; } }", "namespace G.N { public delegate nint Allocate(int s); public delegate dynamic Peek<T>(T k); }", "namespace G { public class K { class var { } public struct nint { } public delegate void dynamic(); } }", "namespace G.K;\npublic class S { public record nuint(int W); }", "public delegate nint var<T>(T v);", "namespace Strada;\npublic class K { }\npublic struct nint { }", "namespace Strada { public class K { class E { } } public class var { } }",
  "#if UNITY_EDITOR\npublic class K : E {\n#else\npublic class K : M {\n#endif\n  void F() { }\n}\npublic struct nint { }", "namespace Strada {\n#if NEVER\n  class H {\n#endif\n  public class var { }\n#if NEVER\n  }\n#endif\n}", "namespace G { class A { } } } class B { class dynamic { } }", "namespace Strada . Kilns { class S { } public class var { } }", "namespace Fırın { public struct nint { } }", "namespace G {\n class K {\n#if X\n int h;\n#elif Y\n#endif\n class var { }\n }\n}", "class Open { class var {", "#endif\n#if A\n{\n#endif", "$\"{ class var }\"", "var s = \"namespace Strada.Acceptance\";", "record struct nint;", "enum nuint { A }", "interface dynamic { }", "class variance { }",
  "using UnityEngine;\nnamespace Game.Jump\n{\n  public interface IJumpRules { float CoyoteSeconds { get; } bool TryJump(int id = 1); event System.Action Jumped { add; remove; } private void P(); }\n  public sealed class JumpRules : IJumpRules\n  {\n    private float _s = 0.3f; public float CoyoteSeconds => _s; public int Jumps { get; private set; } public int Ro { get { return 1; } protected set { } } public bool TryJump(int id) { Debug.Log(\"BODY\"); return true; } internal void H() { }\n    public void Play(int l) => Debug.Log($\"level_{l}_{(l > 1 ? \"x\" : \"y\")}\"); public static string[] Keys() => new[] { \"a\" }; public int[] Defaults => new[] { 1 }; [Obsolete] public int Old = 1; public int this[int i] { get { return i; } init { } } public JumpRules() : base() { }\n    public System.Func<int, int> F = x => x; public static bool operator ==(JumpRules a, JumpRules b) => true; public enum Inner { [Tag(\"a]\")] One = 1, Two, /* c */ Three } private class Hidden { public int N; } public class Nested { public int M; }\n  }\n  public enum State { Grounded, Airborne }\n  public record Ev(int Id, float H);\n  public record class Rc(int A) { public int B { get; init; } }\n  public record struct Rs(int A);\n  public static class Limits { public static readonly int[] PerLevel = { 1, 2 }; }\n  public delegate void Landed(int id, float h);\n  public delegate T Make<T>(int n) where T : new();\n  internal delegate void Hd();\n  class Private { public int Q; }\n  public partial struct Gen<T> where T : struct { public T Value; public List<Dictionary<int, T>> Map { get => null; set => _ = value; } }\n}",
  "namespace Game;\npublic class Top { public int A, B = 2; public const string S = \"x=y\"; public int C <= 1; public delegate int Inner(int a); }\n#if X\npublic class Both { public void X() { } }\n#else\npublic class Both { public void Y() { } }\n#endif\npublic class Höhe { public int 𝒳; public string ICrewDivers => \"😀\"; }", "public class Lives { public int Left; }", "public class IJumpHeight { }", "namespace A { namespace B.C { public interface IQ { } } }", "public class Unclosed { public int X; public void F() {", "} } ; public class After { public int Z { set; } }",
];
const tokens = () => many(4, () => pick(["jump", "rule", "live", "hull", "coyote", "level", "crew", "diver", "i", "second"]));
const stored = () => {
  const mid = pick(["m1", "m2", "m9-x"]);
  const rid = `req-00${int(9)}-abc${int(9)}def`;
  const rendered = A.renderAcceptanceFile(mid, [{ row: asRow({ rid, text: pick(["Win.", "Höhe 😀 \ud83d", "Two\nlines"]), kind: "rule", span: { start: 0, end: 1 } } as never), check: { rid, body: "global::NUnit.Framework.Assert.That(Driver.Phase, global::NUnit.Framework.Is.Not.Null);" } }]);
  return { milestoneId: mid, path: rendered.path, sha256: rendered.sha256, source: rendered.source, writer: { provider: "p", model: "m", independence: "different-model" }, revisions: 1, tests: rendered.tests };
};
const stampedLike = (body: string) => `// strada-acceptance ${sha(body)}\n${body}`;
function sha(text: string): string { return createHash("sha256").update(text, "utf8").digest("hex").slice(0, 16); }

function put(path: string, text: string, mode?: number): Step { return present({ op: "put", path, text: text === FIXTURE ? "<fixture>" : text, mode }) as Step; }
function scenario(i: number, repository: boolean): Step[] {
  const steps: Step[] = [];
  const layout = repository ? pick(["plain", "plain", "nested", "odd", "worktree", "gitfile", "infofile", "excludedir", "nogit-file"]) : "none";
  const root = layout === "nested" ? "repo/games/g1" : layout === "odd" ? "repo/a[1] *?\\b" : layout === "worktree" ? "wt" : layout === "gitfile" ? "sub" : "repo";
  const top = layout === "nested" || layout === "odd" ? "repo" : root;
  const exclude = () => pick(["", "*.log\n", "*.log", "a\r\nb\r\n", "# >>> strada-acceptance: ephemeral checks, removed with them\nstale/\n# <<< strada-acceptance\nkeep\n", "x\n# >>> strada-acceptance: ephemeral checks, removed with them\nnever closed\n", "\n\n"]);
  if (layout === "plain" || layout === "nested" || layout === "odd" || layout === "nogit-file") {
    steps.push({ op: "mkdir", path: `${top}/.git/info` });
    if (int(2)) steps.push(put(`${top}/.git/info/exclude`, exclude()));
  } else if (layout === "worktree") {
    steps.push({ op: "mkdir", path: "main/.git/worktrees/wt" }, put("main/.git/worktrees/wt/commondir", pick(["../..\n", "  ../..  "])), put("wt/.git", `gitdir: <base>/main/.git/worktrees/wt\n`));
  } else if (layout === "gitfile") {
    steps.push(put("sub/.git", pick(["gitdir: ../modules/sub\n", "x\ngitdir:   ../modules/sub  \r\n", "nothing here\n"])), { op: "mkdir", path: "modules/sub" }, { op: "mkdir", path: ".git" });
  } else if (layout === "infofile") {
    steps.push(put("repo/.git/info", "a file"));
  } else if (layout === "excludedir") {
    steps.push({ op: "mkdir", path: "repo/.git/info/exclude" });
  }
  const p = (rel: string) => `${root}/${rel}`;
  const assets = int(25) === 0 ? "file" : int(30) === 0 ? "none" : "dir";
  if (assets === "file") steps.push(put(p("Assets"), "not a folder"));
  else if (assets === "dir") steps.push({ op: "mkdir", path: p("Assets") });
  if (int(8)) steps.push(put(p("Packages/manifest.json"), manifest()));
  if (int(5) === 0) steps.push(put(p("Packages/packages-lock.json"), manifest()));
  if (int(2)) steps.push(put(p("ProjectSettings/ProjectSettings.asset"), settings()));
  if (assets === "dir") {
    const folders = ["Assets", "Assets/Game", "Assets/Game/Sub", "Assets/Game/Editor", "Assets/Tests", "Assets/test", "Assets/Modules/Jump", "Assets/Plugins/SC", "Assets/.hidden", "Assets/Old~", "Assets/node_modules/x", "Assets/Zeta", "Assets/Ärger", "Assets/𝒳dir", "Assets/ﬁ"];
    for (const [k, _] of many(5, () => 0).entries()) steps.push(put(p(`${pick(folders)}/${pick(["A", "b", "Ｃ", "😀"])}${k}.asmdef`), asmdefText()));
    if (int(3) === 0) steps.push(put(p(`${pick(folders)}/R.asmref`), pick([JSON.stringify({ reference: "Game.A" }), JSON.stringify({ reference: " strada.acceptance " }), JSON.stringify({ reference: `GUID:${A.acceptanceGuid(A.ACCEPTANCE_ASMDEF_PATH).toUpperCase()}` }), '{ "reference": "Strada.Acceptance", }', "{ guid " + A.acceptanceGuid(A.ACCEPTANCE_ASMDEF_PATH), "null", "[\"Strada.Acceptance\"]", "{}", "{\"reference\": 4}"])));
    for (const [k, _] of many(int(2) ? 8 : 2, () => 0).entries()) steps.push(put(p(`${pick(folders)}/${pick(["f", "F_", "z", "é"])}${k}.cs`), (int(8) === 0 ? "\ufeff" : "") + pick(csTexts)));
    if (int(4) === 0) steps.push(put(p("Packages/com.x/Runtime/P.cs"), pick(csTexts)));
    if (int(5) === 0) steps.push({ op: "link", path: p("Assets/Loop"), target: "." }, { op: "link", path: p("Assets/Twin"), target: "Game" });
    if (int(9) === 0) steps.push({ op: "link", path: p("Assets/Dangling.cs"), target: "nowhere" });
  }
  const sources = many(3, stored).filter((s, k, all) => all.findIndex((o) => o.path === s.path) === k);
  if (int(20) === 0 && sources.length) sources.push(int(2) ? sources[0]! : { ...sources[0]!, path: pick(["Assets/Game/Evil.cs", `${DIR}/a-b.cs`, `${DIR}/Sub/x.cs`, `${DIR}/.cs`, `${DIR}/x.cs\n`, A.ACCEPTANCE_FIXTURE_PATH]) });
  if (int(25) === 0 && sources.length) sources[0] = { ...sources[0]!, source: sources[0]!.source + "// x\n" };
  const harness = pick([undefined, {}, { asmdef: A.renderAcceptanceAsmdef(["Strada.Core"]) }, { fixture: stampedLike("// older\n") }, { asmdef: "{}\n", fixture: "plain fixture\n" }]);
  const change = (): Step[] => {
    const s = sources.length ? pick(sources) : undefined;
    const target = pick([A.ACCEPTANCE_FIXTURE_PATH, A.ACCEPTANCE_ASMDEF_PATH, s?.path ?? `${DIR}/Acceptance_M1.cs`, `${s?.path ?? DIR + "/Acceptance_M1.cs"}.meta`, `${DIR}.meta`, `${DIR}/Extra.cs`, `${DIR}/Extra.meta`, `${DIR}/notes.txt`]);
    const held = s && target === s.path ? s.source : target === A.ACCEPTANCE_FIXTURE_PATH ? FIXTURE : target === A.ACCEPTANCE_ASMDEF_PATH ? A.renderAcceptanceAsmdef(["Strada.Core", "Old"]) : "text\n";
    return pick<() => Step[]>([
      () => [put(p(target), pick([held, held.replace(/\n/g, "\r\n"), stampedLike("// an older one\n"), stampedLike("// an older one\n").replace(/\n/g, "\r\n"), stampedLike("a\n") + "edit", "emptied\n", held + "// more\n", "\ufeff" + held]))],
      () => [put(p(target), held, 0o604), put(p(target), "weakened\n")],
      () => [{ op: "rm", path: p(target) }],
      () => [{ op: "rm", path: p(target) }, { op: "link", path: p(target), target: "<base>/elsewhere/t" }, put("elsewhere/t", "outside\n")],
      () => [{ op: "rm", path: p(target) }, put(p(`${target}/deep/x.cs`), "class X {}"), put(p(`${target}/deep/y.meta`), "m"), { op: "link", path: p(`${target}/l`), target: "<base>/elsewhere" }],
      () => [{ op: "rm", path: p(DIR) }, { op: "mkdir", path: "elsewhere" }, { op: "link", path: p(DIR), target: "<base>/elsewhere" }],
      () => [{ op: "rm", path: p(DIR) }, put(p(DIR), "a file where the folder goes")],
      () => [put(p(`${DIR}/Sub/More.cs`), "class More {}"), put(p(`${DIR}/Sub/Ärger/𝒳.cs`), "x"), put(p(`${DIR}/Sub/ﬁ.cs`), "x"), put(p(`${DIR}/.hidden`), "h")],
      () => [{ op: "link", path: p(`${DIR}/Dangling`), target: "<base>/nowhere" }],
      () => [put(p("Assets/Game/Shadow.cs"), pick(csTexts))],
      () => [put(p("Assets/New/New.asmdef"), asmdefText())],
    ])();
  };
  const sync = (): Step => present({ op: pick(["materialize", "restore", "restore"]), root, sources, mode: pick(["committed", "ephemeral"]), harness }) as Step;
  if (int(3) === 0) steps.push(...change());
  steps.push(sync());
  for (let k = int(4); k >= 0; k--) {
    if (int(5)) steps.push(...change(), ...(int(2) ? change() : []));
    steps.push(int(6) === 0 ? { op: "remove", root } : sync());
  }
  if (int(2)) steps.push({ op: "remove", root });
  steps.push({ op: "plan", root }, { op: "detect", root }, { op: "scan", root }, { op: "digest", root, tokens: tokens(), cap: pick([null, null, 50, 500, 700, 900, 1500, 16000]) });
  if (int(3) === 0) steps.push(present({ op: "fileSet", root, sources, harness }) as Step);
  return steps;
}

process.umask(0o022);
function runScenario(steps: Step[]): unknown[] {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "sb-acc-")));
  const at = (rel: string) => `${base}/${rel}`;
  const mask = (text: string) => text.split(base).join("<base>");
  const unmask = (text: string) => text.split("<base>").join(base);
  const content = (bytes: Buffer) => { const text = bytes.toString("utf8"); const out = Buffer.from(text, "utf8").equals(bytes) ? text : { b64: bytes.toString("base64") }; return out === FIXTURE ? "<fixture>" : typeof out === "string" ? mask(out) : out; };
  writeFileSync(at("probe-file"), "");
  mkdirSync(at("probe-dir"));
  const made = [statSync(at("probe-file")).mode & 0o7777, statSync(at("probe-dir")).mode & 0o7777];
  rmSync(at("probe-file"));
  rmSync(at("probe-dir"), { recursive: true });
  const tree = () => {
    const out: unknown[] = [];
    const walk = (rel: string) => {
      for (const name of readdirSync(rel === "" ? base : at(rel)).sort()) {
        const child = rel === "" ? name : `${rel}/${name}`;
        const stat = lstatSync(at(child));
        const mode = (fresh: number) => ((stat.mode & 0o7777) === fresh ? "new" : (stat.mode & 0o7777).toString(8));
        if (stat.isSymbolicLink()) out.push([child, "l", mask(readlinkSync(at(child)))]);
        else if (stat.isDirectory()) { out.push([child, "d", mode(made[1]!)]); walk(child); }
        else out.push([child, "f", mode(made[0]!), content(readFileSync(at(child)))]);
      }
    };
    walk("");
    return out;
  };
  // Folders and files a step makes get modes no umask gives, so a mode the code gave stands out.
  const dirs = (dir: string) => {
    if (dir === base) return;
    try { lstatSync(dir); return; } catch { /* not there */ }
    dirs(dirname(dir));
    mkdirSync(dir);
    chmodSync(dir, 0o750);
  };
  const results: unknown[] = [];
  const quiet = (run: () => void) => { try { run(); } catch { /* a step the tree has no room for */ } };
  try {
    for (const step of steps) {
      const path = typeof step.path === "string" ? at(step.path) : "";
      const root = typeof step.root === "string" ? at(step.root) : "";
      if (step.op === "mkdir") quiet(() => dirs(path));
      else if (step.op === "put") quiet(() => { dirs(dirname(path)); const text = step.text === "<fixture>" ? FIXTURE : unmask(step.text as string); let had = true; try { lstatSync(path); } catch { had = false; } writeFileSync(path, text); if (!had || step.mode !== undefined) chmodSync(path, (step.mode as number | undefined) ?? 0o640); });
      else if (step.op === "rm") quiet(() => rmSync(path, { recursive: true, force: true }));
      else if (step.op === "link") quiet(() => { dirs(dirname(path)); symlinkSync(unmask(step.target as string), path); });
      else {
        const changes = step.op === "materialize" || step.op === "restore" || step.op === "remove";
        const before = changes ? tree() : undefined;
        let outcome: Record<string, unknown>;
        try {
          const value =
            step.op === "materialize" ? A.materialize(root, step.sources as never, step.mode as never, step.harness as never)
            : step.op === "restore" ? A.restoreAcceptance(root, step.sources as never, step.mode as never, step.harness as never)
            : step.op === "remove" ? A.removeEphemeral(root)
            : step.op === "plan" ? A.planAcceptanceAssembly(root)
            : step.op === "detect" ? A.detectInputInjection(root)
            : step.op === "scan" ? A.scanForeignAcceptanceNamespace(root)
            : step.op === "digest" ? A.publicSurfaceDigest(root, step.tokens as string[], (step.cap as number | null) ?? undefined)
            : [...A.acceptanceFileSet(root, step.sources as never, step.harness as never)].map(([k, v]) => [k, v === FIXTURE ? "<fixture>" : v]);
          outcome = { ok: plain(value) };
        } catch (error) {
          outcome = { err: mask((error as Error).message) };
        }
        results.push(present({ ...outcome, before, after: changes ? tree() : undefined }));
      }
    }
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
  return results;
}
// Bodies that are mostly acceptable, so the lint's verdict turns on one thing at a time.
const NU = "global::NUnit.Framework";
const good = [
  "var hull = Service<global::Game.IHull>();", "int before = hull.Count;", "yield return TapViewport(0.5f, 0.5f);", "yield return Frames(2);", "yield return Until(() => Driver.IsSessionActive);",
  `${NU}.Assert.That(Service<global::Game.IHull>().Count, ${NU}.Is.GreaterThan(0));`, `${NU}.Assert.That(before + 1, ${NU}.Is.EqualTo(2));`, `${NU}.Assert.IsTrue(Driver.IsSessionActive);`, `${NU}.Assert.AreEqual(3, hull.Count, "crew");`, `${NU}.Assert.Fail("x");`,
];
const nearly = () => pick([...good, statement(), `${NU}.Assert.That(${expr()}, ${NU}.Is.True);`, `${NU}.Assert.AreEqual(${expr()}, ${expr()});`, `var k = ${expr()};\n${NU}.Assert.That(k, ${NU}.Is.Not.Null);`, `var t = typeof(global::Game.X).Name;\nvar u = t.Length;\n${NU}.Assert.That((global::System.Int64)u > ${expr()}, ${NU}.Is.True);`]);
for (let i = 0; i < 260; i++) {
  const r = row();
  const numeric = isNumeric(r);
  const c = numeric
    ? present({ rid: r.rid, observe: pick([expr(), `Service<global::Game.IHull>().Count`, `${expr()} + ${expr()}`, `(int)${expr()}`]), setup: maybe(() => many(2, () => pick(good)).join("\n")) })
    : present({ rid: r.rid, body: many(3, () => pick([...good, ...good, nearly()])).join("\n"), setup: maybe(() => pick(good), 4), act: maybe(() => pick(good), 4) });
  call("lint", [r, c], () => A.lintAcceptanceBody(asRow(r), c));
}

// ---- the public surface ---------------------------------------------------------------------------
const mods = ["public", "public", "public", "private", "protected", "internal", "static", "sealed", "partial", "abstract", "readonly", "override", ""];
const mod = () => many(2, () => pick(mods)).join(" ");
const member = (d: number): string =>
  pick([
    () => `${mod()} int ${pick(names)}${pick(["", " = 1", " = a == b ? 1 : 2", " = x => x"])};`, () => `${mod()} bool ${pick(names)}(int a = 1${pick(["", ", string s = \"}\""])})${pick([";", " { return true; }", " => a > 0;", " => new[] { 1 }.Length > 0;"])}`,
    () => `${mod()} string ${pick(names)} ${pick(["{ get; }", "{ get; private set; }", "{ internal get; set; } = \"a\";", "=> $\"v{1}_{(a ? \"{\" : \"}\")}\";", "{ get { return 1; } init { } }", "{ add; remove; }"])}`,
    () => `[Tag(${pick(['"a]"', "1", "new[] { 1 }"])})] ${mod()} int Tagged;`, () => `// ${mod()} int C;\n/* public class No { } */`, () => `#if X\n${mod()} int InIf;\n#endif`,
    () => (d < 2 ? type(d + 1) : ";"), () => `${mod()} delegate ${pick(["void", "int", "List<int>"])} ${pick(["Fired", "Heard<T>"])}(int a);`, () => soup(5),
  ])();
const type = (d: number): string => {
  const kind = pick(["class", "class", "struct", "interface", "enum", "record", "record class", "record struct", "record  struct"]);
  const name = pick(["Hull", "IJumpRules", "JumpRules", "Crew", "ICrewDivers", "Coyote", "Höhe", "𝒳y", "LiveCounter"]);
  const head = `${mod()} ${kind} ${name}${pick(["", "<T>", " : Base", " : IJumpRules", " where T : class"])}`;
  if (kind === "enum") return `${head} { ${many(4, () => pick(["A", "B = 2", "[X] C", "/* d */ D", "E = 1 << 2", "", "F\n=\n3", "1x"])).join(", ")} }`;
  if (kind.startsWith("record") && int(3) === 0) return `${mod()} ${kind} ${name}(int A, float B);`;
  return `${head}\n{\n${many(5, () => member(d)).join("\n")}\n}`;
};
const file = () => {
  const types = many(3, () => pick([() => type(0), () => type(0), () => `${mod()} delegate void Landed(int id);`, () => `public delegate T Make<T>(int n) where T : new();`])()).join("\n");
  return pick([() => types, () => `namespace Game.Jump\n{\n${types}\n}`, () => `namespace Game;\n${types}`, () => `namespace A { namespace B.C {\n${types}\n} }`, () => `using X;\n${types}\n}`])();
};
for (let i = 0; i < 90; i++) {
  const steps: Step[] = [put("p/Assets/G/G.asmdef", JSON.stringify({ name: "Game.G" }))];
  for (let k = int(4); k >= 0; k--) steps.push(put(`p/Assets/G/${pick(["", "Sub/", "Editor/", "Tests/", "test/"])}F${k}.cs`, int(5) === 0 ? pick(csTexts) : file()));
  if (int(4) === 0) steps.push(put("p/Assets/G/Sub/S.asmref", JSON.stringify({ reference: pick(["Game.G", "Game.None"]) })));
  if (int(4) === 0) steps.push(put("p/Assets/Loose.cs", file()));
  for (let k = int(3); k >= 0; k--) steps.push({ op: "digest", root: "p", tokens: tokens(), cap: pick([null, null, null, 0, 40, 600, 640, 700, 800, 1000, 1500, 3000]) });
  call("surface", [steps], () => runScenario(steps));
}
for (let i = 0; i < 90; i++) {
  const steps = scenario(i, true);
  call("tree", [steps], () => runScenario(steps));
}
for (let i = 0; i < 4; i++) {
  const steps = scenario(i, false);
  call("norepo", [steps], () => runScenario(steps));
}

// ---- nesting far past what any stack takes -----------------------------------------------------
{
  const deep = '$"{'.repeat(10000);
  const r = { rid: "req-001-abcdef", text: "Win.", kind: "rule" as const, span: { start: 0, end: 1 } };
  const n = { ...r, kind: "constant" as const, bounds: { kind: "exact" as const, value: 1, tolerance: 0 } };
  call("unrooted", [deep, {}], () => A.unrootedNames(deep, {}));
  call("lint", [r, { rid: r.rid, body: deep }], () => A.lintAcceptanceBody(asRow(r as never), { rid: r.rid, body: deep }));
  call("render", ["m1", [{ row: n, check: { rid: n.rid, observe: deep } }]], () => A.renderAcceptanceFile("m1", [{ row: asRow(n as never), check: { rid: n.rid, observe: deep } }]));
  const base: Step[] = [put("p/Assets/G/G.asmdef", JSON.stringify({ name: "Game.G" })), put("p/Assets/G/Deep.cs", deep)];
  for (const last of [
    { op: "scan", root: "p" },
    { op: "digest", root: "p", tokens: [], cap: null },
    { op: "restore", root: "p", sources: [], mode: "committed", harness: { asmdef: "{}" } },
    { op: "materialize", root: "p", sources: [], mode: "ephemeral", harness: { asmdef: "{}" } },
  ] as Step[]) {
    const steps = [...base, last];
    call("tree", [steps], () => runScenario(steps));
  }
}
record.write();
