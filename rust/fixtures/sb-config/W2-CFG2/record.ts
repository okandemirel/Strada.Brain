// Records `strada-deps.ts`, `setup-state.ts`, `web-static-dir.ts`, `config-catalog.ts`,
// `setup-env-reload.ts` and `package-checkout.ts` at their public surface.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-config/W2-CFG2/record.ts \
//     rust/fixtures/sb-config/W2-CFG2/cases.json
//
// SB_SEED draws other inputs than the fixture holds. A fixture named `case_sensitive*` holds the trees whose
// package folders are spelled with capitals, which a file system that folds case answers
// otherwise.
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import {
  assessStradaMcpLoadTrust,
  buildMcpRecommendation,
  checkStradaDeps,
  compareUnityVersions,
  describeFrameworkCheckout,
  describeFrameworkInstall,
  detectStradaMcp,
  evaluateProjectSupport,
  formatProjectMatrix,
  installerInvocation,
  installStradaDep,
  installStradaMcpSubmodule,
  parseUnityVersion,
  readUnityProjectVersion,
} from "../../../../src/config/strada-deps.js";
import {
  buildPostSetupBootstrap,
  buildPostSetupWelcomeMessage,
  buildSetupRetryHref,
  createSetupStatus,
  deriveSetupBootstrapView,
  getSetupStatusDetail,
  transitionSetupStatus,
} from "../../../../src/common/setup-state.js";
import { dirHasBuiltAssets, resolveWebStaticDir } from "../../../../src/common/web-static-dir.js";
import {
  buildConfigCatalogEntries,
  describeConfigEntry,
  summarizeConfigCatalog,
} from "../../../../src/config/config-catalog.js";
import { reloadEnvAfterSetup } from "../../../../src/core/setup-env-reload.js";
import { isIncompleteCheckout } from "../../../../src/config/package-checkout.js";
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import { standIn } from "../../../crates/sb-replay/node/standin.mjs";

if (process.version !== "v26.15.0") throw new Error(`record with Node 26.15.0, not ${process.version}`);

const SEED = Number(process.env["SB_SEED"] ?? 20261225);
const CAPITALS = (process.env["SB_REPLAY_OUT"] ?? "").includes("case_sensitive");
const rng = random(SEED);
const pick = <T>(list: readonly T[]): T => list[Math.floor(rng() * list.length)]!;
const chance = (p: number): boolean => rng() < p;

const rec = recorder("W2-CFG2 dependencies, setup state, catalog");
const printed: string[] = [];
const realLog = console.log;

// ── worlds ────────────────────────────────────────────────────────────────────

interface World {
  files: Array<[string, string | null]>;
  links: Array<[string, string]>;
  scripts: Record<string, string>;
  /** Extra variables over PATH=<tmp>/bin:/usr/bin:/bin. */
  env: Record<string, string>;
  calls: Array<Record<string, unknown>>;
}

const world = (): World => ({ files: [], links: [], scripts: {}, env: {}, calls: [] });

function build(w: World, root: string): void {
  const fill = (s: string) => s.split("<tmp>").join(root);
  mkdirSync(join(root, "bin"), { recursive: true });
  for (const [path, content] of w.files) {
    const full = join(root, path);
    if (content === null) mkdirSync(full, { recursive: true });
    else {
      mkdirSync(dirname(full), { recursive: true });
      writeFileSync(full, fill(content));
    }
  }
  for (const [path, target] of w.links) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    symlinkSync(fill(target), join(root, path));
  }
  // A script names the world's folder with `/`, which `sh` on Windows reads too.
  const sh = process.platform === "win32" ? root.replaceAll("\\", "/") : root;
  for (const [name, body] of Object.entries(w.scripts)) {
    standIn(join(root, "bin"), name, `${body.split("<tmp>").join(sh)}\n`);
  }
}

/** Every string with `root` put as `<tmp>`. */
function mask(value: unknown, root: string): unknown {
  if (typeof value === "string") {
    let masked = value.split(root).join("<tmp>");
    // On Windows the folder is spelled both ways, and what is under it is read back with `/`.
    if (process.platform === "win32") {
      masked = masked.split(root.replaceAll("\\", "/")).join("<tmp>");
      if (masked.includes("<tmp>")) masked = masked.replaceAll("\\", "/");
      // The command processor an unstartable `npm` is told by is spelled as this machine has it.
      if (process.env.ComSpec) masked = masked.split(process.env.ComSpec).join("<ComSpec>");
    }
    // What a buffer's worth of output leaves is held by its length and its ends.
    return masked.length > 5000
      ? `${masked.slice(0, 100)}<${masked.length} units>${masked.slice(-100)}`
      : masked;
  }
  if (Array.isArray(value)) return value.map((v) => mask(v, root));
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [mask(k, root), mask(v, root)]));
  }
  return value;
}

