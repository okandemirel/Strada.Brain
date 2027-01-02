#!/usr/bin/env node
/**
 * Strada Brain - AI-powered Unity development assistant
 *
 * Entry point for the application.
 * All initialization logic has been moved to bootstrap.ts
 */

// Early Node.js version guard — must run before any ESM imports that rely on 20+ features
const _nodeParts = process.versions.node.split(".").map(Number);
const _major = _nodeParts[0] ?? 0;
const _minor = _nodeParts[1] ?? 0;
if ((_major === 20 && _minor < 19) || _major === 21 || (_major === 22 && _minor < 12) || _major < 20) {
  console.error(
    `Strada Brain requires Node.js 20.19+ or 22.12+. Current: ${process.versions.node}`,
  );
  process.exit(1);
}

import { Command } from "commander";
import { setupShutdownHandlers } from "./core/shutdown-handlers.js";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import * as path from "node:path";
import { loadConfig, loadConfigSafe, resetConfigCache } from "./config/config.js";
import { createLogger, getLoggerSafe } from "./utils/logger.js";
import { Daemon } from "./gateway/daemon.js";
// NOTE: ./core/bootstrap.js is deliberately NOT imported statically. It pulls
// in the entire agent/vault/provider stack: measured on its own, 313 ms and
// 152 MB RSS against a 5 ms / 47 MB node+commander baseline — i.e. it was
// ~60% of the CLI's cold start and ~100 MB of its footprint, paid by every
// invocation including `--version`, `--help` and every command that never
// bootstraps. It is imported dynamically at its single call site instead.
import { createContainer } from "./core/di-container.js";
import { shouldEnableDaemonMode } from "./core/daemon-mode.js";
import { reloadEnvAfterSetup } from "./core/setup-env-reload.js";
import { SetupWizard, buildSetupAccessUrl, buildSetupReadyUrl } from "./core/setup-wizard.js";
import { AppError, setupGlobalErrorHandlers } from "./common/errors.js";
import { installEnvProxy, reportEnvProxy } from "./common/env-proxy.js";
import {
  acquireRuntimeLock,
  readRuntimeLockHolder,
  STALE_AFTER_MS as RUNTIME_LOCK_STALE_AFTER_MS,
  type RuntimeLockHolder,
} from "./core/runtime-lock.js";
import {
  getSafeCurrentWorkingDirectory,
  initializeRuntimeEnvironment,
  resolveDotenvPath,
} from "./common/runtime-paths.js";
import { CHANNEL_DEFAULTS } from "./common/constants.js";
import { isValidChannelSpec, parseChannelSpec } from "./channels/channel-spec.js";
import { runMetricsCommand } from "./metrics/metrics-cli.js";
import { registerDaemonCommands } from "./daemon/daemon-cli.js";
import { resolveDaemonDashboardClient, resolveDaemonOperatorClient } from "./core/daemon-dashboard-client.js";
import { operatorCredentialPath } from "./core/operator-credential.js";
import { registerPresetCommands } from "./config/preset-cli.js";
import {
  getConfiguredDefaultChannel,
  promptLauncherAction,
  resolveQuickLaunchAction,
  type RootLaunchOptions,
} from "./core/launcher.js";
import {
  DEFAULT_STOP_TIMEOUT_MS,
  describeUnsignalledLockHolder,
  getMatchingLocalRuntimeProcesses,
  inferChannelFromRuntimeCommand,
  isTcpPortBusy,
  restartNeedsWebPorts,
  stopRuntimeProcesses,
  waitForPortFree,
} from "./core/runtime-lifecycle.js";

// Setup global error handlers
process.env["STRADA_LAUNCH_CWD"] ??= getSafeCurrentWorkingDirectory(homedir());
const runtimePaths = initializeRuntimeEnvironment({ moduleUrl: import.meta.url });
// Node's fetch ignores HTTPS_PROXY, so behind a proxy-only network every
// provider call failed to connect; route fetch through it (env-proxy.ts).
// Here, before anything can fetch, and after config.ts loaded .env.
const envProxy = installEnvProxy();

// Until the runtime installs its own (setupShutdownHandlers), this reports
// rejections; the runtime then removes it so none is reported twice (COR-19).
const removeStartupRejectionHandler = setupGlobalErrorHandlers(
  (error) => {
    // Never createLogger here: it is first-call-wins, so a rejection before
    // startApp would pin the whole process to an error-only logger (COR-8).
    getLoggerSafe().error("Unhandled rejection", { error: error.message, stack: error.stack });
  },
);

// CLI Setup
const program = new Command();
program.enablePositionalOptions();

const cliVersion = (() => {
  try {
    const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf-8")) as { version?: string };
    return pkg.version ?? "0.0.0";
  } catch {
    return "0.0.0";
  }
})();

program
  .name("strada")
  .description("AI-powered Unity development assistant for Strada.Core projects")
  .version(cliVersion);

program
  .option("--daemon", "Run the selected launch target in daemon mode")
  .option("--web", "Open or resume Strada through the local web channel")
  .option("--terminal", "Open Strada in the terminal (or use terminal setup if not configured)")
  .option("--cli", "Open Strada in the interactive CLI")
  .option("--telegram", "Start the Telegram channel directly")
  .option("--discord", "Start the Discord channel directly")
  .option("--slack", "Start the Slack channel directly")
  .command("start")
  .description("Start Strada Brain")
  .option(
    "--channel <type>",
    `Channel to use: ${CHANNEL_DEFAULTS.SUPPORTED_TYPES.join(", ")} (or several, e.g. web,telegram)`,
    CHANNEL_DEFAULTS.DEFAULT_TYPE,
  )
  .option("--daemon", "Enable daemon heartbeat mode", false)
  .action(async (opts: { channel: string; daemon: boolean }) => {
    await startApp(opts.channel, opts.daemon);
  });

