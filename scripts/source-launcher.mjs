import { chmodSync, existsSync, lstatSync, mkdirSync, readFileSync, readSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { isatty } from "node:tty";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const ROOT_DIR = path.resolve(SCRIPT_DIR, "..");
const PACKAGE_JSON = path.join(ROOT_DIR, "package.json");
const DIST_ENTRY = path.join(ROOT_DIR, "dist", "index.js");
const SOURCE_ENTRY = path.join(ROOT_DIR, "src", "index.ts");
const PORTAL_SRC_DIR = path.join(ROOT_DIR, "web-portal", "src");
const SERVED_PORTAL_MARKER = path.join(ROOT_DIR, "dist", "channels", "web", "static", "index.html");
const MANAGED_BLOCK_START = "# >>> Strada command >>>";
const MANAGED_BLOCK_END = "# <<< Strada command <<<";
const STRADA_LAUNCH_CWD_ENV = "STRADA_LAUNCH_CWD";
// `keys` are the .env names that move a target, first match wins. The app reads
// STRADA_DAEMON_HEARTBEAT_FILE (src/config/config.ts); DAEMON_HEARTBEAT_FILE is
// the name this purge used to read, kept so an older .env still finds its file.
const DEFAULT_RUNTIME_PURGE_TARGETS = [
  { keys: ["MEMORY_DB_PATH"], fallback: ".strada-memory" },
  { keys: ["WHATSAPP_SESSION_PATH"], fallback: ".whatsapp-session" },
  { keys: ["LOG_FILE"], fallback: "strada-brain.log" },
  { keys: ["STRADA_DAEMON_HEARTBEAT_FILE", "DAEMON_HEARTBEAT_FILE"], fallback: "./HEARTBEAT.md" },
  { keys: [], fallback: "strada-brain-error.log" },
  { keys: [], fallback: "strada-brain-sync.log" },
  { keys: [], fallback: ".strada-update.lock" },
  { keys: [], fallback: "data/tasks.db" },
  { keys: [], fallback: "data/learning.db" },
];
const DEFAULT_SOURCE_PREPARED_PURGE_TARGETS = [
  { fallback: "dist" },
  { fallback: "node_modules" },
  { fallback: "web-portal/dist" },
  { fallback: "web-portal/node_modules" },
];

function isWindows(platform = process.platform) {
  return platform === "win32";
}

function getSafeCurrentWorkingDirectory(fallback) {
  try {
    return process.cwd();
  } catch {
    return fallback;
  }
}

function resolveLaunchCwd(env = process.env, fallback = os.homedir()) {
  const configured = env[STRADA_LAUNCH_CWD_ENV]?.trim();
  if (configured) {
    return configured;
  }
  return getSafeCurrentWorkingDirectory(fallback);
}

function quotePosixSingle(value) {
  return `'${String(value).replace(/'/g, `'\\''`)}'`;
}

function quotePowerShellSingle(value) {
  return `'${String(value).replace(/'/g, "''")}'`;
}

function quoteCmdDouble(value) {
  return `"${String(value).replace(/"/g, '""')}"`;
}

function escapeRegex(value) {
  return String(value).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function ensureRepositoryRoot() {
  if (!existsSync(PACKAGE_JSON)) {
    console.error(`Could not find package.json in ${ROOT_DIR}`);
    console.error("Run this launcher from the Strada.Brain repository root.");
    process.exit(1);
  }
}

function printMissingNpm() {
  console.error("Strada requires npm so it can prepare the local checkout.");
  console.error("npm usually ships with Node.js. Ensure your Node.js installation includes npm,");
  console.error("or re-run the Strada launcher (strada.cmd / strada.ps1) to trigger the automatic Node.js setup.");
}

/**
 * Resolve how to run npm without a shell whenever possible.
 *
 * On Windows npm ships as a `.cmd` stub, and Node.js 22+ only runs `.cmd`/`.bat`
 * through `shell: true` (CVE-2024-27980). With a shell, Node joins the command
 * and its arguments with plain spaces, so an unquoted `C:\Program Files\nodejs\npm.cmd`
 * is split at the space by cmd.exe and npm "is missing" on every launch.
 * Running npm's own JS entry (`node_modules/npm/bin/npm-cli.js`, next to
 * node.exe in every official Windows install) with this Node binary needs no
 * shell at all. When only the `.cmd` stub is present, the stub path is quoted
 * for cmd.exe.
 *
 * Returns `{ command, args, shell }`: `args` are prepended to npm's own arguments.
 */
export function resolveNpmInvocation(options = {}) {
  const platform = options.platform || process.platform;
  if (!isWindows(platform)) {
    return { command: "npm", args: [], shell: false };
  }
  const env = options.env || process.env;
  const execPath = options.execPath || process.execPath;
  const exists = options.exists || existsSync;
  // Injectable so the quoting can be exercised against a real shell on POSIX.
  const pathImpl = options.pathImpl || path.win32;
  // STRADA_NODE_PATH (set by strada.ps1 / strada.cmd, possibly a portable Node
  // that is not on PATH) first, then the Node running this launcher. Absolute
  // paths only: strada.cmd sets a bare `node` when node is on PATH, and its
  // dirname "." would look for npm in the launch directory, which may be an
  // untrusted project.
  const nodeDirs = [...new Set(
    [env.STRADA_NODE_PATH, execPath]
      .filter((nodePath) => Boolean(nodePath) && pathImpl.isAbsolute(nodePath))
      .map((nodePath) => pathImpl.dirname(nodePath)),
  )];
  for (const nodeDir of nodeDirs) {
    const npmCli = pathImpl.join(nodeDir, "node_modules", "npm", "bin", "npm-cli.js");
    if (exists(npmCli)) {
      return { command: execPath, args: [npmCli], shell: false };
    }
  }
  for (const nodeDir of nodeDirs) {
    const npmCmd = pathImpl.join(nodeDir, "npm.cmd");
    if (exists(npmCmd)) {
      return { command: quoteCmdDouble(npmCmd), args: [], shell: true };
    }
  }
  // Bare name: resolved through PATH by cmd.exe, and has no space to split.
  return { command: "npm.cmd", args: [], shell: true };
}

/**
 * Build the `[command, args, options]` triple for an npm call. `options.shell`
 * is set only when the resolved invocation needs cmd.exe (a `.cmd` stub).
 */
export function buildNpmSpawn(npmArgs, spawnOptions = {}, resolveOptions = {}) {
  const invocation = resolveNpmInvocation(resolveOptions);
  const options = invocation.shell ? { ...spawnOptions, shell: true } : spawnOptions;
  return [invocation.command, [...invocation.args, ...npmArgs], options];
}

function runNpmSync(npmArgs, spawnOptions) {
  const [command, args, options] = buildNpmSpawn(npmArgs, spawnOptions);
  return spawnSync(command, args, options);
}

function ensureSourceCheckout() {
  ensureRepositoryRoot();
  try {
    execFileSync(...buildNpmSpawn(["--version"], { stdio: "ignore" }));
  } catch {
    printMissingNpm();
    process.exit(1);
  }

  if (!existsSync(path.join(ROOT_DIR, "node_modules"))) {
    console.log("Preparing Strada dependencies...");
    const result = runNpmSync(["install"], {
      cwd: ROOT_DIR,
      stdio: "inherit",
    });
    if (result.status !== 0) {
      process.exit(result.status ?? 1);
    }
  }
}

/**
 * True when any file under `dir` has an mtime newer than `thresholdMs`, skipping
 * heavy or irrelevant subtrees (node_modules, dist, dot-directories). Stops at
 * the first newer file (the caller only needs a yes/no), and treats an absent or
 * unreadable directory as "nothing newer".
 */
function hasFileNewerThan(dir, thresholdMs, skip = new Set(["node_modules", "dist", ".git"])) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return false;
  }
  for (const entry of entries) {
    if (entry.name.startsWith(".") || skip.has(entry.name)) {
      continue;
    }
    const full = path.join(dir, entry.name);
    try {
      if (entry.isDirectory()) {
        if (hasFileNewerThan(full, thresholdMs, skip)) {
          return true;
        }
      } else if (statSync(full).mtimeMs > thresholdMs) {
        return true;
      }
    } catch {
      // Unreadable entry: ignore it rather than failing the whole scan.
    }
  }
  return false;
}

