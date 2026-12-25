// Records the pure functions of `src/rag`: vector-math, reranker, chunker, file-pattern.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-retrieval/W4-RET1/record-pure.ts \
//     rust/fixtures/sb-retrieval/W4-RET1/pure.json
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import { denseCosineSimilarity } from "../../../../src/rag/vector-math.js";
import { rerankResults } from "../../../../src/rag/reranker.js";
import { chunkCSharpFile, findBraceRange, computeContentHash } from "../../../../src/rag/chunker.js";
import {
  createFilePatternFilter,
  filePatternProblem,
  globPatternProblem,
  escapesGlobRoot,
} from "../../../../src/rag/file-pattern.js";

const seed = Number(process.env.SB_SEED ?? 1);
const rnd = random(seed);
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const rec = recorder("W4-RET1");
Date.now = () => 1_700_000_000_000;

// vector-math -----------------------------------------------------------------
for (let i = 0; i < 60; i++) {
  const n = int(9);
  const value = () => (rnd() < 0.15 ? 0 : rnd() < 0.05 ? 1e200 : (rnd() - 0.5) * 3);
  const a = Array.from({ length: n }, value);
  const b = Array.from({ length: rnd() < 0.15 ? int(9) : n }, value);
  rec.case(`cosine-${i}`, "cosine", { a, b }, () => denseCosineSimilarity(a, b));
}

// reranker --------------------------------------------------------------------
const words = ["Player", "Health", "System", "IComponent", "move", "a", "ab", "İstanbul", "Kelvin", "ΣΑΣ", "x1", "_", "-", "Σ", "😀"];
const sentence = () => Array.from({ length: int(8) }, () => pick(words)).join(pick([" ", "_", ".", ""]));
const kinds = ["class", "struct", "method", "file_header", "markdown", "generic", "odd", "enum", "unknown"];
for (let i = 0; i < 60; i++) {
  const candidates = Array.from({ length: int(6) }, (_, j) => {
    const chunk: Record<string, unknown> = { id: `c${j}`, filePath: "f.cs", content: sentence(), kind: pick(kinds) };
    if (rnd() < 0.6) chunk.symbol = rnd() < 0.2 ? "" : sentence();
    const score = rnd() < 0.2 ? 0.5 : rnd();
    return rnd() < 0.5 ? { chunk, score } : { chunk, vectorScore: score, finalScore: 0 };
  });
  const query = sentence() + " " + sentence();
  const config = rnd() < 0.3 ? { vectorWeight: rnd(), keywordWeight: rnd() < 0.5 ? rnd() : undefined } : undefined;
  const clean = config && JSON.parse(JSON.stringify(config));
  rec.case(`rerank-${i}`, "rerank", { candidates, query, config: clean ?? null }, () =>
    rerankResults(candidates as never, query, clean).map((r) => ({
      id: r.chunk.id,
      vectorScore: r.vectorScore,
      finalScore: r.finalScore,
    })),
  );
}

// chunker ---------------------------------------------------------------------
const body = () =>
  pick([
    "int x = 1;",
    'var s = "}{ \\" }";',
    "var c = '}';",
    "var d = '\\'';",
    '// } comment {',
    "/* { */",
    '/* multi\n } */',
    'var v = @"a "" } b\n{";',
    "if (x) { y(); }",
    "var e = \"😀 héllo\";",
    "return;",
  ]);
const method = () =>
  `    ${pick(["public", "private", "protected override", "public static async"])} ${pick(["void", "int", "Task<int>"])} ${pick(["Run", "Tick", "OnEnable", "Get"])}(${pick(["", "int a", "float dt, World w"])})\n    {\n${Array.from({ length: int(12) }, () => "        " + body()).join("\n")}\n    }`;
const type = () => {
  const name = pick(["Player", "MoveSystem", "Health", "A"]);
  const bases = pick(["", " : MonoBehaviour", " : IComponent", " : SystemBase, IDisposable", " : IEquatable<int>, IComponent"]);
  if (rnd() < 0.25) return `public struct ${name}${bases}\n{\n    public int V;\n}`;
  const members = Array.from({ length: int(9) }, () =>
    pick([method(), method(), `    public ${name}(IService s)\n    {\n        ${body()}\n    }`, "    public int P { get; set; }", "    public abstract void Stub();", "    [SerializeField] private float speed;"]),
  );
  return `${pick(["", "[Serializable]\n"])}public ${pick(["", "sealed ", "partial ", "abstract "])}class ${name}${bases}\n{\n${members.join("\n\n")}\n}`;
};
const file = () => {
  const header = pick(["using System;\nusing UnityEngine;\n\n", "", "// head 😀\n", "using A;   \n\n\n"]);
  const types = Array.from({ length: int(4) }, type).join("\n\n");
  const ns = pick(["Game.Core", ""]);
  const text = ns && rnd() < 0.5 ? `namespace ${ns}\n{\n${types}\n}\n` : ns ? `namespace ${ns};\n\n${types}\n` : types;
  const out = header + text + pick(["", "\n", "\n\n  "]);
  return rnd() < 0.2 ? out.replace(/\n/g, "\r\n") : out;
};
const chunkCase = (name: string, content: string) =>
  rec.case(name, "chunk", { path: "Assets/Ünit/File.cs", content }, () =>
    JSON.stringify(chunkCSharpFile("Assets/Ünit/File.cs", content)),
  );
