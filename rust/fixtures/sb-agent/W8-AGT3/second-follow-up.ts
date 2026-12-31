// `null`, a list or a scalar handed to the original's own writing tools: what each tool answers
// when it is executed, and what a call of it comes to through `executeToolCalls`.
//
// Run with a fake `dotnet`, `gh`, `claude`, `codex` and `npm` first on PATH. The repository and
// its remote are made in a temporary folder.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { ToolRegistry } from "../../../../src/core/tool-registry.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";

createLogger("error", join(tmpdir(), "agt3b.log"));
pin({ now: 1_800_000_000_000, seed: 5 });
const rec = recorder("W8-AGT3-second-follow-up");

const root = realpathSync(mkdtempSync(join(tmpdir(), "agt3b-")));
let made = 0;
/** A repository with a remote it is ahead of, a staged, an unstaged and a stashed change. */
function world() {
  const base = join(root, `w${made++}`);
  const project = join(base, "project");
  const remote = join(base, "remote.git");
  mkdirSync(join(project, "src"), { recursive: true });
  const git = (cwd: string, ...args: string[]) => execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  git(base, "init", "-q", "--bare", remote);
  git(project, "init", "-q", "-b", "main");
  git(project, "config", "user.email", "test@example.invalid");
  git(project, "config", "user.name", "Test");
  writeFileSync(join(project, "src", "a.ts"), "one\n");
  git(project, "add", ".");
  git(project, "commit", "-q", "-m", "first");
  git(project, "remote", "add", "origin", remote);
  git(project, "push", "-q", "-u", "origin", "main");
  writeFileSync(join(project, "src", "b.ts"), "two\n");
  git(project, "add", ".");
  git(project, "commit", "-q", "-m", "second");
  writeFileSync(join(project, "src", "a.ts"), "stashed\n");
  git(project, "stash", "-q");
  writeFileSync(join(project, "src", "c.ts"), "staged\n");
  git(project, "add", ".");
  writeFileSync(join(project, "src", "a.ts"), "changed\n");
  /** Everything a tool could have done to it. */
  const state = () => [
    git(project, "log", "--format=%s", "--all"),
    git(remote, "log", "--format=%s", "--all"),
    git(project, "stash", "list", "--format=%gs").split("\n").length,
    git(project, "status", "--porcelain"),
    git(project, "branch", "--list"),
    readdirSync(project).sort().join(),
    readFileSync(join(project, "src", "a.ts"), "utf8"),
  ].join("|");
  return { project, state };
}

const vaults = { get: () => undefined, list: () => [], register: () => {}, resolveVaultForPath: () => undefined };
const rag = { indexProject: async () => ({ totalFiles: 0, totalChunks: 0, indexed: 0, skipped: 0, durationMs: 0 }), search: async () => [], getStats: () => ({}) };
const memory = { retrieve: async () => ({ kind: "ok", value: [] }), storeNote: async () => {} };
const registry = new ToolRegistry();
await registry.initialize({} as never, { memoryManager: memory, ragPipeline: rag, vaultRegistry: vaults } as never);
const writers = registry.getToolInventory().filter((t) => !t.readOnly).map((t) => t.name).sort();

const INPUTS: Array<[string, unknown]> = [
  ["null", null], ["number", 5], ["true", true], ["string", "abc"], ["empty string", ""],
  ["empty list", []], ["list", ["src/a.ts", "x"]], ["empty object", {}],
];

/** The tool's answer, with the temporary folders masked. */
const masked = (value: unknown, project: string) => String(value).split(project).join("<project>").split(root).join("<root>");

const HANGS = "no answer in 20 s";
const within = <T>(label: string, work: Promise<T>): Promise<T> => {
  if (process.env.SB_SEED) process.stderr.write(`RUN ${label}\n`);
  let timer: NodeJS.Timeout;
  return Promise.race([work, new Promise<never>((_, no) => { timer = setTimeout(() => no(new Error(HANGS)), 20_000); })]).finally(() => clearTimeout(timer));
};

// The tool itself.
for (const name of writers) {
  for (const [label, input] of INPUTS) {
    const { project, state } = world();
    const before = state();
    await rec.caseAsync(`execute ${name} ${label}`, "execute", { name, input }, async () => {
      try {
        const result = await within(`execute ${name} ${label}`, registry.get(name)!.execute(input as never, { projectPath: project, workingDirectory: project, readOnly: false } as never));
        return { content: masked(result.content, project), isError: result.isError ?? false, changed: state() !== before };
      } catch (error: any) {
        return { thrown: String(error.name), message: masked(error.message, project), changed: state() !== before };
      }
    });
  }
}

// What depends on the context or is not registered as writing: the note writer with a vault
// registry attached, and the two .NET tools.
const attached = { resolveVaultForPath: () => undefined, resolveDefaultVault: () => undefined, get: () => undefined, list: () => [] };
for (const [name, extra] of [["vault_write_note", { vaultRegistry: attached }], ["dotnet_build", {}], ["dotnet_test", {}]] as const) {
  for (const [label, input] of INPUTS) {
    const { project, state } = world();
    const before = state();
    await rec.caseAsync(`beside ${name} ${label}`, "beside", { name, input }, async () => {
      try {
        const result = await within(`beside ${name} ${label}`, registry.get(name)!.execute(input as never, { projectPath: project, workingDirectory: project, readOnly: false, ...extra } as never));
        return { content: masked(result.content, project), isError: result.isError ?? false, changed: state() !== before };
      } catch (error: any) {
        return { thrown: String(error.name), message: masked(error.message, project), changed: state() !== before };
      }
    });
  }
}
rec.case("read only", "readonly", null, () => registry.getToolInventory().filter((t) => ["dotnet_build", "dotnet_test"].includes(t.name)).map((t) => [t.name, t.readOnly]));

// The same call as the orchestrator makes it.
for (const name of writers) {
  for (const mode of ["background", "interactive"]) {
    for (const [label, input] of INPUTS.filter(([label]) => ["null", "number", "list", "empty object"].includes(label))) {
      const { project, state } = world();
      const before = state();
      const provider = { name: "mock", capabilities: { toolCalling: true }, chat: async () => ({}) };
      const orch: any = new Orchestrator({
        providerManager: { getProvider: () => provider, getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }), shutdown: () => {} },
        tools: [],
        channel: { name: "cli", sendText: async () => {}, sendMarkdown: async () => {}, requestConfirmation: async () => "Yes" },
        projectPath: project,
        readOnly: false,
        requireConfirmation: true,
      } as never);
      // As the registry registers it, which is what marks it as writing.
      orch.addTool(registry.get(name)!, registry.getMetadata(name)!);
      await rec.caseAsync(`call ${name} ${mode} ${label}`, "call", { name, mode, input }, async () => {
        const [result]: any = await within(`call ${name} ${mode} ${label}`, orch.executeToolCalls("chat1", [{ id: "tc1", name, input }], { mode }));
        return { content: masked(result.content, project), isError: result.isError ?? false, changed: state() !== before };
      });
    }
  }
}
rec.case("writers", "writers", null, () => writers);
rec.write();
process.exit(0);