function unmask(value: any, root: string): any {
  if (typeof value === "string") return value.split("<tmp>").join(root);
  if (Array.isArray(value)) return value.map((v) => unmask(v, root));
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, unmask(v, root)]));
  }
  return value;
}

const outcome = (call: () => unknown): unknown => {
  try {
    return { ok: call() };
  } catch (error: any) {
    return { err: String(error?.message) };
  }
};

async function perform(call: any, root: string): Promise<unknown> {
  const logFile = join(root, "log");
  rmSync(logFile, { force: true });
  const project = call.project as string;
  switch (call.f) {
    case "check":
      return outcome(() =>
        checkStradaDeps(project, call.config, call.installRoot ? { installRoot: call.installRoot } : undefined),
      );
    case "detect":
      return outcome(() =>
        detectStradaMcp(call.config, call.project, call.installRoot ? { installRoot: call.installRoot } : undefined),
      );
    case "support":
      return outcome(() => {
        const options: any = {
          unityProjectPath: call.project,
          config: call.config,
          unityEditorPath: call.editor,
        };
        if (call.scan !== undefined) options.deps = checkStradaDeps(call.scan, call.config);
        const verdict = evaluateProjectSupport(options);
        return { verdict, lines: formatProjectMatrix(verdict) };
      });
    case "recommend":
      return outcome(() => buildMcpRecommendation(checkStradaDeps(project, call.config), call.given));
    case "trust":
      return outcome(() => assessStradaMcpLoadTrust(call.install, call.project, call.config));
    case "version":
      return outcome(() => readUnityProjectVersion(project));
    case "incomplete":
      return outcome(() => isIncompleteCheckout(project));
    case "install":
    case "installMcp": {
      const result =
        call.f === "install"
          ? await installStradaDep(project, call.pkg, call.config)
          : await installStradaMcpSubmodule(project, call.target, call.config);
      const manifest = join(project, "Packages", "manifest.json");
      let written: string | null = null;
      try {
        written = readFileSync(manifest, "utf-8");
      } catch {
        written = null;
      }
      return {
        result,
        log: existsSync(logFile) ? readFileSync(logFile, "utf-8") : "",
        manifest: written,
      };
    }
    default:
      throw new Error(call.f);
  }
}

const startCwd = process.cwd();
const startPath = process.env["PATH"]!;

async function record(name: string, w: World): Promise<void> {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "w2cfg2-")));
  const saved = { ...process.env };
  try {
    build(w, root);
    process.chdir(root);
    process.env["PATH"] = process.platform === "win32" ? join(root, "bin") : `${root}/bin:/usr/bin:/bin`;
    process.env["STRADA_INSTALL_ROOT"] = `${root}/home/Strada.Brain`;
    for (const [k, v] of Object.entries(w.env)) process.env[k] = v.split("<tmp>").join(root);
    const results = [];
    for (const call of w.calls) results.push(await perform(unmask(call, root), root));
    rec.case(name, "world", w, () => mask(results, root));
  } finally {
    process.chdir(startCwd);
    for (const k of Object.keys(process.env)) if (!(k in saved)) delete process.env[k];
    Object.assign(process.env, saved);
    rmSync(root, { recursive: true, force: true });
  }
}

// ── what worlds are made of ───────────────────────────────────────────────────

const VERSIONS: unknown[] = ["1.2.3", "0.0.1-rc", "", 0, 7, 1.5, true, false, null, {}, [1, [2, null]], "\ud800x", { toString: 1 }];
const packageJson = (name: unknown, version?: unknown): string =>
  JSON.stringify(version === undefined ? { name } : { name, version });
const anyVersion = () => (chance(0.7) ? pick(["1.2.3", "2.0.0", "0.9.0"]) : pick(VERSIONS));

/** A package.json, or something that is not one. */
function packageText(name: string): string {
  const roll = rng();
  if (roll < 0.72) return packageJson(name, chance(0.85) ? anyVersion() : undefined);
  return pick(["not json", "null", "[]", '"strada-mcp"', "\ufeff" + packageJson(name, "1.0.0"), packageJson("other", "1.0.0"), packageJson(7)]);
}

