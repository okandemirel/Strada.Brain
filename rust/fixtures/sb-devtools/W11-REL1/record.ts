// Records the original release tools: node rust/crates/sb-replay/node/record.mjs
//   rust/fixtures/sb-devtools/W11-REL1/record.ts rust/fixtures/sb-devtools/W11-REL1/cases.json
import { spawn } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { maskDir } from "../../../crates/sb-replay/node/recorder.mjs";
import { standIn } from "../../../crates/sb-replay/node/standin.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../../../..");
const worlds = path.join(here, "worlds");
const out = process.env.SB_REPLAY_OUT!;

/* --- worlds ----------------------------------------------------------------- */

/** What every world holds: a path in it, and the file of worlds/ put there. */
const BASE: Record<string, string> = {
  "dist/index.js": "daemon.mjs",
  "scripts/backup.sh": "backup.sh",
  "scripts/restore.mjs": "restore.mjs",
  "bin/npm": "npm",
  "bin/strada": "strada",
};

interface Recipe {
  mode?: string;
  files?: Record<string, string>;
  remove?: string[];
}

const PACKAGE = `${JSON.stringify({ name: "strada-brain", version: "1.2.3", type: "module", bin: { strada: "./dist/index.js" } }, null, 2)}\n`;

function put(root: string, rel: string, text: string) {
  mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
  writeFileSync(path.join(root, rel), text);
}

/** A program of the world: a mode bit, and on Windows a stand-in `.exe` that runs the script. */
function program(root: string, rel: string) {
  if (process.platform !== "win32") return chmodSync(path.join(root, rel), 0o755);
  const body = readFileSync(path.join(root, rel), "utf8").replace(/^#!\/bin\/sh\n/, "");
  standIn(path.join(root, path.dirname(rel)), path.basename(rel), body);
}

/** The world's programs first, then what `/usr/bin` and `/bin` hold: Git's tools on Windows. */
function searchPath(root: string): string {
  const node = path.dirname(process.execPath);
  if (process.platform !== "win32") return `${root}/bin:${node}:/usr/bin:/bin`;
  return [path.join(root, "bin"), node, path.join(process.env["SystemRoot"] ?? "", "System32")].join(";");
}

function makeWorld(recipe: Recipe): string {
  const root = realpathSync(mkdtempSync(path.join(os.tmpdir(), "rel1-")));
  put(root, "package.json", PACKAGE);
  put(root, "dist/channels/web/static/index.html", "<html></html>\n");
  for (const dir of ["tmp", "home"]) mkdirSync(path.join(root, dir));
  // `backup.sh` is run by `bash`, which Windows finds in the world alone.
  if (process.platform === "win32") {
    mkdirSync(path.join(root, "bin"), { recursive: true });
    standIn(path.join(root, "bin"), "bash", 'exec /usr/bin/bash "$@"\n');
  }
  for (const [rel, source] of Object.entries(BASE)) {
    put(root, rel, readFileSync(path.join(worlds, source), "utf8").replace("__MODE__", recipe.mode ?? "ok"));
    if (rel.startsWith("bin/")) program(root, rel);
  }
  for (const [rel, text] of Object.entries(recipe.files ?? {})) {
    put(root, rel, text.startsWith("@") ? readFileSync(path.join(worlds, text.slice(1)), "utf8") : text);
    if (rel.startsWith("bin/")) program(root, rel);
  }
  for (const rel of recipe.remove ?? []) rmSync(path.join(root, rel), { recursive: true, force: true });
  // Only the original reads these.
  for (const script of ["ci/release-acceptance.mjs", "ci/boot-smoke.mjs", "audit-env-coverage.mjs", "release/cli-release-smoke.mjs", "release/mock-kimi-hook.mjs"]) {
    mkdirSync(path.dirname(path.join(root, "scripts", script)), { recursive: true });
    copyFileSync(path.join(repo, "scripts", script), path.join(root, "scripts", script));
  }
  symlinkSync(path.join(repo, "node_modules"), path.join(root, "node_modules"), "dir");
  return root;
}

function mask(text: string, root: string): string {
  // Every spelling Windows gives the world's folder, and `/` below it, as `tests/common` has it.
  const rooted = maskDir(text, root, "<ROOT>");
  const below = process.platform === "win32" ? rooted.replace(/<ROOT>[A-Za-z0-9._\\-]*/g, (path) => path.replace(/\\+/g, "/")) : rooted;
  return below
    .replace(/(strada-(?:acceptance|boot-smoke|release-smoke|previous-release)-)[A-Za-z0-9]{6}/g, "$1XXXXXX")
    .replace(/\d+\.\d s\b/g, "N s");
}

function run(root: string, args: string[], env: Record<string, string>): Promise<{ code: number | null; out: string; err: string }> {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, args, {
      cwd: root,
      env: { PATH: searchPath(root), HOME: `${root}/home`, TMPDIR: `${root}/tmp`, ...(process.platform === "win32" ? { USERPROFILE: `${root}/home`, TEMP: `${root}/tmp`, TMP: `${root}/tmp`, SystemRoot: process.env["SystemRoot"] } : {}), ...env },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (c) => { stdout += c; });
    child.stderr.on("data", (c) => { stderr += c; });
    child.on("close", (code) => resolve({ code, out: stdout, err: stderr }));
  });
}

