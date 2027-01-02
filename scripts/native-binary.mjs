// The native (Rust) `strada` program of this install: fetching it, checking it, and handing a run
// to it when STRADA_ENGINE is "rust".
//
//   node scripts/native-binary.mjs install [--base-url <url>]
//
// `install` runs from package.json's postinstall and postbuild and always exits 0: without the
// program, Strada runs on Node.
//
// Layout: <store>/<version>/strada[.exe]. An npm package's store is beside it,
// node_modules/.strada-native, because npm replaces the package's folder at an update; a
// checkout's is its own node_modules/.strada-native. git ignores that at every commit, and npm
// leaves a folder of this name alone. A version folder appears by one rename,
// after the download matched its checksum and the program said it is that version.

import { createHash } from "node:crypto";
import {
  chmodSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, renameSync,
  rmSync, statSync, utimesSync, writeFileSync,
} from "node:fs";
import { isIP, isIPv6 } from "node:net";
import http from "node:http";
import https from "node:https";
import os from "node:os";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import tls from "node:tls";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";

const ROOT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const RELEASES = "https://github.com/okandemirel/Strada.Brain/releases/download";
const PLATFORMS = ["darwin-arm64", "darwin-x64", "linux-x64", "linux-arm64", "win32-x64"];
const VERSION_ARGUMENT = "--strada-native-version";
const SUMS_TIMEOUT_MS = 30_000;
const ARCHIVE_TIMEOUT_MS = 300_000;
const PROBE_TIMEOUT_MS = 30_000;
/** In the store: the version a run was last handed to. */
const STARTED = ".started";

export function platformKey(platform = process.platform, arch = process.arch, glibc = undefined) {
  const key = `${platform}-${arch}`;
  if (!PLATFORMS.includes(key)) return null;
  // The Linux programs are built against glibc.
  if (platform === "linux" && !(glibc ?? process.report?.getReport()?.header?.glibcVersionRuntime)) return null;
  return key;
}

export const archiveName = (version, key) => `strada-${version}-${key}.gz`;
export const checksumName = (version) => `strada-${version}-SHA256SUMS`;

export function storeDir(root = ROOT_DIR) {
  const parent = path.dirname(root);
  return path.join(path.basename(parent) === "node_modules" ? parent : path.join(root, "node_modules"), ".strada-native");
}

function programName(platform = process.platform) {
  return platform === "win32" ? "strada.exe" : "strada";
}

export function packageVersion(root = ROOT_DIR) {
  try {
    const { version } = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8"));
    // It names a folder and a file.
    return typeof version === "string" && /^[0-9A-Za-z][0-9A-Za-z.+-]*$/.test(version) ? version : null;
  } catch {
    return null;
  }
}

/** The program of the version `package.json` carries, or null. */
export function installedBinary(root = ROOT_DIR, platform = process.platform) {
  const version = packageVersion(root);
  if (!version) return null;
  const program = path.join(storeDir(root), version, programName(platform));
  return existsSync(program) ? program : null;
}

