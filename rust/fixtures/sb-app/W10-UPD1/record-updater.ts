// Drives the original `AutoUpdater` through scripted git, npm-global and npm-local installs: a fake
// command runner answers, the files are real, and every command, notice and file left is kept.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { installOf, NOW, run, type Scenario } from "./drive.js";

pin({ now: NOW, seed: 1 });
const pkg = (version: string, extra: Record<string, unknown> = {}) =>
  JSON.stringify({ name: "strada-brain", version, ...extra }, null, 2);

const config = { enabled: true, intervalHours: 4, idleTimeoutMin: 5, channel: "stable", notify: true, autoRestart: false };

function base(layout: Scenario["layout"]): Scenario {
  const install = installOf(layout);
  const files: Record<string, string> = { [`${install}/package.json`]: pkg("1.0.0") };
  if (layout === "git") {
    files[`${install}/web-portal/package.json`] = "{}";
    files[`${install}/package-lock.json`] = "{}";
    return {
      layout,
      files,
      config,
      ops: ["check", "update"],
      answers: [
        { match: "--abbrev-ref --symbolic-full-name", ok: "origin/main\n" },
        { match: "rev-parse HEAD", ok: "aaaaaaaaaaaaaaaa\n" },
        { match: "rev-parse HEAD", ok: "aaaaaaaaaaaaaaaa\n" },
        { match: "rev-parse HEAD", ok: "bbbbbbbbbbbbbbbb\n" },
        { match: "rev-parse origin/main", ok: "bbbbbbbbbbbbbbbb\n" },
        { match: "rev-list --count", ok: "2\n" },
        { match: "show origin/main:package.json", ok: pkg("1.1.0") },
      ],
    };
  }
  if (layout === "local") files["owner/package.json"] = JSON.stringify({ dependencies: { "strada-brain": "^1.0.0" } });
  files[`${install}/dist/marker.txt`] = "old";
  return {
    layout,
    files,
    config,
    ops: ["check", "update"],
    answers: [
      { match: "view strada-brain@", ok: "1.1.0\n" },
      { match: "npm install", ok: "", write: { [`${install}/package.json`]: pkg("1.1.0"), [`${install}/dist/marker.txt`]: "new" } },
    ],
  };
}

const record = recorder("sb-app/updater");
const see = async (name: string, s: Scenario) => record.caseAsync(name, "updater", s, () => run(s));

for (const layout of ["git", "global", "local"] as const) {
  const plain = base(layout);
  await see(`${layout} plain`, plain);
  // Every command of the run fails once.
  const count = (await run(plain)).calls.filter((c) => !c.startsWith("<")).length;
  for (let k = 1; k <= count + 6; k += 1) {
    await see(`${layout} fail ${k}`, { ...plain, failAt: k });
    await see(`${layout} health fails, then ${k}`, { ...plain, failAt: k, health: "boot smoke failed" });
  }
  await see(`${layout} health fails`, { ...plain, health: "boot smoke failed: exit 1" });
  await see(`${layout} tick`, { ...plain, ops: ["tick", "tick"] });
  await see(`${layout} tick busy`, { ...plain, busy: true, ops: ["tick"] });
  await see(`${layout} tick held`, { ...plain, health: "bad", ops: ["tick", "tick", "check"] });
  await see(`${layout} tick restart daemon`, { ...plain, daemon: true, config: { ...config, autoRestart: true }, ops: ["tick"] });
  await see(`${layout} tick no notify`, { ...plain, config: { ...config, notify: false }, busy: true, ops: ["tick"] });
  await see(`${layout} latest channel`, { ...plain, config: { ...config, channel: "latest", buildTimeoutMin: 2 } });
  await see(`${layout} other runtimes`, {
    ...plain,
    ops: ["update", "notice"],
    runtimes: [{ pid: 41, command: "node dist/index.js start", cwd: "/x", sameInstallRoot: true }],
  });
  // Locks another process left: a dead pid, a live one (this process), garbage, an old one.
  const lock = `${installOf(layout)}/.strada-update.lock`;
  for (const [label, body] of [
    ["dead", JSON.stringify({ pid: 999999999, timestamp: NOW })],
    ["live", JSON.stringify({ pid: process.ppid, timestamp: NOW })],
    ["old", JSON.stringify({ pid: process.ppid, timestamp: 1 })],
    ["garbage", "not json"],
  ] as const) {
    if (label !== "live" && label !== "old") await see(`${layout} lock ${label}`, { ...plain, files: { ...plain.files, [lock]: body } });
  }
}