const left = (root: string) => readdirSync(path.join(root, "tmp")).filter((n) => n.startsWith("strada-")).map((n) => n.replace(/[A-Za-z0-9]{6}$/, "XXXXXX")).sort();

/* --- the env audit ----------------------------------------------------------- */

const AUDIT: Array<{ name: string; files: Record<string, string>; args?: string[] }> = [
  { name: "drift", files: { "t/src/a.ts": 'export const x = process.env["NEW_KNOB"];\n', "t/.env.example": "# STALE_KNOB=\n", "t/Dockerfile": "FROM node:22-alpine AS production\nENV UNREAD_PORT=1\n" } },
  { name: "clean", files: { "t/src/a.ts": "const a = env.KNOB; const B_ENV = 'OTHER'; const C_VAR=\"THIRD\"; activeEnv[`FOURTH`]; process.env.HOME;\n", "t/.env.example": "KNOB=1\r\n  ## OTHER=\r\nTHIRD=\r\n# FOURTH=x\r\n" } },
  { name: "test-files-are-not-read", files: { "t/src/a.test.ts": "env.A1", "t/src/a.d.ts": "env.A2", "t/src/tests/b.ts": "env.A3", "t/src/__tests__/b.ts": "env.A4", "t/src/test-support/b.ts": "env.A5", "t/src/node_modules/b.ts": "env.A6", "t/src/x.js": "env.A7", "t/src/deep/er/b.ts": "env.A8", "t/.env.example": "" } },
  { name: "families", files: { "t/src/a.ts": "env[`${p.toUpperCase()}_MODEL`]; env.X_KEY", "t/.env.example": "ABC_MODEL=\nQ9_MODEL=\n_MODEL=\nOTHER_MODELS=\nX_KEY=\n" } },
  { name: "family-without-evidence", files: { "t/src/a.ts": "env.X_KEY", "t/.env.example": "ABC_MODEL=\nX_KEY=\n" } },
  { name: "deploy-forms", files: { "t/src/a.ts": "env.READ", "t/.env.example": "READ=\n", "t/Dockerfile": "ENV A_ONE=1 A_TWO=\"2\" \\\n    A_THREE=3 # B_HIDDEN=4\nenv LEGACY value here\nENV\n  ENV READ=1\nRUN echo ENV NOPE=1\nENV NPM_CONFIG_X=1 GF_Y=2 NGINX_Z=3 HOME=/x\n", "t/docker/Dockerfile.hardened": "ENV A_ONE=2\n", "t/docker-compose.yml": "services:\n  x:\n    environment:\n      - C_ONE=1\n      - lower=2\n      -  C_TWO=\n      - A_ONE=${A_ONE}\n", "t/docker-compose.dev.yml": "- NOT_INDENTED=1\n    - C_ONE=2\n", "t/docker/docker-compose.security.yml": "  - D_ONE=1\r\n" } },
  { name: "odd-text", files: { "t/src/a.ts": "xenv . NO; myEnv [ \"SPACED\" ]; ENV.NO; env.lower; env.Mixed; env.UP1_x; env['QUOTED']; const _ENV = 'NO2'; const A_ENVX = 'NO3';", "t/.env.example": "\uFEFFQUOTED=\n#SPACED=\nlower=\n  # \tTABBED=\nSPACED=again\n" } },
  { name: "no-example", files: { "t/src/a.ts": "env.A" } },
  { name: "no-sources", files: { "t/.env.example": "A=\n" } },
  { name: "root-without-a-value", files: { "src/a.ts": "env.HERE", ".env.example": "" }, args: ["--root"] },
  { name: "deploy-sets-what-only-rust-reads", files: { "t/src/a.ts": "env.READ", "t/.env.example": "READ=\n", "t/Dockerfile": "ENV TZ=UTC PWD=/x\n" } },
  { name: "carriage-return-at-the-end", files: { "t/src/a.ts": "env.READ", "t/.env.example": "READ=\r", "t/Dockerfile": "ENV KEPT=1\r\nENV LAST=1 # NOTE=2\r" } },
  { name: "example-is-a-directory", files: { "t/src/a.ts": "env.READ", "t/.env.example/x": "" } },
];

async function audits() {
  const cases = [];
  for (const { name, files, args = ["--root", "t"] } of AUDIT) {
    const root = makeWorld({ files });
    const result = await run(root, [path.join(root, "scripts/audit-env-coverage.mjs"), ...args], {});
    cases.push({ kind: "audit", name, world: { files }, args, code: result.code, out: mask(result.out, root), error: errorLine(result.err, root) });
    rmSync(root, { recursive: true, force: true });
  }
  return cases;
}

/** The message of an uncaught error, as far as its first line. */
function errorLine(stderr: string, root: string): string | null {
  const line = /^(?:\w*Error)(?: \[\w+\])?: (.*)$/m.exec(stderr)?.[1];
  return line === undefined ? null : mask(line, root);
}

