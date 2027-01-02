// Records the original's skills, trust store and plugin rules.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-extensions/W7-EXT1/record.ts \
//     rust/fixtures/sb-extensions/W7-EXT1/cases.json        (SB_SEED=n draws other inputs: cases
// held out until after the port was written are in heldout.json, seed 7919)
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, delimiter, join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { standIn } from "../../../crates/sb-replay/node/standin.mjs";
import { parseFrontmatter } from "../../../../src/skills/frontmatter-parser.js";
import { findSkillEntryPoint } from "../../../../src/skills/skill-entry-point.js";
import { isValidRepoUrl, isValidSkillName } from "../../../../src/skills/skill-installer.js";
import { findOutsideImports, findOutsidePackageTargets, isSkillCodeFile, specifierLeavesSkill } from "../../../../src/skills/skill-import-scan.js";
import { dependencyListProblem, partitionDependencyGraph } from "../../../../src/plugins/registry.js";
import { searchRegistry } from "../../../../src/skills/skill-registry-client.js";
import { checkGates, requirementShapeProblems } from "../../../../src/skills/skill-gating.js";
import { readSkillConfig, setSkillEnabled } from "../../../../src/skills/skill-config.js";
import * as I from "./pure.js";
import { scenarios } from "./scenarios.js";
import { run } from "./world.js";
import { discoverSkills, loadSkillTools } from "../../../../src/skills/skill-loader.js";

const record = recorder("sb-extensions/W7-EXT1");
const clean = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
let count = 0;
const sync = (op: string, input: unknown, call: () => unknown) => record.case(`${op}-${count++}`, op, clean(input), () => clean(call()));
const later = (op: string, input: unknown, call: () => Promise<unknown>) => record.caseAsync(`${op}-${count++}`, op, clean(input), async () => clean(await call()));

for (const raw of I.frontmatterInputs) sync("frontmatter", { raw }, () => parseFrontmatter(raw));
for (const names of I.entryLists) sync("entry", { names }, () => findSkillEntryPoint(names));
for (const name of I.nameInputs) sync("validName", { name }, () => isValidSkillName(name));
for (const url of I.urlInputs) sync("validUrl", { url }, () => isValidRepoUrl(url));
const hashed = { files: new Set(I.hashedSample.files), dirs: new Set(I.hashedSample.dirs) };
for (const { from, source, hashed: with_ } of I.scanInputs) {
  sync("imports", { from, source, hashed: with_ ? I.hashedSample : null }, () => findOutsideImports("/s", `/s/${from}`, source, with_ ? hashed : undefined));
}
for (const specifier of I.specifiers) {
  for (const from of ["index.js", "lib/c.tsx", "../x.js"]) {
    for (const with_ of [false, true]) {
      sync("leaves", { from, specifier, hashed: with_ ? I.hashedSample : null }, () => specifierLeavesSkill("/s", `/s/${from}`, specifier, with_ ? hashed : undefined));
    }
  }
  sync("isCode", { name: specifier }, () => isSkillCodeFile(specifier));
}
for (const [i, source] of I.packageInputs.entries()) {
  const from = i % 2 ? "lib/package.json" : "package.json";
  sync("package", { from, source, hashed: i % 3 ? I.hashedSample : null }, () => findOutsidePackageTargets("/s", `/s/${from}`, source, i % 3 ? hashed : undefined));
}
for (const graph of I.graphs) {
  sync("graph", { graph }, () => {
    const { order, unresolvable } = partitionDependencyGraph(new Map(graph));
    return { order, unresolvable: [...unresolvable], problems: graph.map(([, raw]) => dependencyListProblem(raw)) };
  });
}
for (const registry of I.registries) {
  for (const query of registry && (registry as any).version ? I.queries : ["a"]) sync("search", { registry, query }, () => searchRegistry(registry as never, query));
}

const bin = realpathSync(mkdtempSync(join(tmpdir(), "sb-bin-")));
for (const name of process.platform === "win32" ? ["which", "where"] : ["which"]) standIn(bin, name, "case \"$1\" in sb-yes) exit 0;; *) exit 1;; esac\n");
const oldPath = process.env.PATH;
process.env.PATH = `${bin}${delimiter}${oldPath}`;
process.env.SBT_SET = "1";
process.env.SBT_EMPTY = "";
for (const [i, requires] of I.gateInputs.entries()) {
  const config = i % 4 ? I.gateConfig : undefined;
  const active = i % 3 ? undefined : ["x", "a"];
  await later("gates", { requires, config, active }, async () => {
    const result = await checkGates(requires as never, config, active && new Set(active));
    // Lookups that race end in any order.
    return { ...result, reasons: [...result.reasons].sort() };
  });
  if (requires && typeof requires === "object") sync("shape", { requires }, () => requirementShapeProblems(requires as never));
}
process.env.PATH = oldPath;
rmSync(bin, { recursive: true, force: true });

for (const text of I.configTexts) {
  const home = mkdtempSync(join(tmpdir(), "sb-config-"));
  process.env.STRADA_HOME = home;
  writeFileSync(join(home, "skills.json"), text);
  await later("config", { text }, async () => {
    const read = await readSkillConfig();
    let written: string | null = null;
    let refused: string | null = null;
    try {
      await setSkillEnabled("t", false);
      written = readFileSync(join(home, "skills.json"), "utf8");
    } catch (error) {
      refused = (error as Error).message.split(home).join("$T");
    }
    return { read, written, refused };
  });
  rmSync(home, { recursive: true, force: true });
}

// Held-out inputs are the seeded ones: the written worlds are the same under every seed.
if (I.seed === 1) {
await record.caseAsync("bundled", "bundled", null, async () => {
  const found = (await discoverSkills(undefined, [])).filter((skill) => skill.tier === "bundled");
  const tools: Record<string, string[]> = {};
  // Raw names: the loader puts `skill_<name>_` in front of each.
  for (const skill of found) {
    const prefix = `skill_${skill.manifest.name}_`;
    tools[basename(skill.path)] = (await loadSkillTools(skill)).map((tool) => tool.name.slice(prefix.length));
  }
  return tools;
});

for (const [name, scenario] of scenarios(I)) {
  await record.caseAsync(name, "scenario", scenario, () => run(scenario));
}
}
record.write();
