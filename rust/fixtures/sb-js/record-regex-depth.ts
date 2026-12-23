// Where Node's RegExp gives up ("Maximum call stack size exceeded") on inputs of millions of units,
// and where it still matches: literals of the app, on `prefix + unit.repeat(n) + suffix`. Every
// probe is at least 1% clear of the depth at which Node, or the port, starts to throw.
import { readFileSync } from "node:fs";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("sb-js/regex-depth");

type Shape = [name: string, file: string, re: RegExp, prefix: string, unit: string, suffix: string, repeats: number[]];

const PATH_PATTERN =
  /(?:^|[\s"'`(<])((?:\/|~\/)(?:\\[^\n]|[^\s"'`)<>|\\])+|[A-Za-z]:[\\/][^\s"'`)<>|]+|file:\/\/[^\s"'`)<>|]+)/gu;
const UNITY_PATH = /\b(?:Assets|Packages|ProjectSettings)\/(?:(?:(?!\b(?:Assets|Packages|ProjectSettings)\/)[^/,;:"`\n])+\/)*[\w.@-]*/g;

const SHAPES: Shape[] = [
  ["test names", "src/tasks/test-verdict.ts", /\b[A-Z][A-Za-z0-9]*(?:\.[A-Za-z_][A-Za-z0-9_]*){2,}\b/g,
    "Aa", ".aa", ".aa", [1_000_000, 3_000_000, 3_500_000]],
  ["names content", "src/campaign/campaign-planner.ts",
    /[A-Za-z0-9_\-]+\/[A-Za-z0-9_\-.]+|\b[A-Za-z0-9_\-]+\.(?:cs|unity|asset|prefab|png|json|md|shader|mat|asmdef|cginc|hlsl|wav|mp3|ogg|ts)\b|\b[A-Z][A-Za-z0-9_]*(?:\.[A-Z][A-Za-z0-9_]*)+\b/,
    "Aa", ".Aa", "", [1_000_000, 3_000_000, 3_500_000]],
  ["unity path, many folders", "src/campaign/requirement-identity.ts", UNITY_PATH,
    "Assets/", "a/", "", [1_000_000, 3_000_000, 8_000_000, 8_600_000]],
  ["unity path, one long folder", "src/campaign/requirement-identity.ts", UNITY_PATH,
    "Assets/", "a", "/", [1_000_000, 8_200_000, 8_600_000]],
  ["user path", "src/security/user-authorized-paths.ts", PATH_PATTERN,
    "/", "a", "", [1_000_000, 4_000_000, 6_000_000, 8_600_000]],
  ["user path, escapes", "src/security/user-authorized-paths.ts", PATH_PATTERN,
    "/", "\\a", "", [1_000_000, 4_000_000, 6_000_000, 8_600_000]],
  ["leading dot slashes", "src/rag/file-pattern.ts", /^(\.\/)+/,
    "", "./", "", [1_000_000, 3_300_000, 3_500_000, 4_500_000]],
  ["quoted strings", "src/agents/tools/shell-exec.ts", /"(?:[^"\\]|\\.)*"|'[^']*'/gu,
    '"', "a", '"', [1_000_000, 8_200_000, 8_600_000, 9_000_000]],
];

for (const [name, file, re, prefix, unit, suffix, repeats] of SHAPES) {
  if (!readFileSync(file, "utf8").includes(String(re))) throw new Error(`${name}: no longer a literal of ${file}`);
  for (const n of repeats) {
    const input = { source: re.source, flags: re.flags, prefix, unit, repeats: n, suffix };
    rec.case(`${name} x ${n}`, "depth", input, () => {
      const found = new RegExp(re).exec(prefix + unit.repeat(n) + suffix);
      return found ? { index: found.index, length: found[0].length } : null;
    });
  }
}

rec.write();
