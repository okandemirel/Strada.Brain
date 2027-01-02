// Two and three manager calls under way at once, with what the registrar is handed and in which
// order; and a walk of a folder that holds names which are not UTF-8 (Linux: a file system that
// refuses such names cannot make that folder).
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { SkillManager } from "../../../../src/skills/skill-manager.js";
import { approveWorkspaceSkill } from "../../../../src/skills/skill-trust.js";
import { walkProjectFiles } from "../../../../src/skills/project-files.js";

createLogger("error", join(tmpdir(), "sb-w12-overlap.log"));
const rec = recorder("W12-NULL1-overlap");

const OWN = ["aa", "bb", "cc"];
const files: [string, string][] = OWN.flatMap((name) => [
  [`home/skills/${name}/SKILL.md`, `---\nname: ${name}\nversion: 1.0.0\ndescription: Skill ${name}\n---\n\nBody of ${name}\n`],
  [`home/skills/${name}/index.js`, `// SPEC {"tools":["${name}_t"]}\nexport const tools = ["${name}_t"].map((name) => ({ name, description: name, inputSchema: {}, execute: async () => ({ content: "" }) }));\n`],
]);

// `now` are made one behind the other; `within` is made while the first of them is inside its
// first call of the registrar. Two loads of all made side by side end either way, as the file
// system has it, so no case makes them so.
const cases: [string, string[], string?][] = [
  ["a load of all within a load of all", ["all"], "all"],
  ["a hot load within a load of all", ["all"], "aa"],
  ["a load of all within a hot load", ["aa"], "all"],
  ["a load of all, then a hot load", ["all", "aa"]],
  ["a hot load, then a load of all", ["aa", "all"]],
  ["two hot loads of one skill and one of another", ["bb", "aa", "aa"]],
];
for (const [name, calls, within] of cases) {
  await rec.caseAsync(name, "overlap", { files, calls, within: within ?? null }, async () => {
    const t = realpathSync(mkdtempSync(join(tmpdir(), "sb-w12-")));
    for (const [path, content] of files) {
      mkdirSync(join(t, path, ".."), { recursive: true });
      writeFileSync(join(t, path), content);
    }
    process.env.HOME = join(t, "home");
    process.env.STRADA_HOME = join(t, "home");
    // A hot load takes the folder above `skills` as the project, and asks for an approval.
    for (const name of OWN) await approveWorkspaceSkill(join(t, "home"), join(t, "home/skills", name));
    const registered: string[] = [];
    const manager = new SkillManager();
    manager.setToolRegistrar(
      (tools) => {
        const own = tools.map((tool) => tool.name).filter((tool) => OWN.some((o) => tool.includes(`${o}_t`)));
        if (own.length) registered.push(own.join(","));
        if (own.length && within && running.length === calls.length) running.push(load(within));
        return undefined as never;
      },
      () => {},
    );
    const entry = (e: any) => [e.manifest.name, e.status, e.gateReason ?? null];
    const own = (entries: readonly any[]) => entries.filter((e) => e.tier !== "bundled").map(entry);
    async function load(call: string): Promise<unknown> {
      return call === "all"
        ? own(await manager.loadAll(join(t, "ws")))
        : await manager.loadSingle(join(t, "home/skills", call)).then((hot) => hot && entry(hot));
    }
    // The registrar reads this while the calls are being made.
    const running: Promise<unknown>[] = [];
    for (const call of calls) running.push(load(call));
    for (let i = 0; i < running.length; i++) await running[i];
    const results = await Promise.all(running);
    rmSync(t, { recursive: true, force: true });
    // Which call ends first is the file system's; with hot loads alone, so is the order they
    // reach the registrar and the entries in.
    const entries = own(manager.getEntries());
    if (![...calls, within].includes("all")) {
      registered.sort();
      entries.sort();
    }
    const said = JSON.stringify({ results, registered, entries });
    return JSON.parse(said.split(join(t, "..")).join("$R"));
  });
}

const names = ["ok.txt", "bad-\\xff.txt", "dir-\\xfe/inner.txt", "sub/\\xc3.md"];
await rec.caseAsync("names that are no UTF-8", "walk", { names }, async () => {
  const t = realpathSync(mkdtempSync(join(tmpdir(), "sb-w12-")));
  const bytes = (name: string) => Buffer.from(`${t}/${name}`.replace(/\\x(..)/g, (_, hex) => String.fromCharCode(parseInt(hex, 16))), "latin1");
  for (const name of names) {
    const path = bytes(name);
    const slash = path.lastIndexOf("/");
    mkdirSync(path.subarray(0, slash), { recursive: true });
    writeFileSync(path, "x");
  }
  const walk = { truncated: false };
  const found: string[] = [];
  for await (const file of walkProjectFiles(t, walk)) found.push(file.relPath);
  rmSync(bytes(""), { recursive: true, force: true });
  return { found: found.sort(), truncated: walk.truncated };
});
rec.write();
process.exit(0);