/** True when `dir` came out a folder. */
function addPackage(w: World, dir: string, name: string): boolean {
  const roll = rng();
  if (roll < 0.25) w.files.push([dir, null]);
  else if (roll < 0.28) w.files.push([dir, "a file"]);
  else w.files.push([`${dir}/package.json`, packageText(name)]);
  return roll < 0.25 || roll >= 0.28;
}

function addMcp(w: World, dir: string): void {
  w.files.push([`${dir}/package.json`, chance(0.85) ? packageJson("strada-mcp", anyVersion()) : packageText("strada-mcp")]);
  if (chance(0.6)) w.files.push([`${dir}/node_modules`, null]);
  if (chance(0.5)) w.files.push([`${dir}/src`, null]);
  if (chance(0.3)) w.files.push([`${dir}/dist/index.js`, ""]);
}

const PACKAGE_DIRS = {
  core: CAPITALS
    ? ["Strada.Core", "Submodules/Strada.Core", "com.strada.core"]
    : ["strada.core", "com.strada.core", "Submodules/Strada.Core"],
  modules: CAPITALS
    ? ["Strada.Modules", "Submodules/Strada.Modules", "com.strada.modules"]
    : ["strada.modules", "com.strada.modules", "Submodules/Strada.Modules"],
};

function manifestText(): string {
  if (chance(0.12)) {
    return pick([
      "not json",
      "null",
      "[]",
      "7",
      '"text"',
      "{}",
      '{"dependencies":null}',
      '{"dependencies":"com.strada.core"}',
      '{"dependencies":["com.strada.core"]}',
      '\ufeff{"dependencies":{"com.strada.core":"1.0.0"}}',
      '{"dependencies":{},"scopedRegistries":[{"scopes":["com.strada.core"]}]}',
    ]);
  }
  const keys = ["com.strada.core", "com.strada.modules", "strada.core", "Strada.Modules", "COM.STRADA.CORE", "Submodules/Strada.Core", "com.unity.ugui", "7", "__proto__", "zeta", "Alpha", "_under"];
  const references: unknown[] = [
    "file:Submodules/Strada.Core",
    "file:Submodules/Strada.Modules",
    "file:../External/Pkg",
    "file:../External/pkg.tgz",
    "file:<tmp>/External/Pkg",
    "file:nowhere",
    "file:",
    "file:a\ud800b",
    "file:x\udc00/../Submodules/Strada.Core",
    "https://example.com/pkg.git",
    "1.2.3",
    "",
    "FILE:Submodules/Strada.Core",
    7,
    null,
  ];
  const dependencies: Record<string, unknown> = {};
  const count = Math.floor(rng() * 5);
  for (let i = 0; i < count; i++) {
    Object.defineProperty(dependencies, pick(keys), { value: pick(references), enumerable: true, configurable: true, writable: true });
  }
  return JSON.stringify(chance(0.3) ? { registry: 1, dependencies, "3": [1] } : { dependencies });
}

const CHECKOUT_SCRIPT = `echo "git $*" >> "<tmp>/log"
if [ "$1" = "-C" ]; then if [ -f "$2/.git/head" ]; then cat "$2/.git/head"; exit 0; fi; exit 128; fi
exit 0`;

const HEADS = ["9033fc7\n", "  abcdef0123456789\n\n", "ABCDEF1\n", "abc\n", "g123456\n", "0123456789012345678901234567890123456789\n", "01234567890123456789012345678901234567890\n", "1234567\n7654321\n"];

