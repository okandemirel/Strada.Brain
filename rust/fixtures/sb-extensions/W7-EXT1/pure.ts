// Inputs for the functions that need no files: written ones, and seeded random ones.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

export const seed = Number(process.env.SB_SEED ?? 1);
const next = random(seed);
export const pick = <T>(list: readonly T[]): T => list[Math.floor(next() * list.length)]!;
export const some = <T>(list: readonly T[], most: number): T[] =>
  Array.from({ length: Math.floor(next() * (most + 1)) }, () => pick(list));

const LINES = [
  "---", "---  ", "name: a", "name:", "version: 1.0", "version: -12", "description: \"x: y\"", "description: \"\"", "description: \"",
  "a-b: [a, \"b\", c ]", "tags: []", "tags: [ ]", "tags: [\",\"]", "x: [", "flag: true", "flag: false", "flag: TRUE", "n: 007", "n: 1.", "n: 1.50",
  "  key: v", "  key:", "   deep: 1", "  - item", "\tkey: v", "requires:", "  bins: [git]", "  env: X", "__proto__:", "  name: from-proto",
  "__proto__: [a]", "__proto__: 3", "12: b", "2: a", "constructor: x", "body text", "", "   ", "é: 1", "k:   v\u2028w", "k: v\r", "k : v", "-k: v", "_k: v",
];
export const frontmatterInputs: string[] = [
  "", "---", "---\n---", "---\nname: a\n---\nbody\n\nmore", "no fence\n---", "\uFEFF---\nname: a\n---", "---\r\nname: a\r\n---\r\nb",
  ...Array.from({ length: 120 }, () => ["---", ...some(LINES, 9), ...(next() < 0.85 ? ["---"] : []), ...some(LINES, 3)].join("\n")),
];

const PIECES = [
  "import x from \"./a.js\"", "import \"./b\"", "export * from '../out.js'", "require(\"fs\")", "require('node:module')", "require(x)",
  "require( './a' )", "require(`./${x}`)", "require(`./a`)", "const r = require;", "(0, require)(\"x\")", "require.call(null)",
  "import(\"./sub\")", "import('pkg')", "import.meta.url", "import.source(\"./w\")", "import.defer ( './a.js' )", "import. Then",
  "process.getBuiltinModule(\"fs/promises\")", "getBuiltinModule?.(\"test\")", "module.exports = 1", "module.constructor", "module?.[0]",
  "module?.require('x')", "this module.", "module . _load", "process.dlopen(m)", "// @jsxImportSource x", "import type { A } from \"pkg\"",
  "export type * as n from 'pkg'", "import type X from \"y\";", "/", "`", "<", "\"", "'", "-->", "<!--", "#!shebang", "//", "/*", "*/",
  "/* import */", "from /* c */ \"../x\"", "from /*from /*from */ './a'", "\\u0072equire(\"evil\")", "\\u{72}equire('x')", "\\u{110000}equire",
  "require\n(\"a\")", "require token", "require\nfoo", "require of", "require as x", "a require token", "require?.('./a')", "require(\"./a\", 1)",
  "require(\"./a\" + x)", "require(\"a\\\n.js\")", "require(\"./.git/x.js\")", "require(\"./.GIT./x.js\")", "require(\"../../skills/s/a.js\")",
  "require(\"./a.wasm\")", "require(\"./data.json\")", "require(\"./x.node\")", "require(\"./types.d.ts\")", "require(\".\")", "require(\"..\")",
  "require(\"./a.mjs\")", "require(\"./a.js?x\")", "require(\"./%61.js\")", "require(\"sea\")", "require(\"node:sea\")", "require(\"_http_agent\")",
  " ", ";", "\n", "\r", "\u2028", "x", "é", "𝒳", "(", ")", ".", "?.", "{", "}",
];
export const hashedSample = { files: ["index.js", "a.js", "a.ts", "b.js", "data.json", "sub/index.js", "lib/c.tsx", "x.node", "m.mts"], dirs: ["", "sub", "lib"] };
export const scanInputs: { from: string; source: string; hashed: boolean }[] = [
  ...PIECES.map((source) => ({ from: "index.js", source, hashed: false })),
  ...Array.from({ length: 500 }, () => ({
    from: pick(["index.js", "sub/x.js", "lib/deep/y.ts", "../x.js"]),
    source: some(PIECES, 8).join(pick([" ", "\n", "", "; "])),
    hashed: next() < 0.5,
  })),
];

export const specifiers = [
  "./a", "./a.js", "./b.jsx", "./lib/c.js", "./lib/c.cjs", "./m.cjs", "./m.mjs", "./sub", "./sub/", "./nothing", "./data", "./x", "..", ".",
  "./..", "../index.js", "fs", "fs/promises", "module", "node:module", "node:x", "test", "sqlite", "sys", "#x", "/etc/x", "file:///x",
  "https://x", "./a.txt", "./A.JS", "./a.D.TS", "./a.d.mts", "./.git", "./. git /x.js", "./sub/../a.js", "./sub/../../s/a.js", "./é.js", "./a\tb.js", "",
];

