// Runs `strada ...` as a process: the original entry point, in a throwaway home, against a fake
// dashboard on this machine (or none), with a fake `git` first on PATH. Every value is invented.
//
// In a case `<home>` stands for its folder, `<port>` for the dashboard's port, `<credential>`
// for where the operator credential lives, `{NOW-3d}` for that long ago and `{WEEK-1}` for the
// start of the week before this one, in milliseconds.
import { spawn } from "node:child_process";
import {
  chmodSync,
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
import { delimiter, dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import Database from "better-sqlite3";
import { operatorCredentialPath } from "../../../../src/core/operator-credential.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { MigrationRunner } from "../../../../src/learning/storage/migrations/index.js";
import { migration001CrossSessionProvenance } from "../../../../src/learning/storage/migrations/001-cross-session-provenance.js";
import { MetricsStorage } from "../../../../src/metrics/metrics-storage.js";
import { lay, windows } from "../W10-SET1/windows.js";

const repository = fileURLToPath(new URL("../../../../", import.meta.url));
const preload = (path: string): string => pathToFileURL(join(repository, path)).href;

export interface Answer {
  status?: number;
  body?: unknown;
  drop?: boolean;
}

export interface Setup {
  argv: string[];
  /** `.strada/.env` beyond the provider key and the project path; `null`: no `.env` at all. */
  env?: string | null;
  /** More variables of the process itself. */
  processEnv?: Record<string, string>;
  /** Path under the home -> content, `-> target` for a link, `dir` for a folder. */
  files?: Record<string, string>;
  /** Files under the home that may be run. */
  programs?: Record<string, string>;
  /** The fake dashboard's table; `"closed"`: configured, but nothing listens. */
  dashboard?: Record<string, Answer[]> | "closed";
  /** The operator credential file; `"ok"`: one naming the fake dashboard. */
  credential?: string;
  /** SQL run on a fresh `learning.db`. */
  seed?: string[];
  /** The cross-session migration has run before the seed. */
  migrated?: boolean;
  columns?: number;
  errColumns?: number;
  /** Ctrl-C once standard error says the command waits. */
  interrupt?: boolean;
  /** Queries of `learning.db` afterwards. */
  queries?: string[];
  /** Files under the home shown afterwards; `null` in the result: not there. */
  shows?: string[];
  registry?: { status: number; statusText: string; body: string };
}

export const KEY = `made-up-key`;
export const TOKEN = "t".repeat(43);
const DAY = 86_400_000;
// Nothing listens here; the configuration wants a port above 1023.
const CLOSED = "1999";

async function seeded(dbPath: string, setup: Setup): Promise<void> {
  mkdirSync(dirname(dbPath), { recursive: true });
  const learning = new LearningStorage(dbPath);
  learning.initialize();
  if (setup.migrated) {
    new MigrationRunner(learning.getDatabase()!, dbPath).run([migration001CrossSessionProvenance]);
  }
  learning.close();
  const metrics = new MetricsStorage(dbPath);
  metrics.initialize();
  metrics.close();
  const db = new Database(dbPath);
  for (const sql of setup.seed ?? []) db.exec(ago(sql));
  db.close();
}

export const ago = (text: string): string =>
  text
    .replace(/\{NOW-(\d+(?:\.\d+)?)d\}/g, (_, days: string) => String(Math.round(Date.now() - Number(days) * DAY)))
    .replace(/\{WEEK-(\d+)\}/g, (_, weeks: string) => String((Math.floor(Date.now() / (7 * DAY)) - Number(weeks)) * 7 * DAY));

export async function run(setup: Setup): Promise<unknown> {
  const made = mkdtempSync(join(tmpdir(), "c-"));
  const home = realpathSync(made);
  const scratch = mkdtempSync(join(tmpdir(), "t-"));
  mkdirSync(join(home, ".strada"), { recursive: true });
  mkdirSync(join(home, "unity/Assets"), { recursive: true });
  mkdirSync(join(home, "bin"));
  const credentialPath = operatorCredentialPath(join(home, ".strada"), repository.replace(/\/$/, ""));

  let server: ReturnType<typeof spawn> | undefined;
  let port = CLOSED;
  const log = join(scratch, "requests");
  writeFileSync(log, "");
  if (setup.dashboard !== undefined && setup.dashboard !== "closed") {
    const routes = join(scratch, "routes.json");
    const portFile = join(scratch, "port");
    writeFileSync(routes, JSON.stringify(setup.dashboard));
    server = spawn(process.execPath, [join(repository, "rust/fixtures/sb-app/W10-CLI1/dashboard.mjs"), routes, log, portFile], {
      env: { PATH: process.env["PATH"]! },
      stdio: "inherit",
    });
    const until = Date.now() + 60_000;
    while (!existsSync(portFile) || readFileSync(portFile, "utf8") === "") {
      if (Date.now() > until) throw new Error("the fake dashboard did not start");
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    port = readFileSync(portFile, "utf8");
  }

  const fill = (text: string): string =>
    ago(text).replaceAll("<home>", home).replaceAll("<port>", port).replaceAll("<credential>", credentialPath);
  const place = (path: string, content: string, mode: number): void => {
    mkdirSync(dirname(join(home, path)), { recursive: true });
    if (content === "dir") mkdirSync(join(home, path), { recursive: true });
    else if (content.startsWith("-> ")) symlinkSync(fill(content.slice(3)), join(home, path));
    else {
      writeFileSync(join(home, path), fill(content));
      chmodSync(join(home, path), mode);
    }
  };
  if (setup.env !== null) {
    const dashboard = setup.dashboard === undefined ? "" : `DASHBOARD_ENABLED=true\nDASHBOARD_PORT=${port}\n`;
    place(".strada/.env", `ANTHROPIC_API_KEY=${KEY}\nUNITY_PROJECT_PATH=<home>/unity\n${dashboard}${setup.env ?? ""}`, 0o600);
  }
  for (const [path, content] of Object.entries(setup.files ?? {})) place(path, content, 0o644);
  for (const [path, content] of Object.entries(setup.programs ?? {})) {
    place(path, content, 0o755);
    // A spawn on Windows finds a program, never a script.
    lay(join(home, path));
  }
  if (setup.credential !== undefined) {
    const content = setup.credential === "ok"
      ? `${JSON.stringify({ baseUrl: "http://127.0.0.1:<port>", pid: 4242, token: TOKEN })}\n`
      : setup.credential;
    mkdirSync(dirname(credentialPath), { recursive: true });
    if (content === "dir") mkdirSync(credentialPath);
    else writeFileSync(credentialPath, fill(content), { mode: 0o600 });
  }
  const dbPath = join(home, ".strada/.strada-memory/learning.db");
  if (setup.seed !== undefined || setup.queries !== undefined) await seeded(dbPath, setup);

  const env: Record<string, string> = {
    PATH: `${join(home, "bin")}:/usr/bin:/bin`,
    HOME: home,
    TMPDIR: scratch,
    TZ: "UTC",
    LANG: "en_US.UTF-8",
    NODE_OPTIONS: "--no-deprecation",
    STRADA_SOURCE_CHECKOUT: "false",
    STRADA_LAUNCH_CWD: home,
    SB_PORT: port,
  };
  // `os.homedir()` reads USERPROFILE, which Windows would otherwise hand on from this process.
  if (windows) {
    const path = process.env["PATH"]!.split(delimiter);
    const git = path.find((dir) => dir !== "" && existsSync(join(dir, "git.exe")));
    Object.assign(env, {
      PATH: [join(home, "bin"), git].filter(Boolean).join(delimiter),
      USERPROFILE: home,
      LOCALAPPDATA: home,
      STRADA_HOME: join(home, ".strada"),
      TEMP: scratch,
      TMP: scratch,
    });
  }
  for (const [key, value] of Object.entries(setup.processEnv ?? {})) env[key] = fill(value);
  if (setup.columns !== undefined) env["SB_COLUMNS"] = String(setup.columns);
  if (setup.errColumns !== undefined) env["SB_ERR_COLUMNS"] = String(setup.errColumns);
  if (setup.registry !== undefined) env["SB_REGISTRY"] = JSON.stringify(setup.registry);

  const child = spawn(
    process.execPath,
    [
      "--import", "tsx",
      "--import", preload("rust/fixtures/sb-app/W10-CLI1/net.mjs"),
      "--import", preload("rust/fixtures/sb-app/tty.mjs"),
      ...(windows && setup.interrupt ? ["--import", preload("rust/fixtures/sb-app/W10-CLI1/interrupt.mjs")] : []),
      "src/index.ts",
      ...setup.argv.map(fill),
    ],
    { cwd: repository, env, stdio: ["ignore", "pipe", "pipe"] },
  );
  const out: Buffer[] = [];
  const err: Buffer[] = [];
  let interrupted = false;
  child.stdout.on("data", (chunk: Buffer) => out.push(chunk));
  child.stderr.on("data", (chunk: Buffer) => {
    err.push(chunk);
    if (!windows && setup.interrupt && !interrupted && Buffer.concat(err).includes("Waiting for job")) {
      interrupted = true;
      child.kill("SIGINT");
    }
  });
  const limit = setTimeout(() => child.kill("SIGKILL"), 120_000);
  const code = await new Promise((resolve) => child.on("close", (status, signal) => resolve(signal ?? status)));
  clearTimeout(limit);
  server?.kill("SIGKILL");

  const clean = (text: string): string => {
    let cleaned = text.replaceAll(credentialPath, "<credential>").replaceAll(repository.replace(/\/$/, ""), "<repository>");
    cleaned = cleaned.replaceAll(home, "<home>").replaceAll(made, "<home>");
    cleaned = cleaned.replaceAll(`127.0.0.1:${port}`, "127.0.0.1:<port>");
    return cleaned;
  };
  const result: Record<string, unknown> = {
    stdout: clean(Buffer.concat(out).toString("utf8")),
    stderr: clean(Buffer.concat(err).toString("utf8")),
    code,
    requests: readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(clean(line))),
  };
  if (setup.queries !== undefined) {
    const db = new Database(dbPath);
    result["queried"] = setup.queries.map((sql) => db.prepare(sql).all());
    db.close();
  }
  if (setup.shows !== undefined) {
    result["shown"] = setup.shows.map((path) => {
      try {
        const full = join(home, path);
        return clean(readFileSync(full, "utf8"));
      } catch (error) {
        return (error as NodeJS.ErrnoException).code === "EISDIR" ? "dir" : null;
      }
    });
  }
  rmSync(made, { recursive: true, force: true });
  rmSync(scratch, { recursive: true, force: true });
  return result;
}