function randomWorld(): World {
  const w = world();
  const project = chance(0.08) ? "Game Ünï" : "Game";
  w.scripts["git"] = CHECKOUT_SCRIPT;
  w.scripts["which"] = chance(0.25)
    ? pick([`echo "<tmp>/global/bin/strada-mcp"`, `printf '\\n<tmp>/global/bin/\\nstrada-mcp\\n\\n'`, `echo "<tmp>/global/bin/strada-mcp"; exit 1`, `echo ""`])
    : "exit 1";
  if (chance(0.4)) addMcp(w, "global/lib/node_modules/strada-mcp");

  w.files.push([project, null]);
  if (chance(0.85)) {
    w.files.push([`${project}/Packages`, null]);
    for (const [kind, name] of [["core", "com.strada.core"], ["modules", "com.strada.modules"]] as const) {
      for (const dir of PACKAGE_DIRS[kind]) if (chance(0.22)) addPackage(w, `${project}/Packages/${dir}`, name);
    }
    if (chance(0.7)) w.files.push([`${project}/Packages/manifest.json`, manifestText()]);
  } else if (chance(0.3)) {
    w.files.push([`${project}/Packages`, "a file"]);
  }
  if (chance(0.5)) addPackage(w, "External/Pkg", "com.strada.core");
  if (chance(0.4)) w.files.push(["External/pkg.tgz", "tar"]);

  for (const relative of ["Packages/Submodules/Strada.MCP", "Assets/Strada.MCP", "Packages/Strada.MCP"]) {
    if (chance(0.12)) addMcp(w, `${project}/${relative}`);
  }
  if (chance(0.25)) addMcp(w, "home/Strada.MCP");
  const config: Record<string, unknown> = {};
  if (chance(0.35)) {
    const where = pick(["other/mcp", `${project}/inner/mcp`, "linked-mcp"]);
    if (where === "linked-mcp") {
      addMcp(w, `${project}/hidden-mcp`);
      w.links.push(["linked-mcp", `<tmp>/${project}/hidden-mcp`]);
    } else addMcp(w, where);
    config["mcpPath"] = pick([`<tmp>/${where}`, where, `  ${where}  `, `<tmp>/${where}/`, "  "]);
  }
  for (const [key, dir, name] of [["corePath", "Strada.Core", "com.strada.core"], ["modulesPath", "Strada.Modules", "com.strada.modules"]] as const) {
    if (chance(0.3)) {
      if (addPackage(w, `home/${dir}`, name) && chance(0.7)) w.files.push([`home/${dir}/.git/head`, pick(HEADS)]);
    }
    if (chance(0.25)) {
      if (addPackage(w, `pinned-${dir}`, name) && chance(0.5)) w.files.push([`pinned-${dir}/.git/head`, pick(HEADS)]);
      config[key] = pick([`<tmp>/pinned-${dir}`, `pinned-${dir}`, ` <tmp>/pinned-${dir}/ `, "missing-checkout", ""]);
    }
  }
  if (chance(0.25)) config["mcpAllowProjectLocal"] = chance(0.8);

  if (chance(0.7)) w.files.push([`${project}/Assets`, null]);
  if (chance(0.7)) w.files.push([`${project}/.git`, chance(0.5) ? null : "gitdir: x"]);
  if (chance(0.75)) {
    const v = pick(["6000.3.22f1", "6000.0.0f1", "6000.9.1b2", "2022.3.1f1", "5999.99.99", "7000.1.1", "6000.1", "soon", "6000.3.22F1", "6000.0.0ſ1"]);
    const text = pick([
      `m_EditorVersion: ${v}\nm_EditorVersionWithRevision: ${v} (abc)\n`,
      `m_EditorVersion:\n  ${v}\n`,
      `x: 1\r\nm_EditorVersion:\t${v}\r\n`,
      `  m_EditorVersion: ${v}\n`,
      `m_EditorVersion: \n`,
      `\ufeffm_EditorVersion: ${v}`,
      `m_editorversion: ${v}`,
    ]);
    w.files.push([`${project}/ProjectSettings/ProjectVersion.txt`, text]);
  }
  if (chance(0.2)) w.files.push(["editor/Unity", "#!/bin/sh\n"]);

  const given = chance(0.1) ? `<tmp>/${project}/` : chance(0.1) ? project : `<tmp>/${project}`;
  if (chance(0.05)) {
    w.links.push(["project-link", `<tmp>/${project}`]);
  }
  const path = w.links.some(([l]) => l === "project-link") ? "<tmp>/project-link" : given;
  const cfg = chance(0.1) ? undefined : config;
  w.calls.push({ f: "check", project: path, config: cfg });
  w.calls.push({ f: "detect", project: chance(0.15) ? undefined : path, config: cfg, installRoot: chance(0.2) ? "<tmp>/nowhere/Strada.Brain" : undefined });
  const editor = pick([undefined, null, "", "<tmp>/editor/Unity", "editor/Unity", "<tmp>/no-editor"]);
  w.calls.push({ f: "support", project: chance(0.1) ? pick([undefined, "", "   "]) : chance(0.1) ? `  ${path}  ` : path, config: cfg, editor, scan: chance(0.08) ? path : undefined });
  w.calls.push({ f: "recommend", project: path, config: cfg, given: chance(0.3) ? { mcpPath: pick(["", "  ", "<tmp>/elsewhere"]) } : cfg });
  w.calls.push({ f: "version", project: path });
  // Nothing can stand under a file.
  const plain = w.files.filter(([, content]) => content !== null).map(([p]) => `${p}/`);
  w.files = w.files.filter(([p]) => !plain.some((f) => p.startsWith(f)));
  return w;
}

// ── installs ──────────────────────────────────────────────────────────────────

