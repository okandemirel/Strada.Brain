// The original's child processes on this machine: cases from stdin, answers to stdout, both JSON.
import { execFile, spawn, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { runBoundedProcess } from "../../../src/daemon/deployment/bounded-process.ts";
import { execFileNoThrow } from "../../../src/utils/execFileNoThrow.ts";
import { planTreeKill, runProcess } from "../../../src/utils/process-runner.ts";

process.removeAllListeners("warning");
process.on("warning", () => {});

const ops = {
  async run(c) {
    const env = c.path === undefined ? undefined : { ...process.env, PATH: c.path };
    const r = await runProcess({ command: c.file, args: c.args, cwd: c.cwd, timeoutMs: c.timeout, env });
    return [r.exitCode, r.stdout, r.stderr, r.timedOut];
  },
  async noThrow(c) {
    const extra = c.path === undefined ? undefined : { PATH: c.path };
    const r = await execFileNoThrow(c.file, c.args, c.timeout, extra, { cwd: c.cwd });
    return [r.exitCode, r.stdout, r.stderr, r.timedOut ?? null];
  },
  async bounded(c) {
    const env = c.path === undefined ? undefined : { ...process.env, PATH: c.path };
    const options = { command: c.file, args: c.args, cwd: c.cwd, timeoutMs: c.timeout, env, maxOutputChars: 1e6 };
    const r = await runBoundedProcess(options);
    return [r.exitCode, r.signal, r.stdout, r.stderr, r.timedOut, r.error?.message ?? null];
  },
  sync(c) {
    const env = { ...process.env, PATH: c.path };
    const r = spawnSync(c.file, c.args, { cwd: c.cwd, env, stdio: ["ignore", "pipe", "pipe"], encoding: "utf8" });
    return [r.status, r.stdout, r.stderr, r.error?.code ?? null];
  },
  shell(c) {
    const own = process.env.comspec;
    if (c.comspec !== undefined) process.env.comspec = c.comspec;
    return new Promise((resolve) => {
      execFile(c.file, c.args, { shell: true, cwd: c.cwd, timeout: c.timeout }, (e, stdout, stderr) => {
        resolve([e?.message ?? null, e?.code ?? null, e?.killed ?? false, stdout, stderr]);
      });
      process.env.comspec = own;
    });
  },
  taskkill(c) {
    const kept = [process.env.SystemRoot, process.env.windir];
    delete process.env.SystemRoot;
    delete process.env.windir;
    process.env[c.args[0]] = c.args[1];
    const { command } = planTreeKill("win32", 1, "SIGTERM");
    delete process.env[c.args[0]];
    [process.env.SystemRoot, process.env.windir] = kept;
    return command;
  },
  async signal(c) {
    const child = spawn(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { stdio: "ignore" });
    await new Promise((resolve) => child.once("spawn", resolve));
    const gone = new Promise((resolve) => child.once("exit", resolve));
    let said = "ok";
    try {
      process.kill(child.pid, c.number);
    } catch (e) {
      said = e.code;
    }
    if (said === "ok" && c.number !== 0) await gone;
    child.kill("SIGKILL");
    return said;
  },
};

const answers = [];
for (const c of JSON.parse(readFileSync(0, "utf8"))) {
  try {
    answers.push(await ops[c.op](c));
  } catch (e) {
    answers.push(["threw", e.name, e.code ?? null, e.message]);
  }
}
process.stdout.write(JSON.stringify(answers));
