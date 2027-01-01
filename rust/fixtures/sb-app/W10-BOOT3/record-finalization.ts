// The channel's start as the original does it: what runs in which order, what is logged, the
// notices and the boot report, for drawn boots. No channel, provider or Unity is reached.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { finalizeChannelStartupStage } from "../../../../src/core/bootstrap-stages/stage-finalization.js";
import { loadConfig, resetConfigCache } from "../../../../src/config/config.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { inJson, windows } from "../W10-SET1/windows.js";

createLogger("error", join(tmpdir(), "record.log"));
const next = random(Number(process.env["SB_SEED"] ?? 20261231));
const count = process.env["SB_SEED"] === undefined ? 24 : 300;
const record = recorder("sb-app/boot3-finalization");
const pick = <T>(items: readonly T[]): T => items[Math.floor(next() * items.length)]!;
const bool = () => pick([true, false]);
const key = ["invented", "-anthropic"].join("");
const home = process.env["STRADA_HOME"];
const folder = process.env["TMPDIR"];

for (let i = 0; i < count; i++) {
  const envs: Record<string, string> = {};
  const maybe = (name: string, values: string[]) => {
    const value = pick([undefined, ...values]);
    if (value !== undefined) envs[name] = value;
  };
  maybe("MULTI_AGENT_ENABLED", ["true", "false"]);
  maybe("STREAMING_ENABLED", ["true", "false"]);
  maybe("SUPERVISOR_ENABLED", ["true", "false"]);
  maybe("TASK_DELEGATION_ENABLED", ["true", "false"]);
  maybe("VAULT_ENABLED", ["true", "false"]);
  maybe("GOAL_MAX_PARALLEL", ["4"]);
  maybe("GOAL_MAX_RETRIES", ["2"]);
  const options = {
    channelType: pick(["web", "cli", "telegram", "web,telegram", ""]),
    channelHealthy: bool(),
    daemonMode: bool(),
    providerHealthy: pick([undefined, true, false]),
    embeddingStatus: pick([
      { state: "active", ragEnabled: true, configuredProvider: "auto", verified: true, usingHashFallback: false },
      { state: "degraded", ragEnabled: true, configuredProvider: "auto", notice: "no embeddings", verified: false, usingHashFallback: true },
      { state: "disabled", ragEnabled: false, configuredProvider: "auto", verified: false, usingHashFallback: false },
    ]),
    deploymentWired: bool(),
    alertingWired: bool(),
    backupWired: bool(),
    primaryProviderSupportsStreaming: pick([undefined, true, false]),
    supervisorWired: pick([undefined, true, false]),
    multiAgentWired: bool(),
    delegationWired: bool(),
    vaultRetrieval: pick([undefined, { registered: 0, semantic: false }, { registered: 2, semantic: true }, { registered: 1, semantic: false }]),
    stradaMcpRuntime: pick([undefined, null, { installed: true, sourcePath: "/m", version: "1.2.0", toolCount: 3, resourceCount: 1, promptCount: 0, bridgeConfigured: true, bridgeConnected: false, bridgeState: "connecting", availableToolCount: 2, unavailableToolCount: 1 }]),
    stradaMcpLoadFailure: pick([undefined, null, { refused: true, detail: "not trusted" }, { refused: false, detail: "boom" }]),
    startupNotices: pick([[], ["one", "two"], ["one", "", "one"]]),
  };
  const before = pick([null, "ok", "ok", "fails"]);
  const connect = pick(["ok", "ok", "ok", "ok", "fails"]);
  const scan = bool();
  const noFolder = pick([true, false, false, false]);
  await record.caseAsync(`start ${i}`, "finalize", { envs, options, before, connect, scan, noFolder }, async () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "boot3-start-")));
    for (const made of ["unity/Assets", "home", "install/dist/core", "tmp"]) mkdirSync(join(root, made), { recursive: true });
    writeFileSync(join(root, "install", "package.json"), "{}");
    const env = { STRADA_HOME: join(root, "home"), ANTHROPIC_API_KEY: key, UNITY_PROJECT_PATH: join(root, "unity"), ...envs };
    process.env["STRADA_HOME"] = env.STRADA_HOME;
    process.env["TMPDIR"] = join(root, noFolder ? "none" : "tmp");
    // `os.tmpdir()` reads these on Windows.
    const temps = { TEMP: process.env["TEMP"], TMP: process.env["TMP"] };
    if (windows) process.env["TEMP"] = process.env["TMP"] = process.env["TMPDIR"];
    resetConfigCache();
    const seen: unknown[] = [];
    const said = (level: string) => (message: string, meta?: unknown) => { seen.push([level, message, meta === undefined ? null : JSON.parse(JSON.stringify(meta))]); };
    const step = (name: string, how: string) => async () => {
      seen.push(`${name} starts`);
      await null;
      if (how === "fails") throw new Error(`${name} failed`);
      seen.push(`${name} done`);
    };
    const { channelHealthy, ...given } = options;
    let report: unknown = null;
    let thrown: string | null = null;
    try {
      const made = await finalizeChannelStartupStage({
        ...given,
        startupNotices: given.startupNotices.slice(),
        beforeChannelConnect: before === null ? undefined : step("before", before),
        channel: { connect: step("connect", connect), isHealthy: () => { seen.push("asked"); return channelHealthy; } },
        logger: { info: said("info"), warn: said("warn"), error: said("error"), debug: said("debug") },
        config: loadConfig(env),
        ...(scan ? { stradaDeps: { modulesInstalled: false, modulesPath: null, modulesVersion: null, modulesUnreferenced: "/m/Strada.Modules", warnings: [] } } : {}),
        moduleUrl: pathToFileURL(join(root, "install", "dist", "core", "bootstrap.js")).href,
      } as never);
      report = { ...made, generatedAt: "AT" };
    } catch (error) {
      thrown = (error as Error).message;
    }
    process.env["STRADA_HOME"] = home;
    process.env["TMPDIR"] = folder;
    if (windows) Object.assign(process.env, temps);
    rmSync(root, { recursive: true, force: true });
    return JSON.parse(JSON.stringify({ seen, thrown, report }).split(inJson(root)).join("$ROOT"));
  });
}
record.write(process.argv[2]!);
process.exit(0);