const LOG = (program: string) => `echo "${program} $* | cwd=$(pwd -P) | prompt=\${GIT_TERMINAL_PROMPT-unset}" >> "<tmp>/log"`;

const GIT_ADD = [
  `mkdir -p "$4"; exit 0`,
  `echo "fatal: no network" >&2; exit 128`,
  `echo "out only"; exit 1`,
  `exit 3`,
  `echo "both out"; echo "both err" >&2; exit 2`,
  `kill -TERM $$`,
  `printf 'caf\\303\\251 \\377' >&2; exit 1`,
];
const NPM = [`exit 0`, `echo "npm ERR! missing" >&2; exit 1`, `echo "added 0"; exit 1`, `exit 254`];

function installWorld(): World {
  const w = world();
  const inRepo = chance(0.92);
  const addStep = chance(0.6) ? GIT_ADD[0]! : pick(GIT_ADD);
  w.scripts["git"] = `${LOG("git")}
if [ "$1" = "rev-parse" ]; then ${inRepo ? 'echo "$(pwd -P)"; exit 0' : "exit 128"}; fi
${addStep}`;
  w.scripts["npm"] = `${LOG("npm")}\n${chance(0.6) ? NPM[0]! : pick(NPM)}`;
  w.files.push(["Game/Packages", null]);
  if (chance(0.85)) {
    const manifest = chance(0.6)
      ? manifestText()
      : pick([
          "null", "[]", "[5,[6]]", '"ab😀"', "7", "true", "{}", "nope", "", '{"a":1,"dependencies":"xy","b":2}', '{"dependencies":[1,2]}',
          '{"dependencies":7,"10":1,"2":2}', '{"dependencies":{"b":"2","10":"x","2":"y","B":"3","a":"1","ä":"4","_":"5","a-b":"6","ab":"7"}}',
          '{"__proto__":{"x":1},"dependencies":{"__proto__":"y","constructor":"z"}}', '{"dependencies":{"k":"\\ud800","n":1e400,"z":-0}}',
        ]);
    w.files.push(["Game/Packages/manifest.json", manifest]);
  } else if (chance(0.3)) {
    w.files.push(["Game/Packages/manifest.json", null]);
  }
  const mcp = chance(0.4);
  const target = pick(["packages", "assets"] as const);
  const pkg = pick(["core", "modules"] as const);
  if (chance(0.12)) {
    const at = mcp
      ? target === "packages" ? "Game/Packages/Submodules/Strada.MCP" : "Game/Assets/Strada.MCP"
      : `Game/Packages/Submodules/Strada.${pkg === "core" ? "Core" : "Modules"}`;
    addPackage(w, at, "com.strada.core");
  }
  const config = pick([
    undefined,
    { coreRepoUrl: "https://example.com/Strada.Core.git", modulesRepoUrl: "https://example.com/Strada.Modules.git", mcpRepoUrl: "https://example.com/Strada.MCP.git" },
    { coreRepoUrl: "", modulesRepoUrl: "repo with space", mcpRepoUrl: "" },
  ]);
  const project = pick(["<tmp>/Game", "<tmp>/Game", "Game", "<tmp>/Game/"]);
  w.calls.push(mcp ? { f: "installMcp", project, target, config } : { f: "install", project, pkg, config });
  return w;
}

// ── fixed worlds ──────────────────────────────────────────────────────────────

