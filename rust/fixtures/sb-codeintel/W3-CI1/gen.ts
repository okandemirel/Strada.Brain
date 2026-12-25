// Seeded C#, TypeScript and Markdown: the same text on every run; another seed (SB_SEED) draws
// the held-out inputs.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

export const seed = Number(process.env.SB_SEED ?? 1);
const rand = random(seed);
export const int = (n: number): number => Math.floor(rand() * n);
export const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
export const many = (max: number, make: () => string, join = " "): string =>
  Array.from({ length: int(max + 1) }, make).join(join);
const maybe = (p: number, make: () => string): string => (rand() < p ? make() : "");

const NAMES = ["Foo", "Bar", "IFoo", "IBar", "I", "Player", "PlayerService", "GameModuleConfig",
  "_hp", "speed", "x", "get", "set", "init", "value", "SystemBase", "IComponent", "List",
  "Dictionary", "Inject", "Test", "SerializeField", "where", "record", "lower", "ß", "İd"];
const TYPES = ["int", "string", "void", "float", "var", "Foo", "List<int>", "Dictionary<string, Foo>",
  "A.B.C", "int[]", "int?", "(int a, string b)", "(int, string)", "ref int", "out Foo", "IEventBus",
  "Action<List<Foo>>", "object", "NativeArray<float>", "Func<int,int>", "IList<IFoo>?"];
const MODS = ["public", "private", "protected", "internal", "static", "abstract", "sealed", "partial",
  "readonly", "const", "virtual", "override", "async", "new", "unsafe", "volatile", "extern"];
const LITERALS = ['"text"', '"a // b"', '@"c:\\x ""q"""', '$"v {x + 1} {{y}}"', '$@"m {Foo("}")}"',
  "'c'", "'\\''", '"unterminated', "12", "3.5f", "0x1F", "100", "-1", "42", "7;", '"😀 é"', "'\ud800'"];
const NOISE = ["{", "}", "(", ")", "[", "]", "<", ">", ";", ":", ",", ".", "=", "=>", "?", "~", "+",
  "*", "/", "\\", "\"", "'", "@", "$", "#", "😀", "é", "\ud800", "\udc00", "\u00a0", "\u2028",
  "\n", "\r\n", "\t", "//", "/*", "*/", "class", "struct", "interface", "enum", "namespace",
  "using", "event", "operator", "implicit", "this", "base", "catch", "if", "return"];

export const name = (): string => pick(NAMES);
const type = (): string => pick(TYPES);
const mods = (): string => many(2, () => pick(MODS));
const expr = (): string =>
  pick([pick(LITERALS), name(), `new ${type()}()`, `${name()}(${pick(LITERALS)}, 3)`, "a < b ? 1 : 2",
    "{ 1, 2 }", `x => ${name()}`]);
const attribute = (): string =>
  `[${maybe(0.1, () => "assembly: ")}${many(2, () => `${pick(["Test", "UnityTest", "Inject", "SerializeField", "Timeout", "TestCaseAttribute", "NUnit.Framework.Test", "return"])}${maybe(0.4, () => `(${many(2, expr, ", ")})`)}`, ", ")}]`;
const comment = (): string => pick(["// note\n", "/* c \n d */", "/// <summary>x</summary>\n", "#if X\n"]);
const statement = (): string =>
  pick([`var ${name()} = ${expr()};`, `${name()}.${name()}(${expr()});`, "catch { }", "try {} catch (Exception) { }",
    `if (${expr()}) { return ${expr()}; }`, "AddSystem<Foo>(); RegisterSystem();", "CreateQuery();", comment()]);
const block = (): string => `{ ${many(3, statement, "\n")} }`;
const parameters = (): string =>
  many(7, () => `${maybe(0.1, attribute)}${maybe(0.2, () => pick(["params ", "ref ", "out ", "in ", "this "]))}${type()} ${name()}${maybe(0.2, () => ` = ${expr()}`)}`, ", ");

export function member(owner: string, depth: number): string {
  const head = `${maybe(0.15, comment)}${maybe(0.2, attribute)}${maybe(0.05, () => "\n")}${mods()} `;
  switch (int(12)) {
    case 0: return `${head}${type()} ${name()}${maybe(0.2, () => "<T>")}(${parameters()})${maybe(0.2, () => " where T : class")} ${pick([block(), `=> ${expr()};`, ";"])}`;
    case 1: return `${head}${type()} ${name()} { ${pick(["get; set;", "get; private set;", "get => _hp; init;", "get { return 1; }", "set { }", "add; remove;"])} }${maybe(0.2, () => ` = ${expr()};`)}`;
    case 2: return `${head}${type()} ${name()}${maybe(0.5, () => ` = ${expr()}`)};`;
    case 3: return `${head}${owner}(${parameters()})${maybe(0.3, () => " : base(x)")} ${block()}`;
    case 4: return `${head}event ${type()} ${name()}${pick([";", " { add { } remove { } }"])}`;
    case 5: return `~${owner}() ${block()}`;
    case 6: return `public static ${pick(["implicit", "explicit"])} operator ${type()}(Foo f) => null;`;
    case 7: return `public ${type()} this[int i] { get { return i; } }`;
    case 8: return `public static Foo operator ${pick(["+", "==", "!", "<<", "true"])}(Foo a, Foo b) => a;`;
    case 9: return `${head}${type()} IFoo${maybe(0.5, () => "<int>")}.${name()}() ${block()}`;
    case 10: return depth < 2 ? declaration(depth + 1) : ";";
    default: return `${head}${type()} ${name()} => ${expr()};`;
  }
}

