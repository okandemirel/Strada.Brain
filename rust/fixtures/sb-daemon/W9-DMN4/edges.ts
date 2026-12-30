// Worlds of the independent check: a logger that throws, a database that fails, calls that
// meet, odd texts and odd times. In these worlds each log line also says in which microtask
// turn it came.
import { deploy, flow, git, hooks, once, script, sh, test, type World } from "./worlds.js";

export const edgeWorlds: Record<string, World> = {};
const edge = (name: string, w: World) => {
  if (edgeWorlds[name]) throw new Error(name);
  edgeWorlds[name] = w;
};

const WAITS = "touch started; while [ ! -f release ]; do sleep 0.02; done";
const during = (...steps: unknown[][]) => ["while", 0, "started", "release", steps];

// ── a logger that throws ──
const refused = (message: string, w: World) => edge(`log refuses: ${message}`, { ...w, refuses: [message] });
refused("Deployment completed successfully", { files: deploy(), steps: once });
refused("Deployment failed", hooks("echo boom >&2; exit 1", "exit 0", "echo restored"));
refused("Post-verify script failed", hooks("echo live", "echo sick >&2; exit 1", "echo restored"));
refused("Running rollback script", hooks("echo boom >&2; exit 1", "exit 0", "echo restored"));
refused("Rollback completed", hooks("echo boom >&2; exit 1", "exit 0", "echo restored"));
refused("Rollback failed", hooks("echo boom >&2; exit 1", "exit 0", "echo worse >&2; exit 2"));
refused("Rollback script error", hooks("exit 4", "exit 0", "exit 0", 0o755, 0o644));
refused("Deployment cancelled", { files: deploy(WAITS), steps: [["propose"], during(["cancel"], ["history"]), ["history"]] });
refused("Ended deployments", { files: deploy(), steps: [["propose"], ["interrupt", 0], ["reopen"], ["history"]] });
const decided = [["ready"], ["fire"], ["decideAll", "approve", "mallory"], ["shouldFire"], ["state"], ["history"], ["stats"]];
refused("Deployment approved", flow({}, decided));
refused("Deployment execution error", flow({ files: [script("deploy.sh", "exit 0", 0o644), test("exit 0"), ...git()] }, decided));
refused("Deployment denied", flow({}, [["ready"], ["fire"], ["decide", "deny", "mallory"], ["shouldFire"], ["state"]]));
refused("Deployment proposed", flow({}, [["ready"], ["fire"], ["start"], ["proposeNow"], ["shouldFire"], ["history"]]));
refused("missing proposalId", flow({}, [["enqueue", "deployment", "deploy-readiness", {}], ["decide", "approve"]]));
edge("log refuses both bridge lines", { ...flow({}, [["ready"], ["fire"], ["decide", "deny"]]), refuses: ["Deployment denied", "Failed to process"] });
edge("log refuses while the table is gone", { files: deploy(), refuses: ["Could not record"], steps: [["propose"], ["sql", "DROP TABLE deployment_log"], ["execute", 0], ["inProgress"]] });
refused("Running test command", { files: deploy(), steps: [["check"], ["check"]] });
refused("Invalid test command", { files: deploy(), config: { testCommand: "'" }, steps: [["check"]] });
refused("Test command error", { files: deploy(), config: { testCommand: "./bin/nowhere" }, steps: [["check"]] });
refused("Test command killed", { files: [...deploy(), test("kill -TERM $$")], steps: [["check"]] });
refused("Test command failed", { files: [...deploy(), test("exit 1")], steps: [["check"]] });
refused("Readiness check complete", { files: deploy(), steps: [["check"], ["check"]] });
refused("Git status error", { files: deploy(), env: { PATH: "$ROOT/nothing-here" }, steps: [["checkFor", 400]] });