/* --- the pure halves of the acceptance runner -------------------------------- */

async function pure() {
  const m = await import(pathToFileURL(path.join(repo, "scripts/ci/release-acceptance.mjs")).href);
  const cases: unknown[] = [];
  const argvs: string[][] = [
    [], ["--keep"], ["--only", "restore,upgrade", "--json", "out/report.json", "--keep", "--port", "4100"],
    ["--only=clean-install"], ["--only", " restore , ,upgrade "], ["--only="], ["--only", "nope"], ["--only", "restore,nope"],
    ["--json"], ["--json", "--keep"], ["--json=--keep"], ["--json", "/abs/x.json"], ["--json=a=b"], ["--port", "-5"], ["--port="],
    ["--port", "0x10"], ["--port", " 12 "], ["--port", "1e3"], ["--port", "abc"], ["--port", "Infinity"], ["--boot-timeout-s", "7.5"],
    ["--previous-release", "../x"], ["--previous-release="], ["extra"], ["-x"], ["--not-a-flag"], ["--not-a-flag=1"], ["--keep=1"], ["--=5"], ["--"], ["--", "v"],
    ["--only", "upgrade", "--only", "restore"],
  ];
  for (const argv of argvs) {
    let flags = null;
    let error = null;
    try { flags = m.parseAcceptanceArgs(argv); } catch (e: any) { error = e.message; }
    if (flags) {
      for (const key of ["bootTimeoutS", "port"]) flags[key] = String(flags[key]);
      for (const key of ["json", "previousRelease"]) if (flags[key]) flags[key] = flags[key].replace(process.cwd(), "<CWD>").replace(path.dirname(process.cwd()), "<PARENT>");
    }
    cases.push({ kind: "args", name: JSON.stringify(argv), argv, flags, error });
  }
  const versions = ["4.2.922", "4.3.0", "5.0.0", "0.0.1", "0.1.0", "1.0.0", "0.0.0", "1.2", "v1.2.3", "01.002.0003", "1.2.3-rc.1", "1.2.3junk", "", "1.2.99999999999999999999999", "99999999999999999999999.0.0", "١.2.3"];
  for (const version of versions) {
    let value = null;
    let error = null;
    try { value = m.previousVersion(version); } catch (e: any) { error = e.message; }
    cases.push({ kind: "previous-version", name: version, version, value, error });
    for (const other of ["4.2.921", "1.2.3", "0.0.0"]) cases.push({ kind: "compare", name: `${version} ${other}`, a: version, b: other, value: m.compareVersions(version, other) });
  }
  let seed = Number(process.env.SB_SEED ?? 11);
  const next = (n: number) => { seed = (seed * 48271) % 2147483647; return seed % n; };
  const ids = ["clean-install", "upgrade", "restore", "registry-install", "docker-image", "ü", "a-very-long-scenario-identifier"];
  for (let i = 0; i < 60; i += 1) {
    const results = Array.from({ length: 1 + next(5) }, () => {
      const id = ids[next(ids.length)];
      const runnableHere = next(3) > 0;
      const reason = [undefined, "", "why it was"][next(3)];
      const steps = next(3) === 0 ? undefined : Array.from({ length: next(3) }, (_, k) => {
        const detail = [undefined, "", "some detail"][next(3)];
        return { name: `step ${k}`, state: ["ok", "failed", "not-measured"][next(3)], ...(detail === undefined ? {} : { detail }) };
      });
      return { id, title: `title of ${id}`, runnableHere, state: ["proven", "failed", "not-run"][next(3)], scope: "scope text", whyNot: "why not", ...(reason === undefined ? {} : { reason }), ...(steps ? { steps } : {}) };
    });
    cases.push({ kind: "report", name: `report ${i}`, results, summary: m.summarizeAcceptance(results), code: m.exitCodeForAcceptance(results), text: m.formatAcceptanceReport(results) });
  }
  cases.push({ kind: "scenarios", name: "the table", value: m.ACCEPTANCE_SCENARIOS });
  return cases;
}

/* --- the boot smoke ---------------------------------------------------------- */

interface Boot { name: string; recipe?: Recipe; env?: Record<string, string>; entry?: string | null; busy?: boolean }