program
  .command("cli")
  .description("Start Strada Brain in CLI mode (for local testing)")
  .action(async () => {
    await startApp("cli");
  });

program
  .command("status")
  .description("Show local runtime status for this Strada install")
  .action(async () => {
    await runStatusCommand();
  });

program
  .command("kill")
  .alias("stop")
  .description("Stop local Strada runtime processes for this install")
  .option("--force", "Use SIGKILL immediately instead of graceful shutdown", false)
  .action(async (opts: { force?: boolean }) => {
    await runKillCommand(opts.force === true);
  });

program
  .command("restart")
  .description("Restart Strada Brain for this install")
  .option(
    "--channel <type>",
    `Channel to use after restart: ${CHANNEL_DEFAULTS.SUPPORTED_TYPES.join(", ")} (or several, e.g. web,telegram)`,
  )
  .option("--daemon", "Enable daemon heartbeat mode after restart")
  .option("--force", "Use SIGKILL immediately instead of graceful shutdown", false)
  .action(async (opts: { channel?: string; daemon?: boolean; force?: boolean }) => {
    await runRestartCommand(opts.channel, opts.daemon, opts.force === true);
  });

program
  .command("supervise")
  .description("Run Strada Brain as an always-on supervisor with auto-restart")
  .option(
    "--channel <type>",
    `Channel to use: ${CHANNEL_DEFAULTS.SUPPORTED_TYPES.join(", ")} (or several, e.g. web,telegram)`,
    CHANNEL_DEFAULTS.DEFAULT_TYPE,
  )
  .action(async (opts: { channel: string }) => {
    const config = loadConfig();
    const logger = createLogger(config.logLevel, config.logFile);
    logger.info("Starting Strada Brain in supervisor mode");

    const daemon = new Daemon({
      args: ["start", "--channel", opts.channel],
    });
    await daemon.start();
  });

program
  .command("metrics")
  .description("Show agent performance metrics")
  .option("--json", "Output as JSON")
  .option("--session <id>", "Filter by session/chat ID")
  .option("--since <duration>", "Time window (e.g., 1d, 7d, 1h)")
  .action((opts: { json?: boolean; session?: string; since?: string }) => {
    runMetricsCommand(opts);
  });

program
  .command("cross-session")
  .description("Show cross-session learning statistics")
  .option("--json", "Output as JSON")
  .action(async (opts: { json?: boolean }) => {
    const { crossSessionCommand } = await import("./metrics/metrics-cli.js");
    crossSessionCommand(opts);
  });

program
  .command("sync")
  .description("Validate and sync Brain's Strada.Core API knowledge against source")
  .requiredOption("--core-path <path>", "Path to Strada.Core source directory")
  .option("--dry-run", "Show drift report without applying changes", false)
  .option("--apply", "Apply auto-generated API updates", false)
  .option("--json", "Output the drift report as JSON", false)
  .option("--max-drift-score <score>", "Fail if drift score exceeds this integer threshold")
  .option("--fail-on-warnings", "Fail if any drift warnings are detected", false)
  .action(async (opts: {
    corePath: string;
    dryRun: boolean;
    apply: boolean;
    json?: boolean;
    maxDriftScore?: string;
    failOnWarnings?: boolean;
  }) => {
    const { runSyncCommand } = await import("./intelligence/strada-api-sync.js");
    await runSyncCommand({
      corePath: opts.corePath,
      dryRun: opts.dryRun,
      apply: opts.apply,
      json: opts.json,
      maxDriftScore:
        opts.maxDriftScore !== undefined ? Number.parseInt(opts.maxDriftScore, 10) : undefined,
      failOnWarnings: opts.failOnWarnings,
    });
  });

program
  .command("setup")
  .description("Interactive setup wizard for first-time configuration")
  .option("--web", "Launch the browser wizard directly", false)
  .option("--terminal", "Use the terminal wizard directly", false)
  .action(async (opts: { web?: boolean; terminal?: boolean }) => {
    if (opts.web && opts.terminal) {
      console.error("Choose either --web or --terminal, not both.");
      process.exit(1);
    }
    await runSetupFlow(opts.web ? "web" : opts.terminal ? "terminal" : undefined);
  });

program
  .command("doctor")
  .description("Check install, build, config, and embedding readiness")
  .action(async () => {
    const { runDoctorCommand } = await import("./core/setup-doctor.js");
    const exitCode = await runDoctorCommand();
    if (exitCode !== 0) {
      process.exit(exitCode);
    }
  });

program
  .command("assets-local-setup")
  .description("Install free open-weights generation models (2D/3D) this device supports")
  .option("--model <id>", "Install a specific catalog model")
  .option("--all-supported", "Install every model this device supports")
  .action(async (opts: { model?: string; allSupported?: boolean }) => {
    const { runAssetsLocalSetup } = await import("./core/assets-local-setup.js");
    const exitCode = await runAssetsLocalSetup({
      ...(opts.model ? { model: opts.model } : {}),
      allSupported: opts.allSupported === true,
    });
    if (exitCode !== 0) {
      process.exit(exitCode);
    }
  });

