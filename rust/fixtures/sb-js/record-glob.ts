// `braceExpand`, `Minimatch` and `picomatch` as the app and `glob` set them up, on patterns from
// the app and its tests and on patterns drawn from the pieces of the grammar.
import vm from "node:vm";
import { Minimatch, braceExpand, GLOBSTAR } from "minimatch";
import picomatch from "picomatch";
import { recorder, random } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-js glob");
const next = random(Number(process.env.SB_SEED ?? 23));
const pick = <T>(list: T[]): T => list[Math.floor(next() * list.length)]!;
const some = <T>(list: T[], least: number, most: number): T[] =>
  Array.from({ length: least + Math.floor(next() * (most - least + 1)) }, () => pick(list));

/** Runs `call`, and gives up on one that does not come back. */
function bounded<T>(call: () => T): T {
  const context = vm.createContext({ call, out: undefined });
  vm.runInContext("out = call()", context, { timeout: 2000 });
  return context.out as T;
}

const app = [
  "**/*.cs", "**/*.asmdef", "**/*.prefab", "**/*.unity", "**/*.md", "src/**/*.ts",
  "**/node_modules/**", "**/Library/**", "**/Temp/**", "**/obj/**", "**/bin/**", "**/.git/**",
  "**/Tests/**", "Tools/**", "**/Samples/**", "**/dist/**", "**/*.test.ts", "**/*.spec.ts",
  "{**/Examples/**/*.cs,**/Samples/**/*.cs}", "Assets/**/ModuleConfig.cs", "**/I*.cs",
  "**/*.{cs,shader,compute,hlsl,cginc,json,xml,yaml}", "*.d.ts", "*.meta", "**/*Damage*",
  "**/Dam?ge.cs", "Assets/Scripts/[!C]*/*.cs", "Assets/Scripts/[A-D]*/*", "Assets/[A-C]*/*",
  "**/Wave{1..3}.cs", "**/[.]config/*", "**/.{config,hidden}/*.json", "./Assets/**",
  "Assets/Scripts/[.][.]/Shaders/*.shader", "{a,b}{a,b}{a,b}", "**/Player{.,}.cs", "**/a\\*b.cs",
  "{/tmp,Assets}/*.cs", "{C:/Temp,Assets}/*.cs", "/etc/**", "../**/*.cs", "a/../b", "**/../a/b",
  "a/**/**/b", "a/*/../b", "./a/./b", "a//b", "**/.*", "**/.hidden/**", "ASSETS/**/*.CS",
  "*.*", "*", "**", "**/*", "???.cs", ".*", "*/*", "**/*.*", "**/.*", "*.[ch]", "[[:alpha:]]*",
  "[[:upper:][:digit:]]?", "[![:space:]]", "[]a]", "[a-]", "[z-a]", "a[", "a]", "[\\]]", "[_]x",
  "C:/x/*.cs", "//server/share/*.cs", "//?/C:/x", "", "/", "a/", "!a", "#a", "{}", "{}{a,b}",
  "x{y,z{a,b}}w", "{a,b\\}c", "a\\{b,c}", "${a,b}", "{1..10..3}", "{01..3}", "{-3..3}", "{a..e..2}",
  "{c..a}", "{Z..a}", "{a}", "{a},b}", "{{a,b}}", "{,}", "{,a}b", "a{,}", "{a,,b}",
];

const atoms = [
  "a", "b", "ab", ".", "..", "*", "**", "?", "/", "/", "/", "[", "]", "[ab]", "[!a]", "[^a]",
  "[a-z]", "[A-Z]", "[[:alpha:]]", "[[:digit:]]", "[[:punct:]]", "{a,b}", "{1..3}", "{", "}", ",",
  "\\", "(", ")", "|", "@(", "+(", "*(", "?(", "!(", "!", "#", " ", "-", "^", "$", "+", "@", "é",
  "😀", "K", "K", "ß", "İ", ":", "C:", '"', "_", "x.cs", ".cs", "\n", "<", "=",
];
const patterns = [...app];
while (patterns.length < 1400) patterns.push(some(atoms, 1, 7).join(""));

const names = [
  "a", "b", "ab", ".a", "..", ".", "", "A", "K", "k", "K", "ß", "İ", "i̇", "é", "é",
  "😀", "x.cs", "X.CS", ".hidden.cs", "a.b", "[", "a-b", "c", "aa", "(", "a|b", "!a", "C:", "#a",
  "a b", "-", "1", "2", "node_modules", "Library", "library", "Assets", "Scripts", "Tests", ".git",
  "x.test.ts", "x.d.ts", "Damage.cs", "config", ".config", "{a}", "a*b.cs", "d.meta", "_x",
];
const paths = () =>
  Array.from({ length: 10 }, () => {
    const parts = some(names, 1, 4);
    if (next() < 0.08) parts.unshift("");
    if (next() < 0.08) parts.push("");
    return parts.join(next() < 0.03 ? "//" : "/");
  });

for (const [i, pattern] of patterns.entries()) {
  const max = next() < 0.1 ? pick([1, 3, 65]) : undefined;
  record.case(`brace ${i}`, "brace", [pattern, max ?? null], () =>
    bounded(() => braceExpand(pattern, max === undefined ? {} : { braceExpandMax: max })),
  );
}

const platforms = ["linux", "darwin", "win32"] as const;
const shapes = ["walk", "ignore", "reads"] as const;
function options(shape: (typeof shapes)[number], platform: (typeof platforms)[number]) {
  const nocase = platform !== "linux";
  const common = { nocomment: true, nonegate: true, noext: true, platform };
  if (shape === "walk")
    return { ...common, nocase, nocaseMagicOnly: nocase, dot: false, optimizationLevel: 2, nobrace: false };
  if (shape === "ignore")
    return { ...common, nocase, nocaseMagicOnly: false, dot: true, optimizationLevel: 2, nobrace: false };
  return { ...common, nocase: false, nocaseMagicOnly: false, dot: false, optimizationLevel: 0, nobrace: true };
}