const BOOTS: Boot[] = [
  { name: "healthy" },
  { name: "default-entry", entry: null },
  { name: "default-entry-without-dist", entry: null, recipe: { remove: ["dist/index.js"] } },
  { name: "missing-entry", entry: "<ROOT>/nowhere.js" },
  { name: "empty-entry", entry: "" },
  { name: "bare-health", recipe: { mode: "bare-health" } },
  { name: "odd-health", recipe: { mode: "odd-health" } },
  { name: "exit-early", recipe: { mode: "exit-early" } },
  { name: "kill-early", recipe: { mode: "kill-early" } },
  { name: "long-output", recipe: { mode: "long-output" } },
  { name: "not-ok", recipe: { mode: "not-ok" }, env: { BOOT_SMOKE_TIMEOUT_S: "2" } },
  { name: "health-500", recipe: { mode: "health-500" }, env: { BOOT_SMOKE_TIMEOUT_S: "2" } },
  { name: "not-json", recipe: { mode: "not-json" }, env: { BOOT_SMOKE_TIMEOUT_S: "1.5" } },
  { name: "no-time", env: { BOOT_SMOKE_TIMEOUT_S: "" } },
  { name: "timeout-not-a-number", env: { BOOT_SMOKE_TIMEOUT_S: "soon" } },
  { name: "dies-of-signal", recipe: { mode: "dies-of-signal" } },
  { name: "bad-exit", recipe: { mode: "bad-exit" } },
  { name: "ignores-sigterm", recipe: { mode: "ignores-sigterm" } },
  { name: "port-busy", busy: true },
  { name: "home-kept", env: { BOOT_SMOKE_HOME: "<ROOT>/kept-home", BOOT_SMOKE_INSTALL_ROOT: "<ROOT>/kept-install" } },
  { name: "entry-is-a-directory", entry: "<ROOT>/dist" },
  { name: "entry-without-extension", entry: "<ROOT>/plain", recipe: { files: { plain: "process.exit(process.argv.length);\n" } } },
  { name: "cpu-limit-signal", recipe: { files: { "dist/index.js": 'process.kill(process.pid, "SIGXCPU"); setInterval(() => {}, 1000);\n' } } },
  {
    name: "what-the-child-is-given",
    env: { STRADA_NODE_PATH: process.execPath, EXTRA: "1" },
    recipe: { files: { "dist/index.js": 'const { statSync } = await import("node:fs");\nconsole.log(Object.keys(process.env).filter((k) => !k.startsWith("__CF")).sort().join(" "), (statSync("..").mode & 0o777).toString(8));\nprocess.exit(2);\n' } },
  },
];

async function holdPort(port: number) {
  const code = `require("node:http").createServer((q, r) => { r.writeHead(418); r.end(); }).listen(${port}, "127.0.0.1", () => console.log("up"))`;
  const child = spawn(process.execPath, ["-e", code], { env: {}, stdio: ["ignore", "pipe", "inherit"] });
  await new Promise((done) => child.stdout.once("data", done));
  return child;
}

async function boots() {
  const cases = [];
  let port = 21600;
  for (const boot of BOOTS) {
    port += 10;
    const root = makeWorld(boot.recipe ?? {});
    const env: Record<string, string> = { BOOT_SMOKE_PORT: String(port), BOOT_SMOKE_TIMEOUT_S: "20", ...boot.env };
    if (boot.entry !== null) env.BOOT_SMOKE_ENTRY = boot.entry ?? "<ROOT>/dist/index.js";
    const real = Object.fromEntries(Object.entries(env).map(([k, v]) => [k, v.replace("<ROOT>", root)]));
    // The recording itself may not listen; a process with an environment of its own may.
    const server = boot.busy ? await holdPort(port) : null;
    const result = await run(root, [path.join(root, "scripts/ci/boot-smoke.mjs")], real);
    server?.kill("SIGKILL");
    const kept = ["kept-home", "kept-install"].filter((d) => existsSync(path.join(root, d)));
    cases.push({ kind: "boot", name: boot.name, world: boot.recipe ?? {}, env, port, busy: boot.busy ?? false, code: result.code, out: mask(result.out, root), err: mask(result.err, root), left: left(root), kept });
    rmSync(root, { recursive: true, force: true });
  }
  return cases;
}

/* --- the acceptance matrix --------------------------------------------------- */

interface Acceptance { name: string; recipe?: Recipe; env?: Record<string, string>; args?: string[] }

const OLD = { "old/package.json": PACKAGE.replace("1.2.3", "1.2.0"), "old/dist/index.js": "@daemon.mjs" };

/** The fake npm runs in the checkout before the older release is copied: `sh` shapes that release. */
const shaped = (sh: string, older: string, newer: Record<string, string> = {}): Recipe => ({
  files: { ...OLD, "old/dist/index.js": older, "old/a/f": "F", "old/a/g": "G", "old/dist/c": "C", "old/dist/f": "old", "old/dist/q/z": "Z", "bin/npm": readFileSync(path.join(worlds, "npm"), "utf8").replace("\n", `\n${sh}\n`), ...newer },
});
const LINKS = `import { lstatSync, readFileSync, readlinkSync } from "node:fs";
const at = (p) => new URL("../a/" + p, import.meta.url);
console.log(["l", "m", "dangling", "abs", "dot", "via", "past"].map((n) => n + " -> " + readlinkSync(at(n))).join(", "));
console.log(["", "f"].map((n) => (lstatSync(at(n)).mode & 0o7777).toString(8)).join(" "));
process.exit(1);
`;
/** The new release tells what the file it laid over a link holds, by the link's own target. */
const OVER = { shared: "old", "dist/f": "new", "dist/index.js": `import { readFileSync } from "node:fs";
console.log(readFileSync(process.env.HOME + "/../../../shared", "utf8"));
process.exit(1);
` };
/** `sh` shapes the new release at its top, over an older one that `before` shaped. */
const topped = (before: string, sh: string): Recipe => {
  const recipe = shaped(before, DAEMON, { "dist/index.js": 'import { readlinkSync } from "node:fs";\nconsole.log(readlinkSync(new URL("../note", import.meta.url)));\nprocess.exit(1);\n' });
  recipe.files!["bin/npm"] = recipe.files!["bin/npm"].replace('    tar -czf "$dest/strada-brain-new.tgz"', `    (cd "$stage/package"; ${sh})\n    tar -czf "$dest/strada-brain-new.tgz"`);
  return recipe;
};
const DAEMON = readFileSync(path.join(worlds, "daemon.mjs"), "utf8");
const FACES = "i=0; while [ $i -lt 500 ]; do printf '\\360\\237\\230\\200'; i=$((i+1)); done; echo b";
const manifest = (text: string): Recipe => ({ files: { "scripts/backup.sh": readFileSync(path.join(worlds, "backup.sh"), "utf8").replace('{"databases":[{"backup":"1.db"}]}', text) } });
const OLDER = ["--only", "upgrade", "--previous-release", "old"];