program
  .command("unity-link")
  .description("Link your Unity account for Asset Store access (one-time sign-in dialog, then fully headless)")
  .action(async () => {
    const { runUnityLink } = await import("./agents/tools/unity/unity-link-runner.js");
    const { isUnityLinked } = await import("./agents/tools/unity/asset-store-cloud.js");
    if (isUnityLinked()) {
      console.log("Unity account is already linked. Delete ~/.strada/unity-asset-store.json to re-link.");
      return;
    }
    console.log("Launching Unity sign-in — a browser/dialog will appear once. Complete the sign-in there.");
    const result = await runUnityLink();
    console.log(result.detail);
    if (!result.ok) {
      process.exit(1);
    }
  });

program
  .command("update")
  .description("Check for and apply updates")
  .option("--check", "Only check for updates, do not apply")
  .action(async (opts) => {
    const { AutoUpdater } = await import("./core/auto-updater.js");
    const { ChannelActivityRegistry } = await import("./core/channel-activity-registry.js");

    const configResult = loadConfigSafe();
    const autoUpdateConfig = configResult.kind === "ok"
      ? { autoUpdate: configResult.value.autoUpdate }
      : { autoUpdate: { enabled: true, intervalHours: 6, idleTimeoutMin: 5, channel: "latest" as const, notify: false, autoRestart: false } };

    const updater = new AutoUpdater(autoUpdateConfig, new ChannelActivityRegistry(), { hasRunningTasks: () => false });
    const result = await updater.checkForUpdate();
    const runtimeInspection = await updater.inspectLocalRuntimes();
    const foreignRuntime = runtimeInspection.runtimes.find((runtime) => (
      runtime.cwd !== null && path.resolve(runtime.cwd) !== path.resolve(updater.getInstallRoot())
    )) ?? null;

    if (result.error) {
      console.error(`❌ Could not check for updates: ${result.error}`);
      process.exit(1);
    }

    if (!result.available) {
      console.log(`✅ Strada Brain is up to date (v${result.currentVersion}) at ${updater.getInstallRoot()}.`);
      if (foreignRuntime) {
        const runtimeRoot = foreignRuntime.cwd ?? "an unknown working directory";
        console.log(`⚠️ Active local runtime is from ${runtimeRoot} (PID ${foreignRuntime.pid}). This install is current, but that checkout was not updated by this command.`);
      }
      return;
    }

    console.log(`🔄 Update available: v${result.currentVersion} → v${result.latestVersion}`);
    if (opts.check) return;

    console.log("Updating...");
    // The updater explains a skipped update (local changes, nothing newer to
    // install) through its notices; print them instead of guessing.
    updater.setNotifyFn((message) => console.log(`ℹ️ ${message}`));
    try {
      const updated = await updater.performUpdate();
      if (!updated) {
        // "Already running" only when a live update really holds the lock (COR-21).
        console.error(updater.wasLockedOut()
          ? "⚠️ Another Strada update is already running for this install. Try again after it finishes."
          : "⚠️ The update was not applied.");
        process.exit(1);
      }
      console.log(`✅ Updated successfully at ${updater.getInstallRoot()}.`);
      const runtimeNotice = await updater.getPostUpdateNotice();
      if (runtimeNotice) {
        console.log(`⚠️ ${runtimeNotice}`);
      } else {
        console.log("Please restart with `strada start`.");
      }
    } catch (err) {
      console.error(`❌ Update failed: ${(err as Error).message}`);
      process.exit(1);
    }
  });

program
  .command("uninstall")
  .description("Remove installed bare-command bindings and optionally purge Strada runtime state")
  .option("--purge-config", "Also remove Strada runtime files and source-checkout generated artifacts for a zero-install rerun", false)
  .option("--force", "With --purge-config in a source checkout, delete without asking", false)
  .action(async (opts: { purgeConfig?: boolean; force?: boolean }) => {
    const sourceLauncherPath = path.join(runtimePaths.installRoot, "scripts", "source-launcher.mjs");
    if (!existsSync(sourceLauncherPath)) {
      console.error("Source launcher not found in this install. Manual cleanup is required.");
      process.exit(1);
    }

    const args = [sourceLauncherPath, "uninstall-command"];
    if (opts.purgeConfig) {
      args.push("--purge-config");
    }
    if (opts.force) {
      args.push("--force");
    }

    const result = spawnSync(process.execPath, args, {
      cwd: runtimePaths.installRoot,
      stdio: "inherit",
      env: process.env,
    });

    if (result.error) {
      throw result.error;
    }
    if ((result.status ?? 0) !== 0) {
      process.exit(result.status ?? 1);
    }
  });

