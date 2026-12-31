// Every tool the original registers as read-only, handed `null` and `{}`: what it answers on
// `null`, which programs it starts and whether it writes a file. For those that start one or write,
// also what a call comes to through `executeToolCalls`.
//
// The script puts its own `dotnet` (a fake) and `git` (a logging wrapper) first on PATH. The
// repository is made in a temporary folder, which is also HOME.
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { ToolRegistry } from "../../../../src/core/tool-registry.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";

const root = realpathSync(mkdtempSync(join(tmpdir(), "agt3c-")));
const logs = realpathSync(mkdtempSync(join(tmpdir(), "agt3c-log-")));
createLogger("error", join(logs, "agt3c.log"));
pin({ now: 1_800_000_000_000, seed: 5 });
const rec = recorder("W8-AGT3-third-follow-up");

const bin = join(logs, "bin");
const started = join(logs, "started");
mkdirSync(bin);
const realGit = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();
for (const [name, then] of [["dotnet", "echo 8.0.100"], ["git", `exec ${realGit} "$@"`]]) {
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
const readers = registry.getToolInventory().filter((t) => t.readOnly).map((t) => t.name).sort();

const acting: string[] = [];
for (const name of readers) {
  for (const [label, input] of [["null", null], ["empty object", {}]] as const) {
    const project = world();
    const before = files();
    await rec.caseAsync(`execute ${name} ${label}`, "execute", { name, input }, async () => {
      let answer: Record<string, unknown>;
      try {
        const result = await within(registry.get(name)!.execute(input as never, { projectPath: project, workingDirectory: project, readOnly: false, vaultRegistry: vaults } as never));
        answer = label === "null" ? { content: masked(result.content, project), isError: result.isError ?? false } : {};
      } catch (error: any) {
        answer = { thrown: String(error.name), message: masked(error.message, project) };
      }
      const ran = programs();
      const wrote = files() !== before;
      if ((ran.length > 0 || wrote) && !acting.includes(name)) acting.push(name);
      return { ...answer, started: ran, wrote };
    });
  }
}
rec.case("read only", "readers", null, () => readers);
rec.case("start a program or write", "acting", null, () => acting);

for (const name of acting) {
  for (const mode of ["background", "interactive"]) {
    for (const [label, input] of [["null", null], ["empty object", {}]] as const) {
      const project = world();
      const provider = { name: "mock", capabilities: { toolCalling: true }, chat: async () => ({}) };
      const orch: any = new Orchestrator({
        providerManager: { getProvider: () => provider, getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }), shutdown: () => {} },
        tools: [],
        channel: { name: "cli", sendText: async () => {}, sendMarkdown: async () => {}, requestConfirmation: async () => "Yes" },
        projectPath: project,
        readOnly: false,
        requireConfirmation: true,
      } as never);
      orch.addTool(registry.get(name)!, registry.getMetadata(name)!);
      await rec.caseAsync(`call ${name} ${mode} ${label}`, "call", { name, mode, input }, async () => {
        const [result]: any = await within(orch.executeToolCalls("chat1", [{ id: "tc1", name, input }], { mode }));
        return { ...(label === "null" ? { content: masked(result.content, project), isError: result.isError ?? false } : {}), started: programs() };
      });
    }
  }
}
rec.write();
rmSync(root, { recursive: true, force: true });
rmSync(logs, { recursive: true, force: true });
process.exit(0);