async function fixedWorlds(): Promise<void> {
  const repo = (git: string, npm = "exit 0"): World => {
    const w = world();
    w.scripts["git"] = `${LOG("git")}\nif [ "$1" = "rev-parse" ]; then exit 0; fi\n${git}`;
    w.scripts["npm"] = `${LOG("npm")}\n${npm}`;
    w.files.push(["Game/Packages/manifest.json", '{"dependencies":{}}']);
    return w;
  };
  let w = repo(`head -c 1100000 /dev/zero | tr '\\0' a >&2; exit 0`);
  w.calls.push({ f: "install", project: "<tmp>/Game", pkg: "core" });
  await record("git that says more than the buffer holds", w);

  w = repo(`mkdir -p "$4"; rm "<tmp>/Game/Packages/manifest.json"; mkdir "<tmp>/Game/Packages/manifest.json"`);
  w.calls.push({ f: "install", project: "<tmp>/Game", pkg: "core" });
  await record("the manifest becomes a folder before it is written", w);

  w = repo(`mkdir -p "$4"; rm "<tmp>/Game/Packages/manifest.json"`);
  w.calls.push({ f: "installMcp", project: "<tmp>/Game", target: "assets" });
  await record("the manifest is gone before it is written", w);

  w = world();
  w.files.push(["Game/Packages/manifest.json", "{}"]);
  w.env["PATH"] = "<tmp>/empty";
  w.calls.push({ f: "install", project: "<tmp>/Game", pkg: "core" });
  w.calls.push({ f: "installMcp", project: "<tmp>/Game", target: "packages" });
  w.calls.push({ f: "check", project: "<tmp>/Game" });
  await record("no git, npm or which on PATH", w);

  w = world();
  w.scripts["git"] = `${LOG("git")}\nif [ "$1" = "rev-parse" ]; then exit 0; fi\nmkdir -p "$4"`;
  w.files.push(["Game/Packages/manifest.json", "{}"]);
  w.env["PATH"] = "<tmp>/bin";
  w.scripts["git"] = `echo "git $*" >> "<tmp>/log"\nif [ "$1" = "rev-parse" ]; then exit 0; fi\nexit 0`;
  w.calls.push({ f: "installMcp", project: "<tmp>/Game", target: "packages" });
  await record("npm is not on PATH", w);

  w = world();
  w.scripts["which"] = `sleep 10; echo "<tmp>/global/bin/strada-mcp"`;
  addMcp(w, "global/lib/node_modules/strada-mcp");
  w.calls.push({ f: "detect" });
  await record("which that takes longer than its time", w);

  w = world();
  w.files.push(["Game/Packages/Submodules/Strada.MCP/package.json", packageJson("strada-mcp", "1.0.0")]);
  w.files.push(["outside", null]);
  w.links.push(["Game/out", "<tmp>/outside"], ["in", "<tmp>/Game/Packages"]);
  for (const install of ["<tmp>/Game/out", "<tmp>/in", "<tmp>/in/missing", "<tmp>/Game/missing", "Game", "<tmp>/Game-x", "", "<tmp>/Game/..", "<tmp>/Game/..cache"]) {
    for (const project of ["<tmp>/Game", "Game", undefined, "", " ", " <tmp>/Game "]) {
      w.calls.push({ f: "trust", install, project });
    }
    w.calls.push({ f: "trust", install, project: "<tmp>/Game", config: { mcpAllowProjectLocal: true } });
  }
  w.calls.push({ f: "incomplete", project: "<tmp>/Game" }, { f: "incomplete", project: "Game/Packages/Submodules/Strada.MCP" });
  await record("the trust gate through links and odd paths", w);
}

// ── the small functions ───────────────────────────────────────────────────────

const TEXTS = [undefined, "", " ", "  x  ", "\u00a0\ufeff", "Ready now", "/chat", "http://127.0.0.1:3000/", "\u0085y\u0085"];
const WARNINGS = [undefined, [], [{ providerId: "a", providerName: "A", detail: "d" }]];
const BOOTSTRAPS = [undefined, { language: "tr" }, { language: "en", autonomy: { enabled: true, hours: 4 } }];
const STATES = ["collecting", "saved", "booting", "ready", "failed"] as const;

function setupCases(): void {
  for (const state of [undefined, ...STATES]) rec.case(`create ${state}`, "create", { state }, () => createSetupStatus(state));
  rec.case("retry href", "href", {}, () => buildSetupRetryHref());
  for (const language of ["en", "tr", "ja", "ko", "zh", "de", "es", "fr", "", "EN", "xx"]) {
    rec.case(`welcome ${language}`, "welcome", { language }, () => buildPostSetupWelcomeMessage(language));
  }
  for (let i = 0; i < 300; i++) {
    const current: any = { state: pick(STATES) };
    for (const [key, value] of [["detail", pick(TEXTS)], ["readyUrl", pick(TEXTS)], ["providerFailures", pick(WARNINGS)], ["providerWarnings", pick(WARNINGS)], ["postSetupBootstrap", pick(BOOTSTRAPS)]] as const) {
      if (value !== undefined) current[key] = value;
    }
    const type = pick(["reset", "config_saved", "bootstrap_starting", "bootstrap_ready", "bootstrap_failed"] as const);
    const transition: any = { type };
    const fields =
      type === "config_saved" ? ["detail", "readyUrl", "providerWarnings", "postSetupBootstrap"]
      : type === "bootstrap_starting" || type === "bootstrap_ready" ? ["detail", "readyUrl"]
      : type === "bootstrap_failed" ? ["detail"] : [];
    for (const field of fields) {
      const value = field === "providerWarnings" ? pick(WARNINGS) : field === "postSetupBootstrap" ? pick(BOOTSTRAPS) : pick(TEXTS);
      if (value !== undefined) transition[field] = value;
    }
    if (type === "bootstrap_failed") transition.detail ??= "failed";
    rec.case(`transition ${i}`, "transition", { current, transition }, () => {
      const next = transitionSetupStatus(current, transition);
      return { next, view: deriveSetupBootstrapView(next), before: deriveSetupBootstrapView(current), detail: getSetupStatusDetail(current) };
    });
  }
  const numbers = [undefined, "", "1", "24", "168", "168.9", "169", "0.5", "1.9", "-4", " 12 ", "0x18", "0b11", "1e2", "Infinity", "NaN", "12h", "\u00a024\u00a0", "4_0", ".5e1"];
  for (let i = 0; i < 200; i++) {
    const config: Record<string, string> = {};
    const language = pick([undefined, "en", "tr", " ja ", "zh\n", "EN", "pt", "", "\ufefffr"]);
    const enabled = pick([undefined, "true", "true", "TRUE", "false", " true"]);
    const hours = pick(numbers);
    if (language !== undefined) config["LANGUAGE_PREFERENCE"] = language;
    if (enabled !== undefined) config["AUTONOMOUS_DEFAULT_ENABLED"] = enabled;
    if (hours !== undefined) config["AUTONOMOUS_DEFAULT_HOURS"] = hours;
    rec.case(`bootstrap ${i}`, "bootstrap", { config }, () => buildPostSetupBootstrap(config));
  }
}