const ACCEPTANCES: Acceptance[] = [
  { name: "bad-flag", args: ["--nope"] },
  { name: "no-dist", recipe: { remove: ["dist"] } },
  { name: "clean-install", args: ["--only", "clean-install"] },
  { name: "restore", args: ["--only", "restore"] },
  { name: "nothing-selected", args: ["--only="] },
  { name: "all-with-registry", env: { FAKE_NPM: "registry-older" } },
  { name: "all-without-registry" },
  { name: "no-registry-asked", args: ["--only", "upgrade"], env: { STRADA_ACCEPTANCE_NO_REGISTRY: "1" } },
  { name: "registry-silent", args: ["--only", "upgrade"], env: { FAKE_NPM: "registry-silent" } },
  { name: "previous-not-older", args: ["--only", "upgrade", "--previous-release", "."], env: { STRADA_ACCEPTANCE_NO_REGISTRY: "1" } },
  { name: "previous-absent", args: ["--only", "upgrade"], env: { STRADA_PREVIOUS_RELEASE: "<ROOT>/none", STRADA_ACCEPTANCE_NO_REGISTRY: "1" } },
  { name: "previous-without-package", args: ["--only", "upgrade", "--previous-release", "dist"], env: { STRADA_ACCEPTANCE_NO_REGISTRY: "1" } },
  { name: "previous-without-version", recipe: { files: { "old/package.json": '{"name":"strada-brain"}' } }, args: ["--only", "upgrade", "--previous-release", "old"], env: { STRADA_ACCEPTANCE_NO_REGISTRY: "1" } },
  { name: "previous-fixture-tarball-broken", recipe: { files: { "tests/fixtures/release-acceptance/x.tgz": "not a tarball" } }, args: ["--only", "upgrade"], env: { STRADA_ACCEPTANCE_NO_REGISTRY: "1" } },
  { name: "upgrade-from-directory", recipe: { files: OLD }, args: ["--only", "upgrade", "--previous-release", "old"] },
  { name: "upgrade-no-databases", recipe: { mode: "no-databases", files: OLD }, args: ["--only", "upgrade", "--previous-release", "old"] },
  { name: "upgrade-drops-a-database", recipe: { mode: "drops-a-database", files: OLD }, args: ["--only", "upgrade", "--previous-release", "old"] },
  { name: "upgrade-eats-the-sentinel", recipe: { mode: "eats-the-sentinel", files: OLD }, args: ["--only", "upgrade", "--previous-release", "old"] },
  { name: "upgrade-old-does-not-boot", recipe: { mode: "exit-early", files: OLD }, args: ["--only", "upgrade", "--previous-release", "old"] },
  { name: "pack-fails", env: { FAKE_NPM: "pack-fails" }, args: ["--only", "clean-install,upgrade"] },
  { name: "pack-nothing", env: { FAKE_NPM: "pack-nothing" }, args: ["--only", "clean-install"] },
  { name: "no-package-dir", env: { FAKE_NPM: "no-package-dir" }, args: ["--only", "clean-install"] },
  { name: "no-dashboard", recipe: { remove: ["dist/channels"] }, args: ["--only", "clean-install"] },
  { name: "no-bin", recipe: { files: { "package.json": '{"name":"strada-brain","version":"1.2.3","type":"module"}' } }, args: ["--only", "clean-install"] },
  { name: "wrong-version", recipe: { mode: "wrong-version" }, args: ["--only", "clean-install"] },
  { name: "version-fails", recipe: { mode: "version-fails" }, args: ["--only", "clean-install"] },
  { name: "does-not-boot", recipe: { mode: "bad-exit" }, args: ["--only", "clean-install"] },
  { name: "boot-timeout-not-a-number", args: ["--only", "clean-install", "--boot-timeout-s", "soon"] },
  { name: "no-backup-script", recipe: { remove: ["scripts/backup.sh"] }, args: ["--only", "restore"] },
  { name: "backup-fails", env: { FAKE_BACKUP: "fails" }, args: ["--only", "restore"] },
  { name: "two-archives", env: { FAKE_BACKUP: "two" }, args: ["--only", "restore"] },
  { name: "no-manifest", env: { FAKE_BACKUP: "no-manifest" }, args: ["--only", "restore"] },
  ...["accepts-tampered", "mute-refusal", "writes-anyway", "fails", "unverified", "restores-nothing", "skips-campaigns", "leaves-wal"].map((mode) => ({ name: `restore-${mode}`, env: { FAKE_RESTORE: mode }, args: ["--only", "restore"] })),
  { name: "temporary-folder-by-TMP", args: ["--only=", "--keep"], env: { TMPDIR: "", TMP: "<ROOT>/home" } },
  { name: "no-temporary-folder", args: ["--only="], env: { TMPDIR: "<ROOT>/none/x" } },
  { name: "no-tar", recipe: { files: { "bin/npm": '#!/bin/sh\n: > "$4/x.tgz"\n' } }, args: ["--only", "clean-install"], env: { PATH: "<ROOT>/bin" } },
  ...["1e13", "-1e30", "-91"].map((s) => ({ name: `boot-timeout-${s}`, args: ["--only", "clean-install", "--boot-timeout-s", s] })),
  ...['{"databases":[{"backup":5}]}', '{"databases":[{"backup":{}}]}', '{"databases":"ab"}'].map((text) => ({ name: `manifest ${text}`, recipe: manifest(text), args: ["--only", "restore"] })),
  { name: "pack-failure-cut-in-a-pair", recipe: { files: { "bin/npm": `#!/bin/sh\n${FACES}\nexit 1\n` } }, args: ["--only", "clean-install"] },
  { name: "version-never-ends", recipe: { files: { "dist/index.js": 'const { writeSync } = await import("node:fs");\nfor (;;) writeSync(1, "f".repeat(65536));\n' } }, args: ["--only", "clean-install"] },
  { name: "previous-holds-the-run", recipe: { files: { "tmp/package.json": OLD["old/package.json"] } }, args: ["--only", "upgrade", "--previous-release", "tmp"] },
  { name: "previous-links-and-modes", recipe: shaped("cd old/a; ln -s f l; ln -s l m; ln -s ../none dangling; ln -s /abs/x/../y abs; ln -s . dot; ln -s dot/f via; ln -s gone/../g past; chmod 750 f; chmod 1710 .; cd ../..", LINKS), args: OLDER },
  { name: "previous-with-a-pipe", recipe: shaped("mkfifo old/a/p", 'console.log("booted");\nprocess.exit(1);\n'), args: OLDER },
  { name: "new-file-on-a-link", recipe: shaped("rm old/dist/f; ln -s ../../shared old/dist/f", DAEMON, OVER), args: OLDER },
  { name: "new-file-on-a-folder", recipe: shaped("rm old/dist/f; ln -s q old/dist/f", DAEMON, OVER), args: OLDER },
  ...([
    ["folder-on-file", ": > old/note", "mkdir note; : > note/x"],
    ["file-on-folder", "mkdir old/note", ": > note"],
    ["link-on-link", "ln -s package.json old/note", "ln -s dist/index.js note"],
    ["link-on-file", ": > old/note", "ln -s dist/index.js note"],
    ["link-on-lost-link", "ln -s gone old/note", "ln -s dist/index.js note"],
    ["link-on-nothing", ":", "ln -s ../gone note"],
    ["pipe", ":", "mkfifo note"],
  ] as const).map(([name, before, sh]) => ({ name: `new-top-${name}`, recipe: topped(before, sh), args: OLDER })),
  { name: "new-folder-on-a-file", recipe: shaped(":", DAEMON, { "dist/f/x": "new" }), args: OLDER },
];

