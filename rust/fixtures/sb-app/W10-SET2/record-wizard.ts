// `strada setup` driven over a pipe: each answer is sent when its question has been printed.
// The wizard runs as a process of its own in a throwaway install, with fake `npm`, `xdg-open`,
// `git`, `claude` and `codex` on PATH. Every value is invented.
import { spawn } from "node:child_process";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import type { Case } from "./cases.ts";

const { cases } = (await import(process.env.SB_CASES ?? "./cases.ts")) as { cases: Case[] };
const here = dirname(fileURLToPath(import.meta.url));
const repository = join(here, "../../../../");
const root = realpathSync(process.env.HOME!);
const tsx = pathToFileURL(join(repository, "node_modules/tsx/dist/loader.mjs")).href;

const install = join(root, "install");
mkdirSync(install, { recursive: true });
cpSync(join(repository, "src"), join(install, "src"), { recursive: true });
cpSync(join(repository, "package.json"), join(install, "package.json"));
cpSync(join(here, "runner.ts"), join(install, "runner.ts"));
symlinkSync(join(repository, "node_modules"), join(install, "node_modules"));
// The portal in the copy is built only by the cases that say so.
rmSync(join(install, "src/channels/web/static"), { recursive: true, force: true });

const write = (path: string, text: string, mode?: number) => {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, text);
  if (mode !== undefined) chmodSync(path, mode);
};

const bin = join(root, "bin");
const script = (body: string) => `#!/bin/sh\necho "$(basename "$0") $* [cwd $(pwd)]" >> "$SB_COMMANDS"\n${body}\n`;
const build = 'mkdir -p web-portal/dist/assets && echo "<html><head></head><body></body></html>" > web-portal/dist/index.html && : > web-portal/dist/assets/app.js';
write(
  join(bin, "npm"),
  script(
    `case "$1 $2 $3" in "install --prefix web-portal") exit "\${SB_NPM_INSTALL:-0}";; "--prefix web-portal run") if [ -n "$SB_NPM_BUILDS" ]; then ${build}; fi; exit "\${SB_NPM_BUILD:-0}";; esac; exit 0`,
  ),
  0o755,
);
write(join(bin, "xdg-open"), script("exit 0"), 0o755);
write(
  join(bin, "git"),
  script(
    'case "$*" in *"submodule add"*) for last; do :; done; mkdir -p "$last/unity-package/com.strada.mcp"; echo \'{"name":"strada-mcp","version":"9.8.7"}\' > "$last/package.json"; echo \'{"name":"com.strada.mcp","version":"9.8.7"}\' > "$last/unity-package/com.strada.mcp/package.json";; esac; exit "${SB_GIT:-0}"',
  ),
  0o755,
);
for (const name of ["claude", "codex", "which"]) write(join(bin, name), "#!/bin/sh\nexit 1\n", 0o755);

const freePort = () =>
  new Promise<number>((resolve) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address() as { port: number };
      server.close(() => resolve(port));
    });
  });

const tree = (dir: string, under = ""): string[] =>
  existsSync(dir)
    ? readdirSync(dir)
        .sort()
        .flatMap((name) => {
          const path = join(dir, name);
          return statSync(path).isDirectory() ? tree(path, `${under}${name}/`) : [`${under}${name}`];
        })
    : [];

const read = (path: string) =>
  existsSync(path) && statSync(path).isFile() ? readFileSync(path, "utf8") : null;

const until = async (ready: () => boolean, what: string) => {
  const deadline = Date.now() + 60_000;
  while (!ready()) {
    if (Date.now() > deadline) throw new Error(`waited too long for ${what}`);
    await new Promise((done) => setTimeout(done, 10));
  }
};

