// Starts one daemon, the original or the port, in a throwaway install and home: the sources and
// the built portal, fake programs that sign in or publish first on PATH, and a local model
// endpoint.
import { spawn } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const repository = fileURLToPath(new URL("../../../../", import.meta.url)).replace(/[\\/]$/, "");
const windows = process.platform === "win32";

/** A port nothing listens on now. */
export async function freePort() {
  const server = createServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

export async function prepare({ configured, sinkUrl, webPort, dashboardPort, extraEnv = [] }) {
  if (!existsSync(join(repository, "web-portal", "dist", "index.html"))) {
    throw new Error("the portal is not built: npm --prefix web-portal ci && npm --prefix web-portal run build");
  }
  const root = realpathSync(mkdtempSync(join(tmpdir(), "p-")));
  const install = join(root, "install");
  const home = join(root, "home");
  const project = join(root, "project");
  const bin = join(root, "bin");
  for (const folder of [install, home, join(project, "Assets"), join(project, "ProjectSettings"), join(project, "Packages"), bin, join(home, ".strada")]) {
    mkdirSync(folder, { recursive: true });
  }
  for (const part of ["src", "scripts", "bin", "strada.js", "package.json"]) cpSync(join(repository, part), join(install, part), { recursive: true });
  cpSync(join(repository, "web-portal", "dist"), join(install, "web-portal", "dist"), { recursive: true });
  symlinkSync(join(repository, "node_modules"), join(install, "node_modules"), windows ? "junction" : "dir");
  writeFileSync(join(project, "Packages", "manifest.json"), '{"dependencies":{}}\n');
  writeFileSync(join(project, "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.0f1\n");
  // `npm` answers the launcher's `--version` and does nothing else; what it was asked is kept.
  const calls = join(root, "npm-calls");
  for (const program of ["gh", "npm", "claude", "codex"]) {
    writeFileSync(join(bin, program), program === "npm" ? `#!/bin/sh\necho "$*" >> "${calls}"\n[ "$1" = --version ] && echo 11.0.0\nexit 0\n` : "#!/bin/sh\nexit 1\n");
    chmodSync(join(bin, program), 0o755);
    if (windows) writeFileSync(join(bin, `${program}.cmd`), program === "npm" ? "@if \"%1\"==\"--version\" echo 11.0.0\r\n@exit /b 0\r\n" : "@exit /b 1\r\n");
  }
  const shared = [
    `WEB_CHANNEL_PORT=${webPort}`,
    `DASHBOARD_PORT=${dashboardPort}`,
    "AUTO_UPDATE_ENABLED=false",
    "MODEL_INTELLIGENCE_ENABLED=false",
    `LOG_FILE=${join(home, "strada.log")}`,
    ...extraEnv,
  ];
  const own = configured
    ? [
        "PROVIDER_CHAIN=opencode",
        `OPENCODE_API_KEY=sk-${"invented-key-for-a-recording"}`,
        `UNITY_PROJECT_PATH=${project}`,
        "RAG_ENABLED=false",
        "LANGUAGE_PREFERENCE=en",
      ]
    : [];
  writeFileSync(join(home, ".strada", ".env"), [...own, ...shared, ""].join("\n"));
  return { root, install, home, project, bin, sinkUrl, webPort };
}

/** Starts the daemon of `world`; `lines` fills with what it prints. */
export function startDaemon(world, engine) {
  const node = process.execPath;
  const env = {
    PATH: [world.bin, dirname(node), windows ? process.env.PATH : "/usr/local/bin:/usr/bin:/bin"].join(delimiter),
    HOME: world.home,
    USERPROFILE: world.home,
    STRADA_HOME: join(world.home, ".strada"),
    // State and `.env` live in STRADA_HOME, as for an installed package.
    STRADA_SOURCE_CHECKOUT: "false",
    TMPDIR: world.root,
    TZ: "UTC",
    LANG: "en_US.UTF-8",
    OPENCODE_BASE_URL: world.sinkUrl,
    SETUP_WIZARD_PORT: String(world.webPort),
    ...(windows ? { TEMP: world.root, TMP: world.root, SystemRoot: process.env.SystemRoot, ComSpec: process.env.ComSpec, PATHEXT: process.env.PATHEXT, APPDATA: join(world.home, "AppData"), LOCALAPPDATA: join(world.home, "AppData", "Local") } : {}),
  };
  let program = node;
  // Each engine is entered as a person enters it: the launcher, and the program the launcher
  // hands to with `STRADA_ENGINE=rust` (`scripts/native-binary.mjs`, `handOff`).
  let args = [join(world.install, "strada.js"), "start", "--channel", "web"];
  if (engine === "port") {
    program = process.env.SB_PORT_BINARY ?? join(repository, "rust", "target", "debug", "strada");
    args = ["start", "--channel", "web"];
    Object.assign(env, { STRADA_ENGINE: "rust", STRADA_NATIVE_ROOT: world.install, STRADA_NODE_PATH: node });
  }
  const child = spawn(program, args, { cwd: world.project, env, stdio: ["ignore", "pipe", "pipe"] });
  const lines = [];
  for (const stream of [child.stdout, child.stderr]) {
    stream.setEncoding("utf8");
    stream.on("data", (text) => lines.push(text));
  }
  const ended = new Promise((resolve) => child.on("exit", (code, signal) => resolve(signal ?? code)));
  return {
    child,
    lines,
    output: () => lines.join(""),
    async stop() {
      child.kill("SIGTERM");
      const timer = setTimeout(() => child.kill("SIGKILL"), 20_000);
      await ended;
      clearTimeout(timer);
    },
  };
}

export function remove(world) {
  rmSync(world.root, { recursive: true, force: true, maxRetries: 5 });
}

export const log = (world) => {
  try {
    return readFileSync(join(world.home, "strada.log"), "utf8");
  } catch {
    return "";
  }
};