function report(file: string, root: string) {
  if (!existsSync(file)) return null;
  const value = JSON.parse(readFileSync(file, "utf8"));
  value.generatedAtIso = "<ISO>";
  value.host = "<HOST>";
  for (const s of value.scenarios) if (s.durationMs !== undefined) s.durationMs = 0;
  return mask(JSON.stringify(value, null, 2), root);
}

async function acceptances() {
  const cases = [];
  let port = 22000;
  for (const c of ACCEPTANCES) {
    port += 10;
    const root = makeWorld(c.recipe ?? {});
    const args = [...(c.args ?? []), ...(c.name === "bad-flag" ? [] : ["--port", String(port), "--json", "tmp/out/report.json"])];
    if (!args.includes("--boot-timeout-s") && c.name !== "bad-flag") args.push("--boot-timeout-s", "8");
    const env = Object.fromEntries(Object.entries(c.env ?? {}).map(([k, v]) => [k, v.replace("<ROOT>", root)]));
    const result = await run(root, [path.join(root, "scripts/ci/release-acceptance.mjs"), ...args], env);
    cases.push({ kind: "acceptance", name: c.name, world: c.recipe ?? {}, env: c.env ?? {}, args, code: result.code, out: mask(result.out, root), err: /^Node\.js v/m.test(result.err) ? `Error: ${errorLine(result.err, root)}\n` : mask(result.err, root), report: report(path.join(root, "tmp/out/report.json"), root), left: left(root) });
    rmSync(root, { recursive: true, force: true });
  }
  return cases;
}

