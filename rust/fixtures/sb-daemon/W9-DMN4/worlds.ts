// The invented worlds of the deployment recording: a project folder with its scripts, a fake
// git, an environment, a configuration and the steps taken in it. `$ROOT` stands for the
// project folder.

export type Json = Record<string, any>;

export const sh = (body: string) => `#!/bin/sh\n${body}\n`;

/** Answers `status` and `rev-parse` from the files beside it. */
const GIT = sh(`d=$(dirname "$0")
case "$1" in
status) cat "$d/status"; exit $(cat "$d/status.code") ;;
rev-parse) if [ -f "$d/hang" ]; then exec sleep 60; fi; cat "$d/branch"; exit $(cat "$d/branch.code") ;;
esac`);

interface GitState { status?: string; statusCode?: number; branch?: string; branchCode?: number; hang?: boolean }

export function git(state: GitState = {}): Json[] {
  const files: Json[] = [
    { path: "bin/git", body: GIT, mode: 0o755 },
    { path: "bin/status", body: state.status ?? "" },
    { path: "bin/status.code", body: String(state.statusCode ?? 0) },
    { path: "bin/branch", body: state.branch ?? "main\n" },
    { path: "bin/branch.code", body: String(state.branchCode ?? 0) },
  ];
  if (state.hang) files.push({ path: "bin/hang", body: "" });
  return files;
}

export const script = (name: string, body: string, mode = 0o755): Json => ({ path: `scripts/${name}`, body: sh(body), mode });
export const test = (body: string, name = "bin/check"): Json => ({ path: name, body: sh(body), mode: 0o755 });

export const BASE_ENV = {
  PATH: "$ROOT/bin:/usr/bin:/bin",
  HOME: "$ROOT/home",
  SHELL: "/bin/invented-shell",
  LANG: "tr_TR.UTF-8",
  TERM: "dumb",
  NODE_ENV: "staging",
  UNRELATED_SETTING: "never for a deploy script",
};

export const BASE_CONFIG = {
  enabled: true,
  scriptPath: "scripts/deploy.sh",
  testCommand: "./bin/check",
  targetBranch: "main",
  requireCleanGit: true,
  testTimeoutMs: 600000,
  executionTimeoutMs: 600000,
  cooldownMinutes: 30,
  notificationUrgency: "high",
};

export interface World {
  config?: Json; env?: Json; files?: Json[]; links?: Json[]; root?: string; steps: unknown[][];
  /** Parts of log messages the logger throws at. */
  refuses?: string[];
  /** Every approval request is approved as it is announced. */
  eager?: boolean;
}

export const worlds: Record<string, World> = {};
const world = (name: string, w: World) => {
  if (worlds[name]) throw new Error(name);
  worlds[name] = w;
};

/** Worlds whose outcome is the system's own, kept in a fixture of their own. */
export const systemWorlds: Record<string, World> = {};
const system = (name: string, w: World) => { systemWorlds[name] = w; };

export const deploy = (body = "echo deployed") => [script("deploy.sh", body), test("exit 0"), ...git()];
export const once = [["propose"], ["execute", 0, "alice"], ["history"], ["stats"]];

