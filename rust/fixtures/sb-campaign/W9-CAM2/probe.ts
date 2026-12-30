// The original module with its private names exported, written under rust/target (git-ignored)
// so that its imports and node_modules resolve. Nothing under src/ is changed.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "../../../..");

export async function original(names: readonly string[]): Promise<any> {
  const from = resolve(repository, "src/campaign");
  const dir = resolve(repository, `rust/target/w9cam2-probe/${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const source = readFileSync(resolve(from, "campaign-manager.ts"), "utf8").replace(
    /(\bfrom\s+|\bimport\()"(\.\.?\/[^"]+)"/g,
    (_, head: string, path: string) => `${head}"${pathToFileURL(resolve(from, path.replace(/\.js$/, ".ts"))).href}"`,
  );
  const exported = new Set([...source.matchAll(/^export (?:async )?(?:function|const|class) (\w+)/gm)].map((m) => m[1]));
  const file = resolve(dir, "campaign-manager.ts");
  writeFileSync(file, `${source}\nexport { ${names.filter((n) => !exported.has(n)).join(", ")} };\n`);
  return import(pathToFileURL(file).href);
}