async function run(c: Case) {
  const dir = join(root, "case");
  rmSync(dir, { recursive: true, force: true });
  rmSync(join(install, "web-portal"), { recursive: true, force: true });
  const home = join(dir, "home");
  const strada = join(home, ".strada");
  mkdirSync(strada, { recursive: true });
  const port = await freePort();
  const fill = (text: string) => text.split("<DIR>").join(dir).split("<PORT>").join(String(port));
  for (const [path, text] of Object.entries(c.files ?? {})) write(join(dir, path), fill(text));
  for (const [path, text] of Object.entries(c.portal ?? {})) write(join(install, "web-portal", path), text);
  if (c.built) {
    write(join(install, "web-portal/dist/index.html"), "<html><head></head><body></body></html>\n");
    write(join(install, "web-portal/dist/assets/app.js"), "");
  }
  const commands = join(dir, "commands.log");
  const requests = join(dir, "requests.log");

  let holder: ReturnType<typeof createServer> | undefined;
  if (c.occupy) {
    holder = createServer();
    await new Promise<void>((done) => holder!.listen(port, "127.0.0.1", done));
  }

  const env: Record<string, string> = {
    PATH: `${bin}:/usr/bin:/bin`,
    HOME: home,
    USERPROFILE: home,
    STRADA_HOME: strada,
    STRADA_SOURCE_CHECKOUT: "false",
    STRADA_INSTALL_ROOT: install,
    SETUP_WIZARD_PORT: String(port),
    TZ: "UTC",
    LANG: "en_US.UTF-8",
    SB_COMMANDS: commands,
    SB_REQUESTS: requests,
    SB_MODE: c.mode ?? "",
  };
  for (const [key, value] of Object.entries(c.env ?? {})) env[key] = fill(value);

  const child = spawn(
    process.execPath,
    ["--no-deprecation", "--import", tsx, "--import", pathToFileURL(join(here, "preload.mjs")).href, join(install, "runner.ts")],
    { cwd: home, env },
  );
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", (data) => (stdout += data));
  child.stderr.on("data", (data) => (stderr += data));
  child.stdin.on("error", () => {});
  const exited = new Promise<number | null>((done) => child.on("close", done));
  let seen = 0;
  let ended = false;
  for (const step of c.steps) {
    const [wait, send] = step;
    if (wait === "<requests>") {
      await until(() => (read(requests) ?? "").includes(send as string), `${c.name}: request`);
      continue;
    }
    if (wait === "<commands>") {
      await until(() => (read(commands) ?? "").includes(send as string), `${c.name}: command`);
      continue;
    }
    await until(
      () => stdout.indexOf(fill(wait), seen) >= 0 || child.exitCode !== null,
      `${c.name}: ${wait}\n${stdout}\n${stderr}`,
    );
    if (stdout.indexOf(fill(wait), seen) < 0) throw new Error(`${c.name}: left before ${wait}\n${stdout}\n${stderr}`);
    seen = stdout.indexOf(fill(wait), seen) + fill(wait).length;
    if (send === null) {
      child.stdin.end();
      ended = true;
    } else if (send.endsWith("<END>")) {
      child.stdin.end(fill(send.slice(0, -5)));
      ended = true;
    } else {
      child.stdin.write(`${fill(send)}\n`);
    }
  }
  if (c.kill) child.kill("SIGKILL");
  const timer = setTimeout(() => child.kill("SIGKILL"), 120_000);
  const code = await exited;
  clearTimeout(timer);
  if (!ended) child.stdin.destroy();
  if (holder) await new Promise((done) => holder!.close(done));

  // The two clocks, whose digits can hold the port's; folders innermost first; then the port.
  const mask = (text: string) =>
    text
      .replace(/([?&]\^?t=)\d+/g, "$1<T>")
      .replace(/(Generated by strada setup on )\S+/g, "$1<TS>")
      .split(dir).join("<DIR>")
      .split(install).join("<INSTALL>")
      .split(String(port)).join("<PORT>")
      .split(String(port + 1)).join("<PORT+1>");
  const envFile = read(join(strada, ".env"));
  return {
    stdout: mask(stdout),
    stderr: mask(stderr),
    code: c.kill ? null : code,
    dotenv: envFile === null ? null : mask(envFile),
    commands: mask(read(commands) ?? ""),
    requests: mask((read(requests) ?? "").replace("hanging\n", "")),
    files: tree(strada),
  };
}

const out = [];
const only = process.env.SB_SEED;
for (const c of cases) {
  if (only && !c.name.includes(only)) continue;
  out.push({ ...c, result: await run(c) });
  console.log(`recorded ${c.name}`);
}
writeFileSync(
  process.env.SB_REPLAY_OUT!,
  JSON.stringify({ node: process.versions.node, cases: out }, null, 1) + "\n",
);