// ── readiness ──
world("ready", { files: deploy(), steps: [["check"], ["check"], ["check", true], ["invalidate"], ["check"]] });
world("test fails", { files: [...deploy(), test("echo 'one suite broke' >&2\nexit 7", "bin/fails")], config: { testCommand: "./bin/fails" }, steps: [["check"]] });
world("test fails loudly", { files: [...deploy(), test("i=0; while [ $i -lt 40 ]; do printf 'abcdefgh\\303\\251 ' >&2; i=$((i+1)); done; exit 1", "bin/loud")], config: { testCommand: "./bin/loud" }, steps: [["check"]] });
world("test fails, astral at the cut", { files: [...deploy(), { path: "bin/err", body: "x".repeat(199) + "😀tail" }, test("cat bin/err >&2; exit 1", "bin/astral")], config: { testCommand: "./bin/astral" }, steps: [["check"]] });
world("test killed by a signal", { files: [...deploy(), test("kill -TERM $$", "bin/killed")], config: { testCommand: "./bin/killed" }, steps: [["check"]] });
world("test runs out of time", { files: [...deploy(), test("exec sleep 100", "bin/slow")], config: { testCommand: "./bin/slow", testTimeoutMs: 700 }, steps: [["check"]] });
world("test command is missing", { files: deploy(), config: { testCommand: "./bin/nowhere --fast" }, steps: [["check"]] });
world("test command is not executable", { files: [...deploy(), { path: "bin/plain", body: "exit 0\n" }], config: { testCommand: "./bin/plain" }, steps: [["check"]] });
world("quoting", {
  files: [...deploy(), test('for a in "$@"; do printf "<%s>" "$a" >&2; done; exit 2', "bin/two words")],
  config: { testCommand: `  "./bin/two words" 'a b' c\\ d "e\\"f" '' g""h  \\\\ "i'j" \u00a0k\u2028l  ` },
  steps: [["check"]],
});
for (const [name, testCommand] of [["unmatched double", 'npm run "broken'], ["unmatched single", "a 'b"], ["trailing backslash", "a \\"], ["empty", ""], ["blank", "   "], ["only quotes", `""`]]) {
  world(`test command: ${name}`, { files: deploy(), config: { testCommand }, steps: [["check"]] });
}
world("dirty tree", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ status: " M src/a.ts\n?? b\n" })], steps: [["check"]] });
world("status of spaces only", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ status: "\n \u00a0\ufeff\n" })], steps: [["check"]] });
world("status fails", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ statusCode: 128 })], steps: [["check"]] });
world("other branch", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ branch: "topic\n" })], steps: [["check"]] });
world("rev-parse fails", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ branchCode: 1 })], steps: [["check"]] });
world("rev-parse hangs", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ hang: true })], steps: [["check"]] });
world("no git", { files: deploy(), env: { PATH: "$ROOT/nothing-here" }, steps: [["check"]] });
world("clean tree not required", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ status: " M a\n" })], config: { requireCleanGit: false }, steps: [["check"]] });
world("everything wrong", { files: [test("exit 1"), ...git({ status: "x", branch: "dev" })], config: { scriptPath: undefined, targetBranch: "release/1" }, steps: [["check"]] });
world("empty script path", { files: deploy(), config: { scriptPath: "" }, steps: [["check"], ...once] });

// ── paths ──
const PATHS = ["scripts/deploy.sh", "scripts/../scripts/deploy.sh", "./scripts//deploy.sh", "$ROOT/scripts/deploy.sh", "", ".", "..", "../outside.sh", "/etc/passwd",
  "scripts/../../x", "scripts/missing.sh", "scripts/plain.sh", "scripts", "out.sh", "out-dir/passwd", "back.sh", "inner/deploy.sh", "loop.sh", "dangling.sh", "scripts/evil\u0000.sh", "scripts/deploy.sh/", "..scripts", "$ROOT-sibling/x.sh"];
const pathFiles = [...deploy(), script("plain.sh", "exit 0", 0o644), { path: "../outside.sh", body: sh("exit 0"), mode: 0o755 }, { path: "../elsewhere/passwd", body: "nobody\n", mode: 0o755 }];
const pathLinks = [
  { path: "out.sh", target: "$ROOT/../outside.sh" }, { path: "out-dir", target: "$ROOT/../elsewhere" }, { path: "back.sh", target: "scripts/deploy.sh" },
  { path: "inner", target: "scripts" }, { path: "loop.sh", target: "loop.sh" }, { path: "dangling.sh", target: "nowhere" },
];
world("paths", { files: pathFiles, links: pathLinks, steps: PATHS.map((p) => ["validate", p]) });
world("paths, root through a link", { files: pathFiles, links: [...pathLinks, { path: "../alias", target: "$ROOT" }], root: "$ROOT/../alias", steps: PATHS.map((p) => ["validate", p]) });
world("paths, root with a slash", { files: pathFiles, root: "$ROOT/", steps: [["validate", "scripts/deploy.sh"], ["validate", "."]] });
world("root is the file system", { files: pathFiles, root: "/", steps: [["validate", "bin/sh"], ["validate", "/"], ["validate", "."]] });
world("deploy through a link", { files: deploy("echo \"$0\""), links: pathLinks, config: { scriptPath: "inner/deploy.sh" }, steps: once });
world("script outside", { files: deploy(), config: { scriptPath: "../outside.sh" }, steps: once });
system("script is a directory", { files: deploy(), config: { scriptPath: "scripts" }, steps: once });
system("script is the root", { files: deploy(), config: { scriptPath: "." }, steps: once });
system("test command is the root folder", { files: deploy(), config: { testCommand: "/" }, steps: [["check"]] });
system("project root is a file", { files: deploy(), root: "$ROOT/scripts/deploy.sh", steps: [["validate", "scripts/deploy.sh"], ["check"], ["propose"], ["execute", 0], ["history"]] });
system("script has no shebang", { files: [...deploy(), { path: "scripts/bare.sh", body: "echo bare\n", mode: 0o755 }], config: { scriptPath: "scripts/bare.sh" }, steps: once });