// ── a database that fails ──
const every = [["history"], ["stats"], ["propose"], ["cancel"], ["fire"], ["state"], ["execute", "p", "ivan"], ["inProgress"], ["reopen"]];
edge("database closed", { files: deploy(), steps: [["propose"], ["close"], ...every] });
edge("table dropped", { files: deploy(), steps: [["propose"], ["sql", "DROP TABLE deployment_log"], ...every, ["history"]] });
edge("table dropped during the deploy", { ...hooks(WAITS, "exit 0", "exit 0"), steps: [["propose"], during(["sql", "DROP TABLE deployment_log"], ["execute", "q"], ["execute", 0], ["cancel"])] });
edge("closed during an approved deploy", flow({ files: deploy(`${WAITS}; exit 1`) }, [["ready"], ["fire"], ["decide", "approve", "judy"], ["close"], ["release"], ["inProgress"], ["shouldFire"], ["state"]]));
edge("closed with a proposal pending", flow({}, [["ready"], ["fire"], ["close"], ["shouldFire"], ["decide", "approve"]]));
const guard = (status: string) => ["sql", `CREATE TRIGGER guard BEFORE UPDATE ON deployment_log WHEN NEW.status = '${status}' BEGIN SELECT RAISE(ABORT, 'no ${status} here'); END`];
const guarded = (status: string, w: World) => edge(`table refuses: ${status}`, { ...w, steps: [["propose"], guard(status), ["execute", 0, "alice"], ["history"], ["stats"], ["inProgress"]] });
guarded("executing", { files: deploy(), steps: [] });
guarded("completed", { files: deploy(), steps: [] });
guarded("failed", hooks("echo boom >&2; exit 1", "exit 0", "echo restored"));
guarded("post_verify_failed", hooks("echo live", "exit 1", "echo restored"));
guarded("rollback_completed", hooks("echo boom >&2; exit 1", "exit 0", "echo restored"));
guarded("rollback_failed", hooks("echo boom >&2; exit 1", "exit 0", "exit 2"));
edge("table refuses: cancelled", { files: deploy(WAITS), steps: [["propose"], guard("cancelled"), during(["cancel"]), ["history"]] });
edge("what is stored", {
  files: deploy("printf 'a\\0b'; printf 'c\\0d' >&2"),
  steps: [
    ["propose", "agent"], ["execute", 0], ["propose"],
    ["query", "SELECT sql FROM sqlite_master WHERE tbl_name = 'deployment_log' ORDER BY name"],
    ["query", "SELECT typeof(id) a, typeof(proposed_at) b, typeof(approved_at) c, typeof(approved_by) d, typeof(agent_id) e, typeof(script_output) f, length(CAST(script_output AS BLOB)) g, typeof(duration) h, typeof(error) i FROM deployment_log ORDER BY proposed_at"],
    ["sql", "UPDATE deployment_log SET proposed_at = 1.5, approved_at = 'soon', approved_by = 7, agent_id = '', status = 'odd', duration = 2.25, error = ''"],
    ["history"], ["stats"], ["history", 10000000000], ["history", NaN], ["history", Infinity],
  ],
});

// ── calls that meet ──
edge("cancelled during the verify", { ...hooks("echo live", WAITS, "echo restored"), steps: [["propose"], during(["cancel"], ["cancel"], ["history"], ["stats"]), ["history"], ["stats"], ["cancel"]] });
edge("cancelled during the rollback", { ...hooks("echo boom >&2; exit 1", "exit 0", WAITS), steps: [["propose"], during(["history"], ["cancel"], ["history"]), ["history"]] });
edge("two approvals in one turn", flow({}, [["ready"], ["fire"], ["fire"], ["decideAll", "approve", "ken"], ["history"], ["stats"], ["state"]]));
edge("approved as it is asked", { ...flow({}, [["ready"], ["fire"], ["shouldFire"], ["release"], ["shouldFire"], ["shouldFire"], ["ready"], ["shouldFire"], ["history"]]), eager: true });
edge("cannot be started, approved at once", { ...flow({ config: { scriptPath: "scripts" } }, [["ready"], ["fire"], ["inProgress"], ["history"], ["stats"]]), eager: true });
edge("denied while another runs", flow({ files: deploy(WAITS) }, [["ready"], ["fire"], ["decide", "approve", "leo"], ["fire"], ["decide", "deny", "leo"], ["state"], ["shouldFire"], ["ready"], ["release"], ["state"], ["history"]]));
edge("approved while another runs", flow({ files: deploy(WAITS) }, [["ready"], ["fire"], ["decide", "approve", "leo"], ["fire"], ["decide", "approve", "leo"], ["ready"], ["shouldFire"], ["release"], ["state"], ["history"]]));
edge("same deploy three times", { files: deploy(), steps: [["propose"], ["propose"], ["together", [["execute", 0, "a"], ["execute", 0, "b"], ["execute", 1, "c"], ["inProgress"], ["history"]]], ["history"]] });
edge("cache dropped during a check", { files: [...deploy(), test("sleep 0.3")], steps: [["together", [["check"], ["invalidate"]]], ["check"], ["invalidate"], ["check"]] });
edge("turns of the short ways out", { files: deploy(), config: { scriptPath: "" }, steps: [["propose"], ["execute", 0], ["execute", "p"], ["check"], ["check"]] });
edge("turns of a script that is refused", { files: deploy(), config: { scriptPath: "../x" }, steps: [["propose"], ["execute", 0]] });

// ── times ──
for (const ms of [0, -5, 0.5, 700.75, 2147483648, 1e21]) {
  edge(`deploy budget ${ms}`, { files: deploy("exec sleep 20"), config: { executionTimeoutMs: ms }, steps: once });
  edge(`test budget ${ms}`, { files: [...deploy(), test("exec sleep 20")], config: { testTimeoutMs: ms }, steps: [["check"]] });
}
edge("largest budget", { files: deploy(), config: { executionTimeoutMs: 2147483647, testTimeoutMs: 2147483647 }, steps: [["check"], ...once] });
for (const minutes of [0.0005, -1, 1e300]) edge(`cooldown ${minutes}`, flow({ config: { cooldownMinutes: minutes } }, [["ready"], ["fire"], ["decide", "deny"], ["state"], ["ready"], ["shouldFire"]]));