program
  .command("version-info")
  .description("Show version and update status")
  .action(async () => {
    const { AutoUpdater } = await import("./core/auto-updater.js");
    const { ChannelActivityRegistry } = await import("./core/channel-activity-registry.js");

    const configResult = loadConfigSafe();
    const autoUpdateConfig = configResult.kind === "ok"
      ? { autoUpdate: configResult.value.autoUpdate }
      : { autoUpdate: { enabled: true, intervalHours: 6, idleTimeoutMin: 5, channel: "latest" as const, notify: false, autoRestart: false } };

    const updater = new AutoUpdater(autoUpdateConfig, new ChannelActivityRegistry(), { hasRunningTasks: () => false });
    const currentVersion = updater.getCurrentVersion();
    const method = updater.detectInstallMethod();

    console.log(`Strada Brain v${currentVersion}`);
    console.log(`Install method: ${method}`);
    console.log(`Install root: ${updater.getInstallRoot()}`);
    console.log(`Update channel: ${autoUpdateConfig.autoUpdate.channel}`);

    const runtimeInspection = await updater.inspectLocalRuntimes();
    const foreignRuntime = runtimeInspection.runtimes.find((runtime) => (
      runtime.cwd !== null && path.resolve(runtime.cwd) !== path.resolve(updater.getInstallRoot())
    )) ?? null;

    if (runtimeInspection.matchingRuntime) {
      console.log(`Active local runtime: PID ${runtimeInspection.matchingRuntime.pid} from this install root.`);
    } else if (runtimeInspection.runtimes.length > 0) {
      const activeRuntime = runtimeInspection.runtimes[0]!;
      const runtimeRoot = activeRuntime.cwd ?? "unknown working directory";
      console.log(`Active local runtime: PID ${activeRuntime.pid} from ${runtimeRoot}.`);
    } else {
      console.log("Active local runtime: none detected.");
    }
    if (foreignRuntime && (!runtimeInspection.matchingRuntime || foreignRuntime.pid !== runtimeInspection.matchingRuntime.pid)) {
      const runtimeRoot = foreignRuntime.cwd ?? "unknown working directory";
      console.log(`Other local runtime: PID ${foreignRuntime.pid} from ${runtimeRoot}.`);
    }

    try {
      const result = await updater.checkForUpdate();
      if (result.error) {
        console.log(`Could not check for updates: ${result.error}`);
      } else if (result.available) {
        console.log(`Update available: v${result.latestVersion}`);
      } else {
        console.log("Up to date.");
      }
    } catch {
      console.log("Could not check for updates.");
    }
  });

// Register preset management commands (list, show, set, models)
registerPresetCommands(program);

// Register daemon management commands (status, trigger, reset, audit, config, budget)
// Context is provided via callback since daemon may not be initialized at registration time.
// A `strada daemon …` process never runs startApp, so its context is always
// undefined: its commands reach the running runtime over the dashboard API
// instead (COR-13) — reads as any dashboard client, changes as the local
// operator, with the credential that runtime published for this install.
let appResult: import("./core/bootstrap.js").BootstrapResult | undefined;
registerDaemonCommands(program, () => appResult?.daemonContext, () => {
  const configResult = loadConfigSafe();
  if (configResult.kind === "err") {
    return { kind: "unavailable", message: `the configuration could not be loaded (${configResult.error})` };
  }
  return resolveDaemonDashboardClient(configResult.value);
}, async () => {
  const configResult = loadConfigSafe();
  if (configResult.kind === "err") {
    return { kind: "unavailable", message: `the configuration could not be loaded (${configResult.error})` };
  }
  return resolveDaemonOperatorClient(
    operatorCredentialPath(runtimePaths.configRoot, runtimePaths.installRoot),
    configResult.value,
  );
});

// Register skill management commands (install, remove, list, update, search, info)
import { registerSkillCommands } from "./skills/skill-cli.js";
registerSkillCommands(program);

// Register the learning ledger (suspects, search, ledger, retire) — plan 6.4.
// How long wrong guidance keeps having an effect is the measure; these commands
// are the find -> read -> retire -> verify loop a person needs to shorten it.
import { registerLearningCommands } from "./learning/ledger-cli.js";
registerLearningCommands(program);

program.action(async (opts: RootLaunchOptions) => {
  await runRootLauncher(opts);
});

// Run CLI. parse() drops the promise an async action returns, so a command
// that failed was an unhandled rejection and the CLI still exited 0 (COR-8).
program.parseAsync().catch((error: unknown) => {
  console.error(error instanceof Error ? error.message : String(error));
  getLoggerSafe().error("Command failed", {
    error: error instanceof Error ? error.message : String(error),
    stack: error instanceof Error ? error.stack : undefined,
  });
  process.exitCode = 1;
});

// ============================================================================
// Application Startup
// ============================================================================