// ── execution ──
world("succeeds", { files: deploy("echo \"$PWD\"; echo \"$DEPLOY_TRIGGER/$DEPLOY_APPROVED_BY\"; echo note >&2"), steps: once });
world("approver not given", { files: deploy(), steps: [["propose", "agent-7"], ["execute", 0], ["history"]] });
world("environment fallbacks", { files: deploy(), env: {}, steps: once });
world("environment left empty", { files: deploy(), env: { PATH: "", HOME: "", SHELL: "", LANG: "", TERM: "", NODE_ENV: "" }, steps: once });
world("approver with a null byte", { files: deploy(), steps: [["propose"], ["execute", 0, "a\u0000b"], ["history"]] });
world("fails", { files: deploy("echo out; echo 'it broke' >&2; exit 3"), steps: once });
world("fails silently", { files: deploy("echo out; exit 9"), steps: once });
world("fails by signal", { files: deploy("kill -KILL $$"), steps: once });
world("runs out of time", { files: deploy("exec sleep 100"), config: { executionTimeoutMs: 700 }, steps: once });
world("runs out of time after speaking", { files: deploy("echo started >&2; exec sleep 100"), config: { executionTimeoutMs: 6000 }, steps: once });
world("leaves a process behind", { files: deploy("sleep 3 & echo done"), steps: once });
world("output past the cap", { files: [...deploy("cat big; cat big >&2"), { path: "big", body: "0123456789".repeat(3000) }], steps: once });
world("error past the cap", { files: [...deploy("cat big >&2; exit 1"), { path: "big", body: "e".repeat(20000) }], steps: once });
world("astral at the output cap", { files: [...deploy("cat big"), { path: "big", body: "y".repeat(10239) + "😀 z" }], steps: once });
world("no script", { files: deploy(), config: { scriptPath: undefined }, steps: once });
world("script not executable", { files: [script("deploy.sh", "exit 0", 0o644), test("exit 0"), ...git()], steps: once });

