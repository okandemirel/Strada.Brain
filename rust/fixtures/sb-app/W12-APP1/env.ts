// What the original's other readers see of the variables a skill sets: the shell command's
// environment, a later read of `process.env`, and the environment of a deployment script.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W12-APP1/env.ts \
//     rust/fixtures/sb-app/W12-APP1/env.json
import { chmodSync, mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { buildShellEnv } from "../../../../src/agents/tools/shell-env-policy.js";
import { DeploymentExecutor } from "../../../../src/daemon/deployment/deployment-executor.js";
import { SkillEnvInjector } from "../../../../src/skills/skill-env-injector.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("sb-app/W12-APP1/env");
const NAMES = ["W12_SKILL_VALUE", "W12_KEPT", "BROWSER_HEADLESS", "NODE_ENV", "OPENAI_API_KEY"];
const START: Record<string, string> = {
  PATH: "/usr/bin:/bin",
  W12_KEPT: "from-the-start",
  NODE_ENV: "started",
  SHELL_EXEC_ENV_PASSTHROUGH: "W12_SKILL_VALUE,W12_KEPT",
};
for (const name of NAMES) delete process.env[name];
Object.assign(process.env, START);

const project = join(realpathSync(process.env["HOME"]!), "project");
mkdirSync(project);
const script = join(project, "deploy.sh");
writeFileSync(script, '#!/bin/sh\nprintf "%s|%s" "$PATH" "$NODE_ENV"\n');
chmodSync(script, 0o755);
const db = { exec() {}, prepare: () => ({ all: () => [], run: () => ({ changes: 0 }), get() {} }) };
const logger = { debug() {}, info() {}, warn() {}, error() {} };
const executor = new DeploymentExecutor(
  { enabled: true, scriptPath: "deploy.sh", executionTimeoutMs: 60_000 } as never,
  project,
  logger,
  db as never,
);

async function seen() {
  const shell = buildShellEnv(process.env).env;
  const deployed = await (executor as unknown as {
    runScript(path: string, proposal: { id: string }): Promise<{ stdout: string }>;
  }).runScript(script, { id: "p" });
  return {
    read: NAMES.map((name) => process.env[name] ?? null),
    shell: ["W12_SKILL_VALUE", "W12_KEPT"].map((name) => shell[name] ?? null),
    headless: process.env["BROWSER_HEADLESS"] !== "false",
    deploy: deployed.stdout,
  };
}

const injector = new SkillEnvInjector();
const STEPS: [string, "inject" | "restore", string, Record<string, string>?][] = [
  ["first skill", "inject", "first", {
    W12_SKILL_VALUE: "one", W12_KEPT: "changed", BROWSER_HEADLESS: "false",
    NODE_ENV: "skill", PATH: "/usr/bin:/bin:/invented/skill", OPENAI_API_KEY: "invented-one",
  }],
  ["second skill", "inject", "second", { W12_SKILL_VALUE: "two", BROWSER_HEADLESS: "true" }],
  ["the first is unloaded", "restore", "first"],
  ["the second is unloaded", "restore", "second"],
];
await rec.caseAsync("the start", "env", { step: "start", start: START }, seen);
for (const [name, op, owner, env] of STEPS) {
  await rec.caseAsync(name, "env", { step: op, owner, env: env ?? null }, async () => {
    if (op === "inject") injector.inject(owner, env!);
    else injector.restore(owner);
    return seen();
  });
}
rec.write();