function catalogCases(): void {
  const heads = ["unityProjectPath", "providerChain", "web", "dashboard", "tasks", "security", "telegram", "rag", "memory", "agent", "autoUpdate", "logLevel", "Zeta", "ärger", "_x", "7", "10", "x y", "a-b", "ab"];
  const tails = ["", ".enabled", ".port", ".readOnlyMode", ".dbPath", ".interactiveMaxIterations", ".x", "."];
  for (let i = 0; i < 150; i++) {
    const config: Record<string, unknown> = {};
    for (let n = Math.floor(rng() * 12); n > 0; n--) {
      config[pick(heads) + (chance(0.6) ? pick(tails) : "")] = pick([null, 1, "v", false, [1], { a: 1 }]);
    }
    rec.case(`catalog ${i}`, "catalog", { config }, () => {
      const entries = buildConfigCatalogEntries(config);
      return { entries, summary: summarizeConfigCatalog(entries) };
    });
  }
  const source = readFileSync(new URL("../../../../src/config/config-catalog.ts", import.meta.url), "utf8");
  const keys = [...source.matchAll(/^  "?([A-Za-z][\w.]*)"?: \{$/gm), ...source.matchAll(/prefix: "([\w.]+)"/g)].map((m) => m[1]!);
  // The prefix of the removed Teams channel stays in the inputs, where it stood.
  keys.splice(keys.indexOf("dashboard."), 0, "teams.");
  keys.forEach((key, i) => {
    rec.case(`describe ${i}`, "describe", { key }, () => describeConfigEntry(key));
    rec.case(`describe below ${i}`, "describe", { key: `${key}x` }, () => describeConfigEntry(`${key}x`));
  });
}

function staticCases(): void {
  for (let i = 0; i < 80; i++) {
    const w = world();
    const candidates: string[] = [];
    for (let n = Math.floor(rng() * 4); n > 0; n--) {
      const dir = `s${n}`;
      if (chance(0.15)) candidates.push(`<tmp>/absent`);
      else {
        w.files.push([dir, null]);
        if (chance(0.8)) w.files.push(chance(0.9) ? [`${dir}/index.html`, ""] : [`${dir}/index.html`, null]);
        if (chance(0.8)) {
          if (chance(0.1)) w.files.push([`${dir}/assets`, "a file"]);
          else {
            w.files.push([`${dir}/assets`, null]);
            for (const file of ["a.js", "a.css", "a.map", "a.JS", ".js", "js", "a.json"]) if (chance(0.15)) w.files.push([`${dir}/assets/${file}`, ""]);
          }
        }
        candidates.push(chance(0.2) ? dir : `<tmp>/${dir}`);
      }
    }
    const root = realpathSync(mkdtempSync(join(tmpdir(), "w2cfg2-")));
    try {
      build(w, root);
      process.chdir(root);
      const given = unmask(candidates, root) as string[];
      rec.case(`static ${i}`, "static", { files: w.files, candidates }, () =>
        mask({ each: given.map((d) => dirHasBuiltAssets(d)), resolved: resolveWebStaticDir(given) }, root),
      );
    } finally {
      process.chdir(startCwd);
      rmSync(root, { recursive: true, force: true });
    }
  }
}

function reloadCases(): void {
  const lines = ["A=1", "B='two'", "STRADA_DAEMON_ENABLED=true", "STRADA_DAEMON_ENABLED=false", "KEY=", "C=\"x\\ny\"", "# comment", "export D=4", "A=again", "N=a\u0000b", "BAD LINE", "UNRELATED=new", "\ufeffE=5"];
  for (let i = 0; i < 120; i++) {
    const env: Record<string, string> = {};
    for (const key of ["A", "B", "UNRELATED", "STRADA_DAEMON_ENABLED", "OPENAI_API_KEY", "KEY", "N"]) {
      if (chance(0.4)) env[key] = `old-${key}`;
    }
    const text = chance(0.1) ? null : Array.from({ length: Math.floor(rng() * 6) }, () => pick(lines)).join(pick(["\n", "\r\n"]));
    const removedKeys = chance(0.5) ? undefined : [pick(["A", "OPENAI_API_KEY", "UNRELATED", "ABSENT", "DOTENV_KEY"])];
    const dotenvKey = chance(0.1) ? pick(["", "dotenv://:key_00@example.invalid/vault/.env.vault?environment=ci"]) : undefined;
    const processEnv = chance(0.3);
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "w2cfg2-")));
    const saved = { ...process.env };
    try {
      const path = join(dir, ".env");
      if (text !== null) writeFileSync(path, text);
      printed.length = 0;
      console.log = (...args: unknown[]) => void printed.push(args.join(" "));
      if (dotenvKey !== undefined) process.env["DOTENV_KEY"] = dotenvKey;
      let target: Record<string, string | undefined> = { ...env };
      if (processEnv) {
        for (const k of Object.keys(process.env)) if (k !== "DOTENV_KEY") delete process.env[k];
        Object.assign(process.env, env);
        target = process.env;
      }
      reloadEnvAfterSetup({ path, removedKeys, ...(processEnv ? {} : { env: target }) });
      const after = Object.fromEntries(Object.entries(target).sort(([a], [b]) => (a < b ? -1 : 1)));
      console.log = realLog;
      rec.case(`reload ${i}`, "reload", { env, text, removedKeys, dotenvKey, processEnv }, () => after);
    } finally {
      console.log = realLog;
      for (const k of Object.keys(process.env)) if (!(k in saved)) delete process.env[k];
      Object.assign(process.env, saved);
      rmSync(dir, { recursive: true, force: true });
    }
  }
}

