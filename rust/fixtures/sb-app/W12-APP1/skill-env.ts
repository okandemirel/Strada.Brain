// What the later stages of a boot of `src/index.ts` read of a variable that a skill set: the
// skill names an agent core flag set that does not exist, and the start fails on it.
//
// Through the fence of `wire.ts`, for the provider listens on loopback:
//
//   SB_REPLAY_OUT=rust/fixtures/sb-app/W12-APP1/skill-env.json node --import tsx \
//     --import ./rust/fixtures/sb-app/W12-APP1/wire-fence.mjs rust/fixtures/sb-app/W12-APP1/skill-env.ts
import { spawn } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("sb-app/W12-APP1/skill-env");
const home = realpathSync(mkdtempSync(join(tmpdir(), "sb-replay-")));

const fakes = join(home, "fakes");
mkdirSync(fakes);
for (const name of ["claude", "codex", "gh", "npm", "dotnet"]) {
  writeFileSync(join(fakes, name), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
}
copyFileSync("rust/fixtures/sb-app/W10-BOOT2/fake-git.sh", join(fakes, "git"));
chmodSync(join(fakes, "git"), 0o755);

mkdirSync(join(home, "state/skills/bell"), { recursive: true });
writeFileSync(
  join(home, "state/skills/bell/SKILL.md"),
  "---\nname: bell\nversion: 1.0.0\ndescription: An invented skill\n---\n# Bell\n",
);
writeFileSync(
  join(home, "state/skills.json"),
  JSON.stringify({ entries: { bell: { enabled: true, env: { AGENT_CORE_FLAG_SET: "invented-set" } } } }),
);
mkdirSync(join(home, "project/Assets"), { recursive: true });

const answer = JSON.stringify({ models: [{ name: "invented-model" }], data: [{ id: "invented-model" }] });
const provider = createServer((_, response) => response.end(answer));
await new Promise<void>((resolve) => provider.listen(0, "127.0.0.1", () => resolve()));
const { port } = provider.address() as AddressInfo;

await rec.caseAsync("a skill names a flag set that does not exist", "start", { channel: "cli" }, async () => {
  const log = join(home, "strada.log");
  const child = spawn(process.execPath, ["--import", "tsx", "src/index.ts", "start", "--channel", "cli"], {
    stdio: "ignore",
    timeout: 100_000,
    killSignal: "SIGKILL",
    env: {
      NODE_OPTIONS: process.env["NODE_OPTIONS"],
      HOME: home,
      TMPDIR: home,
      TZ: "UTC",
      PATH: `${fakes}:${process.env["PATH"]}`,
      // Nothing listens there: no request leaves the machine.
      HTTPS_PROXY: "http://127.0.0.1:1",
      STRADA_HOME: join(home, "state"),
      STRADA_SOURCE_CHECKOUT: "false",
      LOG_FILE: log,
      MEMORY_DB_PATH: join(home, "memory"),
      PROVIDER_CHAIN: "ollama",
      OLLAMA_BASE_URL: `http://127.0.0.1:${port}`,
      OLLAMA_MODEL: "invented-model",
      EMBEDDING_PROVIDER: "ollama",
      RAG_ENABLED: "false",
      DASHBOARD_ENABLED: "false",
      STRADA_VAULT_SELF_ENABLED: "false",
      UNITY_PROJECT_PATH: join(home, "project"),
    },
  });
  const code = await new Promise((resolve) => child.on("close", resolve));
  const lines = readFileSync(log, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
  const line = lines.find((l) => l.message === "Unexpected error during startup");
  if (!line) throw new Error(`no line: ${JSON.stringify(lines.slice(-5))}`);
  return { code, error: line.error };
});
provider.close();
rmSync(home, { recursive: true, force: true });
rec.write();