/* --- the release smoke ------------------------------------------------------- */

const SMOKES = ["", "exits-at-start", "forgets-name", "no-ultrathink", "leaks-extra", "splits-burst", "no-autonomy-file", "wrong-proof", "no-agent", "idle-agent", "no-observation", "failed-metric", "one-iteration", "unchecked-proof", "hands-back", "listed-format", "null-preferences", "numbered-agent", "gone-after-delegation"];

async function smokes() {
  const cases = [];
  for (const mode of SMOKES) {
    const recipe = { files: { "src/index.ts": "@agent.mjs" } };
    const root = makeWorld(recipe);
    const env = mode ? { FAKE_AGENT: mode } : {};
    const result = await run(root, [path.join(root, "scripts/release/cli-release-smoke.mjs")], env);
    cases.push({ kind: "smoke", name: mode || "passes", world: recipe, env, code: result.code, out: mask(result.out, root), error: errorLine(result.err, root), left: left(root) });
    rmSync(root, { recursive: true, force: true });
  }
  const m = await import(pathToFileURL(path.join(repo, "scripts/release/cli-release-smoke.mjs")).href);
  const sandbox = m.createSmokeSandbox("/t/root");
  const saved = process.env;
  process.env = { KEEP: "1", ANTHROPIC_API_KEY: "from-the-shell", OLLAMA_MODEL: "x", HOME: "/developer", LOG_LEVEL: "debug" } as any;
  const env = Object.fromEntries(Object.entries(m.buildBaseEnv("/t/root/memory", "/t/root/project", sandbox)).filter(([, v]) => v !== undefined));
  const given = process.env;
  process.env = saved;
  cases.push({ kind: "smoke-env", name: "base environment", given: { ...given }, sandbox, env, gitConfig: m.OFFLINE_GIT_CONFIG, answer: m.PROVIDER_FALLBACK_ANSWER, prompt: m.PROVIDER_FALLBACK_PROMPT });
  return cases;
}

/* --- the mock provider ------------------------------------------------------- */