/**
 * True when the SERVED web portal bundle (dist/channels/web/static) is older
 * than its source (web-portal/src), so `./strada` would serve a stale UI. The
 * launcher only rebuilds when dist/index.js is entirely absent, so without this
 * check a portal source change after the first build never reaches the browser.
 * Returns false for a packaged install (no web-portal/src — it ships a prebuilt
 * portal) and when STRADA_SKIP_STALE_REBUILD is set (opt-out / fast restarts).
 */
export function isServedPortalStale(options = {}) {
  const env = options.env || process.env;
  const portalSrcDir = options.portalSrcDir || PORTAL_SRC_DIR;
  const servedMarker = options.servedMarker || SERVED_PORTAL_MARKER;
  if (env.STRADA_SKIP_STALE_REBUILD) {
    return false;
  }
  if (!existsSync(portalSrcDir)) {
    return false;
  }
  let servedMtime;
  try {
    servedMtime = statSync(servedMarker).mtimeMs;
  } catch {
    return true;
  }
  return hasFileNewerThan(portalSrcDir, servedMtime);
}

function ensurePrepared() {
  ensureSourceCheckout();
  if (!existsSync(DIST_ENTRY)) {
    console.log("Preparing Strada build...");
    const result = runNpmSync(["run", "bootstrap"], {
      cwd: ROOT_DIR,
      stdio: "inherit",
    });
    if (result.status !== 0) {
      process.exit(result.status ?? 1);
    }
    // First boot just bootstrapped a fresh portal — skip the staleness check.
    return;
  }
  if (isServedPortalStale()) {
    // `build:portal-static` (vite) needs web-portal/node_modules; if they were
    // removed, fall back to a full bootstrap (which installs them) rather than
    // failing with a cryptic vite error.
    const rebuildScript = existsSync(path.join(ROOT_DIR, "web-portal", "node_modules"))
      ? "build:portal-static"
      : "bootstrap";
    console.log("Web portal source changed since the last build; rebuilding it so the latest UI is served...");
    console.log("(set STRADA_SKIP_STALE_REBUILD=1 to skip this check)");
    const result = runNpmSync(["run", rebuildScript], {
      cwd: ROOT_DIR,
      stdio: "inherit",
    });
    if (result.status !== 0) {
      process.exit(result.status ?? 1);
    }
  }
}

function normalizeWindowsPathEntry(value) {
  return String(value).replace(/[\\/]+$/, "").toLowerCase();
}

function normalizePathForComparison(value, platform = process.platform) {
  const pathImpl = platform === "win32" ? path.win32 : path.posix;
  const resolved = pathImpl.resolve(String(value));
  const trimmed = resolved.replace(/[\\/]+$/, "");
  return platform === "win32" ? trimmed.toLowerCase() : trimmed;
}

function pathsEqual(left, right, platform = process.platform) {
  return normalizePathForComparison(left, platform) === normalizePathForComparison(right, platform);
}

function isWithinPath(targetPath, parentPath) {
  const relative = path.relative(parentPath, targetPath);
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
}

export function mergeWindowsUserPath(existingPath, installDir) {
  const current = String(existingPath ?? "").trim();
  const present = current
    .split(";")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .some((entry) => normalizeWindowsPathEntry(entry) === normalizeWindowsPathEntry(installDir));

  if (present) {
    return {
      updated: false,
      path: current,
    };
  }

  return {
    updated: true,
    path: current ? `${installDir};${current}` : installDir,
  };
}

export function removeWindowsUserPath(existingPath, installDir) {
  const current = String(existingPath ?? "").trim();
  if (!current) {
    return {
      updated: false,
      path: "",
    };
  }

  const remaining = current
    .split(";")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .filter((entry) => normalizeWindowsPathEntry(entry) !== normalizeWindowsPathEntry(installDir));
  const next = remaining.join(";");

  return {
    updated: next !== current,
    path: next,
  };
}

function hasWindowsPathEntry(existingPath, installDir) {
  return !mergeWindowsUserPath(existingPath, installDir).updated;
}

function defaultWindowsPathSync(installDir) {
  const readScript = "[Environment]::GetEnvironmentVariable('Path','User')";
  const existing = execFileSync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", readScript],
    { encoding: "utf8" },
  ).trim();
  const merged = mergeWindowsUserPath(existing, installDir);
  if (merged.updated) {
    const escapedPath = quotePowerShellSingle(merged.path);
    execFileSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        `[Environment]::SetEnvironmentVariable('Path', ${escapedPath}, 'User')`,
      ],
      { stdio: "ignore" },
    );
  }
  return merged;
}

function defaultWindowsPathRemoveSync(installDir) {
  const readScript = "[Environment]::GetEnvironmentVariable('Path','User')";
  const existing = execFileSync(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", readScript],
    { encoding: "utf8" },
  ).trim();
  const updated = removeWindowsUserPath(existing, installDir);
  if (updated.updated) {
    const escapedPath = quotePowerShellSingle(updated.path);
    execFileSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        `[Environment]::SetEnvironmentVariable('Path', ${escapedPath}, 'User')`,
      ],
      { stdio: "ignore" },
    );
  }
  return updated;
}

function defaultWindowsDeferredDelete(targetPaths, installDir) {
  const existingTargets = targetPaths.filter((targetPath) => existsSync(targetPath));
  if (existingTargets.length === 0) {
    return false;
  }

  const deleteCommands = existingTargets
    .map((targetPath) => `del /f /q ${quoteCmdDouble(targetPath)} >nul 2>nul`)
    .join(" & ");
  const cleanupScript = [
    "ping 127.0.0.1 -n 3 >nul",
    deleteCommands,
    `if exist ${quoteCmdDouble(installDir)} rd ${quoteCmdDouble(installDir)} >nul 2>nul`,
  ].join(" & ");

  const cleanupProcess = spawn("cmd.exe", ["/d", "/s", "/c", cleanupScript], {
    detached: true,
    stdio: "ignore",
    windowsHide: true,
  });
  cleanupProcess.unref();
  return true;
}

function getPosixInstallDir(env = process.env, homeDir = os.homedir()) {
  return env.XDG_BIN_HOME || path.join(homeDir, ".local", "bin");
}

function getWindowsLocalAppData(env = process.env, homeDir = os.homedir()) {
  return env.LOCALAPPDATA || path.join(homeDir, "AppData", "Local");
}

function getWindowsInstallDir(env = process.env, homeDir = os.homedir()) {
  return path.join(getWindowsLocalAppData(env, homeDir), "Strada", "bin");
}

function resolveStradaHome(env = process.env, homeDir = os.homedir(), cwd = homeDir, platform = process.platform) {
  const configured = env.STRADA_HOME?.trim();
  if (configured) {
    return path.isAbsolute(configured) ? path.normalize(configured) : path.resolve(cwd, configured);
  }
  if (platform === "win32") {
    return path.join(getWindowsLocalAppData(env, homeDir), "Strada");
  }
  return path.join(homeDir, ".strada");
}