/** Why the program at `program` is not version `version`, or null when it is. */
function probe(program, version) {
  const asked = spawnSync(program, [VERSION_ARGUMENT], { encoding: "utf8", timeout: PROBE_TIMEOUT_MS });
  if (asked.error || asked.status !== 0) {
    return "the downloaded program does not run on this machine";
  }
  const said = asked.stdout.trim();
  return said === version ? null : `the downloaded program says it is version ${said || "unknown"}, not ${version}`;
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

/** Removes what cannot be removed at the time: a program that runs on Windows, a killed install. */
export function sweep(root = ROOT_DIR) {
  const store = storeDir(root);
  let names;
  try {
    names = readdirSync(store);
  } catch {
    return;
  }
  for (const name of names) {
    const left = /^\.(?:tmp|old)-(\d+)/.exec(name);
    if (!left || alive(Number(left[1]))) continue;
    try {
      rmSync(path.join(store, name), { recursive: true, force: true });
    } catch {
      // Still in use: the next start tries again.
    }
  }
}

/** Removes a version. A program that runs is moved aside until a later install or start. */
function setAside(store, version) {
  const aside = path.join(store, `.old-${process.pid}-${version}`);
  renameSync(path.join(store, version), aside);
  try {
    rmSync(aside, { recursive: true, force: true });
  } catch {
    // `sweep` tries again once this process has ended.
  }
}

/** The version folders of `store`, the one installed last first. */
function versions(store) {
  return readdirSync(store, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && !entry.name.startsWith("."))
    .map((entry) => ({ name: entry.name, at: statSync(path.join(store, entry.name)).mtimeMs }))
    .sort((a, b) => b.at - a.at);
}

function lastStarted(store) {
  try {
    return readFileSync(path.join(store, STARTED), "utf8");
  } catch {
    return null;
  }
}

/** Keeps the version just installed, the one installed before it, and the one started last. */
function prune(store, version) {
  const started = lastStarted(store);
  const others = versions(store).filter(({ name }) => name !== version);
  for (const { name } of others.slice(1)) {
    if (name === started) continue;
    try {
      setAside(store, name);
    } catch {
      // A folder that cannot be moved stays.
    }
  }
}

/** True the first time for `marker`, which is left behind. */
function firstTime(store, marker) {
  const file = path.join(store, marker);
  // For a store that cannot be written to: a package that root installed.
  const id = createHash("sha256").update(store).digest("hex").slice(0, 16);
  const elsewhere = path.join(os.tmpdir(), `strada-native-${id}${marker}`);
  if (existsSync(file) || existsSync(elsewhere)) return false;
  try {
    mkdirSync(store, { recursive: true });
    writeFileSync(file, "");
  } catch {
    try {
      writeFileSync(elsewhere, "", { flag: "wx" });
    } catch {
      // Then it is said every time.
    }
  }
  return true;
}

/**
 * The proxy the environment names for `url`, read as src/common/env-proxy.ts reads it, or null.
 * Loopback is direct whatever NO_PROXY says, and a value that is no http(s) URL counts as unset.
 */
function proxyFor(url, env) {
  const value = (upper, lower) => (env[upper] ?? env[lower] ?? "").trim() || undefined;
  const proxy = (upper, lower) => {
    const named = value(upper, lower);
    if (!named) return null;
    try {
      const parsed = new URL(/^[a-z][a-z\d+.-]*:\/\//iu.test(named) ? named : `http://${named}`);
      return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed : null;
    } catch {
      return null;
    }
  };
  const secure = url.protocol === "https:";
  const http_ = proxy("HTTP_PROXY", "http_proxy");
  const chosen = secure ? (proxy("HTTPS_PROXY", "https_proxy") ?? http_) : http_;
  if (!chosen) return null;
  const host = url.hostname.toLowerCase();
  const port = Number(url.port) || (secure ? 443 : 80);
  const direct = (value("NO_PROXY", "no_proxy") ?? "")
    .split(",")
    .map((entry) => entry.trim().toLowerCase())
    .filter(Boolean)
    .map((entry) => (isIPv6(entry) ? `[${entry}]` : entry))
    .concat("localhost", "127.0.0.1", "[::1]")
    .some((entry) => {
      const pinned = /^(.+):(\d+)$/u.exec(entry);
      const name = (pinned?.[1] ?? entry).replace(/^\*?\./u, "");
      if (pinned && Number(pinned[2]) !== port) return false;
      return name === "*" || host === name || host.endsWith(`.${name}`);
    });
  return direct ? null : chosen;
}

/** A socket to the host of `url` through a CONNECT tunnel of `proxy`. */
function tunnel(proxy, url, signal) {
  const authority = `${url.hostname}:${url.port || (url.protocol === "https:" ? 443 : 80)}`;
  return new Promise((resolve, reject) => {
    const headers = { host: authority };
    if (proxy.username || proxy.password) {
      const credentials = `${decodeURIComponent(proxy.username)}:${decodeURIComponent(proxy.password)}`;
      headers["proxy-authorization"] = `Basic ${Buffer.from(credentials).toString("base64")}`;
    }
    const asked = (proxy.protocol === "https:" ? https : http).request({
      host: proxy.hostname.replace(/^\[(.*)\]$/u, "$1"),
      port: proxy.port || (proxy.protocol === "https:" ? 443 : 80),
      method: "CONNECT",
      path: authority,
      headers,
      agent: false,
      signal,
    });
    asked.once("connect", (response, socket) => {
      if (response.statusCode === 200) return resolve(socket);
      socket.destroy();
      reject(new Error(`the proxy answered HTTP ${response.statusCode}`));
    });
    asked.once("error", reject);
    asked.end();
  });
}

const REDIRECTS = [301, 302, 303, 307, 308];

/**
 * `fetch` through the proxy the environment names: Node's own follows none unless
 * NODE_USE_ENV_PROXY is set. Redirects are followed, as a release download has them.
 */
async function proxiedFetch(address, { signal }, env) {
  let url = new URL(address);
  if ((env.NODE_USE_ENV_PROXY ?? "").trim()) return fetch(url, { signal });
  for (let followed = 0; followed <= 20; followed++) {
    const proxy = proxyFor(url, env);
    if (!proxy) {
      // Hop by hop: where this one leads to may be behind the proxy.
      const response = await fetch(url, { signal, redirect: "manual" });
      const location = response.headers.get("location");
      if (!REDIRECTS.includes(response.status) || !location) return response;
      await response.body?.cancel();
      url = new URL(location, url);
      continue;
    }
    try {
      const socket = await tunnel(proxy, url, signal);
      const secure = url.protocol === "https:";
      const host = url.hostname.replace(/^\[(.*)\]$/u, "$1");
      // An address has no server name; `host` is what the certificate is checked against.
      const over = { socket, host, ...(isIP(host) ? {} : { servername: host }) };
      const response = await new Promise((resolve, reject) => {
        const asked = (secure ? https : http).request(url, {
          signal,
          // Without an agent Node takes 80, and names it in `Host`.
          defaultPort: secure ? 443 : 80,
          createConnection: () => (secure ? tls.connect(over) : socket),
        });
        asked.once("response", resolve);
        asked.once("error", reject);
        asked.end();
      });
      const { statusCode: status, headers } = response;
      if (REDIRECTS.includes(status) && headers.location) {
        socket.destroy();
        url = new URL(headers.location, url);
        continue;
      }
      const chunks = [];
      for await (const chunk of response) chunks.push(chunk);
      socket.destroy();
      return new Response(Buffer.concat(chunks), { status });
    } catch (error) {
      if (signal.aborted) throw signal.reason;
      throw new TypeError("fetch failed", { cause: error });
    }
  }
  throw new TypeError("fetch failed", { cause: new Error("redirect count exceeded") });
}

async function download(url, timeoutMs, env) {
  let response;
  try {
    response = await proxiedFetch(url, { signal: AbortSignal.timeout(timeoutMs) }, env);
    if (response.ok) return Buffer.from(await response.arrayBuffer());
  } catch (error) {
    const cause = error.cause?.code ?? error.cause?.message ?? error.name;
    throw new Error(`could not download ${url}: ${cause}`);
  }
  await response.body?.cancel();
  throw new Error(`could not download ${url}: HTTP ${response.status}`);
}

function listedChecksum(sums, name) {
  for (const line of sums.split("\n")) {
    const [hash, file] = line.trim().split(/\s+/);
    if (file?.replace(/^\*/, "") === name) return hash.toLowerCase();
  }
  return null;
}

/**
 * Puts the program of this install's version in place. Never throws: answers what happened.
 * `onStep` is called before each step; `probeProgram` says why a program is not a version.
 */
export async function installNativeBinary(options = {}) {
  const root = options.root ?? ROOT_DIR;
  const platform = options.platform ?? process.platform;
  const arch = options.arch ?? process.arch;
  const log = options.log ?? console.log;
  const onStep = options.onStep ?? (() => {});
  const probeProgram = options.probeProgram ?? probe;
  const version = packageVersion(root);
  if (!version) return { state: "no-version" };
  const store = storeDir(root);
  const key = platformKey(platform, arch, options.glibc);
  try {
    if (!key) {
      if (firstTime(store, `.unavailable-${version}`)) {
        log(`Strada: there is no native binary for ${platform}-${arch}. Strada keeps running on Node.`);
      }
      return { state: "unsupported" };
    }
    sweep(root);
    const target = path.join(store, version);
    const installed = path.join(target, programName(platform));
    const base = (options.baseUrl ?? `${RELEASES}/v${version}`).replace(/\/+$/, "");
    const name = archiveName(version, key);
    const work = path.join(store, `.tmp-${process.pid}`);
    try {
      const there = existsSync(installed);
      if (there && !probeProgram(installed, version)) {
        try {
          // A rollback came back to it: it is the one installed last.
          utimesSync(target, new Date(), new Date());
        } catch {
          // Another user's store.
        }
        return { state: "present", program: installed };
      }
      // A start runs what is there: a program that did not pass goes, also when no other comes.
      if (there) setAside(store, version);
      // Before the download, which is for nothing where this fails.
      mkdirSync(path.join(work, version), { recursive: true });
      onStep("checksums");
      const env = options.env ?? process.env;
      const sums = await download(`${base}/${checksumName(version)}`, SUMS_TIMEOUT_MS, env);
      const expected = listedChecksum(sums.toString("utf8"), name);
      if (!expected) throw new Error(`${checksumName(version)} lists no ${name}`);
      onStep("archive");
      const archive = await download(`${base}/${name}`, ARCHIVE_TIMEOUT_MS, env);
      onStep("write");
      const beside = path.join(work, name);
      writeFileSync(beside, archive);
      onStep("checksum");
      if (createHash("sha256").update(readFileSync(beside)).digest("hex") !== expected) {
        throw new Error(`checksum mismatch for ${name}`);
      }
      onStep("unpack");
      const program = path.join(work, version, programName(platform));
      writeFileSync(program, gunzipSync(readFileSync(beside)));
      chmodSync(program, 0o755);
      onStep("version");
      const refused = probeProgram(program, version);
      if (refused) throw new Error(refused);
      onStep("replace");
      // Another install that ran at the same time.
      if (existsSync(target)) setAside(store, version);
      onStep("rename");
      renameSync(path.join(work, version), target);
      onStep("prune");
      prune(store, version);
      rmSync(path.join(store, `.unavailable-${version}`), { force: true });
      log(`Strada: installed the native binary ${version} (${key}).`);
      return { state: "installed", program: installed };
    } finally {
      rmSync(work, { recursive: true, force: true });
      sweep(root);
    }
  } catch (error) {
    if (firstTime(store, `.unavailable-${version}`)) {
      log(`Strada: the native binary ${version} was not installed (${error.message}). Strada keeps running on Node.`);
    }
    return { state: "failed", reason: error.message };
  }
}

/** What a shell reports for a process killed by `signal`: 128 + its number. */
const signalExitCode = (signal) => 128 + (os.constants.signals[signal] ?? 0);

/** Runs the program as a child and stands in for it until it exits, as the launcher does. */
function standIn(program, args, env) {
  const child = spawn(program, args, { stdio: "inherit", env });
  // Node's app moves to its config root and is then listed once, by its lock. The one that only
  // waits leaves this folder, or `status` lists it as a second runtime of the install.
  process.chdir(path.parse(process.cwd()).root);
  // SIGINT and SIGHUP reach the whole foreground process group, the child included.
  const wait = () => {};
  const handlers = [["SIGTERM", () => child.kill("SIGTERM")], ["SIGINT", wait], ["SIGHUP", wait]];
  for (const [signal, handler] of handlers) process.on(signal, handler);
  child.on("error", (error) => {
    if (child.pid !== undefined) return;
    console.error(`Could not start Strada: ${error.message}`);
    process.exit(1);
  });
  child.on("exit", (code, signal) => {
    for (const [name, handler] of handlers) process.off(name, handler);
    if (!signal) process.exit(code ?? 1);
    setTimeout(() => process.exit(signalExitCode(signal)), 1_000);
    try {
      process.kill(process.pid, signal);
    } catch {
      process.exit(signalExitCode(signal));
    }
  });
}

/**
 * Hands this run to the native program when STRADA_ENGINE is "rust" and the program of this
 * version is there. Answers whether it did; when not, the caller goes on with Node.
 *
 * A start fetches only when no install ever tried: npm 12 and `--ignore-scripts` run no
 * install script of a package.
 */
export async function handOff(args, extraEnv = {}, options = {}) {
  const env = options.env ?? process.env;
  const root = options.root ?? ROOT_DIR;
  const platform = options.platform ?? process.platform;
  if (env.STRADA_ENGINE !== "rust") return false;
  sweep(root);
  const version = packageVersion(root) ?? "unknown";
  const store = storeDir(root);
  // The Rust engine's root commands are built for Unix only.
  if (platform === "win32") {
    if (firstTime(store, `.said-${version}`)) {
      console.error("Strada: the Rust engine is not available on Windows yet. Strada keeps running on Node.");
    }
    return false;
  }
  let program = installedBinary(root, platform);
  if (!program) {
    if (!existsSync(path.join(store, `.unavailable-${version}`))) {
      const fetched = await installNativeBinary({ ...options, root, platform, log: (line) => console.error(line) });
      program = fetched.program ?? null;
      if (!program) firstTime(store, `.said-${version}`);
    } else if (firstTime(store, `.said-${version}`)) {
      console.error(`Strada: there is no native binary ${version} in this install. Strada keeps running on Node.`);
    }
    if (!program) return false;
  }
  try {
    if (lastStarted(store) !== version) writeFileSync(path.join(store, STARTED), version);
  } catch {
    // Another user's store.
  }
  // The entry and the root are this caller's to say, not inherited from the program that started
  // it. The program cannot tell the root where `node_modules` is a link.
  standIn(program, args, {
    STRADA_NODE_PATH: process.execPath, ...env, STRADA_NATIVE_ENTRY: undefined, STRADA_NATIVE_ROOT: root, ...extraEnv,
  });
  return true;
}

function isDirectExecution() {
  if (!process.argv[1]) return false;
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isDirectExecution()) {
  const [command, ...rest] = process.argv.slice(2);
  if (command === "install") {
    const at = rest.indexOf("--base-url");
    await installNativeBinary(at === -1 ? {} : { baseUrl: rest[at + 1] });
  } else {
    console.error("usage: node scripts/native-binary.mjs install [--base-url <url>]");
    process.exitCode = 2;
  }
}
