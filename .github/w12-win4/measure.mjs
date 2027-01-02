// Temporary (W12-WIN4 .5): what the boot smoke leaves behind for a daemon that answers 500,
// original and port, on this system.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const repo = process.cwd();
const port = resolve("rust/target/debug/strada-dev.exe");
const daemon = readFileSync("rust/fixtures/sb-devtools/W11-REL1/worlds/daemon.mjs", "utf8").replace("__MODE__", "health-500");
const sides = { original: [process.execPath, [join(repo, "scripts/ci/boot-smoke.mjs")]], port: [port, ["boot-smoke"]] };
let at = 22100;
for (const [side, [program, args]] of Object.entries(sides)) {
  const seen = new Map();
  for (let i = 0; i < 150; i += 1) {
    const root = realpathSync.native(mkdtempSync(join(process.env.RUNNER_TEMP, "w12-")));
    for (const dir of ["tmp", "home", "dist"]) mkdirSync(join(root, dir));
    writeFileSync(join(root, "package.json"), '{"name":"invented","version":"1.2.3","type":"module"}');
    writeFileSync(join(root, "dist/index.js"), daemon);
    symlinkSync(join(repo, "node_modules"), join(root, "node_modules"), "junction");
    at += 10;
    const ran = spawnSync(program, args, {
      cwd: root,
      encoding: "utf8",
      timeout: 120_000,
      env: {
        PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, TEMP: join(root, "tmp"), TMP: join(root, "tmp"),
        HOME: join(root, "home"), USERPROFILE: join(root, "home"), STRADA_DEV_REPO_ROOT: root,
        BOOT_SMOKE_PORT: String(at), BOOT_SMOKE_TIMEOUT_S: "2", BOOT_SMOKE_ENTRY: join(root, "dist/index.js"),
      },
    });
    const left = readdirSync(join(root, "tmp")).filter((n) => n.startsWith("strada-"));
    const words = [...ran.stderr.matchAll(/\b(EBUSY|EPERM|ENOTEMPTY|EACCES)\b|^\s*at .*boot-smoke.*$/gm)].map((m) => m[1] ?? "stack");
    const under = left.length === 0 ? [] : readdirSync(join(root, "tmp", left[0]), { recursive: true }).slice(0, 12);
    const key = JSON.stringify({ code: ran.status, failed: ran.stderr.includes("boot-smoke FAILED: no ok /health within 2 s"), left: left.length, words: [...new Set(words)], under });
    seen.set(key, (seen.get(key) ?? 0) + 1);
    if (i === 0) console.log(`--- ${side}, first run, stderr:\n${ran.stderr.slice(-2500)}`);
  }
  for (const [key, count] of seen) console.log(`MEASURE ${side}: ${count} of 150 ${key}`);
}