async function mocks() {
  const log = path.join(os.tmpdir(), "mock.log");
  process.env.STRADA_MOCK_LOG_PATH = log;
  Date.now = () => 1_700_000_000_123;
  const m = await import(pathToFileURL(path.join(repo, "scripts/release/mock-kimi-hook.mjs")).href);
  const HEADER = m.TURN_CONTEXT_HEADER;
  let seed = Number(process.env.SB_SEED ?? 7);
  const next = (n: number) => { seed = (seed * 48271) % 2147483647; return seed % n; };
  const pick = <T>(list: T[]) => list[next(list.length)];
  const users = [
    "My name is CodexTester", "What is my name?", "Adın Atlas olsun.", "What assistant name should you use?", 'Reply with only: "Atlas"',
    "Rapid message smoke part 1: x", "Rapid message smoke part 2: y", "Rapid message smoke part 1 Rapid message smoke part 2",
    "Task: Summarize release risk in one sentence.", "task: summarize release risk in one sentence.", "Delegate a brief release-risk analysis to a sub-agent",
    "Run the analysis continuation smoke", "[AUTONOMY REQUIRED] go on", "Run the PAOR recovery smoke: x", "Run the provider fallback smoke",
    "Use file_write to create Assets/autonomy-proof.txt", "Review this supervisor worker result", "Decompose this task into sub-goals: x", "Please create a new plan.",
    'Create the final user-facing response for this completed decomposed task.\nOriginal user request:\nplease reply with only: "Exact Words"',
    "Create the final user-facing response for this completed decomposed task.\nVerified sub-goal outcomes:\n- [ok] a: first\n  - [OK] b: Second: LAST  \n- [failed] c: no\n\nRaw sub-goal draft:\n",
    "Create the final user-facing response for this completed decomposed task.\nVerified sub-goal outcomes:\n- [ok] nothing\n\nRaw sub-goal draft:\n",
    "Create the final user-facing response for this completed decomposed task.", "Create the final user-facing response for this completed decomposed task.\nVerified sub-goal outcomes:\n\n\nRaw sub-goal draft:",
    "## Reflection Phase", "hello", "  spaced  ", "", "İSTANBUL ΟΔΟΣ 😀", "odd \ud800 half",
  ];
  const systems = [
    "You are Strada.", "Name: Ada\nx", "name: no", "Name:    \n\nName: Bob", 'Assistant Identity: When referring to yourself, use the name "Atlas".\nResponse Format Instruction: short then long',
    'Assistant Identity: When referring to yourself, use the name "Atlas".', "You are a shell safety arbiter.", "## Plan Phase", "## Replanning Phase", "## Reflection Phase", "a reviewer of completions",
  ];
  const results = [
    "Error: file not found: Assets/missing-proof.txt", "File written: Assets/paor-proof.txt (2 lines)", "$ npm test\nExit code: 0", "$ npm test\nExit code: 1", "Contents of 'Assets/Resources/Levels' (1 items):", "File: Assets/Resources/Levels/Level_031.asset", "Sub-agent analysis: low", "", "  padded  ",
  ];
  const content = (text: string) => {
    switch (next(8)) {
      case 0: return [{ type: "text", text }, { type: "image", text: "no" }, { type: "text", text: "tail" }, { type: "text", text: 5 }, null];
      case 1: return [{ type: "text", text }];
      default: return text;
    }
  };
  const message = () => {
    switch (next(10)) {
      case 0: return { role: "tool", content: content(pick(results)) };
      case 1: return { role: "tool", content: pick(results) };
      case 2: return { role: "assistant", content: pick([null, "1. a plan", "## Plan Phase"]) };
      case 3: return { role: "user", content: `${HEADER}\n${pick(["## Plan Phase", "## Replanning Phase", "## Reflection Phase", "none"])}` };
      case 4: return { role: "user", content: `${content(pick(users)) as string}\n${HEADER}\n${pick(["## Plan Phase", "## Replanning Phase", "## Reflection Phase"])}` };
      case 5: return pick([null, 3, {}, { role: 1 }]);
      case 6: return { role: "system", content: content(pick(systems)) };
      default: return { role: "user", content: content(pick(users)) };
    }
  };
  const chat = "https://api.kimi.com/coding/v1/chat/completions";
  const qwen = "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/chat/completions";
  const calls: Array<[string, string | undefined]> = [];
  for (let i = 0; i < 700; i += 1) {
    const messages = [{ role: "system", content: pick(systems) }, ...Array.from({ length: 1 + next(5) }, message)];
    calls.push([pick([chat, chat, qwen]), JSON.stringify({ messages, ...pick([{}, { stream: true }, { stream: "true" }]) })]);
  }
  for (const body of [undefined, "", "not json", "null", "[1]", "5", "{}", '{"messages":null}', '{"messages":"abc"}', '{"messages":5}', '{"messages":{}}', '{"messages":[],"stream":true}']) calls.push([chat, body]);
  const embed = "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/embeddings";
  for (const body of [{ input: "a", dimensions: 4 }, { input: ["ab", "ab", "", "😀é"], dimensions: 3 }, { input: "x", model: "text-embedding-3-small", dimensions: 2.5 }, { dimensions: 5 }, { input: null, dimensions: 2 }, { input: [1, null, true, { a: 1 }, [1, [2]]], dimensions: 8 }, { input: "abc", dimensions: 0 }, { input: "abc", dimensions: -1 }, { input: "q", model: "constructor" }, { input: "q", model: "__proto__" }, { input: 7, dimensions: "4", model: 9 }, { input: "a", model: ["text-embedding-3-small"] }]) {
    calls.push([embed, JSON.stringify({ model: "m", ...body })]);
  }
  calls.push([embed, JSON.stringify({ input: "default width" })], [embed, "null"]);
  for (const url of ["http://localhost:11434/api/tags", "https://x/api/tags?a", "https://api.kimi.com/coding/v1/models", "https://example.com/models/x", "http://localhost:1/x", "http://127.0.0.1/y", "http://[::1]:9/", "http://LOCALHOST/", "http://127.1/", "https://example.com/", "not a url", "https://docs.anthropic.com/en"]) calls.push([url, undefined]);

  // What the two streaming cases of mock-kimi-hook-stream.test.ts ask.
  for (const prompt of ["My name is CodexTester", "Use file_write to create Assets/autonomy-proof.txt with exact content 'autonomy ok'."]) {
    calls.push([chat, JSON.stringify({ messages: [{ role: "system", content: "system" }, { role: "user", content: prompt }], stream: true })]);
  }

  const cases = [];
  for (const [url, body] of calls) {
    rmSync(log, { force: true });
    let response = null;
    let error = null;
    try {
      const res = await (globalThis.fetch as any)(url, body === undefined ? undefined : { method: "POST", body });
      response = { status: res.status, type: res.headers.get("content-type"), cache: res.headers.get("cache-control"), body: await res.text() };
    } catch (e: any) {
      // Loopback goes on to the process's own fetch, which a recording refuses.
      error = e.message.startsWith("sb-replay") ? { pass: true } : { message: e.message, cause: e.cause?.message ?? null };
    }
    cases.push({ kind: "mock", name: `${url} ${cases.length}`, url, body: body ?? null, response, error, log: existsSync(log) ? readFileSync(log, "utf8") : "" });
  }
  cases.push({ kind: "mock-constants", name: "constants", verify: m.PAOR_VERIFY_COMMAND, header: HEADER });
  return cases;
}

const groups: Record<string, () => Promise<unknown[]>> = { audits, pure, boots, acceptances, smokes, mocks };
const cases: unknown[] = [];
for (const [name, group] of Object.entries(groups)) {
  console.error(`recording ${name}`);
  cases.push(...(await group()));
}
writeFileSync(out, `${JSON.stringify({ base: BASE, package: PACKAGE, cases }, null, 1)}\n`);
process.exit(0);