/**
 * What STRADA_SOURCE_CHECKOUT says, or undefined when it says nothing.
 *
 * Round 13 #35: this launcher read only "true", so an explicit `false` was
 * ignored and root selection followed `.git` anyway — and then the source
 * branch below OVERWROTE the operator's flag with "true" for the child. A
 * destructive command (`uninstall --purge-config`) therefore aimed at the
 * checkout when the operator had said the state lives in the app home. Same
 * three states as src/common/runtime-paths.ts.
 */
function explicitSourceCheckout(env) {
  const raw = typeof env.STRADA_SOURCE_CHECKOUT === "string" ? env.STRADA_SOURCE_CHECKOUT.trim().toLowerCase() : "";
  if (raw === "") return undefined;
  if (raw === "true" || raw === "1" || raw === "yes") return true;
  if (raw === "false" || raw === "0" || raw === "no") return false;
  return undefined;
}

/**
 * The flag the source child inherits.
 *
 * Running FROM source does not decide WHERE runtime state lives: an operator
 * who said `false` keeps the app-home layout, and overwriting that with
 * "true" here is what let `uninstall --purge-config` aim at the checkout
 * (round 13 #35).
 */
export function sourceCheckoutFlagForChild(env = process.env) {
  return explicitSourceCheckout(env) === false ? "false" : "true";
}

export function resolveRuntimeRoots(options = {}) {
  const platform = options.platform || process.platform;
  const env = options.env || process.env;
  const homeDir = options.homeDir || os.homedir();
  const installRoot = options.rootDir || ROOT_DIR;
  const cwd = options.cwd || resolveLaunchCwd(env, homeDir);
  const sourceCheckout = options.sourceCheckout
    ?? explicitSourceCheckout(env)
    ?? existsSync(path.join(installRoot, ".git"));
  return {
    installRoot,
    sourceCheckout,
    configRoot: sourceCheckout ? installRoot : resolveStradaHome(env, homeDir, cwd, platform),
  };
}

function getDefaultLauncherPath(wrapperKind) {
  if (wrapperKind === "powershell") return path.join(ROOT_DIR, "strada.ps1");
  if (wrapperKind === "cmd") return path.join(ROOT_DIR, "strada.cmd");
  return path.join(ROOT_DIR, "strada");
}

function buildPosixWrapper({ wrapperPath }) {
  const nodeBinExpr = "${STRADA_NODE_PATH:-node}";
  return `#!/bin/sh
NODE_BIN="${nodeBinExpr}"
exec "$NODE_BIN" ${quotePosixSingle(path.join(ROOT_DIR, "scripts", "source-launcher.mjs"))} --wrapper-kind posix --wrapper-path ${quotePosixSingle(wrapperPath)} "$@"
`;
}

/**
 * The PowerShell the Windows `.cmd` launchers (strada.cmd and the generated
 * wrapper) run to fetch a portable Node (OPS-17).
 *
 * Paths and names arrive through the environment (STRADA_NODE_TMP,
 * STRADA_NODE_ZIP, STRADA_NODE_VERSION), never through cmd's %VAR% expansion
 * into the command text: a quote in %TEMP% (user O'Brien) used to end a
 * single-quoted PowerShell string early. The archive must match the official
 * SHASUMS256.txt of that exact release before anything is extracted. One line,
 * because cmd cannot continue a quoted argument onto the next line.
 *
 * The hash is computed with .NET, not Get-FileHash: that cmdlet lives in a
 * script module Windows PowerShell 5.1 fails to load when it inherits a
 * PowerShell 7 PSModulePath (strada.cmd started from a pwsh terminal).
 */
export const CMD_NODE_DOWNLOAD_POWERSHELL = [
  "$ErrorActionPreference='Stop';",
  "[Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12;",
  "$ProgressPreference='SilentlyContinue';",
  "$dir=$env:STRADA_NODE_TMP; $zip=$env:STRADA_NODE_ZIP;",
  "$base='https://nodejs.org/dist/'+$env:STRADA_NODE_VERSION+'/';",
  "$zipPath=Join-Path $dir $zip; $sumsPath=Join-Path $dir 'SHASUMS256.txt';",
  "Invoke-WebRequest -Uri ($base+$zip) -OutFile $zipPath -UseBasicParsing;",
  "Invoke-WebRequest -Uri ($base+'SHASUMS256.txt') -OutFile $sumsPath -UseBasicParsing;",
  "$expected=$null;",
  "foreach($line in Get-Content -LiteralPath $sumsPath){$fields=$line.Trim() -split '\\s+'; if($fields.Count -eq 2 -and $fields[1] -eq $zip){$expected=$fields[0]}};",
  "if(-not $expected){throw ('SHASUMS256.txt lists no '+$zip)};",
  "$fs=[IO.File]::OpenRead($zipPath); try{$actual=[BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($fs)).Replace('-','')}finally{$fs.Dispose()};",
  "if($actual -ne $expected){throw ('SHA-256 mismatch for '+$zip)};",
  "[void][Reflection.Assembly]::LoadWithPartialName('System.IO.Compression.FileSystem'); [IO.Compression.ZipFile]::ExtractToDirectory($zipPath,$dir)",
].join(" ");