async function startApp(
  channelType: string,
  daemonMode = false,
  initialWizard: SetupWizard | null = null,
): Promise<void> {
  const MAX_WIZARD_ATTEMPTS = 3;
  const wizardPort = Number.parseInt(process.env["SETUP_WIZARD_PORT"] ?? "3000", 10) || 3000;
  let activeWizard: SetupWizard | null = initialWizard;

  if (activeWizard) {
    reloadEnvAfterSetup({
      path: resolveDotenvPath({ moduleUrl: import.meta.url }),
      removedKeys: activeWizard.getRemovedEnvKeys(),
    });
    resetConfigCache();
  }

  // Try loading config — if invalid and using web channel, launch setup wizard
  let configResult = loadConfigSafe();
  if (configResult.kind === "err") {
    if (activeWizard) {
      activeWizard.markBootstrapFailed(
        `Configuration was saved, but validation still failed: ${configResult.error}`,
      );
      return retryAfterNextSetupSave(activeWizard, channelType, daemonMode);
    }

    if (channelType === "web") {
      for (let attempt = 1; attempt <= MAX_WIZARD_ATTEMPTS; attempt++) {
        console.log(
          attempt === 1
            ? "Configuration missing or invalid. Starting setup wizard..."
            : `Configuration still invalid. Retrying setup wizard (attempt ${attempt}/${MAX_WIZARD_ATTEMPTS})...`,
        );
        console.log(`Open ${buildSetupAccessUrl(wizardPort)} in your browser to configure.`);
        const wizard = new SetupWizard({ port: wizardPort });
        await wizard.start();
        console.log("Setup complete! Validating configuration...");
        // Reload .env into process.env and reset config cache
        reloadEnvAfterSetup({
          path: resolveDotenvPath({ moduleUrl: import.meta.url }),
          removedKeys: wizard.getRemovedEnvKeys(),
        });
        resetConfigCache();
        configResult = loadConfigSafe();
        if (configResult.kind === "ok") {
          activeWizard = wizard; // Keep wizard alive until app starts on same port
          break;
        }
        await wizard.shutdown();
        console.error(`Configuration invalid: ${configResult.error}`);
      }
      if (configResult.kind === "err") {
        console.error(
          `Configuration still invalid after ${MAX_WIZARD_ATTEMPTS} attempts: ${configResult.error}`,
        );
        process.exit(1);
      }
    } else {
      // Non-web channels: offer setup wizard as a web-based option
      console.warn(`Config invalid: ${configResult.error}. Run 'strada setup' to configure.`);
      console.log(`\nStarting setup wizard on ${buildSetupAccessUrl(wizardPort)} — open in your browser to configure.`);
      const wizard = new SetupWizard({ port: wizardPort });
      await wizard.start();
      console.log("Setup complete! Validating configuration...");
      await wizard.shutdown();
      reloadEnvAfterSetup({
        path: resolveDotenvPath({ moduleUrl: import.meta.url }),
        removedKeys: wizard.getRemovedEnvKeys(),
      });
      resetConfigCache();
      configResult = loadConfigSafe();
      if (configResult.kind === "err") {
        console.error(`Configuration still invalid: ${configResult.error}`);
        process.exit(1);
      }
    }
  }

  const config = configResult.value;
  const logger = createLogger(config.logLevel, config.logFile);
  logger.info("Runtime paths resolved", {
    installRoot: runtimePaths.installRoot,
    configRoot: runtimePaths.configRoot,
    cwd: process.cwd(),
    sourceCheckout: runtimePaths.sourceCheckout,
    setupWizardPort: wizardPort,
  });
  reportEnvProxy(envProxy, logger);

  if (parseChannelSpec(channelType).includes("web") && !activeWizard) {
    const updater = await createCliAutoUpdater(config.autoUpdate);
    const inspection = await updater.inspectLocalRuntimes();
    const matchingRuntimes = getMatchingLocalRuntimeProcesses(inspection, process.pid, await readThisInstallRuntimeLockHolder());
    const matchingWebRuntimes = matchingRuntimes.filter((runtime) => (
      parseChannelSpec(inferChannelFromRuntimeCommand(runtime.command, getConfiguredDefaultChannel())).includes("web")
    ));
    const busyPorts = [
      ...(await isTcpPortBusy(config.web.port) ? [config.web.port] : []),
      ...(await isTcpPortBusy(config.dashboard.port) ? [config.dashboard.port] : []),
    ];

    if (matchingWebRuntimes.length > 0 && busyPorts.length > 0) {
      const activeRuntime = matchingWebRuntimes[0]!;
      const activeChannel = inferChannelFromRuntimeCommand(
        activeRuntime.command,
        getConfiguredDefaultChannel(),
      );
      console.log(
        `Strada is already running from this install (PID ${activeRuntime.pid}, channel ${activeChannel}).`,
      );
      console.log(`Web: http://127.0.0.1:${config.web.port}`);
      console.log(`Dashboard: http://127.0.0.1:${config.dashboard.port}`);
      console.log("Use `strada restart` to restart it or `strada kill` to stop it.");
      return;
    }

    if (matchingWebRuntimes.length === 0 && busyPorts.length > 0) {
      const detectedRuntime = inspection.runtimes[0] ?? null;
      const runtimeHint = detectedRuntime
        ? ` Detected local runtime PID ${detectedRuntime.pid} from ${detectedRuntime.cwd ?? "an unknown working directory"}.`
        : "";
      console.error(
        `Cannot start web mode because port${busyPorts.length > 1 ? "s" : ""} ${busyPorts.join(", ")} ${busyPorts.length > 1 ? "are" : "is"} already in use.${runtimeHint}`,
      );
      console.error("Stop the conflicting process or use a different configured port.");
      process.exit(1);
    }
  }

  let lock: Awaited<ReturnType<typeof acquireRuntimeLock>> | undefined;
  try {
    // Validate channel type
    if (!isValidChannelType(channelType)) {
      throw new AppError(
        `Invalid channel type: ${channelType}. Supported: ${CHANNEL_DEFAULTS.SUPPORTED_TYPES.join(", ")}`,
        "INVALID_CHANNEL_TYPE",
        400,
      );
    }

    // Create DI container
    const container = createContainer();

    if (activeWizard) {
      activeWizard.markBootstrapStarting("Strada is starting the main web app.");
      logger.info("Setup bootstrap handoff started", {
        channelType,
        webPort: config.web.port,
        dashboardPort: config.dashboard.port,
      });
    }

    const postSetupBootstrap = activeWizard?.getPendingPostSetupBootstrap();

    // Single-instance gate: one install gets exactly one live runtime. Must run
    // BEFORE bootstrap touches the SQLite stores — a second runtime's writes
    // (daemon trigger firing, budget entries) would double-apply.
    lock = await acquireRuntimeLock({
      installRoot: runtimePaths.installRoot,
      // The install root may be read-only; the config root is always writable (COR-21).
      configRoot: runtimePaths.configRoot,
      channelType,
      logger,
    });
    if (!lock.acquired) {
      if (lock.recoveryFile) {
        console.error(
          `Another start (PID ${lock.holder.pid}${lock.holder.host ? ` on ${lock.holder.host}` : ""}) is taking over this install's stale runtime lock and has not finished (${lock.recoveryFile}).`,
        );
        console.error(`If no other Strada start is running, delete ${lock.recoveryFile} and start again.`);
        process.exit(1);
      }
      console.error(
        `Strada is already running for this install (PID ${lock.holder.pid}${lock.local ? "" : ` on ${lock.holder.host ?? "another host"}, in another container or host`}, channel ${lock.holder.channel || "unknown"}, started ${lock.holder.startedAtIso || "at an unknown time"}).`,
      );
      // kill and restart leave a holder alone that they cannot confirm as the
      // runtime, so pointing at them would send the operator round in a loop.
      const unsignalled = lock.local ? describeUnsignalledLockHolder(await readThisInstallRuntimeLockHolder()) : null;
      for (const line of unsignalled ?? [
        lock.local
          ? "Use `strada restart` to replace it or `strada kill` to stop it first."
          : `Stop it where it runs. If it crashed, its lock is taken over once it has gone ${Math.round(RUNTIME_LOCK_STALE_AFTER_MS / 1000)}s without a refresh.`,
      ]) {
        console.error(line);
      }
      process.exit(1);
    }

    // Bootstrap the application
    const effectiveDaemonMode = shouldEnableDaemonMode(channelType, daemonMode);
    const { bootstrap } = await import("./core/bootstrap.js");
    const app = await bootstrap({
      channelType,
      config,
      container,
      daemonMode: effectiveDaemonMode,
      postSetupBootstrap,
      beforeChannelConnect: activeWizard
        ? async () => {
          await activeWizard?.shutdown();
        }
        : undefined,
    });

    if (activeWizard) {
      // When the wizard ran on a different port than the web channel, a relative
      // "/" redirect would point the browser back at the (now-closed) wizard port.
      // Use the absolute web-channel URL so the redirect lands on the running app.
      const readyUrl = buildSetupReadyUrl(config.web.port);
      activeWizard.markBootstrapReady(readyUrl);
      logger.info("Setup bootstrap handoff ready", {
        readyUrl,
        channelType,
      });
      activeWizard = null;
    }

    // Store bootstrap result for daemon CLI context access
    appResult = app;

    // Register container services after bootstrap creates them. The DIContainer
    // is intentionally RESERVED — not used for resolution in production (services
    // are wired manually); these registrations stage Logger/Config for a future
    // opt-in DI-resolution migration. See src/core/README.md.
    container.registerInstance("Logger", logger);
    container.registerInstance("Config", config);

    // Setup graceful shutdown — release the runtime lock after the app drains,
    // so the very next start never sees a stale lock from a graceful exit.
    setupShutdownHandlers({ shutdown: app.shutdown, afterShutdown: lock.release });
    removeStartupRejectionHandler();

    // Keep process alive
    await new Promise(() => {
      // Process will stay alive until shutdown
    });
  } catch (error) {
    if (activeWizard) {
      const detail = error instanceof AppError
        ? error.message
        : error instanceof Error
          ? error.message
          : "Unexpected startup error";
      try {
        await activeWizard.listen();
      } catch {
        // Best-effort re-open so the failure state can still be surfaced.
      }
      activeWizard.markBootstrapFailed(detail);
      logger.error("Setup bootstrap handoff failed", {
        detail,
        channelType,
      });
    }
    if (error instanceof AppError) {
      logger.error("Failed to start application", {
        code: error.code,
        message: error.message,
        context: error.context,
      });
    } else {
      logger.error("Unexpected error during startup", {
        error: error instanceof Error ? error.message : String(error),
        stack: error instanceof Error ? error.stack : undefined,
      });
    }
    // A failed start must not keep the install locked: the wizard may wait a
    // long time for the next Save, and `strada start` elsewhere would be
    // refused for a runtime that never came up (COR-7).
    if (lock?.acquired) await lock.release().catch(() => undefined);
    if (activeWizard) {
      return retryAfterNextSetupSave(activeWizard, channelType, daemonMode);
    }
    process.exit(1);
  }
}