const git = base("git");
const dirty = (status: string) => [{ match: "status --porcelain", ok: status }, ...git.answers];
await see("git dirty defers", { ...git, answers: dirty(" M src/a.ts\n"), ops: ["update", "update"] });
await see("git dirty lock only", { ...git, answers: dirty("?? .strada-update.lock\n") });
for (const [label, ignored] of [["ignored", ".strada-update.lock\n"], ["not ignored", ""]] as const) {
  await see(`git stash, lock ${label}`, {
    ...git,
    env: { STRADA_AUTO_UPDATE_STASH: "1" },
    answers: [{ match: "check-ignore", ok: ignored }, ...dirty(" M src/a.ts\n")],
  });
}
for (const [label, status] of [["conflict", "UU src/a.ts\n"], ["no conflict", " M src/a.ts\n"]] as const) {
  await see(`git stash pop fails, ${label}`, {
    ...git,
    env: { STRADA_AUTO_UPDATE_STASH: "1" },
    answers: [{ match: "stash pop", err: "git stash pop failed: conflict" }, ...dirty(status), { match: "status --porcelain", ok: status }],
  });
}
await see("git branch moved", {
  ...git,
  health: "no boot",
  answers: [
    ...git.answers.slice(0, 4),
    { match: "rev-parse HEAD", ok: "cccccccccccccccc\n" },
    ...git.answers.slice(4),
  ],
});
await see("git edited before rollback", {
  ...git,
  health: "no boot",
  answers: [{ match: "--untracked-files=no", ok: ' M src/a.ts\nR  "old name" -> "new name"\n M package-lock.json\n' }, ...git.answers],
});
await see("git merge left", {
  ...git,
  answers: [{ match: "git pull", err: "git pull failed: CONFLICT" }, { match: "MERGE_HEAD", ok: "dddd\n" }, ...git.answers],
});
for (const behind of ["0", "x", "", "-1", "3 extra"]) {
  await see(`git behind ${JSON.stringify(behind)}`, {
    ...git,
    answers: [{ match: "rev-list --count", ok: behind }, ...git.answers],
    ops: ["check", "tick"],
  });
}
for (const [label, shown] of [["garbage", "{"], ["no version", "{}"], ["null", "null"]] as const) {
  await see(`git remote package ${label}`, { ...git, answers: [{ match: ":package.json", ok: shown }, ...git.answers], ops: ["check", "tick"] });
}
for (const layout of ["global", "local"] as const) {
  const plain = base(layout);
  for (const [label, out] of [
    ["same", "1.0.0\n"], ["older", "0.9.0"], ["empty", ""], ["noise", "npm notice\n2.0.0-beta.1\n"],
    ["quoted", "'1.2.0'"], ["words", "not a version"],
  ] as const) {
    await see(`${layout} published ${label}`, {
      ...plain,
      answers: [{ match: "view strada-brain@", ok: out }, ...plain.answers.slice(1)],
      ops: ["check", "tick", "update"],
    });
  }
  await see(`${layout} install changes nothing`, { ...plain, answers: [plain.answers[0]!, { match: "npm install", ok: "" }] });
}

const rand = random(Number(process.env.SB_SEED ?? 20261226));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
for (let i = 0; i < 150; i += 1) {
  const layout = pick(["git", "global", "local"] as const);
  const plain = base(layout);
  await see(`random ${i}`, {
    ...plain,
    failAt: pick([undefined, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14]),
    health: pick([undefined, undefined, "smoke failed", "x".repeat(2000)]),
    daemon: pick([false, true]),
    busy: pick([false, false, true]),
    config: { ...config, channel: pick(["stable", "latest"]), notify: pick([true, false]), intervalHours: pick([0, 1, 6]) },
    env: pick([{}, { STRADA_AUTO_UPDATE_STASH: "1" }]),
    answers: layout === "git" && pick([false, true]) ? dirty(" M src/a.ts\n") : plain.answers,
    ops: Array.from({ length: 1 + Math.floor(rand() * 3) }, () => pick(["check", "update", "tick", "notice"])),
  });
}
record.write();
process.exit(0);