function buildPowerShellWrapper() {
  const sourceLauncherPath = quotePowerShellSingle(path.join(ROOT_DIR, "scripts", "source-launcher.mjs"));
  return `$ErrorActionPreference = "Stop"
# --- Node.js resolution with portable fallback ---
$nodePath = $null
if ($env:STRADA_NODE_PATH) { $nodePath = $env:STRADA_NODE_PATH }
if (-not $nodePath) { $nodePath = (Get-Command node -ErrorAction SilentlyContinue).Source }
if (-not $nodePath) {
  $stradaLocal = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $env:USERPROFILE 'AppData\\Local' }
  $portable = Join-Path $stradaLocal 'Strada\\node\\node.exe'
  if (Test-Path $portable) { $nodePath = $portable }
}
if (-not $nodePath) {
  $stradaLocal = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $env:USERPROFILE 'AppData\\Local' }
  $nodeDir = Join-Path $stradaLocal 'Strada\\node'
  $nodeVer = 'v22.18.0'
  $arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64' -or $env:PROCESSOR_ARCHITEW6432 -eq 'ARM64') { 'arm64' } else { 'x64' }
  Write-Host ''; Write-Host 'Node.js is not installed. Strada can download a portable copy (~30 MB, one-time).'
  Write-Host "Install to: $nodeDir"; Write-Host ''
  $r = Read-Host 'Download portable Node.js now? [Y/n]'
  if ($r -and $r.ToLower() -eq 'n') { Write-Host 'Install Node.js from https://nodejs.org or set STRADA_NODE_PATH'; exit 1 }
  $zip = "node-$nodeVer-win-$arch.zip"; $url = "https://nodejs.org/dist/$nodeVer/$zip"
  $tmp = Join-Path ([IO.Path]::GetTempPath()) 'strada-node-install'
  try {
    New-Item -ItemType Directory -Path $tmp -Force | Out-Null; New-Item -ItemType Directory -Path $nodeDir -Force | Out-Null
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $ProgressPreference = 'SilentlyContinue'; Write-Host "Downloading Node.js $nodeVer ($arch)..."
    Invoke-WebRequest -Uri $url -OutFile (Join-Path $tmp $zip) -UseBasicParsing
    # Extract only an archive listed in the official SHASUMS256.txt of this release (OPS-17).
    $sums = Join-Path $tmp 'SHASUMS256.txt'
    Invoke-WebRequest -Uri "https://nodejs.org/dist/$nodeVer/SHASUMS256.txt" -OutFile $sums -UseBasicParsing
    $expected = Get-Content -LiteralPath $sums | ForEach-Object { $f = $_.Trim() -split '\\s+'; if ($f.Count -eq 2 -and $f[1] -eq $zip) { $f[0] } } | Select-Object -First 1
    if (-not $expected) { throw "SHASUMS256.txt lists no $zip" }
    # .NET rather than Get-FileHash, which is missing when PowerShell 5.1 inherits a PowerShell 7 PSModulePath.
    $fs = [IO.File]::OpenRead((Join-Path $tmp $zip)); try { $actual = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($fs)).Replace('-', '') } finally { $fs.Dispose() }
    if ($actual -ne $expected) { throw "SHA-256 mismatch for $zip" }
    # .NET rather than Expand-Archive, for the same PSModulePath reason; it does not overwrite, so a killed install's folder goes first.
    $ex = Join-Path $tmp "node-$nodeVer-win-$arch"; if (Test-Path -LiteralPath $ex) { Remove-Item -LiteralPath $ex -Recurse -Force }
    [void][Reflection.Assembly]::LoadWithPartialName('System.IO.Compression.FileSystem'); [IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $tmp $zip), $tmp)
    Copy-Item (Join-Path $ex 'node.exe') $nodeDir -Force
    foreach ($f in @('npm','npm.cmd','npx','npx.cmd','corepack','corepack.cmd')) { $s = Join-Path $ex $f; if (Test-Path $s) { Copy-Item $s $nodeDir -Force } }
    $nm = Join-Path $ex 'node_modules'; if (Test-Path $nm) { Copy-Item $nm (Join-Path $nodeDir 'node_modules') -Recurse -Force }
    Write-Host "Installed Node.js $nodeVer to $nodeDir"
    $nodePath = Join-Path $nodeDir 'node.exe'
  } catch { Write-Host "Download failed: $_"; Write-Host 'Install Node.js from https://nodejs.org'; exit 1 }
  finally { if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
$env:STRADA_NODE_PATH = $nodePath
$nd = Split-Path -Parent $nodePath; if ($env:PATH -notlike "*$nd*") { $env:PATH = "$nd;$env:PATH" }
$launcherPath = $MyInvocation.MyCommand.Path
& $nodePath ${sourceLauncherPath} '--wrapper-kind' 'powershell' '--wrapper-path' $launcherPath @args
exit $LASTEXITCODE
`;
}

function buildCmdWrapper() {
  const sourceLauncher = path.join(ROOT_DIR, "scripts", "source-launcher.mjs");
  // No EnableDelayedExpansion: nothing below uses !var!, and with it on cmd
  // strips every "!" from the arguments and paths (OPS-17).
  return `@echo off
setlocal
set "STRADA_SOURCE_LAUNCHER=${sourceLauncher}"
:: --- Node.js resolution with portable fallback ---
if defined STRADA_NODE_PATH ( set "NODE_EXE=%STRADA_NODE_PATH%" & goto :strada_found )
where node >nul 2>nul
if not errorlevel 1 ( set "NODE_EXE=node" & goto :strada_found )
if defined LOCALAPPDATA ( set "SNDIR=%LOCALAPPDATA%\\Strada\\node" ) else ( set "SNDIR=%USERPROFILE%\\AppData\\Local\\Strada\\node" )
if exist "%SNDIR%\\node.exe" ( set "NODE_EXE=%SNDIR%\\node.exe" & goto :strada_found )
echo. & echo Node.js is not installed. Strada can download a portable copy (~30 MB, one-time).
echo Install to: %SNDIR% & echo.
set /p "CONFIRM=Download portable Node.js now? [Y/n] "
if /i "%CONFIRM%"=="n" ( echo Install Node.js from https://nodejs.org or set STRADA_NODE_PATH & exit /b 1 )
if /i "%CONFIRM%"=="no" ( echo Install Node.js from https://nodejs.org or set STRADA_NODE_PATH & exit /b 1 )
set "ARCH=x64"
if "%PROCESSOR_ARCHITECTURE%"=="ARM64" set "ARCH=arm64"
if "%PROCESSOR_ARCHITEW6432%"=="ARM64" set "ARCH=arm64"
:: One set per line: cmd expands %NV% when it reads the line, so a set and a use
:: on the same line gave a zip name without the version.
set "NV=v22.18.0"
set "ZN=node-%NV%-win-%ARCH%.zip"
echo. & echo Downloading Node.js %NV% (%ARCH%)...
set "TD=%TEMP%\\strada-node-install"
if exist "%TD%" rmdir /s /q "%TD%"
mkdir "%TD%" & mkdir "%SNDIR%" 2>nul
:: PowerShell reads the paths from the environment, not from %VAR% in its source,
:: and extracts only a zip that matches the release's SHASUMS256.txt (OPS-17).
set "STRADA_NODE_TMP=%TD%"
set "STRADA_NODE_ZIP=%ZN%"
set "STRADA_NODE_VERSION=%NV%"
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "${CMD_NODE_DOWNLOAD_POWERSHELL}"
if errorlevel 1 ( echo Download or checksum verification failed. Install Node.js from https://nodejs.org & rmdir /s /q "%TD%" 2>nul & exit /b 1 )
set "EX=%TD%\\node-%NV%-win-%ARCH%"
copy /y "%EX%\\node.exe" "%SNDIR%\\node.exe" >nul
for %%F in (npm npm.cmd npx npx.cmd corepack corepack.cmd) do ( if exist "%EX%\\%%F" copy /y "%EX%\\%%F" "%SNDIR%\\%%F" >nul )
if exist "%EX%\\node_modules" xcopy /e /i /q /y "%EX%\\node_modules" "%SNDIR%\\node_modules" >nul
rmdir /s /q "%TD%" 2>nul
echo Installed Node.js %NV% to %SNDIR% & echo.
set "NODE_EXE=%SNDIR%\\node.exe"
:strada_found
if /i "%NODE_EXE%"=="node" goto :strada_path_ready
for %%I in ("%NODE_EXE%") do set "NDIR=%%~dpI"
set "NDIR=%NDIR:~0,-1%"
echo "%PATH%" | findstr /i /c:"%NDIR%" >nul 2>nul
if errorlevel 1 set "PATH=%NDIR%;%PATH%"
:strada_path_ready
set "STRADA_NODE_PATH=%NODE_EXE%"
"%NODE_EXE%" "%STRADA_SOURCE_LAUNCHER%" --wrapper-kind cmd --wrapper-path "%~f0" %*
exit /b %ERRORLEVEL%
`;
}

function detectProfilePath(env = process.env, homeDir = os.homedir()) {
  const shellName = path.basename(env.SHELL || "sh");
  if (shellName === "fish") {
    return {
      shellName,
      profilePath: path.join(env.XDG_CONFIG_HOME || path.join(homeDir, ".config"), "fish", "conf.d", "strada.fish"),
    };
  }
  if (shellName === "bash") {
    const bashProfile = path.join(homeDir, ".bash_profile");
    return {
      shellName,
      profilePath: existsSync(bashProfile) ? bashProfile : path.join(homeDir, ".bashrc"),
    };
  }
  if (shellName === "zsh") {
    return {
      shellName,
      profilePath: path.join(env.ZDOTDIR || homeDir, ".zshrc"),
    };
  }
  return {
    shellName,
    profilePath: path.join(homeDir, ".profile"),
  };
}