export const hooks = (deployBody: string, verify: string | null, rollback: string | null, verifyMode = 0o755, rollbackMode = 0o755): World => ({
  files: [
    ...deploy(deployBody),
    ...(verify === null ? [] : [script("verify.sh", verify, verifyMode)]),
    ...(rollback === null ? [] : [script("rollback.sh", rollback, rollbackMode)]),
  ],
  config: { postScriptPath: "scripts/verify.sh", ...(rollback === null ? {} : { rollbackScriptPath: "scripts/rollback.sh" }) },
  steps: once,
});
world("verified", hooks("echo live", "echo ok", "echo never"));
world("verify fails, no rollback", hooks("echo live", "echo sick >&2; exit 1", null));
world("verify fails silently", hooks("echo live", "exit 1", null));
world("verify fails, rolled back", hooks("echo live", "echo sick >&2; exit 1", "echo restored"));
world("verify fails, rollback silent", hooks("echo live", "exit 1", "exit 0"));
world("verify cannot run", hooks("echo live", "exit 0", "echo restored", 0o644));
world("verify is missing", hooks("echo live", null, "echo restored"));
world("rollback fails", hooks("echo boom >&2; exit 1", "exit 0", "echo worse >&2; exit 2"));
world("rollback fails silently", hooks("exit 1", "exit 0", "exit 2"));
world("rollback cannot run", hooks("echo boom >&2; exit 1", "exit 0", "exit 0", 0o755, 0o644));
world("rollback is missing", hooks("exit 4", "exit 0", null));
world("rollback output after the cap", { ...hooks("cat big >&2; exit 1", "exit 0", "echo restored"), files: [...hooks("cat big >&2; exit 1", "exit 0", "echo restored").files!, { path: "big", body: "e".repeat(10230) }] });
world("rollback path empty", { files: deploy("exit 1"), config: { rollbackScriptPath: "", postScriptPath: "" }, steps: once });
world("cancelled", { ...hooks("touch started; exec sleep 100", "exit 0", "echo restored"), steps: [["propose"], ["cancel"], ["cancelDuring", 0, "started"], ["history"], ["stats"]] });
world("two at once", { files: deploy("touch started; while [ ! -f release ]; do sleep 0.02; done"), steps: [["propose"], ["propose"], ["while", 0, "started", "release", [["inProgress"], ["execute", 1, "dave"], ["execute", 0, "dave"], ["history"]]], ["inProgress"], ["history"], ["stats"]] });
world("unknown proposal", { files: deploy(), steps: [["execute", "no-such-id", "eve"], ["history"], ["stats"]] });
world("ledger", { files: [...deploy("exit 0")], steps: [["stats"], ["history"], ["propose", "one"], ["propose"], ["propose", ""], ["history", 2], ["history", 0], ["history", -1], ["history", 1.5], ["execute", 1, "frank"], ["interrupt", 0], ["stats", "HALF_OPEN"], ["reopen"], ["history"], ["stats"], ["reopen"]] });

// ── the trigger, the bridge and propose ──
export const flow = (w: Partial<World>, steps: unknown[][]): World => ({ files: deploy(), ...w, steps });
world("approved end to end", flow({}, [["state"], ["shouldFire"], ["ready"], ["shouldFire"], ["fire"], ["shouldFire"], ["state"], ["approve", "grace"], ["shouldFire"], ["state"], ["history"], ["stats"], ["audit"]]));
world("denied", flow({}, [["ready"], ["fire"], ["deny", "heidi"], ["state"], ["ready"], ["shouldFire"], ["shouldFire", 1800000], ["shouldFire", 1860000], ["history"]]));
world("expired", flow({ config: { cooldownMinutes: 0 } }, [["ready"], ["fire"], ["expire"], ["shouldFire"], ["shouldFire"], ["ready"], ["shouldFire", 5]]));
world("fired without readiness", flow({}, [["fire"], ["state"]]));
world("urgency low", flow({ config: { notificationUrgency: "low" } }, [["ready"], ["fire"]]));
world("urgency critical", flow({ config: { notificationUrgency: "critical" } }, [["ready"], ["fire"]]));
world("failures open the breaker", flow({ files: [...deploy("exit 1")] }, [["ready"], ["fire"], ["approve"], ["state"], ["ready"], ["shouldFire"], ["fire"], ["approve"], ["state"], ["stats"], ["ready"], ["shouldFire"], ["proposeNow"]]));
world("execution throws", flow({ files: [script("deploy.sh", "exit 0", 0o644), test("exit 0"), ...git()] }, [["ready"], ["fire"], ["approve"], ["history"], ["stats"], ["state"]]));
world("other approvals", flow({}, [["enqueue", "file_write", "nightly", { path: "a" }], ["approve"], ["enqueue", "deployment", "nightly", { proposalId: "x" }], ["approve"], ["enqueue", "deployment", "deploy-readiness", {}], ["approve"], ["enqueue", "deployment", "deploy-readiness", { proposalId: 5 }], ["deny"], ["enqueue", "deployment", "deploy-readiness", { proposalId: "" }], ["deny"], ["history"]]));
world("propose", flow({}, [["proposeNow"], ["start"], ["proposeNow"], ["proposeNow"], ["approve"], ["proposeNow"], ["history"]]));
world("propose when not ready", flow({ files: [script("deploy.sh", "exit 0"), test("exit 1"), ...git()] }, [["start"], ["proposeNow"], ["shouldFire"]]));
world("propose without a trigger", flow({}, [["proposeWithout"]]));
world("propose unregistered", flow({}, [["start"], ["unregistered"], ["proposeNow"], ["shouldFire"]]));