const MAINS = ["index.js", "./a.js", "lib", "../x", "/etc/passwd", "C:\\x", "node:fs", "data.json", "sub", ".", "", "a%20", "nothing.js", "é"];
export const packageInputs: string[] = [
  "", "{", "[]", "1", "null", "\uFEFF{\"main\":\"../x\"}", "{\"main\":1}", "{\"main\":null,\"x\":\"main\"}", "{\"ma\\u0069n\":\"../x\"}",
  "{\"a\":{\"main\":\"../x\"},\"main\":\"a.js\"}", "{\"x\":[\"main\",\"../x\"]}", "{\"main\" : \"../x\" , \"main\":\"../x\"}",
  "{\"main\":{\"main\":\"../y\"}}", "{\"main\":[\"../x\"]}", "{\"main\":\"\\u002e\\u002e/x\"}",
  ...Array.from({ length: 40 }, () => JSON.stringify({ [pick(["main", "name", "exports"])]: pick(MAINS), nested: { main: pick(MAINS) } })),
];

const NAMES = ["a", "b", "c", "d", "e", "f"];
export const graphs: [string, unknown][][] = [
  [["A", ["B"]], ["B", []], ["S", "missing"], ["T", ["S"]], ["N", [1]]],
  [["a", ["a"]]], [["a", null], ["b", { x: 1 }], ["c", true], ["d", 3], ["e", [""]], ["f", [null]], ["g", [["x"]]], ["h", [{}]]],
  ...Array.from({ length: 150 }, () => {
    const names = NAMES.slice(0, 1 + Math.floor(next() * 6));
    return names.map((name): [string, unknown] => [name, next() < 0.1 ? pick(["x", 2, [false]]) : some([...names, "zz"], next() < 0.7 ? 1 : 3)]);
  }),
];

const VALUES: unknown[] = ["gh", "", 1, 0, true, false, ["a"], [1], ["a", "b"], [], {}, { a: 1 }, "é\"\n", 1.5, ["sb-yes"], ["sb-no", "sb-yes", "sb-other"], ["SBT_SET"], ["SBT_EMPTY", "SBT_UNSET"], ["a.b", "a.c", "a.b.c", "d.length", "d.0", "d.1", "s.length", "n", "toString", "a.constructor", "a.constructor.name", "z"]];
export const gateConfig = { a: { b: 1, c: null }, d: [false], s: "str", n: 0 };
export const gateInputs: unknown[] = [
  undefined, null, {}, [], "str", 0, 5, { bins: "gh" }, { env: "PATH" }, { bins: ["sb-no"], env: ["SBT_UNSET"], config: ["z"], skills: ["x"] },
  ...Array.from({ length: 80 }, () => Object.fromEntries(some(["bins", "env", "config", "skills", "other"], 4).map((k) => [k, pick(VALUES)]))),
];

const WORDS = ["Git", "unity", "DOCKER", "é", "İ", "ß", "", "tool", "x", "ǅ"];
export const queries = [...WORDS, "git tool"];
export const registries: unknown[] = [
  null, {}, { skills: null }, { skills: 3 }, { skills: [] }, { skills: "ab" }, { skills: { a: null } }, { skills: { a: {} } },
  { skills: { a: { description: 1, tags: [] } } }, { skills: { a: { description: "d", tags: "t" } } }, { skills: { a: { description: "d", tags: [1] } } },
  { skills: { a: { description: "d" } } },
  ...Array.from({ length: 30 }, () => ({
    version: 1,
    skills: Object.fromEntries(some(["git-tool", "Unity", "2", "1", "İx", "docker"], 4).map((n) => [n, { description: some(WORDS, 3).join(" "), tags: some(WORDS, 3) }])),
  })),
];

export const configTexts = [
  "", "{", "1", "null", "\"s\"", "[]", "{}", "{\"entries\":null}", "{\"entries\":1,\"keep\":2}", "{\"entries\":{}}", "{\"entries\":[1,{},[]]}",
  "{\"other\":1,\"entries\":{\"a\":{\"enabled\":false},\"b\":{},\"c\":null,\"d\":1,\"e\":[],\"f\":{\"env\":{\"K\":\"v\"},\"enabled\":\"no\",\"x\":1},\"9\":{},\"2\":{}},\"unreadable\":\"u\"}",
  "{\"entries\":{\"t\":{\"enabled\":true,\"env\":{\"A\":1,\"B\":null},\"config\":{\"q\":[1.5,1e21]}}}}", "{\"entries\":{\"t\":{}},}", "\uFEFF{}",
];

export const nameInputs = ["a", "", ".", "..", "...", "a.b", "-", "_", "a/b", "a b", "é", "a\n", "A9._-"];
export const urlInputs = [
  "https://github.com/o/r", "HTTPS://x", " https://x ", "https:x", "https://", "http://x", "ssh://x", "git://x", "file:///x", "ext::sh -c x",
  "not a url", "", "https://[::1]/x", "https://a b/", "https:\\\\x", "ht\ttps://x",
];
export const entryLists = [[], ["index.js"], ["index.ts", "index.js"], ["INDEX.JS"], ["Index.Ts", "index.js"], ["index.jsx"], ["a", "ıNDEX.JS"], ["ｉndex.js"], ["index.J\u017F"], ["\u0130ndex.js"]];