function getManagedProfilePaths(env = process.env, homeDir = os.homedir()) {
  return Array.from(new Set([
    path.join(env.ZDOTDIR || homeDir, ".zshrc"),
    path.join(homeDir, ".bash_profile"),
    path.join(homeDir, ".bashrc"),
    path.join(homeDir, ".profile"),
    path.join(env.XDG_CONFIG_HOME || path.join(homeDir, ".config"), "fish", "conf.d", "strada.fish"),
    detectProfilePath(env, homeDir).profilePath,
  ]));
}

function appendManagedPathBlock(profilePath, installDir, shellName) {
  mkdirSync(path.dirname(profilePath), { recursive: true });
  const content = existsSync(profilePath) ? readFileSync(profilePath, "utf8") : "";
  if (content.includes(MANAGED_BLOCK_START)) {
    return false;
  }

  const block = shellName === "fish"
    ? `${MANAGED_BLOCK_START}
if not contains "${installDir}" $PATH
    set -gx PATH "${installDir}" $PATH
end
${MANAGED_BLOCK_END}
`
    : `${MANAGED_BLOCK_START}
case ":$PATH:" in
  *:"${installDir}":*) ;;
  *) export PATH="${installDir}:$PATH" ;;
esac
${MANAGED_BLOCK_END}
`;

  writeFileSync(profilePath, `${content}${content.endsWith("\n") || content.length === 0 ? "" : "\n"}${block}`);
  return true;
}

function stripManagedPathBlock(content) {
  const blockPattern = new RegExp(
    `(?:\\r?\\n)?${escapeRegex(MANAGED_BLOCK_START)}[\\s\\S]*?${escapeRegex(MANAGED_BLOCK_END)}(?:\\r?\\n)?`,
    "g",
  );
  return content.replace(blockPattern, (match, offset) => {
    if (offset === 0) {
      return "";
    }
    return "\n";
  });
}

function removeManagedPathBlock(profilePath) {
  if (!existsSync(profilePath)) {
    return false;
  }

  const content = readFileSync(profilePath, "utf8");
  if (!content.includes(MANAGED_BLOCK_START)) {
    return false;
  }

  const updated = stripManagedPathBlock(content);
  if (updated.trim().length === 0) {
    rmSync(profilePath, { force: true });
    return true;
  }

  writeFileSync(profilePath, updated, "utf8");
  return true;
}

function writeTextFile(filePath, content, mode) {
  writeFileSync(filePath, content, { encoding: "utf8" });
  if (mode !== undefined) {
    chmodSync(filePath, mode);
  }
}

function removeEntryIfExists(targetPath) {
  if (!existsSync(targetPath)) {
    return false;
  }
  rmSync(targetPath, { recursive: true, force: true });
  return true;
}

function removeDirectoryIfEmpty(dirPath) {
  if (!existsSync(dirPath)) {
    return false;
  }
  if (readdirSync(dirPath).length > 0) {
    return false;
  }
  rmSync(dirPath, { recursive: true, force: true });
  return true;
}

function parseDotenvFile(filePath) {
  if (!existsSync(filePath)) {
    return {};
  }

  const content = readFileSync(filePath, "utf8");
  const env = {};
  for (const rawLine of content.split(/\r?\n/u)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) {
      continue;
    }

    const match = line.match(/^([A-Za-z_][A-Za-z0-9_]*)=(.*)$/u);
    if (!match) {
      continue;
    }

    let value = match[2] ?? "";
    if (
      (value.startsWith('"') && value.endsWith('"'))
      || (value.startsWith("'") && value.endsWith("'"))
    ) {
      value = value.slice(1, -1);
    }

    env[match[1]] = value;
  }

  return env;
}

function resolveManagedPath(rootDir, configuredValue, fallback) {
  const raw = String(configuredValue || fallback).trim();
  if (!raw) {
    return null;
  }
  return path.isAbsolute(raw) ? path.normalize(raw) : path.resolve(rootDir, raw);
}

/**
 * Whether git tracks `targetPath` or anything under it, as `{ tracked }`, or
 * `{ gitError }` when git cannot answer (not installed, the Xcode-licence shim,
 * dubious ownership, not a repository). git's stderr is captured for that
 * reason and never reaches the terminal.
 */