for (let i = 0; i < 60; i++) chunkCase(`chunk-${i}`, file());
for (const [i, content] of ["", "   \n\t", "\uFEFF", "using X;", "class A", "class A {", "public class A\n{\n}\n", "x".repeat(20) + "\ud800", "public class B\n{\n" + "    public void M() { var s = \"\ud800\"; }\n".repeat(60) + "}\n"].entries())
  chunkCase(`chunk-fixed-${i}`, content);
rec.case("chunk-too-big", "chunkBig", { length: 1024 * 1024 + 1 }, () => chunkCSharpFile("a.cs", "class A {}".padEnd(1024 * 1024 + 1)).length);
rec.case("chunk-at-limit", "chunkBig", { length: 1024 * 1024 }, () => chunkCSharpFile("a.cs", "class A {}".padEnd(1024 * 1024)).length);
for (let i = 0; i < 80; i++) {
  const content = file();
  const lines = content.split("\n").length;
  const line = pick([0, -1, 1.5, NaN, lines, lines + 3, 1, int(lines) + 1, int(lines) + 1, int(lines) + 1]);
  rec.case(`brace-${i}`, "brace", { content, line }, () => findBraceRange(content, line));
}
for (const [i, text] of ["", "abc", "héllo 😀", "\ud800x"].entries())
  rec.case(`hash-${i}`, "hash", { text }, () => computeContentHash(text));

// file-pattern ----------------------------------------------------------------
const atoms = ["a", "b", "A", "İ", "Σ", "*", "**", "?", "[", "]", "{", "}", ",", "!", "/", ".", "\\", "@", "+", "(", ")", "^", "-", "#", "..", "./", ".cs", "src", "😀", ":", "|"];
const pattern = () => Array.from({ length: int(10) }, () => pick(atoms)).join("");
const segment = () => pick(["a", "b", "A", ".a", "ab", "src", "x.cs", "İ", "i̇", "ΣΑΣ", "😀", "..", "-", "]", "{a}"]);
const path = () => Array.from({ length: 1 + int(4) }, segment).join("/");
const fixed = [
  "", "*", "**", "**/*.cs", "src", "src/", "src///", "/abs", "./a", "././b", "{a,b}", "{a}", "{a},b}", "a{b,c{d,e}}f", "[!a]", "[^a-z]", "[]a]", "[a-]", "[\\]]", "[", "a\\",
  "+(a|b)", "{+,@}(a|b)", "\\+(a)", "*a*a*a*a*a*a*a*a*b", "*a*", "*a*b*", "*a*b*c*", "*a*/*b*/*c*/*d*/*e*/*f*/*g*/*h*/*i*", "*a*b*c*/x*y*",
  "{a,b,c,d,e,f,g,h}{a,b,c,d,e,f,g,h}", "{a,b,c,d,e,f,g,h}{a,b,c,d,e,f,g,h,i}", "x".repeat(256), "x".repeat(257), "😀".repeat(128) + "a", "x".repeat(200) + "{a,b,c,d,e,f}",
  "{1..9}", "{1..100}", "{a..z}{a..c}", "..", "a/..", "\\.\\.", "[.][.]", "[\\.]./x", "{.,x}.", "C:", "c:/x", "{/,a}", "\\/a", ".\\./b", "{,}", "{,a}{,b}", "${a,b}", "a{},b}", "**/{+,@}(?|??)#",
];
const patternCases = (name: string, pat: string) => {
  rec.case(`problem-${name}`, "problem", { pattern: pat }, () => filePatternProblem(pat) ?? null);
  rec.case(`glob-${name}`, "glob", { pattern: pat }, () => globPatternProblem(pat, "pattern") ?? null);
  rec.case(`escapes-${name}`, "escapes", { pattern: pat }, () => escapesGlobRoot(pat));
};
fixed.forEach((pat, i) => patternCases(`fixed-${i}`, pat));
for (let i = 0; i < 700; i++) patternCases(`r${i}`, pattern());
const roots = ["/p", "/p/sub", "/q/", "/p"];
for (let i = 0; i < 700; i++) {
  const pat = rnd() < 0.15 ? pick(fixed) : pattern();
  const nocase = rnd() < 0.5;
  const chosen = Array.from({ length: int(3) }, () => pick(roots));
  const paths = Array.from({ length: 6 }, () => {
    const p = path();
    return pick([p, `/p/${p}`, `/p/sub/${p}`, `/q/${p}`, `/other/${p}`, `../${p}`, "/p", `/p/${pat}`, pat, `${p}/${pat}`]);
  });
  rec.case(`filter-${i}`, "filter", { pattern: pat, roots: chosen, nocase, paths }, () => {
    const match = createFilePatternFilter(pat, chosen, { nocase });
    return [...paths, paths[0]!].map((p) => match(p));
  });
}
// What glob's parser makes no RegExp of is thrown, not answered.
patternCases("no-regexp", "a,[[:alpha:]]");
rec.write();