function versionCases(): void {
  const raws = ["6000.3.22f1", " 6000.3.9 ", "6000.3.22", "6000.3.22F1", "6000.3.22fx", "6000.3.22f1-extra", "6000.3", "v6000.3.22", "not-a-version", "", "١.٢.٣", "1.2.3ſ4", "1.2.3K5", "99999999999999999999.1.1", "007.08.09a0", "\ufeff1.2.3b3\n"];
  for (let i = 0; i < 80; i++) {
    const a = pick(raws);
    const b = pick(raws);
    rec.case(`compare ${i}`, "unity", { a, b }, () => {
      const [left, right] = [parseUnityVersion(a), parseUnityVersion(b)];
      return { left, right, order: left && right ? compareUnityVersions(left, right) : null };
    });
  }
  for (const platform of ["linux", "darwin", "win32"] as const) {
    for (const command of ["git", "npm"] as const) {
      rec.case(`invocation ${command} ${platform}`, "invocation", { command, platform }, () => {
        const { env, ...rest } = installerInvocation(command, platform);
        return { ...rest, prompt: env["GIT_TERMINAL_PROMPT"] ?? null };
      });
    }
  }
  for (const kind of ["core", "modules"] as const) {
    for (const source of ["configured-path", "sibling-checkout"] as const) {
      for (const commit of [null, "", "abcdef1"]) {
        const checkout = { path: "/x/y", source, version: null, commit };
        rec.case(`describe checkout ${kind} ${source} ${commit}`, "checkout", { kind, checkout }, () => ({
          line: describeFrameworkCheckout(kind, checkout),
          install: describeFrameworkInstall(kind),
        }));
      }
    }
  }
}

if (CAPITALS) {
  for (let i = 0; i < 60; i++) await record(`capitals ${i}`, randomWorld());
} else {
  setupCases();
  catalogCases();
  staticCases();
  reloadCases();
  versionCases();
  await fixedWorlds();
  for (let i = 0; i < 300; i++) await record(`matrix ${i}`, randomWorld());
  for (let i = 0; i < 110; i++) await record(`install ${i}`, installWorld());
}
process.env["PATH"] = startPath;
rec.write();