function gitTracksPath(repoRoot, targetPath) {
  const relative = path.relative(repoRoot, targetPath).split(path.sep).join("/");
  try {
    const listed = execFileSync(
      "git",
      ["--literal-pathspecs", "-C", repoRoot, "ls-files", "-z", "--", relative],
      { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
    );
    return { tracked: listed.length > 0 };
  } catch (error) {
    if (error?.code === "ENOENT") {
      return { gitError: "git is not installed or not on PATH" };
    }
    const firstLine = String(error?.stderr ?? "").split(/\r?\n/u).map((line) => line.trim()).find(Boolean);
    return { gitError: firstLine || error?.message || "git failed" };
  }
}

/**
 * `targetPath` spelled the way the filesystem stores it. macOS and Windows
 * volumes are case-insensitive by default, so `.GIT/config` opens git's config
 * and `heartbeat.md` the tracked HEARTBEAT.md, while a path comparison and
 * git's pathspecs are case-sensitive. Only the parent is resolved: a symlink
 * stays the link a purge would delete, not the file it points at.
 */
function storedPath(targetPath) {
  try {
    const parent = realpathSync.native(path.dirname(targetPath));
    const name = path.basename(targetPath);
    const entries = readdirSync(parent);
    const stored = entries.includes(name)
      ? name
      : entries.find((entry) => entry.toLowerCase() === name.toLowerCase());
    return path.join(parent, stored ?? name);
  } catch {
    return targetPath;
  }
}

function realDirectory(dirPath) {
  try {
    return realpathSync.native(dirPath);
  } catch {
    return dirPath;
  }
}

function isDirectoryEntry(targetPath) {
  try {
    return lstatSync(targetPath).isDirectory();
  } catch {
    return false;
  }
}

/**
 * Why `candidate` must survive the purge, or null when it may go.
 *
 * A .env value can name any folder (`MEMORY_DB_PATH=src` took a source tree
 * with it), so a folder is only Strada's when it is where Strada would put it.
 * In a source checkout the root is the developer's working tree: anything git
 * tracks (the default HEARTBEAT.md is) and git's own metadata stay, judged on
 * the stored spelling of both paths.
 */
function purgeRefusal(candidate, root, sourceCheckout) {
  if (candidate.namedBy && isDirectoryEntry(candidate.path)) {
    return { reason: `folder named by ${candidate.namedBy} in .env is not a Strada default location` };
  }
  if (!sourceCheckout) {
    return null;
  }
  const realRoot = realDirectory(root);
  const stored = storedPath(candidate.path);
  if (!isWithinPath(stored, realRoot)) {
    return { reason: "resolves outside the checkout through a symlink" };
  }
  if (isWithinPath(stored, path.join(realRoot, ".git"))) {
    return { reason: "git metadata is never removed" };
  }
  const answer = gitTracksPath(realRoot, stored);
  if (answer.gitError) {
    return { reason: "could not ask git whether it is tracked", gitError: answer.gitError };
  }
  return answer.tracked ? { reason: "tracked by git; never removed" } : null;
}

function planPurgeTargets(root, candidates, sourceCheckout, rootLabel) {
  const targets = [];
  const skipped = [];
  let gitError = null;
  for (const candidate of candidates) {
    if (pathsEqual(candidate.path, root)) {
      skipped.push(`${candidate.path} (${rootLabel} is never removed)`);
      continue;
    }
    if (!isWithinPath(candidate.path, root)) {
      skipped.push(`${candidate.path} (outside ${rootLabel})`);
      continue;
    }
    if (!existsSync(candidate.path) || targets.some((target) => pathsEqual(target, candidate.path))) {
      continue;
    }
    const refusal = purgeRefusal(candidate, root, sourceCheckout);
    if (refusal) {
      skipped.push(`${candidate.path} (${refusal.reason})`);
      gitError ??= refusal.gitError ?? null;
      continue;
    }
    targets.push(candidate.path);
  }
  return { targets, skipped, gitError };
}

function planRuntimePurge(options = {}) {
  const configRoot = options.configRoot;
  const envPath = path.join(configRoot, ".env");
  const envConfig = parseDotenvFile(envPath);
  const candidates = [];

  for (const target of DEFAULT_RUNTIME_PURGE_TARGETS) {
    const namedKey = target.keys.find((key) => envConfig[key]?.trim());
    const configured = namedKey ? envConfig[namedKey].trim() : undefined;
    const resolvedPath = resolveManagedPath(configRoot, configured, target.fallback);
    if (!resolvedPath) {
      continue;
    }
    const defaultPath = resolveManagedPath(configRoot, undefined, target.fallback);
    candidates.push({
      path: resolvedPath,
      namedBy: configured && !pathsEqual(resolvedPath, defaultPath) ? namedKey : null,
    });
  }
  candidates.push({ path: envPath, namedBy: null });

  return planPurgeTargets(configRoot, candidates, options.sourceCheckout, "runtime root");
}

function planSourcePreparedPurge(options = {}) {
  const installRoot = options.installRoot;
  const candidates = [];
  for (const target of DEFAULT_SOURCE_PREPARED_PURGE_TARGETS) {
    const resolvedPath = resolveManagedPath(installRoot, undefined, target.fallback);
    if (resolvedPath) {
      candidates.push({ path: resolvedPath, namedBy: null });
    }
  }
  return planPurgeTargets(installRoot, candidates, true, "install root");
}

/**
 * The command that runs `args` through the checkout's own launcher. The bare
 * `strada` this run was started through can be one of the bindings it has
 * just removed, so a rerun hint that says `strada ...` names a missing command.
 */
function checkoutLauncherCommand(installRoot, wrapperKind, platform, args) {
  const kind = wrapperKind || (isWindows(platform) ? "powershell" : "posix");
  if (kind === "powershell") {
    return `& ${quotePowerShellSingle(path.join(installRoot, "strada.ps1"))} ${args}`;
  }
  if (kind === "cmd") {
    return `${quoteCmdDouble(path.join(installRoot, "strada.cmd"))} ${args}`;
  }
  return `${quotePosixSingle(path.join(installRoot, "strada"))} ${args}`;
}

/**
 * Ask on the terminal and wait for the answer. Anything but a yes is a no, and
 * so is having no terminal: a purge run from a script has to say --force.
 */
function askOnTerminal(question) {
  if (!isatty(0)) {
    return false;
  }
  process.stdout.write(question);
  const buffer = Buffer.alloc(256);
  let answer = "";
  try {
    while (!answer.includes("\n")) {
      const bytes = readSync(0, buffer, 0, buffer.length, null);
      if (bytes === 0) {
        break;
      }
      answer += buffer.toString("utf8", 0, bytes);
    }
  } catch {
    return false;
  }
  return /^y(?:es)?$/iu.test(answer.split(/\r?\n/u)[0].trim());
}

export function installCommand(options = {}) {
  const platform = options.platform || process.platform;
  const env = options.env || process.env;
  const homeDir = options.homeDir || os.homedir();
  const launcherPath = options.launcherPath || getDefaultLauncherPath(options.wrapperKind);

  if (isWindows(platform)) {
    const installDir = options.installDir || getWindowsInstallDir(env, homeDir);
    mkdirSync(installDir, { recursive: true });
    const cmdPath = path.join(installDir, "strada.cmd");
    const ps1Path = path.join(installDir, "strada.ps1");
    writeTextFile(cmdPath, buildCmdWrapper());
    writeTextFile(ps1Path, buildPowerShellWrapper());

    let pathResult = { updated: false, path: env.PATH || env.Path || "" };
    let pathSyncFailed = false;
    try {
      const syncWindowsPath = options.windowsPathSync || defaultWindowsPathSync;
      pathResult = syncWindowsPath(installDir);
    } catch {
      pathSyncFailed = true;
    }

    console.log("Installed user-local Strada commands:");
    console.log(`  ${cmdPath}`);
    console.log(`  ${ps1Path}`);
    if (pathSyncFailed) {
      console.log("Could not update the Windows user PATH automatically.");
      console.log("Add this directory to your user PATH manually:");
      console.log(`  ${installDir}`);
    } else if (pathResult.updated) {
      console.log("Updated Windows user PATH:");
      console.log(`  ${installDir}`);
    } else {
      console.log("Windows user PATH already contains the Strada install directory:");
      console.log(`  ${installDir}`);
    }

    const currentPath = [env.PATH || "", env.Path || ""].filter(Boolean).join(";");
    if (!hasWindowsPathEntry(currentPath, installDir)) {
      console.log("");
      console.log("Open a new PowerShell or Command Prompt window to pick up the new PATH automatically.");
      console.log("If you want it in this session immediately, run:");
      console.log(`  PowerShell: $env:PATH = "${installDir};$env:PATH"`);
      console.log(`  CMD:        set PATH=${installDir};%PATH%`);
    }

    console.log("");
    console.log("You can keep using this checkout immediately without changing directories:");
    console.log(`  ${launcherPath} setup`);
    console.log(`  ${launcherPath} doctor`);
    return;
  }

  const installDir = options.installDir || getPosixInstallDir(env, homeDir);
  mkdirSync(installDir, { recursive: true });
  const wrapperPath = path.join(installDir, "strada");
  const aliasPath = path.join(installDir, "strada-brain");
  writeTextFile(wrapperPath, buildPosixWrapper({ wrapperPath }), 0o755);
  writeTextFile(aliasPath, buildPosixWrapper({ wrapperPath: aliasPath }), 0o755);

  const { shellName, profilePath } = detectProfilePath(env, homeDir);
  const profileUpdated = appendManagedPathBlock(profilePath, installDir, shellName);

  console.log("Installed user-local Strada commands:");
  console.log(`  ${wrapperPath}`);
  console.log(`  ${aliasPath}`);
  if (profileUpdated) {
    console.log("Updated shell profile:");
    console.log(`  ${profilePath}`);
  } else {
    console.log("Shell profile already contains the Strada PATH entry:");
    console.log(`  ${profilePath}`);
  }

  const pathEntries = String(env.PATH || "").split(":");
  if (!pathEntries.includes(installDir)) {
    console.log("");
    console.log("Open a new terminal to pick up the new PATH automatically.");
    console.log("If you want it in this shell immediately, run:");
    if (shellName === "fish") {
      console.log(`  source "${profilePath}"`);
    } else {
      console.log(`  . "${profilePath}"`);
    }
  }

  console.log("");
  console.log("You can keep using this checkout immediately without changing directories:");
  console.log(`  ${launcherPath} setup`);
  console.log(`  ${launcherPath} doctor`);
}

export function refreshInstalledCommandBindings(options = {}) {
  const platform = options.platform || process.platform;
  const env = options.env || process.env;
  const homeDir = options.homeDir || os.homedir();
  const launcherPath = options.launcherPath || env.STRADA_LAUNCHER_PATH;

  if (!launcherPath) {
    return false;
  }

  if (isWindows(platform)) {
    const installDir = options.installDir || getWindowsInstallDir(env, homeDir);
    const cmdPath = path.join(installDir, "strada.cmd");
    const ps1Path = path.join(installDir, "strada.ps1");
    const launchedFromInstalledWrapper = pathsEqual(launcherPath, cmdPath, platform)
      || pathsEqual(launcherPath, ps1Path, platform);

    if (!launchedFromInstalledWrapper) {
      return false;
    }

    mkdirSync(installDir, { recursive: true });
    writeTextFile(cmdPath, buildCmdWrapper());
    writeTextFile(ps1Path, buildPowerShellWrapper());
    return true;
  }

  const installDir = options.installDir || getPosixInstallDir(env, homeDir);
  const wrapperPath = path.join(installDir, "strada");
  const aliasPath = path.join(installDir, "strada-brain");
  const launchedFromInstalledWrapper = pathsEqual(launcherPath, wrapperPath, platform)
    || pathsEqual(launcherPath, aliasPath, platform);

  if (!launchedFromInstalledWrapper) {
    return false;
  }

  mkdirSync(installDir, { recursive: true });
  writeTextFile(wrapperPath, buildPosixWrapper({ wrapperPath }), 0o755);
  writeTextFile(aliasPath, buildPosixWrapper({ wrapperPath: aliasPath }), 0o755);
  return true;
}

export function uninstallCommand(options = {}) {
  const platform = options.platform || process.platform;
  const env = options.env || process.env;
  const homeDir = options.homeDir || os.homedir();
  const purgeConfig = options.purgeConfig === true;
  const force = options.force === true;
  const confirm = options.confirm || askOnTerminal;
  const launcherPath = options.launcherPath
    || env.STRADA_LAUNCHER_PATH
    || getDefaultLauncherPath(options.wrapperKind);
  const runtimeRoots = resolveRuntimeRoots({
    platform,
    env,
    homeDir,
    rootDir: options.rootDir || ROOT_DIR,
    sourceCheckout: options.sourceCheckout,
    cwd: options.cwd || resolveLaunchCwd(env, homeDir),
  });
  const removed = [];
  const skipped = [];

  if (isWindows(platform)) {
    const installDir = options.installDir || getWindowsInstallDir(env, homeDir);
    const cmdPath = path.join(installDir, "strada.cmd");
    const ps1Path = path.join(installDir, "strada.ps1");
    const deferredTargets = [];
    for (const targetPath of [cmdPath, ps1Path]) {
      if (!existsSync(targetPath)) {
        continue;
      }
      if (launcherPath && pathsEqual(launcherPath, targetPath, platform)) {
        deferredTargets.push(targetPath);
        continue;
      }
      if (removeEntryIfExists(targetPath)) {
        removed.push(targetPath);
      }
    }
    if (deferredTargets.length > 0) {
      try {
        const scheduleWindowsDeferredDelete =
          options.windowsDeferredDelete || defaultWindowsDeferredDelete;
        if (scheduleWindowsDeferredDelete(deferredTargets, installDir)) {
          for (const targetPath of deferredTargets) {
            removed.push(`${targetPath} (scheduled for deletion after process exit)`);
          }
        } else {
          skipped.push(
            `Could not schedule deletion of active Windows launcher(s) under ${installDir}`,
          );
        }
      } catch {
        skipped.push(`Could not schedule deletion of active Windows launcher(s) under ${installDir}`);
      }
    } else {
      removeDirectoryIfEmpty(installDir);
    }

    let pathResult = { updated: false, path: env.PATH || env.Path || "" };
    try {
      const syncWindowsPath = options.windowsPathRemoveSync || defaultWindowsPathRemoveSync;
      pathResult = syncWindowsPath(installDir);
    } catch {
      skipped.push(`Could not update Windows user PATH for ${installDir}`);
    }
    if (pathResult.updated) {
      removed.push(`PATH:${installDir}`);
    }
  } else {
    const installDir = options.installDir || getPosixInstallDir(env, homeDir);
    const wrapperPath = path.join(installDir, "strada");
    const aliasPath = path.join(installDir, "strada-brain");
    if (removeEntryIfExists(wrapperPath)) {
      removed.push(wrapperPath);
    }
    if (removeEntryIfExists(aliasPath)) {
      removed.push(aliasPath);
    }
    removeDirectoryIfEmpty(installDir);

    for (const profilePath of getManagedProfilePaths(env, homeDir)) {
      if (removeManagedPathBlock(profilePath)) {
        removed.push(profilePath);
      }
    }
  }

  let purged = false;
  let gitError = null;
  if (purgeConfig) {
    const { configRoot, installRoot, sourceCheckout } = runtimeRoots;
    const runtimePlan = planRuntimePurge({ configRoot, sourceCheckout });
    const preparedPlan = sourceCheckout
      ? planSourcePreparedPurge({ installRoot })
      : { targets: [], skipped: [], gitError: null };
    const targets = [...runtimePlan.targets, ...preparedPlan.targets];
    skipped.push(...runtimePlan.skipped, ...preparedPlan.skipped);
    // Without git's answer no path can be shown to be untracked, so the plan
    // is not trusted at all: nothing goes, and the run says so.
    gitError = runtimePlan.gitError ?? preparedPlan.gitError;

    if (targets.length > 0 && !gitError) {
      console.log("--purge-config will delete:");
      for (const target of targets) {
        console.log(`  ${target}`);
      }
    }
    // A checkout's .env is the developer's own configuration with no backup,
    // so deleting from a working tree takes a yes or an explicit --force.
    purged = !gitError && (!sourceCheckout || targets.length === 0 || force
      || confirm(`Delete these ${targets.length} path(s) from ${configRoot}? [y/N] `));

    if (purged) {
      for (const target of targets) {
        if (removeEntryIfExists(target)) {
          removed.push(target);
        }
      }
      const dataDir = path.join(configRoot, "data");
      if (removeDirectoryIfEmpty(dataDir)) {
        removed.push(dataDir);
      }
      if (!sourceCheckout && removeDirectoryIfEmpty(configRoot)) {
        removed.push(configRoot);
      }
    }
  }

  console.log("Removed Strada user-local command bindings.");
  if (removed.length > 0) {
    console.log("Removed:");
    for (const item of removed) {
      console.log(`  ${item}`);
    }
  } else {
    console.log("No installed user-local command bindings were found.");
  }

  if (skipped.length > 0) {
    console.log("Skipped:");
    for (const item of skipped) {
      console.log(`  ${item}`);
    }
  }

  if (purgeConfig && purged) {
    console.log("");
    console.log(`Strada runtime files under ${runtimeRoots.configRoot} were purged.`);
    if (runtimeRoots.sourceCheckout) {
      console.log("Generated source-checkout dependencies and build artifacts were also removed for a zero-install rerun.");
    }
  } else if (gitError) {
    console.log("");
    console.log(`Nothing under ${runtimeRoots.configRoot} was purged: git could not say which of these paths it tracks, and a tracked path is never deleted.`);
    console.log(`git said: ${gitError}`);
    console.log("Once git answers in this checkout, rerun:");
    console.log(`  ${checkoutLauncherCommand(runtimeRoots.installRoot, options.wrapperKind, platform, "uninstall --purge-config")}`);
  } else if (purgeConfig) {
    console.log("");
    console.log(`Nothing under ${runtimeRoots.configRoot} was purged. To delete the paths listed above without being asked, run:`);
    console.log(`  ${checkoutLauncherCommand(runtimeRoots.installRoot, options.wrapperKind, platform, "uninstall --purge-config --force")}`);
  }

  console.log("The repository checkout itself was not deleted.");
  return {
    removed,
    skipped,
    purgeDeclined: purgeConfig && !purged && !gitError,
    purgeBlocked: gitError,
  };
}

export function shouldRunFromSource(args) {
  if (!args.length) {
    return true;
  }

  return args.some((arg) => [
    "start",
    "cli",
    "setup",
    "doctor",
    "update",
    "version-info",
    "kill",
    "stop",
    "restart",
    "status",
    "--help",
    "-h",
    "--version",
    "-V",
    "--web",
    "--terminal",
  ].includes(arg));
}

export function requiresPreparedSourceCheckout(args) {
  if (args.length === 0) {
    return true;
  }

  if (args.includes("--web")) {
    return true;
  }

  if (args[0] === "setup") {
    return !args.includes("--terminal");
  }

  if (args[0] === "start") {
    const channelFlagIndex = args.indexOf("--channel");
    if (channelFlagIndex === -1) {
      return true;
    }
    const requestedChannel = args[channelFlagIndex + 1];
    return !requestedChannel || requestedChannel === "web";
  }

  return false;
}

function parseCliArgs(argv) {
  let wrapperKind = null;
  let wrapperPath = null;
  const args = [...argv];
  while (args.length > 0) {
    const head = args[0];
    if (head === "--wrapper-kind") {
      args.shift();
      wrapperKind = args.shift() || null;
      continue;
    }
    if (head === "--wrapper-path") {
      args.shift();
      wrapperPath = args.shift() || null;
      continue;
    }
    break;
  }
  return { wrapperKind, wrapperPath, userArgs: args };
}

/** What a shell reports for a process killed by `signal`: 128 + its number. */
function signalExitCode(signal) {
  return 128 + (os.constants.signals[signal] ?? 0);
}

/**
 * Leave the way the child left: its exit code, or death by the same signal so
 * whoever started the launcher sees what happened to the app.
 */
function exitLikeChild(code, signal) {
  if (!signal) {
    process.exit(code ?? 1);
  }
  // The timer keeps the loop alive until the signal lands; it only fires when
  // the signal does not end this process (ignored, or unsupported on Windows).
  setTimeout(() => process.exit(signalExitCode(signal)), 1_000);
  try {
    process.kill(process.pid, signal);
  } catch {
    process.exit(signalExitCode(signal));
  }
}

/**
 * Run the app as a child and stand in for it until it exits (OPS-25).
 *
 * `spawnSync` left the launcher deaf to signals, so `kill <launcher pid>` (what
 * a supervisor or script sends to the process it started) ended the launcher
 * alone and orphaned the daemon on its ports. SIGTERM is forwarded now. SIGINT
 * and SIGHUP are not: the terminal sends those to the whole foreground process
 * group, child included, and a second copy would trip the app's "second signal
 * means force shutdown". The launcher just outlives the child's shutdown.
 * SIGBREAK is waited out on Windows for the same reason (Ctrl+Break reaches the
 * whole console group), and `child.kill()` there is TerminateProcess, which
 * would skip the app's shutdown entirely.
 */
function runNode(entryArgs, extraEnv = {}) {
  const launchCwd = resolveLaunchCwd(process.env, ROOT_DIR);
  const child = spawn(process.execPath, entryArgs, {
    cwd: ROOT_DIR,
    stdio: "inherit",
    env: {
      ...process.env,
      STRADA_NODE_PATH: process.execPath,
      [STRADA_LAUNCH_CWD_ENV]: launchCwd,
      ...extraEnv,
    },
  });
  const waitForChild = () => {};
  const handlers = [
    ["SIGTERM", () => child.kill("SIGTERM")],
    ["SIGINT", waitForChild],
    ["SIGHUP", waitForChild],
    ...(isWindows() ? [["SIGBREAK", waitForChild]] : []),
  ];
  for (const [signal, handler] of handlers) {
    process.on(signal, handler);
  }
  child.on("error", (error) => {
    // A failed kill of a live child changes nothing: its own exit decides.
    if (child.pid !== undefined) return;
    console.error(`Could not start Strada: ${error.message}`);
    process.exit(1);
  });
  child.on("exit", (code, signal) => {
    for (const [name, handler] of handlers) {
      process.off(name, handler);
    }
    exitLikeChild(code, signal);
  });
}

export function main(argv = process.argv.slice(2)) {
  if (process.env.STRADA_ENGINE === "rust") {
    return mainWithRustEngine(argv);
  }
  return runCommand(argv);
}

/** The native program runs the command when this install has it; Node does otherwise. */
async function mainWithRustEngine(argv) {
  const { wrapperPath, userArgs } = parseCliArgs(argv);
  // The program is kept in node_modules, and a checkout without that folder is one whose
  // dependencies are not installed yet: nothing may make it before they are.
  if (!existsSync(path.join(ROOT_DIR, "node_modules"))) {
    if (["install-command", "refresh-command-bindings", "uninstall-command", "uninstall"].includes(userArgs[0])) {
      runCommand(argv);
      return;
    }
    ensureSourceCheckout();
  }
  const { handOff } = await import("./native-binary.mjs");
  const launcherEnv = wrapperPath ? { STRADA_LAUNCHER_PATH: process.env.STRADA_LAUNCHER_PATH || wrapperPath } : {};
  if (!(await handOff(userArgs, launcherEnv))) {
    runCommand(argv);
  }
}

function runCommand(argv) {
  const { wrapperKind, wrapperPath, userArgs } = parseCliArgs(argv);
  const launcherKind = wrapperKind || (isWindows() ? "powershell" : "posix");
  const resolvedLauncherPath = wrapperPath || getDefaultLauncherPath(launcherKind);

  if (userArgs[0] === "install-command") {
    installCommand({
      wrapperKind: launcherKind,
      launcherPath: resolvedLauncherPath,
    });
    return;
  }

  if (userArgs[0] === "refresh-command-bindings") {
    refreshInstalledCommandBindings({
      launcherPath: process.env.STRADA_LAUNCHER_PATH || resolvedLauncherPath,
    });
    return;
  }

  if (userArgs[0] === "uninstall-command" || userArgs[0] === "uninstall") {
    const purgeConfig = userArgs.includes("--purge-config");
    const result = uninstallCommand({
      wrapperKind: launcherKind,
      launcherPath: process.env.STRADA_LAUNCHER_PATH || resolvedLauncherPath,
      purgeConfig,
      force: userArgs.includes("--force"),
    });
    if (result.purgeDeclined || result.purgeBlocked) {
      process.exitCode = 1;
    }
    return;
  }

  if (shouldRunFromSource(userArgs)) {
    if (requiresPreparedSourceCheckout(userArgs)) {
      ensurePrepared();
    } else {
      ensureSourceCheckout();
    }
    runNode(
      ["--import", "tsx", SOURCE_ENTRY, ...userArgs],
      {
        STRADA_INSTALL_ROOT: ROOT_DIR,
        STRADA_SOURCE_CHECKOUT: sourceCheckoutFlagForChild(process.env),
        STRADA_LAUNCHER_PATH: resolvedLauncherPath,
      },
    );
    return;
  }

  ensurePrepared();
  runNode(
    [DIST_ENTRY, ...userArgs],
    {
      STRADA_INSTALL_ROOT: ROOT_DIR,
      STRADA_LAUNCHER_PATH: resolvedLauncherPath,
    },
  );
}

/**
 * Node runs the entry module from its realpath while argv[1] keeps the path as
 * typed, so a string comparison failed whenever a symlinked directory was on
 * the way (macOS /var -> /private/var, a ~/code link, Fedora Atomic's /home ->
 * /var/home): main() never ran and `./strada <cmd>` exited 0 without a word.
 */
function isDirectExecution() {
  if (!process.argv[1]) return false;
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isDirectExecution()) {
  main();
}