/**
 * A failed start after setup keeps the wizard up with "Re-open setup". The next
 * Save starts the app again — before, nothing ever did, and the page polled a
 * process that would never boot (COR-7).
 */
async function retryAfterNextSetupSave(
  wizard: SetupWizard,
  channelType: string,
  daemonMode: boolean,
): Promise<void> {
  await wizard.waitForCompletion();
  await startApp(channelType, daemonMode, wizard);
}

async function startWebAppFromSetupWizard(wizard: SetupWizard | undefined): Promise<void> {
  if (!wizard) {
    return;
  }
  await startApp("web", false, wizard);
}

async function runSetupFlow(mode?: "terminal" | "web"): Promise<void> {
  const { runTerminalWizard } = await import("./core/terminal-wizard.js");
  const wizard = await runTerminalWizard({ mode });
  await startWebAppFromSetupWizard(wizard);
}

async function runRootLauncher(options: RootLaunchOptions): Promise<void> {
  const configResult = loadConfigSafe();
  if (configResult.kind === "err") {
    console.log("First-time setup is required before Strada can start.\n");
    await runSetupFlow(options.web ? "web" : options.terminal ? "terminal" : undefined);
    return;
  }

  const quickAction = resolveQuickLaunchAction(options);
  if (quickAction) {
    await runLauncherAction(quickAction);
    return;
  }

  const defaultChannel = getConfiguredDefaultChannel(process.env, { refuseRemoved: true });
  if (options.daemon) {
    await runLauncherAction({
      kind: "start",
      channelType: defaultChannel,
      daemonMode: true,
    });
    return;
  }

  const action = await promptLauncherAction({
    defaultChannel,
    webPort: configResult.value.web.port,
    dashboardPort: configResult.value.dashboard.port,
  });
  await runLauncherAction(action);
}