for (const [i, pattern] of patterns.entries()) {
  // The app's own patterns under every setup; a drawn one under one of them.
  const setups =
    i < app.length
      ? shapes.flatMap((shape) => platforms.map((platform) => [shape, platform] as const))
      : [[pick([...shapes]), pick([...platforms])] as const];
  for (const [shape, platform] of setups) {
    const set = options(shape, platform);
    const tried = paths();
    // A literal spelling of the pattern itself, so that something matches.
    tried.push(pattern, pattern.replace(/\*+/g, "a").replace(/\?/g, "b"));
    record.case(`match ${i} ${shape} ${platform}`, "match", [pattern, set, tried], () =>
      bounded(() => {
        const matcher = new Minimatch(pattern, set);
        return {
          set: matcher.set.map((parts) =>
            parts.map((part) =>
              part === GLOBSTAR
                ? null
                : typeof part === "string"
                  ? part
                  : { re: (part as any)._src, flags: part.flags },
            ),
          ),
          matches: tried.map((path) => matcher.match(path)),
        };
      }),
    );
  }
}

const picoAtoms = [
  ...atoms, "@(a|b)", "+(a)", "*(a)", "*(a)*(b)", "+(a|aa)", "+(*(a))", "!(a)", "!(*.cs)",
  ".!(x)", "?(a)", "(?:", "(?<", "(?=", "\\\\", "\\.", "{a..c}", "..", "[:alpha:]", "[[:", ":]]",
  "./", "**/", "/**", "***", "**/**", "|)", "'",
];
const picoPatterns = [...app, "**/node_modules/**", "**/.git/**", "*.cs", "*.{ts,js}", "./a", "!**/*.cs",
  "!!a", "a!", "**a", "a**", "a**/b", "**/a**", "{a,**/b}", "(a|**)", "+(a|b)c", "!(a/b)", "a/!(*)",
  "a/**/b/**", "**/**/a", "*/**/*", "[a/b]", "\\", "a\\", "a\\\\", "*.*.cs", "**/*.x.y", ".**", "*..*",
  "[[:alpha:][:digit:]]", "[^/]", "a{b,c}{d..f}", "{a..}", "{..a}", "a..b", "{[..]}", '"a*"', 'a"(b"',
  // These the parser never finishes.
  "a/\\\\\\\\", "(\\\\\\\\\\", "[][:alpha:",
];
while (picoPatterns.length < 2600) picoPatterns.push(some(picoAtoms, 1, 7).join(""));

for (const [i, pattern] of picoPatterns.entries()) {
  const kinds = i < app.length + 50 ? ["plain", "dot", "windows"] : [pick(["plain", "dot", "dot", "windows"])];
  for (const kind of kinds) {
    const set =
      kind === "plain" ? undefined : { dot: true, windows: kind === "windows" };
    const tried = paths().slice(0, 6);
    tried.push(pattern, pattern.replace(/\*+/g, "a").replace(/\?/g, "b"), some(names, 1, 3).join("\\"));
    // A pattern the parser never finishes is recorded as such.
    let source: unknown;
    try {
      source = bounded(() => picomatch.makeRe(pattern, set).source);
    } catch (error: any) {
      if (error?.code === "ERR_SCRIPT_EXECUTION_TIMEOUT") {
        record.case(`pico hang ${i} ${kind}`, "pico-hang", [pattern, kind], () => true);
        continue;
      }
    }
    let answer: unknown;
    let failure: unknown;
    try {
      answer = bounded(() => {
        const match = set === undefined ? picomatch(pattern) : picomatch(pattern, set);
        return {
          source: picomatch.makeRe(pattern, set).source,
          matches: tried.map((path) => match(path)),
        };
      });
    } catch (error: any) {
      // An expression that backtracks for longer than we wait has no recorded answer.
      if (error?.code === "ERR_SCRIPT_EXECUTION_TIMEOUT") {
        console.log(`sb-replay: gave up on ${JSON.stringify(pattern)} (${kind})`);
        continue;
      }
      failure = error;
    }
    record.case(`pico ${i} ${kind}`, "pico", [pattern, kind, tried], () => {
      if (failure) throw failure;
      return answer;
    });
  }
}

// Text that spells the stand-ins an escaped character is read behind: the original puts a random
// number in its own, so its input cannot hold them.
const spelled = ["SLASH", "OPEN", "CLOSE", "COMMA", "PERIOD"].flatMap((name) => {
  const mark = `\0${name}\u0001\0`;
  return [`${mark}{a,b}`, `{a,b}${mark}`, `{${mark},x\\${","}y}`, `\0${name}\u0001\u0001\0{1..2}`, `a\0${name}\u0001{a,b}\\{`];
});
for (const [i, pattern] of spelled.entries()) {
  record.case(`brace stand-in ${i}`, "brace", [pattern, null], () => braceExpand(pattern));
}
// The same, assembled by the expansion out of runs the pattern holds apart.
const joined = ["SLASH", "OPEN", "CLOSE", "COMMA", "PERIOD"].flatMap((name) => {
  const head = `\0${name}\u0001`;
  return [
    `${head}{\u0001,a}\0`,
    `{${head},a}{\u0001,b}\0`,
    `${head}{}{\u0001,a}{\u0001,b}\0`,
    `{\\},x}${head}{\u0001,a}\0`,
  ];
});
for (const [i, pattern] of joined.entries()) {
  record.case(`brace assembled ${i}`, "brace", [pattern, null], () => braceExpand(pattern));
}
record.write();