export function declaration(depth = 0): string {
  const kind = pick(["class", "class", "class", "struct", "interface", "enum", "record"]);
  const owner = name();
  const head = `${maybe(0.2, comment)}${maybe(0.2, () => attribute() + "\n")}${mods()} ${kind} ${maybe(0.97, () => owner)}`;
  if (kind === "enum") return `${head}${maybe(0.3, () => " : byte")} { ${many(4, () => `${maybe(0.2, attribute)}${name()}${maybe(0.4, () => " = " + expr())}`, ", ")} }`;
  const bases = maybe(0.5, () => ` : ${many(4, () => pick([name(), type(), "SystemBase", "IComponent", "ModuleConfig", "JobSystemBase", ""]), ", ")}`);
  return `${head}${maybe(0.2, () => pick(["<T>", "<in T, out U>", "<>"]))}${maybe(0.05, () => "(int a)")}${bases}${maybe(0.1, () => " where T : new()")}${maybe(0.3, () => "\n")} {\n${many(6, () => member(owner, depth), pick(["\n", " ", "\n\n"]))}\n}${maybe(0.1, () => ";")}`;
}

const structured = (): string => {
  const usings = many(3, () => `using ${maybe(0.2, () => "static ")}${maybe(0.2, () => "A = ")}${pick(["System", "UnityEngine", "A.B"])};`, "\n");
  const types = many(3, () => declaration(), "\n\n");
  const space = pick([types, `namespace N.M {\n${types}\n}`, `namespace N;\n${types}`, `namespace Out { namespace In { ${types} } }`]);
  return `${usings}\n${space}\n`;
};

const soup = (): string => many(60, () => (rand() < 0.55 ? pick(NOISE) : pick([name(), type(), pick(LITERALS), pick(MODS)])), pick([" ", ""]));

export function csharp(): string {
  let text = rand() < 0.7 ? structured() : soup();
  // A few edits anywhere, which is how half-written files look.
  for (let n = int(4) - 1; n > 0; n -= 1) {
    const at = int(text.length + 1);
    text = text.slice(0, at) + pick(["", pick(NOISE)]) + text.slice(at + int(4));
  }
  return text;
}

export function typescript(): string {
  const tsName = () => pick(["a", "Foo", "bar", "run", "T", "éx"]);
  const call = () => pick([`${tsName()}()`, `this.${tsName()}(${tsName()}())`, `a.b.c()`, `new Foo()`, `${tsName()}<number>(1)`, `(x)()`, `a['b']()`]);
  const body = () => `{ ${many(3, () => `${call()};`)} }`;
  const doc = () => maybe(0.4, () => pick(["/** doc */\n", "// line\n", "/* block */\n"]));
  const top = () => doc() + pick([
    () => `import ${pick(["x", "{ a, b as c }", "* as ns", "d, { e }", "type { T }"])} from ${pick(["'./m'", '"pkg"', "'a`b'"])};`,
    () => `import './side';`,
    () => `${maybe(0.5, () => "export ")}${maybe(0.2, () => "abstract ")}class ${tsName()} extends B { ${many(3, () => `${doc()}${pick(["", "static ", "async ", "get "])}${tsName()}() ${body()}`)} x = ${call()}; }`,
    () => `${maybe(0.5, () => "export ")}interface ${tsName()} { ${many(3, () => `${doc()}${tsName()}(a: string): void;`)} p: number }`,
    () => `${maybe(0.5, () => "export ")}${maybe(0.3, () => "default ")}function ${maybe(0.9, tsName)}(p = ${call()}) ${body()}`,
    () => `const ${tsName()} = () => ${call()};`,
    () => `export { ${tsName()} } from './z';`,
    () => pick([call(), "}", "{", "<div/>", "😀", "@dec class X {}", "namespace N { function f() { g() } }"]),
  ])();
  return many(7, top, "\n");
}

export function markdown(): string {
  const piece = () => pick(["# Head", "text", "#tag", "#a/b-c_d", " #é", "x#no", "[[Note]]", "[[ Other | alias ]]", "[[a|]]",
    "[[]]", "[[x\ny]]", "```", "```ts\n[[in]] #in\n```", "---", "key: value", "title: \"Q\"", "q: 'x", "__proto__: y",
    "constructor: c", "10: ten", "2: two", ": none", "empty:", "a: b: c", "\"", "  spaced :  v  ", "\r", "😀", "\ud800"]);
  const front = maybe(0.6, () => `---\n${many(5, piece, pick(["\n", "\r\n"]))}\n---\n`);
  return front + many(12, piece, pick(["\n", " "]));
}