async function runLauncherAction(action: {
  kind: "start";
  channelType: string;
  daemonMode: boolean;
} | { kind: "setup" } | { kind: "doctor" } | { kind: "exit" }): Promise<void> {
  if (action.kind === "start") {
    await startApp(action.channelType, action.daemonMode);
    return;
  }

  if (action.kind === "setup") {
    await runSetupFlow();
    return;
  }

  if (action.kind === "doctor") {
    const { runDoctorCommand } = await import("./core/setup-doctor.js");
    const exitCode = await runDoctorCommand();
    if (exitCode !== 0) {
      process.exit(exitCode);
    }
    return;
  }
}

async function createCliAutoUpdater(
  autoUpdateConfig?: {
    enabled: boolean;
    intervalHours: number;
    idleTimeoutMin: number;
    channel: "stable" | "latest";
    notify: boolean;
    autoRestart: boolean;
  },
) {
  const { AutoUpdater } = await import("./core/auto-updater.js");
  const { ChannelActivityRegistry } = await import("./core/channel-activity-registry.js");
  const configResult = loadConfigSafe();
  const resolvedAutoUpdateConfig = autoUpdateConfig ?? (
    configResult.kind === "ok"
      ? configResult.value.autoUpdate
      : {
        enabled: true,
        intervalHours: 6,
        idleTimeoutMin: 5,
        channel: "latest" as const,
        notify: false,
        autoRestart: false,
      }
  );
  return new AutoUpdater(
    { autoUpdate: resolvedAutoUpdateConfig },
    new ChannelActivityRegistry(),
    { hasRunningTasks: () => false },
  );
}

function warnIfWindows(): boolean {
  if (process.platform === "win32") {
    console.warn("Runtime detection is not supported on Windows. Process management commands (kill, restart, status) are unavailable.");
    return true;
  }
  return false;
}

/**
 * This install's runtime as its lock names it, read the way `start` acquires
 * it. Outside a source checkout the runtime's cwd is the config root, where
 * the process scan does not look.
 */
async function readThisInstallRuntimeLockHolder(): Promise<RuntimeLockHolder | null> {
  return readRuntimeLockHolder({ installRoot: runtimePaths.installRoot, configRoot: runtimePaths.configRoot });
}

/**
 * A lock holder kill and restart will not signal still holds this install:
 * say who and what to do, and fail, instead of "nothing is running" (kill)
 * or a start the lock then refuses (restart).
 */
function reportUnsignalledLockHolder(lockHolder: RuntimeLockHolder | null): void {
  const unsignalled = describeUnsignalledLockHolder(lockHolder);
  if (!unsignalled) return;
  for (const line of unsignalled) console.error(line);
  process.exit(1);
}

async function runStatusCommand(): Promise<void> {
  if (warnIfWindows()) return;
  const updater = await createCliAutoUpdater();
  const inspection = await updater.inspectLocalRuntimes();
  const lockHolder = await readThisInstallRuntimeLockHolder();
  const matchingRuntimes = getMatchingLocalRuntimeProcesses(inspection, process.pid, lockHolder);

  console.log(`Install root: ${inspection.installRoot}`);
  console.log(`Version: v${updater.getCurrentVersion()}`);
  console.log(`Install method: ${updater.detectInstallMethod()}`);

  const configResult = loadConfigSafe();
  if (configResult.kind === "ok") {
    const webPortBusy = await isTcpPortBusy(configResult.value.web.port);
    const dashboardPortBusy = await isTcpPortBusy(configResult.value.dashboard.port);
    console.log(`Web port ${configResult.value.web.port}: ${webPortBusy ? "busy" : "free"}`);
    console.log(`Dashboard port ${configResult.value.dashboard.port}: ${dashboardPortBusy ? "busy" : "free"}`);
  }

  if (matchingRuntimes.length === 0) {
    const [first, ...rest] = describeUnsignalledLockHolder(lockHolder) ?? ["no active process detected for this install."];
    console.log(`Runtime: ${first}`);
    for (const line of rest) console.log(`  ${line}`);
  } else {
    console.log(`Runtime: ${matchingRuntimes.length} active process${matchingRuntimes.length === 1 ? "" : "es"} for this install.`);
    for (const runtime of matchingRuntimes) {
      const channel = inferChannelFromRuntimeCommand(runtime.command, getConfiguredDefaultChannel());
      console.log(`- PID ${runtime.pid} (${channel}) from ${runtime.cwd ?? "unknown working directory"}`);
    }
  }

  const foreignRuntimes = inspection.runtimes.filter((runtime) => (
    (runtime.cwd === null || path.resolve(runtime.cwd) !== inspection.installRoot)
    && !matchingRuntimes.some((matching) => matching.pid === runtime.pid)
  ));
  if (foreignRuntimes.length > 0) {
    console.log("Other local Strada runtimes:");
    for (const runtime of foreignRuntimes) {
      console.log(`- PID ${runtime.pid} from ${runtime.cwd ?? "unknown working directory"}`);
    }
  }

  // Operator read-out (2026-09-10): health, provider benches, campaign, last
  // auto-update — the questions that used to need the log and the databases.
  if (configResult.kind === "ok") {
    const { gatherStatusReport, renderStatusReport } = await import("./core/status-report.js");
    const report = await gatherStatusReport({
      memoryDbPath: configResult.value.memory.dbPath,
      installRoot: inspection.installRoot,
      updateRecordsRoot: updater.getUpdateRecordsRoot(),
      healthUrl: `http://127.0.0.1:${configResult.value.web.port}/health`,
    });
    for (const line of renderStatusReport(report)) console.log(line);
  } else {
    console.log("Config not loadable — health, providers, campaign and update history not read.");
  }
}

