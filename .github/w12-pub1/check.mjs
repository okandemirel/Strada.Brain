// Temporary (W12-PUB1). Installs the packed package globally from a local registry, with the
// programs served from a local file server, and runs it with both engines.
//   node check.mjs <dir with tarballs/ and releases/> <platform>
import { createHash } from "node:crypto";
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [assets, platform] = process.argv.slice(2).map((a, i) => (i === 0 ? path.resolve(a) : a));
const windows = process.platform === "win32";
const OLD = process.env.W12_OLD, NEW = process.env.W12_NEW, BROKEN = process.env.W12_BROKEN;
const base = mkdtempSync(path.join(process.env.RUNNER_TEMP ?? os.tmpdir(), "w12-"));
const failures = [];
const check = (ok, what, detail = "") => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) { failures.push(what); if (detail) console.log(String(detail).slice(-4000)); }
};

// ---- the registry and the file server
const manifests = {};
for (const version of [OLD, NEW, BROKEN]) {
  const file = path.join(assets, "tarballs", `strada-brain-${version}.tgz`);
  const text = spawnSync("tar", ["-xzOf", path.basename(file), "package/package.json"], { cwd: path.dirname(file), encoding: "utf8", maxBuffer: 1 << 24 }).stdout;
  const bytes = readFileSync(file);
  manifests[version] = { ...JSON.parse(text), _hasShrinkwrap: true, hasInstallScript: true,
    dist: { integrity: `sha512-${createHash("sha512").update(bytes).digest("base64")}` }, file };
}
let listed = [OLD];
const asked = [];
const server = createServer((req, res) => {
  const url = decodeURIComponent(req.url.split("?")[0]);
  const origin = `http://127.0.0.1:${server.address().port}`;
  if (url === "/strada-brain") {
    const versions = Object.fromEntries(listed.map((v) => {
      const { file, dist, ...rest } = manifests[v];
      return [v, { ...rest, _id: `strada-brain@${v}`, dist: { ...dist, tarball: `${origin}/strada-brain/-/strada-brain-${v}.tgz` } }];
    }));
    res.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
    return res.end(JSON.stringify({ name: "strada-brain", "dist-tags": { latest: listed.at(-1) }, versions, time: {} }));
  }
  const tarball = /^\/strada-brain\/-\/strada-brain-(.+)\.tgz$/.exec(url);
  const release = /^\/releases\/(v[^/]+)\/([^/]+)$/.exec(url);
  const file = tarball ? manifests[tarball[1]]?.file : release ? path.join(assets, "releases", release[1], release[2]) : null;
  if (release) asked.push(url);
  if (file || release) {
    if (!file || !existsSync(file)) { res.writeHead(404); return res.end(); }
    res.writeHead(200);
    return res.end(readFileSync(file));
  }
  res.writeHead(307, { location: `https://registry.npmjs.org${req.url}` });
  res.end();
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

// A port nothing listens on.
const closed = createServer();
await new Promise((r) => closed.listen(0, "127.0.0.1", r));
const deadPort = closed.address().port;
await new Promise((r) => closed.close(r));

// native-binary.mjs names the GitHub release; only the request is sent elsewhere.
const preload = path.join(base, "redirect.mjs");
writeFileSync(preload, `const real = globalThis.fetch;
const from = "https://github.com/okandemirel/Strada.Brain/releases/download";
globalThis.fetch = (url, options) => real(String(url).startsWith(from) ? process.env.W12_FILES + String(url).slice(from.length) : url, options);
`);

// ---- one world per engine
function world(name) {
  const dir = path.join(base, name);
  const home = path.join(dir, "home"), prefix = path.join(dir, "prefix");
  for (const d of [home, prefix, path.join(dir, "cwd")]) mkdirSync(d, { recursive: true });
  writeFileSync(path.join(dir, "npmrc"), "");
  const env = { ...process.env, HOME: home, USERPROFILE: home,
    npm_config_prefix: prefix, npm_config_registry: origin, npm_config_userconfig: path.join(dir, "npmrc"),
    npm_config_cache: path.join(base, "npm-cache"), npm_config_audit: "false", npm_config_fund: "false",
    npm_config_update_notifier: "false", npm_config_prefer_online: "true",
    NODE_OPTIONS: `--import=${pathToFileURL(preload).href}`, W12_FILES: `${origin}/releases` };
  for (const key of Object.keys(env)) if (/^(STRADA_|GITHUB_TOKEN|GH_TOKEN)/.test(key)) delete env[key];
  const root = windows ? path.join(prefix, "node_modules", "strada-brain") : path.join(prefix, "lib", "node_modules", "strada-brain");
  const shim = windows ? path.join(prefix, "strada.cmd") : path.join(prefix, "bin", "strada");
  return { name, dir, home, prefix, env, root, shim, cwd: path.join(dir, "cwd") };
}

function run(command, args, { env, cwd, timeout = 900_000 }) {
  return new Promise((resolve) => {
    const child = spawn(command, args, { env, cwd, shell: windows && /\.cmd$|^npm$/.test(command), stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "", stderr = "";
    child.stdout.on("data", (d) => (stdout += d));
    child.stderr.on("data", (d) => (stderr += d));
    // A program started by the command keeps the pipes open after the command is killed.
    const timer = setTimeout(() => { child.kill("SIGKILL"); child.stdout.destroy(); child.stderr.destroy(); }, timeout);
    child.on("error", (e) => (stderr += e.message));
    child.on("close", (status, signal) => { clearTimeout(timer); resolve({ status, signal, stdout, stderr }); });
  });
}
const both = (r) => `${r.stdout}\n${r.stderr}\n(status ${r.status} ${r.signal ?? ""})`;
const strada = (w, engine, args, extra = {}) =>
  run(w.shim, args, { env: { ...w.env, ...(engine === "rust" ? { STRADA_ENGINE: "rust" } : {}), ...extra }, cwd: w.cwd });
const install = (w, version, flags = [], extra = {}) =>
  run("npm", ["install", "-g", "--foreground-scripts", ...flags, `strada-brain@${version}`], { env: { ...w.env, ...extra }, cwd: w.cwd });
const store = (w) => path.join(w.root, "node_modules", ".strada-native");
const programs = (w) => existsSync(store(w)) ? readdirSync(store(w)).sort() : [];
const program = (w, v) => path.join(store(w), v, windows ? "strada.exe" : "strada");
const installedVersion = (w) => JSON.parse(readFileSync(path.join(w.root, "package.json"), "utf8")).version;
const clean = (w, text) => text.split(w.dir).join("<world>").split(w.dir.replace(/\\/g, "/")).join("<world>");

/** Every file of `name` under the world, by its path. */
function filesNamed(dir, name, found = {}) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory() && entry.name !== "node_modules") filesNamed(file, name, found);
    else if (entry.name === name) found[file] = readFileSync(file, "utf8");
  }
  return found;
}
// The config root is the home or the installed package, which the search of the world does not enter.
const envFiles = (w) => ({ ...filesNamed(w.dir, ".env"), ...filesNamed(w.root, ".env") });

/** The same command on both engines; with `prove`, the native one cannot fall back to Node. */
async function compare(w, args, prove = true) {
  const readEnv = () => envFiles(w);
  const before = readEnv();
  const node = await strada(w, "node", args);
  const wrote = readEnv();
  for (const file of Object.keys(wrote)) if (!(file in before)) rmSync(file);
  for (const [file, text] of Object.entries(before)) writeFileSync(file, text);
  const dist = path.join(w.root, "dist", "index.js");
  const kept = readFileSync(dist);
  if (prove && !windows) writeFileSync(dist, "process.exit(97)\n");
  const rust = await strada(w, "rust", args);
  writeFileSync(dist, kept);
  if (args[1] === "set") {
    const files = JSON.stringify(wrote);
    check(files === JSON.stringify(readEnv()) && (rust.status !== 0 || files !== "{}"), `both engines write the same .env: ${args.join(" ")}`, `${files}\n${JSON.stringify(readEnv())}`);
  }
  const what = `both engines agree: ${args.join(" ")} (status ${node.status})`;
  const same = node.status === rust.status && clean(w, node.stdout) === clean(w, rust.stdout)
    && (windows || clean(w, node.stderr) === clean(w, rust.stderr));
  check(same, what, `--- node\n${both(node)}\n--- rust\n${both(rust)}`);
  return { node, rust };
}

// ---- first start: /health, then SIGTERM
async function firstStart(w, engine, port) {
  const ollama = createServer((req, res) => { res.writeHead(req.url === "/api/tags" ? 200 : 404); res.end(JSON.stringify({ models: [] })); });
  await new Promise((r) => ollama.listen(0, "127.0.0.1", r));
  const unity = path.join(w.dir, "UnityProject");
  for (const d of ["Assets", "ProjectSettings"]) mkdirSync(path.join(unity, d), { recursive: true });
  writeFileSync(path.join(unity, "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.0f1\n");
  const env = { ...w.env, STRADA_HOME: path.join(w.home, ".strada"), MEMORY_DB_PATH: path.join(w.home, ".strada", "memory"),
    UNITY_PROJECT_PATH: unity, PROVIDER_CHAIN: "ollama", OLLAMA_BASE_URL: `http://127.0.0.1:${ollama.address().port}`,
    WEB_CHANNEL_PORT: String(port), DASHBOARD_PORT: String(port + 1), AUTO_UPDATE_ENABLED: "false", STRADA_AUTO_UPDATE: "false",
    NODE_ENV: "production", CI: "1", ...(engine === "rust" ? { STRADA_ENGINE: "rust" } : {}) };
  rmSync(path.join(store(w), ".started"), { force: true });
  const child = spawn(process.execPath, [path.join(w.root, "bin", "dist", "index.js"), "start", "--channel", "web"], { env, cwd: w.cwd, stdio: ["ignore", "pipe", "pipe"] });
  let output = "", exited = null;
  child.stdout.on("data", (d) => (output += d));
  child.stderr.on("data", (d) => (output += d));
  child.on("exit", (code, signal) => (exited = { code, signal }));
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  let healthy = false;
  for (const end = Date.now() + 240_000; Date.now() < end && !exited && !healthy; await sleep(1000)) {
    try { healthy = (await (await fetch(`http://127.0.0.1:${port}/health`, { signal: AbortSignal.timeout(2000) })).json()).status === "ok"; } catch {}
  }
  check(healthy, `${engine}: first start answers /health`, output);
  if (engine === "rust" && !windows) check(existsSync(path.join(store(w), ".started")), "rust: the start was handed to the program", output);
  if (windows) spawnSync("taskkill", ["/F", "/T", "/PID", String(child.pid)]);
  else {
    child.kill("SIGTERM");
    for (const end = Date.now() + 60_000; Date.now() < end && !exited;) await sleep(250);
    check(exited?.code === 0, `${engine}: first start ends with 0 on SIGTERM`, `${JSON.stringify(exited)}\n${output}`);
    if (!exited) child.kill("SIGKILL");
  }
  ollama.close();
}

// The updater's records, wherever under the world the config root puts them.
const history = (w) => Object.values({ ...filesNamed(w.dir, "auto-update.json"), ...filesNamed(w.root, "auto-update.json") })
  .join("\n").replace(/"at":\s*\d+/g, '"at":0');

if (windows) console.log("Windows: STRADA_ENGINE=rust runs Node there (scripts/native-binary.mjs), so of strada.exe only the build and its version answer are checked; not run either: the exit code on SIGTERM (no such signal), a rollback by a failed health check (no update applies)");
console.log(`node ${process.version}, npm ${(await run("npm", ["-v"], { env: process.env })).stdout.trim()}, ${platform}`);
const outcomes = {};
let port = 3940;
for (const engine of ["node", "rust"]) {
  console.log(`\n=== engine ${engine}`);
  const w = world(engine);
  listed = [OLD];
  const first = await install(w, OLD);
  check(first.status === 0, `${engine}: global install of ${OLD}`, both(first));
  console.log(both(first).split("\n").filter((l) => /Strada|warn/i.test(l)).join("\n"));
  check(existsSync(program(w, OLD)), `${engine}: the install fetched the program`, both(first));
  if (!windows) check((statSync(program(w, OLD)).mode & 0o111) === 0o111, `${engine}: the program is executable`);
  const tree = await run(process.execPath, ["scripts/release/verify-installed-shrinkwrap.mjs", w.root], { env: process.env });
  check(tree.status === 0, `${engine}: the installed tree is the shrinkwrap's`, both(tree));
  const other = await run(path.join(path.dirname(w.shim), path.basename(w.shim).replace("strada", "strada-brain")), ["--version"], { env: { ...w.env, ...(engine === "rust" ? { STRADA_ENGINE: "rust" } : {}) }, cwd: w.cwd });
  check(other.stdout.trim() === OLD, `${engine}: the strada-brain command`, both(other));
  const version = await strada(w, engine, ["--version"]);
  check(version.stdout.trim() === OLD, `${engine}: --version says ${OLD}`, both(version));
  await firstStart(w, engine, (port += 10));

  if (engine === "rust") {
    const presets = await compare(w, ["preset", "list", "--json"]);
    const names = JSON.parse(presets.node.stdout).map((p) => p.name);
    for (const args of [["--version"], ["--help"], ["preset"], ["preset", "list"], ["preset", "show", names[0]], ["preset", "show", names[0], "--json"],
      ["preset", "show", "nope"], ["preset", "models"], ["preset", "set", names[0]], ["preset", "set", "nope"]]) await compare(w, args);
    await compare(w, ["version-info"]);
  }

  listed = [OLD, NEW];
  const available = await strada(w, engine, ["update", "--check"]);
  check(available.status === 0 && available.stdout.includes(NEW), `${engine}: update --check sees ${NEW}`, both(available));
  if (windows) {
    // The original asks `npm.cmd` for the global root without a shell, which gets no answer, so it
    // takes this install for a local one and applies nothing. Both engines here are Node.
    const refused = await strada(w, engine, ["update"]);
    console.log(clean(w, both(refused)).slice(-2000));
    check(refused.status === 1 && /Cannot update: no package\.json owns/.test(refused.stdout) && installedVersion(w) === OLD,
      `${engine}: on Windows strada update applies nothing and says why`, both(refused));
    const upgraded = await install(w, NEW);
    check(upgraded.status === 0 && installedVersion(w) === NEW && existsSync(program(w, NEW)), `${engine}: npm install -g of ${NEW} (update through npm)`, both(upgraded));
    check(existsSync(program(w, OLD)), `${engine}: the program of ${OLD} is kept`, programs(w));
    outcomes[engine] = { check: clean(w, available.stdout) };
  } else {
    rmSync(path.join(store(w), ".started"), { force: true });
    const updated = await strada(w, engine, ["update"]);
    if (engine === "rust") check(existsSync(path.join(store(w), ".started")), "rust: the update was handed to the program", both(updated));
    console.log(clean(w, both(updated)).slice(-3000));
    check(updated.status === 0 && installedVersion(w) === NEW, `${engine}: strada update to ${NEW}`, both(updated));
    check(existsSync(program(w, NEW)), `${engine}: the program of ${NEW} is there`, programs(w));
    check(existsSync(program(w, OLD)), `${engine}: the program of ${OLD} is kept`, programs(w));

    listed = [OLD, NEW, BROKEN];
    rmSync(path.join(store(w), ".started"), { force: true });
    const back = await strada(w, engine, ["update"]);
    if (engine === "rust") check(existsSync(path.join(store(w), ".started")), "rust: the failing update was handed to the program", both(back));
    console.log(clean(w, both(back)).slice(-3000));
    check(back.status === 1 && installedVersion(w) === NEW, `${engine}: a failed health check rolls back to ${NEW}`, both(back));
    check(existsSync(program(w, NEW)), `${engine}: after the rollback the program of ${NEW} is there`, programs(w));
    const after = await strada(w, engine, ["--version"]);
    check(after.stdout.trim() === NEW, `${engine}: after the rollback --version says ${NEW}`, both(after));
    outcomes[engine] = { check: clean(w, available.stdout), update: clean(w, updated.stdout), back: clean(w, back.stdout), history: history(w) };
    check(outcomes[engine].history.length > 0, `${engine}: the update left a history`);
    console.log(outcomes[engine].history);
  }

  listed = [OLD, NEW];
  const down = await install(w, OLD);
  check(down.status === 0 && installedVersion(w) === OLD && existsSync(program(w, OLD)), `${engine}: npm install -g of ${OLD} again (manual rollback)`, both(down));
  const old = await strada(w, engine, ["--version"]);
  check(old.stdout.trim() === OLD, `${engine}: after it --version says ${OLD}`, both(old));
}
for (const key of Object.keys(outcomes.node)) {
  check(outcomes.node[key] === outcomes.rust[key], `both engines: the same ${key} of update`, JSON.stringify([outcomes.node[key], outcomes.rust[key]]));
}

console.log("\n=== no network for the program");
{
  const w = world("offline");
  listed = [OLD];
  const down = { W12_FILES: `http://127.0.0.1:${deadPort}/releases` };
  const first = await install(w, OLD, [], down);
  check(first.status === 0, "install succeeds", both(first));
  check(new RegExp(`Strada: the native binary ${OLD.replace(/\./g, "\\.")} was not installed \\(could not download https://github\\.com/.*\\). Strada keeps running on Node\\.`).test(both(first)), "it says so", both(first));
  console.log(both(first).split("\n").filter((l) => /Strada/.test(l)).join("\n"));
  check(!existsSync(program(w, OLD)) && existsSync(path.join(store(w), `.unavailable-${OLD}`)), "no program, the marker is there", programs(w));
  const one = await strada(w, "rust", ["--version"], down);
  const two = await strada(w, "rust", ["--version"], down);
  console.log(both(one));
  check(one.stdout.trim() === OLD && one.status === 0, "it runs on Node", both(one));
  check(/keeps running on Node|not available on Windows/.test(one.stderr) && two.stderr.trim() === "", "said once", both(one) + both(two));
}

console.log("\n=== no install scripts: the first start fetches");
{
  const w = world("noscripts");
  listed = [OLD];
  const first = await install(w, OLD, ["--ignore-scripts"]);
  check(first.status === 0 && !existsSync(program(w, OLD)), "installed without a program", both(first));
  const one = await strada(w, "rust", ["--version"]);
  console.log(both(one));
  check(one.stdout.trim() === OLD && (windows || existsSync(program(w, OLD))), "the first start fetched it (Windows: runs Node)", both(one));
}

console.log("\nrequests for releases:", [...new Set(asked)].join(" "));
server.close();
rmSync(base, { recursive: true, force: true, maxRetries: 5 });
console.log(failures.length ? `\n${failures.length} FAILED:\n${failures.join("\n")}` : "\nall passed");
process.exit(failures.length ? 1 : 0);
