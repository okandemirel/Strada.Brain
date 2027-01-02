// Every built-in tool and bundled skill of the original, handed `null`, `{}`, lists and scalars:
// what it answers, which programs it starts and whether it writes a file.
//
// The script puts its own `dotnet`, `gh` and `npm` (fakes) and `git` (a logging wrapper) first on
// PATH. The repository is made in a temporary folder, which is also HOME.
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { ToolRegistry } from "../../../../src/core/tool-registry.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";

const root = realpathSync(mkdtempSync(join(tmpdir(), "null1-")));
const logs = realpathSync(mkdtempSync(join(tmpdir(), "null1-log-")));
createLogger("error", join(logs, "null1.log"));
pin({ now: 1_800_000_000_000, seed: 5 });
const rec = recorder("W12-NULL1-builtins");

const bin = join(logs, "bin");
const started = join(logs, "started");
mkdirSync(bin);
const realGit = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();
for (const [name, then] of [["dotnet", "echo 8.0.100"], ["gh", "echo fake-gh"], ["npm", "exit 1"], ["git", `exec ${realGit} "$@"`]]) {
  writeFileSync(join(bin, name!), `#!/bin/sh\necho ${name} "$1" >> ${started}\n${then}\n`);
  chmodSync(join(bin, name!), 0o755);
}
process.env["PATH"] = `${bin}:${process.env["PATH"]}`;
process.env["HOME"] = root;
process.env["OPENAI_API_KEY"] = "test";

let made = 0;
function world() {
  const project = join(root, `w${made++}`);
  mkdirSync(join(project, "src"), { recursive: true });
  const git = (...args: string[]) => execFileSync(realGit, args, { cwd: project, stdio: "pipe" });
  git("init", "-q", "-b", "main");
  git("config", "user.email", "test@example.invalid");
  git("config", "user.name", "Test");
  writeFileSync(join(project, "src", "a.ts"), "one\n");
  git("add", ".");
  git("commit", "-q", "-m", "first");
  writeFileSync(join(project, "src", "a.ts"), "changed\n");
  rmSync(started, { force: true });
  return project;
}

/** Every file under the temporary folder with its size and time; git's index is git's own. */
function files(dir = root): string {
  return readdirSync(dir, { withFileTypes: true })
    .map((entry) => {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) return files(path);
      if (entry.name === "index") return "";
      const stat = statSync(path);
      return `${path} ${stat.size} ${stat.mtimeMs}\n`;
    })
    .sort()
    .join("");
}
const programs = () => (existsSync(started) ? [...new Set(readFileSync(started, "utf8").trim().split("\n"))] : []);
const masked = (value: unknown, project: string) =>
  String(value).split(project).join("<project>").split(root).join("<root>").replace(/\b[0-9a-f]{7,40}\b/g, "<id>");
const within = <T>(work: Promise<T>): Promise<T> => {
  let timer: NodeJS.Timeout;
  return Promise.race([work, new Promise<never>((_, no) => { timer = setTimeout(() => no(new Error("no answer in 60 s")), 60_000); })]).finally(() => clearTimeout(timer));
};

const vaults = { get: () => undefined, list: () => [], register: () => {}, resolveVaultForPath: () => undefined, resolveDefaultVault: () => undefined };
const rag = { indexProject: async () => ({}), search: async () => [], getStats: () => ({}) };
const memory = { retrieve: async () => ({ kind: "ok", value: [] }), storeNote: async () => {}, cacheAnalysis: async () => {} };
const registry = new ToolRegistry();
await registry.initialize({} as never, { memoryManager: memory, ragPipeline: rag, vaultRegistry: vaults } as never);
await registry.waitForRegistrations?.();
const tools: [string, any, "built-in" | "skill"][] = registry.getToolInventory().map((t) => t.name).sort()
  .map((name) => [name, registry.get(name)!, "built-in"]);
for (const skill of ["file-utils", "github-utils", "hello-world", "json-utils", "system-info", "unity-helpers", "web-search"]) {
  const module: any = await import(`../../../../src/skills/bundled/${skill}/index.js`);
  const list: any[] = module.tools ?? module.default?.tools ?? module.default;
  for (const tool of list) tools.push([tool.name, tool, "skill"]);
}

const inputs: [string, unknown][] = [
  ["null", null], ["empty object", {}], ["empty list", []], ["list", ["a"]],
  ["text", "x"], ["empty text", ""], ["number", 7], ["zero", 0], ["true", true], ["false", false],
];
const differs: string[] = [];
/** The machine's own numbers, which change from one call to the next. */
const own = (name: string, content: unknown) => (name.startsWith("system_") ? "<the machine's>" : content);
for (const [name, tool, kind] of tools) {
  let empty = "";
  for (const [label, input] of inputs) {
    const project = world();
    const before = files();
    let seen = "";
    await rec.caseAsync(`execute ${name} ${label}`, "execute", { name, kind, input }, async () => {
      let answer: Record<string, unknown>;
      try {
        const result = await within(tool.execute(input as never, { projectPath: project, workingDirectory: project, readOnly: false, vaultRegistry: vaults } as never)) as any;
        answer = { content: own(name, masked(result.content, project)), isError: result.isError ?? false };
      } catch (error: any) {
        answer = { thrown: String(error.name), message: masked(error.message, project) };
      }
      const out = { ...answer, started: programs(), wrote: files() !== before };
      seen = JSON.stringify(out);
      return out;
    });
    if (label === "empty object") empty = seen;
    else if (label !== "null" && empty && seen !== empty) differs.push(`${name} ${label}`);
  }
}
// `null` under the other contexts a run can have: a tool may answer before it reads anything.
for (const [name, tool, kind] of tools) {
  for (const [label, extra] of [["read only", { readOnly: true }], ["no vault", { vaultRegistry: undefined }]] as const) {
    const project = world();
    const before = files();
    await rec.caseAsync(`null ${name} ${label}`, "context", { name, kind, context: label }, async () => {
      let answer: Record<string, unknown>;
      try {
        const result = await within(tool.execute(null as never, { projectPath: project, workingDirectory: project, readOnly: false, vaultRegistry: vaults, ...extra } as never)) as any;
        answer = { content: own(name, masked(result.content, project)), isError: result.isError ?? false };
      } catch (error: any) {
        answer = { thrown: String(error.name), message: masked(error.message, project) };
      }
      return { ...answer, started: programs(), wrote: files() !== before };
    });
  }
}
rec.case("every tool", "names", null, () => tools.map(([name, , kind]) => ({ name, kind })));
rec.case("lists and scalars that differ from an empty object", "differs", null, () => differs);
console.log(differs.join("\n"));
rec.write();
rmSync(root, { recursive: true, force: true });
rmSync(logs, { recursive: true, force: true });
process.exit(0);