/** A graceful stop can take a minute; say so, or people Ctrl-C it into a hard kill. */
function announceGracefulStop(force: boolean): void {
  if (force) return;
  console.log(`Waiting up to ${Math.round(DEFAULT_STOP_TIMEOUT_MS / 1000)}s for a graceful shutdown (--force stops immediately)...`);
}

async function runKillCommand(force: boolean): Promise<void> {
  if (warnIfWindows()) return;
  const updater = await createCliAutoUpdater();
  const inspection = await updater.inspectLocalRuntimes();
  const lockHolder = await readThisInstallRuntimeLockHolder();
  const matchingRuntimes = getMatchingLocalRuntimeProcesses(inspection, process.pid, lockHolder);

  if (matchingRuntimes.length === 0) {
    reportUnsignalledLockHolder(lockHolder);
    console.log(`No running Strada runtime detected for ${inspection.installRoot}.`);
    return;
  }

  announceGracefulStop(force);
  const result = await stopRuntimeProcesses(matchingRuntimes, { force });
  for (const runtime of result.stopped) {
    console.log(`Stopped PID ${runtime.pid}.`);
  }
  for (const runtime of result.alreadyStopped) {
    console.log(`PID ${runtime.pid} was already stopped.`);
  }

  if (result.failed.length > 0) {
    for (const runtime of result.failed) {
      console.error(`Failed to stop PID ${runtime.pid}.`);
    }
    process.exit(1);
  }
}

async function runRestartCommand(
  channelType: string | undefined,
  daemonMode: boolean | undefined,
  force: boolean,
): Promise<void> {
  if (warnIfWindows()) return;
  const updater = await createCliAutoUpdater();
  const inspection = await updater.inspectLocalRuntimes();
  const lockHolder = await readThisInstallRuntimeLockHolder();
  const matchingRuntimes = getMatchingLocalRuntimeProcesses(inspection, process.pid, lockHolder);
  const defaultChannel = getConfiguredDefaultChannel(process.env, { refuseRemoved: !channelType });
  const inferredChannel = matchingRuntimes[0]
    ? inferChannelFromRuntimeCommand(matchingRuntimes[0].command, defaultChannel)
    : defaultChannel;
  const nextChannel = channelType ?? inferredChannel;

  if (!isValidChannelType(nextChannel)) {
    console.error(
      `Invalid channel type: ${nextChannel}. Supported: ${CHANNEL_DEFAULTS.SUPPORTED_TYPES.join(", ")}`,
    );
    process.exit(1);
  }

  if (matchingRuntimes.length > 0) {
    console.log(`Restarting ${matchingRuntimes.length} local runtime process${matchingRuntimes.length === 1 ? "" : "es"}...`);
    announceGracefulStop(force);
    const result = await stopRuntimeProcesses(matchingRuntimes, { force });
    if (result.failed.length > 0) {
      for (const runtime of result.failed) {
        console.error(`Failed to stop PID ${runtime.pid}.`);
      }
      process.exit(1);
    }

    // Wait for ports to become free after stopping old process (TIME_WAIT)
    if (restartNeedsWebPorts(nextChannel)) {
      const configResult = loadConfigSafe();
      if (configResult.kind === "ok") {
        const { web, dashboard } = configResult.value;
        const portsFree = await Promise.all([
          waitForPortFree(web.port),
          waitForPortFree(dashboard.port),
        ]);
        if (portsFree.some((free) => !free)) {
          console.warn("Warning: ports may still be occupied. Proceeding with restart...");
        }
      }
    }
  } else {
    reportUnsignalledLockHolder(lockHolder);
    console.log("No running local Strada runtime detected; starting a fresh process.");
  }

  const wasSupervisedMode = matchingRuntimes.some((runtime) => /\bsupervise\b/.test(runtime.command));
  if (wasSupervisedMode && daemonMode === undefined) {
    console.log("Previous process was running under `strada supervise`. Restarting in supervisor mode.");
    const config = loadConfig();
    const logger = createLogger(config.logLevel, config.logFile);
    logger.info("Restarting in supervisor mode after restart command");
    const daemon = new Daemon({ args: ["start", "--channel", nextChannel] });
    await daemon.start();
    return;
  }

  const inferredDaemonMode = matchingRuntimes.some((runtime) => /\s--daemon(?:\s|$)/.test(runtime.command));
  await startApp(nextChannel, daemonMode === true || inferredDaemonMode);
}

// ============================================================================
// Helpers
// ============================================================================

function isValidChannelType(type: string): boolean {
  // A single type or a comma list ("web,telegram") — every member must exist.
  return isValidChannelSpec(type);
}