// ── texts ──
const branch = (name: string, printed: string, targetBranch: string) => edge(`branch: ${name}`, { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ branch: printed })], config: { targetBranch }, steps: [["check"]] });
const long = "b".repeat(1023);
branch("a pair cut in two", `${long}😀`, `${long}\ufffd`);
branch("a pair cut in two, whole target", `${long}😀`, `${long}😀`);
branch("cut to the target", `${long}cdef`, `${long}c`);
branch("a mark before it", "\ufeffmain\n", "main");
branch("a next-line character after it", "main\u0085", "main");
branch("spaces in the target", " main ", " main ");
branch("nothing", "", "");
edge("status blank up to the cap", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ status: `${" ".repeat(65536)} M a` })], steps: [["check"]] });
edge("status blank below the cap", { files: [script("deploy.sh", "exit 0"), test("exit 0"), ...git({ status: `${" ".repeat(65535)}M a` })], steps: [["check"]] });
const noisy = (command: string) => sh(`[ "$1" = ${command} ] && head -c 4000000 /dev/zero >&2; [ "$1" = status ] || echo main`);
edge("much on the error output of rev-parse", { files: [script("deploy.sh", "exit 0"), test("exit 0"), { path: "bin/git", body: noisy("rev-parse"), mode: 0o755 }], steps: [["check"]] });
edge("bytes that are not text", { files: deploy("printf 'x\\300\\257y\\355\\240\\200z\\360\\237\\230'; printf '\\377\\376' >&2; exit 1"), steps: once });
edge("a mark at the start", { files: deploy("printf '\\357\\273\\277text'"), steps: once });
const SHOW = test('for a in "$@"; do printf "<%s>" "$a" >&2; done; exit 2', "bin/show");
const COMMANDS: Record<string, string> = {
  spaces: "./bin/show a\u0085b c\u180ed e\ufefff g\u200bh i\u3000j k\u000bl m\u001fn",
  "escaped line break": "./bin/show a\\\nb 'c\nd'\ne",
  "escaped space at the end": "./bin/show a\\ ",
  "joined quotes": `./bin/show a"b"'c'd "" '' "'" '"' "\\\\" '\\'' x'`,
  "escape in single quotes": "./bin/show 'a\\bc' '\\\\'",
  "quoted name": `"./bin/sh"ow 'x'`,
  astral: "./bin/show 😀 \\😀 '😀 a'",
  "null in an argument": "./bin/show a\u0000b",
  "null in the name": "./bin/sh\u0000ow a",
  shell: "./bin/show $HOME * ~ `x` $(y) a|b > c; d && e #f",
  "found on the path": "show it",
  "home sign": "~/show",
};
for (const [name, testCommand] of Object.entries(COMMANDS)) edge(`command: ${name}`, { files: [...deploy(), SHOW], config: { testCommand }, steps: [["check"]] });
const PATHS = [" scripts/deploy.sh", "scripts/deploy.sh ", "scripts/Ünï côde 😀.sh", "scripts\\deploy.sh", "~/x", "a/../../project/scripts/deploy.sh", "scripts/./../scripts", "\u0000", "bin/git", "link/../scripts/deploy.sh", "traversal via symlink", "chain.sh"];
edge("more paths", {
  files: [...deploy(), script("Ünï côde 😀.sh", "exit 0"), { path: "../elsewhere/deep/x", body: "" }],
  links: [{ path: "link", target: "$ROOT/../elsewhere/deep" }, { path: "chain.sh", target: "chain2.sh" }, { path: "chain2.sh", target: "./scripts/../bin/git" }],
  steps: PATHS.map((p) => ["validate", p]),
});
const root = (name: string, value: string) => edge(`root: ${name}`, { files: deploy(), root: value, steps: [["validate", "scripts/deploy.sh"], ["check"], ["propose"], ["execute", 0], ["history"]] });
root("missing", "$ROOT/none");
root("with a null", "$ROOT/a\u0000b");
root("through dots", "$ROOT/scripts/..//./");
edge("some of the environment", { files: deploy('echo "$HOME|$SHELL|$LANG|$TERM|$NODE_ENV|$UNRELATED_SETTING"'), env: { PATH: "$ROOT/bin:/usr/bin:/bin", HOME: "/h", LANG: "C", UNRELATED_SETTING: "x", "7": "seven" }, steps: [["check"], ...once] });
edge("post-verify times out", { ...hooks("echo live", "echo slow >&2; exec sleep 20", "echo restored"), config: { postScriptPath: "scripts/verify.sh", rollbackScriptPath: "scripts/rollback.sh", executionTimeoutMs: 2500 } });
edge("rollback is outside", { files: deploy("exit 3"), config: { rollbackScriptPath: "../../x" }, steps: once });
edge("cap across output and rollback", { ...hooks("cat big >&2; exit 1", "exit 0", "cat big"), files: [...hooks("cat big >&2; exit 1", "exit 0", "cat big").files!, { path: "big", body: "é".repeat(5113) + "😀".repeat(3) }] });
