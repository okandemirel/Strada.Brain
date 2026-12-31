// Held-out inputs of `strada daemon`: what the checker of the port asked beyond the recordings.
import { TOKEN, type Answer, type Setup } from "./harness.js";

type Add = (name: string, setup: Setup) => void;
type More = Omit<Setup, "argv">;
const ok = (body: unknown): Answer => ({ status: 200, body });
const say = (status: number, body: unknown): Answer => ({ status, body });
const words = (line: string): string[] => line.split(" ").filter(Boolean);

const AT = 1_790_000_000_000;
const ID = "0a1b2c3d-1111-2222-3333-444455556666";
const JOB = "9f8e7d6c-aaaa-4bbb-8ccc-0123456789ab";

export function daemonHeldOut(add: Add): void {
  const cli = (name: string, line: string | string[], setup: More = {}): void =>
    add(name, { argv: ["daemon", ...(typeof line === "string" ? words(line) : line)], ...setup });
  const get = (path: string, ...answers: Answer[]): More => ({ dashboard: { [`GET ${path}`]: answers } });
  const post = (path: string, answer: Answer, more: More = {}): More =>
    ({ dashboard: { [`POST ${path}`]: [answer] }, credential: "ok", ...more });

  // Spellings of a command line.
  const audit = get("/api/daemon/audit?limit=5", ok({ enabled: true, entries: [] }));
  for (const args of [
    ["--", "status"], ["status", "--"], ["status", "--", "--help"], ["audit", "--", "--limit", "5"], ["-"], ["status", "-"],
    ["status", "-h"], ["-h", "status"], ["--help", "status"], ["help", "help"], ["help", "--help"], ["help", "budget", "reset"],
    ["help", ""], [""], ["agent", ""], ["agent", "help"], ["agent", "help", "budget", "set"], ["agent", "budget", "help", "set"],
    ["agent", "budget", "help", "sett"], ["agent", "nosuch", "--help"], ["nosuch", "--nope"], ["nosuch", "--help"], ["--json", "status"],
    ["--nope"], ["--hepl"], ["-x"], ["agent", "-x", "list"], ["status", "--json"], ["status", "-hx"], ["audit", "--limi", "5"],
    ["audit", "-l", "5"], ["audit", "-5"], ["audit", "--limit=5", "--limits"], ["audit", "--level", "x"],
    ["trigger", "-x"], ["trigger", "a", "-x"], ["trigger", "a", "--name=b"], ["digest", "--dryrun"], ["digest", "--dry-run=1"],
    ["digest", "--no-dry-run"], ["digest", "--dry"], ["deploy:check", "--execute=true"], ["deploy:check", "--exec", "--force"],
    ["notify", "--message", "--level", "high"], ["notify", "--level", "high", "--message"], ["notify", "--mesage", "x", "--level", "low"],
    ["notify", "x", "--help"], ["stat"], ["Status"], ["delegation"], ["deploy"], ["memory"], ["budgets"], ["helpp"], ["jobs"],
    ["memory:consolidate-status"], ["agent", "sta"], ["agent", "st"], ["agent", "lst"], ["agent", "budget", "st"], ["stätus"], ["😀"],
    ["status", "--😀"], ["agent", "stop", ID, "-f"], ["agent", "stop", ID, "--forse"], ["agent", "budget", "set", ID, "-5"],
    ["agent", "budget", "set", ID], ["delegation:history", "--type"], ["delegation:history", "--typ", "x"], ["delegation:tier"],
    ["delegation:tier", "a", "--tier", "cheap"], ["notifications", "--levels", "x"], ["job", "--json", JOB], ["budget", "resett"],
    ["approve", "--force", ID], ["aprove", ID], ["deploy:chek"], ["deploy:histori"], ["chain"], ["config", "--help=1"],
  ]) {
    cli(`argv ${JSON.stringify(args)}`, args);
  }
  for (const args of [["--limit=5"], ["--limit", " 5"], ["--limit", "5", "--"], ["x", "--limit", "5", "y"], ["--limit", "+5"], ["--limit", "5e9"]]) {
    cli(`audit ${JSON.stringify(args)}`, ["audit", ...args], audit);
  }
  for (const value of ["", "0x10", "1".repeat(25), "9".repeat(400), "-0", "٣", "\t7", "Infinity"]) {
    const n = Number.parseInt(value, 10) || 20;
    cli(`audit --limit ${value.length > 30 ? "of 400 digits" : JSON.stringify(value)}`, ["audit", `--limit=${value}`],
      get(`/api/daemon/audit?limit=${n}`, ok({ enabled: true, entries: [] })));
    cli(`notifications --limit ${value.length > 30 ? "of 400 digits" : JSON.stringify(value)}`, ["notifications", "--level=low", `--limit=${value}`],
      get(`/api/daemon/notifications?${new URLSearchParams({ limit: String(n), level: "low" }).toString()}`, ok({ enabled: true, entries: [] })));
  }
  const terminals: Array<[string, string, More]> = [
    ["79", "help notify", { columns: 79 }], ["120", "agent --help", { columns: 120 }], ["43", "delegation:history --help", { columns: 43 }],
    ["200", "--help", { columns: 200 }], ["0", "deploy:check --help", { columns: 0 }], ["1", "agent budget --help", { columns: 1 }],
    ["72, bare", "", { errColumns: 72 }], ["72 of the other stream", "", { columns: 50 }], ["66, unknown", "agent nosuch", { errColumns: 66 }],
    ["74, job", "job --help", { columns: 74 }], ["68", "memory:consolidation-undo -h", { columns: 68 }], ["76", "--help", { columns: 76 }],
  ];
  for (const [name, line, more] of terminals) cli(`terminal of ${name}`, line, more);

  // Approvals: the ids the runtime gives, which the recordings never sent.
  for (const action of ["approve", "deny"]) {
    const path = `/api/daemon/approvals/${ID}/${action}`;
    const word = action === "approve" ? "approved" : "denied";
    cli(`${action}: done`, [action, ID], post(path, ok({ status: word })));
    cli(`${action}: upper case`, [action, ID.toUpperCase()], post(path, ok({ status: `${word} 😀` })));
    cli(`${action}: empty status`, [action, ID, "more"], post(path, ok({ status: "" })));
    cli(`${action}: conflict`, [action, ID], post(path, say(409, { error: "is expired, not pending", status: "expired" })));
    cli(`${action}: number for a status`, [action, ID], post(path, ok({ status: 1 })));
    cli(`${action}: no credential`, [action, ID], { dashboard: "closed" });
  }
  for (const id of [`${ID} `, ` ${ID}`, `${ID}\n`, `{${ID}}`, ID.replace("a", "g"), ID.replaceAll("-", ""), "", `${ID}-1`, ID.replace("0", "０")]) {
    cli(`approve id ${JSON.stringify(id)}`, ["approve", id], { dashboard: {}, credential: "ok" });
  }

  // `daemon job <id>` of a real id.
  const job = (state: string, more: object = {}): Answer => ok({ id: JOB, kind: "memory:consolidate", state, startedAt: AT, ...more });
  const run = { status: "done", processed: 3, remaining: 1, clustersFound: 2, costUsd: 0.12345 };
  const ready = { ready: true, testPassed: true, gitClean: true, branchMatch: true };
  const check = { kind: "deploy:check", finishedAt: AT + 3_600_000 };
  const jobs: Array<[string, Answer]> = [
    ["running", job("running")], ["running with an end", job("running", { finishedAt: AT + 1, result: run })],
    ["running since never", job("running", { startedAt: 1e20 })], ["running since a fraction", job("running", { startedAt: AT + 0.9 })],
    ["done", job("done", { finishedAt: AT + 65_000, result: run })], ["done, no end", job("done", { result: { ...run, more: 1 } })],
    ["done, no result", job("done", { finishedAt: AT })], ["done, null result", job("done", { finishedAt: AT, result: null })],
    ["done, a text", job("done", { finishedAt: AT + 999, result: "ab\n\"c\" \u2028\u0007" })],
    ["done, other shape", job("done", { finishedAt: AT + 90_061_000, result: { status: "x", processed: "3", list: [], none: {}, deep: [[1, [2]]] } })],
    ["ended before it began", job("done", { finishedAt: AT - 5000, result: 7 })],
    ["another kind", job("done", { kind: "x y", finishedAt: AT + 3_599_999, result: run })],
    ["check done", job("done", { ...check, result: ready })], ["check proposed", job("done", { ...check, result: { ...ready, proposed: true } })],
    ["check not proposed", job("done", { ...check, result: { ...ready, reason: "", proposed: false } })],
    ["check refused", job("done", { ...check, result: { ...ready, proposed: false, proposalRefused: "" } })],
    ["check not ready, proposed false", job("done", { ...check, result: { ...ready, ready: false, reason: "dirty", gitClean: false, proposed: false } })],
    ["check not ready yet proposed", job("done", { ...check, result: { ...ready, ready: false, proposed: true } })],
    ["check off", job("done", { ...check, result: { enabled: false, more: 1 } })], ["check on?", job("done", { ...check, result: { ...ready, enabled: true } })],
    ["failed", job("failed", { finishedAt: AT + 5, error: "boom 😀" })], ["failed, no end, no reason", job("failed")],
    ["failed, empty reason", job("failed", { finishedAt: AT + 60_000, error: "" })],
    ["odd state", job("queued")], ["null end", job("done", { finishedAt: null })], ["a text start", job("done", { startedAt: "1" })],
    ["another id", ok({ id: "", kind: "", state: "running", startedAt: 0 })], ["refused", say(404, { error: "no such job" })],
    ["huge numbers", ok(`{"id":"${JOB}","kind":"memory:consolidate","state":"done","startedAt":0,"finishedAt":1e15,"result":{"status":"s","processed":1e21,"remaining":-0,"clustersFound":1e-7,"costUsd":1e21}}`)],
    ["infinite", ok(`{"id":"${JOB}","kind":"k","state":"done","startedAt":0,"finishedAt":1e999}`)],
  ];
  for (const [name, answer] of jobs) cli(`job ${name}`, ["job", JOB], get(`/api/daemon/jobs/${JOB}`, answer));
  cli("job upper case", ["job", JOB.toUpperCase(), "x"], get(`/api/daemon/jobs/${JOB}`, job("running")));
  cli("job upper case, refused", ["job", JOB.toUpperCase()], get(`/api/daemon/jobs/${JOB}`, say(500, "[]")));

  // Waiting for a job.
  const RUN = "/api/consolidation/run";
  const CHECK = "/api/deployment/check";
  const waiting = (path: string, start: Answer, looks: Answer[], more: More = {}, id = JOB): More =>
    ({ dashboard: { [`POST ${path}`]: [start], [`GET /api/daemon/jobs/${id}`]: looks }, credential: "ok", ...more });
  const started = say(202, { jobId: JOB, status: "started" });
  const wait = (name: string, looks: Answer[], more: More = {}): void => cli(`wait: ${name}`, "memory:consolidate --force", waiting(RUN, started, looks, more));
  const drop: Answer = { drop: true };
  const running = job("running");
  wait("three misses", [running, drop, drop, drop], { errColumns: 90 });
  wait("a miss, then not JSON", [drop, ok("<p>")]);
  wait("a miss, then forbidden", [drop, drop, say(403, { error: "no" })]);
  wait("not JSON", [ok("")]);
  wait("null", [ok("null")]);
  wait("unauthorized on a terminal", [running, say(401, "x")], { errColumns: 80 });
  wait("many frames", [running, running, running, running, running, job("done", { result: run })], { errColumns: 80 });
  wait("misses show no frame", [running, drop, drop, running, drop, job("failed", { error: "" })], { errColumns: 80 });
  wait("done without a result", [job("done")]);
  wait("done with null", [job("done", { result: null })]);
  wait("done with infinity", [ok(`{"id":"i","kind":"k","state":"done","startedAt":1,"result":{"status":"s","processed":1e999,"remaining":1,"clustersFound":1,"costUsd":1}}`)]);
  wait("done with more", [job("done", { kind: "other", id: "other", result: { ...run, costUsd: -0.00004, processed: 1.5 } })]);
  wait("with a dashboard token", [running, job("done", { result: run })], { env: "WEBSOCKET_DASHBOARD_AUTH_TOKEN=dash-token\n" });
  wait("interrupted", [running], { interrupt: true });
  const starts: Array<[string, Answer]> = [
    ["200 with a job", ok({ jobId: JOB })], ["both", ok({ ...run, jobId: JOB })], ["a number for a job", ok({ ...run, jobId: 5 })],
    ["null job", ok({ jobId: null })], ["a list", ok([])], ["null", ok("null")], ["no body", ok("")], ["202 result", say(202, run)],
    ["a refusal with a job", say(400, { error: "bad", jobId: JOB })], ["409 with a number", say(409, { error: "busy", jobId: 1 })],
    ["409 text", say(409, "busy")], ["409 with a job", say(409, { jobId: "a b" })], ["409 with a job and a long word", say(409, { error: "", jobId: JOB })],
    ["401", say(401, { error: "who?" })], ["503", say(503, { error: 5 })], ["403 empty", say(403, "")],
  ];
  for (const [name, start] of starts) {
    cli(`start: ${name}`, "memory:consolidate", waiting(RUN, start, [job("done", { result: run })]));
    cli(`check start: ${name}`, "deploy:check --force --execute", waiting(CHECK, start, [job("done", { result: { ...ready, proposed: false } })]));
  }
  const checks: Array<[string, unknown]> = [
    ["off", { enabled: false }], ["said nothing", ready], ["proposed", { ...ready, proposed: true }],
    ["not ready but proposed", { ...ready, ready: false, proposed: true }], ["null proposed", { ...ready, proposed: null }],
    ["enabled and ready", { ...ready, enabled: true, reason: "fine" }], ["enabled text", { enabled: "false" }],
  ];
  for (const [name, result] of checks) {
    for (const flags of ["", "--execute", "--force", "--force --execute --force"]) {
      cli(`check waited ${flags}: ${name}`, `deploy:check ${flags}`, waiting(CHECK, started, [job("done", { result })]));
    }
  }

  // Answers of a change.
  const trigger = (name: string, answer: Answer, arg = "n"): void => cli(`trigger: ${name}`, ["trigger", arg], post("/api/daemon/trigger", answer));
  trigger("submitted without a task", ok({ status: "submitted" }));
  trigger("refused without a reason", say(409, { status: "refused" }));
  trigger("refused with both", say(409, { status: "refused", reason: "", error: "e" }));
  trigger("another status", ok({ status: "queued", taskId: "t" }));
  trigger("a refusal that was submitted", say(500, { status: "submitted", taskId: "" }));
  trigger("a refusal of no JSON", say(404, "not_found"));
  trigger("a list", ok([{ status: "approval" }]));
  trigger("an empty name", ok({ status: "not_found" }), "");
  trigger("a name on two lines", ok({ status: "submitted", taskId: "a\u001b[0mb\n" }), "a\nb\t\\");
  for (const [name, body] of [
    ["empty list, empty miss", { status: "", deliveredTo: [], missed: "" }], ["one miss", { status: "s", deliveredTo: ["a", "", "😀"], missed: "m" }],
    ["empty miss", { status: "s", deliveredTo: ["a"], missed: "" }], ["null list", { status: "s", deliveredTo: null }],
    ["a number inside", { status: "s", deliveredTo: ["a", 1] }], ["missed alone", { status: "s", missed: "m" }],
    ["null miss", { status: "s", deliveredTo: ["a"], missed: null }],
  ] as Array<[string, unknown]>) {
    cli(`notify: ${name}`, ["notify", "--message=a=b \"c\" 😀\n", "--level=critical"], post("/api/daemon/notify", ok(body)));
  }
  cli("notify an empty message", ["notify", "--level", "low", "--message", ""], post("/api/daemon/notify", ok({ status: "s", deliveredTo: ["x"] })));
  cli("notify a message like an option", ["notify", "--message", "-x", "--level", "low", "--level", "high"], post("/api/daemon/notify", ok({ status: "s", deliveredTo: ["x"] })));
  for (const [name, body] of [["null reason", { status: "x", reason: null }], ["empty reason", { status: "", reason: "" }], ["sent with a reason", { status: "sent", reason: "r" }]] as Array<[string, unknown]>) {
    cli(`digest: ${name}`, "digest", post("/api/daemon/digest/send", ok(body)));
  }
  const budget = `/api/agents/${ID}/budget`;
  for (const amount of [["1e21"], ["1.005"], ["0.004"], [" 7"], ["1e-7"], [".5"], ["5."], ["1_000"], ["1e400"], ["0x10"], ["-0"], ["--", "3"], ["2.675", "x"], ["123456789.125"]]) {
    cli(`agent budget set ${JSON.stringify(amount)}`, ["agent", "budget", "set", ID, ...amount], post(budget, ok({ status: "ok" })));
  }
  cli("agent stop, the option first", ["agent", "stop", "--force", ID], post(`/api/agents/${ID}/stop`, ok({ status: "ok" })));
  cli("agent stop, the option twice", ["agent", "stop", ID, "--force", "--force"], post(`/api/agents/${ID}/stop`, ok({ status: "ok" })));
  cli("agent start with a blank", ["agent", "start", `${ID} `], post(`/api/agents/${ID}/start`, ok({ status: "ok" })));
  cli("undo with an odd id", ["memory:consolidation-undo", "a/b?c 'd'"], post("/api/consolidation/undo", ok({ status: "ok" })));
  cli("tier with an empty type", ["delegation:tier", "", "standard"], post("/api/delegations/tier", ok({ status: "ok" })));
  cli("tier with blanks", ["delegation:tier", "t", " cheap"], post("/api/delegations/tier", ok({ status: "ok" })));
  const reset = "/api/daemon/circuit/reset";
  for (const [name, answer] of [
    ["201", say(201, { status: "ok" })], ["299", say(299, { status: "ok" })], ["400 null", say(400, "null")], ["400 null error", say(400, { error: null })],
    ["400 empty error", say(400, { error: "" })], ["400 list", say(400, [])], ["400 lone surrogate", say(400, '{"error":"a\\ud83db"}')],
    ["403 number", say(403, { error: 1 })], ["500 two lines", say(500, { error: "a\nb" })],
  ] as Array<[string, Answer]>) cli(`reset: ${name}`, "reset n", post(reset, answer));
  for (const [name, credential] of [
    ["empty", ""], ["null", "null"], ["a list", "[]"], ["no token", '{"baseUrl":"http://127.0.0.1:<port>","pid":1}'],
    ["slashes after", `{"baseUrl":"http://127.0.0.1:<port>//","pid":1,"token":"${TOKEN}"}`], ["pid a text", `{"baseUrl":"http://127.0.0.1:<port>","pid":"1","token":"${TOKEN}"}`],
    ["more", `{"baseUrl":"http://127.0.0.1:<port>","pid":1,"token":"${TOKEN}","x":1}`], ["no pid", `{"baseUrl":"http://127.0.0.1:<port>","token":"${TOKEN}"}`],
    ["a long token", `{"baseUrl":"http://127.0.0.1:<port>","pid":1,"token":"${TOKEN}${TOKEN}"}`], ["pid zero", `{"baseUrl":"http://127.0.0.1:<port>","pid":0,"token":"${TOKEN}"}`],
    ["a path", `{"baseUrl":"http://127.0.0.1:<port>/x","pid":1,"token":"${TOKEN}"}`], ["a link", "-> nowhere"],
  ]) cli(`credential: ${name}`, "reset n", post(reset, ok({ status: "ok" }), { credential: credential! }));

  reads(cli, get, ok, say);
}

type Cli = (name: string, line: string | string[], setup?: More) => void;

function reads(cli: Cli, get: (path: string, ...answers: Answer[]) => More, good: (body: unknown) => Answer, bad: typeof say): void {
  const both = (name: string, line: string, path: string, body: unknown): void => {
    cli(name, line, get(path, good(body)));
    cli(`${name}, as JSON`, `${line} --json`, get(path, good(body)));
  };
  const one = (name: string, line: string, path: string, body: unknown): void => cli(name, line, get(path, good(body)));

  const status = "/api/daemon";
  one("status: no limit", "status", status, { running: true, budget: { usedUsd: 0.005, limitUsd: 0, pct: 0 } });
  one("status: negative limit", "status", status, { running: true, intervalMs: 0.1, budget: { usedUsd: -0.001, limitUsd: -1, pct: 2 } });
  one("status: huge", "status", status, { running: false, configured: true, intervalMs: 1e21, budget: { usedUsd: 1e21, limitUsd: 1.005, pct: 1.23456 }, approvalQueue: [null, [], "x"] });
  one("status: null queue", "status", status, { running: true, approvalQueue: null });
  one("status: null triggers", "status", status, { running: true, triggers: null });
  one("status: null budget", "status", status, { running: true, budget: null });
  one("status: null interval", "status", status, { running: true, intervalMs: null });
  one("status: configured null", "status", status, { running: true, configured: null });
  one("status: a text for running", "status", status, { running: "true" });
  one("status: null", "status", status, "null");
  one("status: repeated keys", "status", status, '{"running":false,"running":true,"triggers":[{"name":"","type":"","state":"","nextRun":""}],"__proto__":{"budget":1}}');
  one("status: wide names", "status", status, { running: true, triggers: [
    { name: "x".repeat(25), type: "t".repeat(10), state: "s".repeat(12), circuitState: "", nextRun: "soon" },
    { name: "é\u0301漢字👩‍👩‍👧", type: "\t", state: "a\nb", circuitState: "HALF_OPEN" },
  ] });
  one("status: infinity", "status", status, '{"running":true,"intervalMs":1e999}');
  cli("status: 404 with text", "status", get(status, bad(404, '"gone"')));
  cli("status: error an object", "status", get(status, bad(500, { error: { message: "x" } })));
  cli("status: empty", "status", get(status, good("")));
  cli("status: blanks around", "status", get(status, good(' \n{"running":true}\n ')));
  cli("status: trailing comma", "status", get(status, good('{"running":true,}')));

  const auditing = "/api/daemon/audit?limit=20";
  const entry = { timestamp: AT, toolName: "t", decision: "d" };
  one("audit: empties", "audit", auditing, { enabled: true, entries: [{ ...entry, decidedBy: "", triggerName: "" }, { ...entry, timestamp: -1, toolName: "漢".repeat(21) }] });
  one("audit: a bad time after a good one", "audit", auditing, { enabled: true, entries: [entry, { ...entry, timestamp: 8.64e15 + 1 }, entry] });
  one("audit: the last time", "audit", auditing, { enabled: true, entries: [{ ...entry, timestamp: 8.64e15 }, { ...entry, timestamp: -62198755200000 }, { ...entry, timestamp: 0.5 }] });
  one("audit: off without a reason", "audit", auditing, { enabled: false });
  one("audit: off, empty reason", "audit", auditing, { enabled: false, reason: "", entries: 1 });
  one("audit: on and a reason", "audit", auditing, { enabled: true, reason: "r", entries: null });
  one("audit: enabled 0", "audit", auditing, { enabled: 0, reason: "r" });
  one("audit: a hole", "audit", auditing, { enabled: true, entries: [null] });

  const notes = "/api/daemon/notifications?limit=20";
  const note = { urgency: "low", title: "t", createdAt: AT };
  one("notifications: cut inside a pair", "notifications", notes, { enabled: true, entries: [
    { ...note, title: `${"a".repeat(33)}😀b`, deliveredTo: ["", ""] }, { ...note, title: "漢".repeat(34), deliveredTo: [""] },
    { ...note, title: "", urgency: "😀".repeat(5), deliveredTo: ["a".repeat(30), "b"] },
  ] });
  one("notifications: null deliveries", "notifications", notes, { enabled: true, entries: [{ ...note, deliveredTo: null }] });
  one("notifications: bad time first", "notifications", notes, { enabled: true, entries: [{ ...note, createdAt: 1e300 }] });
  one("notifications: a surrogate alone", "notifications", notes, `{"enabled":true,"entries":[{"urgency":"\\ud83d","title":"\\ude00x","createdAt":1}]}`);

  one("digest preview: empty", "digest --dry-run", "/api/daemon/digest/preview", { enabled: true, markdown: "" });
  one("digest preview: null", "digest --dry-run", "/api/daemon/digest/preview", { enabled: true, markdown: null });
  one("digest preview: %", "digest --dry-run", "/api/daemon/digest/preview", { enabled: true, markdown: "100%s %d %% %o\r\n\u001b[1m" });

  const config = (name: string, body: unknown): void => one(`config: ${name}`, "config", "/api/config", body);
  config("every setting", { config: {
    "daemon.heartbeat.intervalMs": 1e21, "daemon.heartbeat.heartbeatFile": "", "daemon.heartbeat.idlePause": false,
    "daemon.security.approvalTimeoutMin": 0.1, "daemon.security.autoApproveTools": [], "daemon.budget.dailyBudgetUsd": 0,
    "daemon.budget.limitScope": "daemon", "daemon.budget.warnPct": 0, "daemon.backoff.baseCooldownMs": null,
    "daemon.backoff.maxCooldownMs": [1, [2, null], {}], "daemon.backoff.failureThreshold": { a: 1 }, "daemon.timezone": "Europe/Istanbul 😀",
  } });
  config("odd tools", { config: { "daemon.security.autoApproveTools": [null, 1, "a", [2, 3], {}, true, ""], "daemon.budget.dailyBudgetUsd": "***", "daemon.budget.limitScope": 5 } });
  config("tools a text", { config: { "daemon.security.autoApproveTools": "a,b", "daemon.budget.dailyBudgetUsd": [1, 2], "daemon.budget.limitScope": "" } });
  config("nested", { config: { daemon: { heartbeat: { intervalMs: 5 } } } });
  config("a stranger", { config: { "daemon.": 1 } });
  config("a list", { config: ["daemon.x"] });
  config("null", { config: null });
  config("proto", '{"config":{"__proto__":{"x":1},"daemon.timezone":"UTC"}}');

  const decay = (name: string, body: unknown): void => both(`decay: ${name}`, "memory:decay-status", "/api/maintenance", { decay: body });
  const tier = { entries: 1, avgScore: 1.005, atFloor: 0, lambda: 1e21 };
  decay("strangers", { enabled: true, tiers: { zeta: tier, "2": tier, "1": tier, ephemeral: { ...tier, more: 1 }, working: { ...tier, entries: 12345678901 } }, more: 1 });
  decay("one domain", { totalExempt: 2.5, exemptDomains: [""], tiers: {}, enabled: true });
  decay("a hole", { enabled: true, tiers: { working: null } });
  decay("off and wrong", { enabled: false });
  decay("null defaults", { enabled: true, tiers: {}, totalExempt: null });
  one("decay: proto", "memory:decay-status --json", "/api/maintenance", '{"decay":{"enabled":true,"tiers":{"__proto__":{"entries":1,"avgScore":1,"atFloor":1,"lambda":1},"constructor":{"entries":1,"avgScore":1,"atFloor":1,"lambda":1}}}}');

  const resilience = { parallelEnabled: true, rollbackEnabled: false, compensationTimeoutMs: 1.5, maxParallelBranches: 1e21, more: 2 };
  const chain = { occurrences: 0, successRate: 0.66666, parallelCapable: true, rollbackCapable: true, steps: 0.5, name: "c", more: 1 };
  const chains = (name: string, body: unknown): void => both(`chains: ${name}`, "chain:status", "/api/chain-resilience", body);
  chains("lengths", { more: 1, config: resilience, chains: [24, 25, 26].map((n) => ({ ...chain, name: "n".repeat(n) })).concat([{ ...chain, name: `${"m".repeat(21)}😀tail`, successRate: 1.0005 }]) });
  chains("negative", { config: resilience, chains: [{ ...chain, successRate: -0.0001, occurrences: 1e-7 }] });
  chains("no config", { chains: [] });
  chains("null chains", { chains: null, config: resilience });

  const agent = { memoryEntryCount: 0, budgetCapUsd: 0, lastActivity: AT, createdAt: 1000, status: "active", chatId: "12345678😀", channelType: "web", id: ID };
  const agents = (name: string, list: unknown): void => {
    both(`agents: ${name}`, "agent list", "/api/agents", { enabled: true, agents: list });
    both(`agent: ${name}`, `agent status ${ID}`, "/api/agents", { enabled: true, agents: list });
  };
  agents("no cap", [{ ...agent, budgetUsed: 3 }]);
  agents("over the cap", [{ ...agent, budgetCapUsd: 3, budgetUsed: 10.005, key: "" }, { ...agent, budgetCapUsd: 1 }]);
  agents("negative cap", [{ ...agent, budgetCapUsd: -1, budgetUsed: -0.5, chatId: "1234567😀" }]);
  agents("half", [{ ...agent, budgetCapUsd: 8, budgetUsed: 0.2, channelType: "a-long-channel-type", status: "s".repeat(18) }]);
  agents("more members", [{ z: 1, "2": "b", "1": "a", ...agent, nested: { b: [], a: null }, budgetPct: "mine", uptimeMs: "mine" }]);
  agents("null key", [{ ...agent, key: null }]);
  agents("upper case id", [{ ...agent, id: ID.toUpperCase() }]);
  one("agent: a bad time", `agent status ${ID}`, "/api/agents", { enabled: true, agents: [{ ...agent, lastActivity: 1e20 }] });
  one("agent list: a bad time", "agent list", "/api/agents", { enabled: true, agents: [{ ...agent, createdAt: 1e-5 }] });
  one("agent list: null agents", "agent list", "/api/agents", { enabled: true, agents: null });
  one("agent list: off with more", "agent list --json", "/api/agents", { enabled: false, agents: 1 });
  one("agent list: proto", "agent list --json", "/api/agents", `{"enabled":true,"agents":[${JSON.stringify(agent).replace("{", '{"__proto__":{"x":1},')}]}`);

  const delegations = "/api/delegations";
  const row = { status: "ok", model: "m", tier: "t", type: "a", parentAgentId: "1234567890123", id: 1234567 };
  const history = (name: string, args: string, list: unknown): void => both(`history: ${name}`, `delegation:history ${args}`, delegations, { enabled: true, history: list });
  history("widths", "", [{ ...row, model: "m".repeat(26) }, { ...row, model: "m".repeat(27) }, { ...row, model: `${"m".repeat(23)}😀xyz`, parentAgentId: "12345678901😀" }, { ...row, id: 0.5, costUsd: 0, durationMs: 0, parentAgentId: "" }, { ...row, costUsd: 0.00005, durationMs: 1.5, extra: [1] }]);
  const twenty = Array.from({ length: 20 }, (_, n) => ({ ...row, id: n }));
  history("twenty, 21 asked", "--limit 21", twenty);
  history("twenty, 20 asked", "--limit 20 --type a", twenty);
  history("twenty-one, 25 asked", "--limit 25 --type b", [...twenty, row]);
  history("less than none", "--limit -30", twenty);
  history("all but 18", "--limit -18", twenty);
  history("a null", "", [{ ...row, status: null }]);
  cli("history: empty type", ["delegation:history", "--type", ""], get(delegations, good({ enabled: true, history: [row] })));
  const stat = { tierBreakdown: {}, successRate: 1, avgCostUsd: 0, avgDurationMs: -0.5, count: 0, type: "" };
  both("stats: less than nothing", "delegation:stats", delegations, '{"enabled":true,"history":[],"stats":[{"type":"-0","count":-0,"avgDurationMs":-0,"avgCostUsd":-0,"successRate":-0,"tierBreakdown":{"a":-0}}]}');
  both("stats: odd", "delegation:stats", delegations, { enabled: true, stats: [stat, { ...stat, avgDurationMs: 2.5, tierBreakdown: { premium: 1.5, "3": 1e21, "1": 0, "": 0 }, more: 1 }, { ...stat, avgDurationMs: -2.5, successRate: 0.00049 }] });
  both("stats: a text inside", "delegation:stats", delegations, { enabled: true, stats: [{ ...stat, tierBreakdown: { a: "1" } }] });
  one("watch: measures", "delegation:watch", delegations, { enabled: true, active: [
    [0, 999, 1000, 59_999, 60_000, 3_599_999, 3_600_000, 86_399_999, 86_400_000, 1e15, -1, -61_000, 0.5].map((elapsedMs) => ({ subAgentId: "s", type: "t", startedAt: 1, elapsedMs })),
  ].flat() });
  one("watch: null measure", "delegation:watch", delegations, { enabled: true, active: [{ subAgentId: "s", type: "t", startedAt: 1, elapsedMs: null }] });
  one("watch: history wrong", "delegation:watch", delegations, { enabled: true, active: [], history: [1] });

  const cons = { totalCostUsd: 1.00005, totalRuns: 1e21, lifetimeSavings: -1, perTier: { b: { total: 1, pending: 2, clustered: 3, x: 1 }, "7": { total: 1, pending: 2, clustered: 3 }, ephemeral: { total: 12345678901, pending: 0.5, clustered: 0 } } };
  both("consolidation: strangers", "memory:consolidation-status", "/api/consolidation", { ...cons, enabled: true });
  both("consolidation: a missing count", "memory:consolidation-status", "/api/consolidation", { ...cons, enabled: true, perTier: { working: { total: 1, pending: 2 } } });
  const cluster = { tier: "", avgSimilarity: 0.9995, memberIds: [], seedId: `${"s".repeat(35)}😀z`, more: 1 };
  both("preview: odd", "memory:consolidation-preview", "/api/consolidation/preview", { totalEstimatedCost: 1e21, estimatedCostPerCluster: -0.00001, clusters: [cluster, { ...cluster, avgSimilarity: 1e21 }], enabled: true });
  both("preview: no cost", "memory:consolidation-preview", "/api/consolidation/preview", { clusters: [], enabled: true });

  const counts = { circuitBreakerState: "", failed: 1.5, successful: 1e21, totalDeployments: 0 };
  const deployment = (name: string, last: unknown): void =>
    both(`deployment: ${name}`, "deploy:status", "/api/deployment", { enabled: true, stats: { ...counts, lastDeployment: last } });
  deployment("a real one", { status: "completed", proposedAt: AT, id: "d", "9": 1 });
  deployment("without a time", { status: "x" });
  deployment("without a status", { proposedAt: 0 });
  deployment("null inside", { proposedAt: null, status: null });
  deployment("a date text", { proposedAt: "2026-01-02", status: ["a", ["b"]] });
  deployment("a date and time text", { proposedAt: "2026-01-02 03:04", status: { a: 1 } });
  deployment("words for a date", { proposedAt: "Jan 5, 2026 10:00 UTC", status: 5 });
  deployment("a list for a date", { proposedAt: [5], status: true });
  deployment("a list of a number", { proposedAt: [AT], status: true });
  deployment("true for a date", { proposedAt: true, status: 1e21 });
  deployment("a text", "completed");
  deployment("a list", [1]);
  for (const [name, last] of [["zero", 0], ["empty", ""], ["false", false], ["null", null]] as Array<[string, unknown]>) deployment(name, last);
  const deployed = { status: "s", proposedAt: AT };
  const past = (name: string, args: string, list: unknown): void => both(`deployments: ${name}`, `deploy:history ${args}`, "/api/deployment", { enabled: true, stats: counts, history: list });
  past("odd", "", [{ ...deployed, duration: 0, approvedBy: "", "1": 1 }, { ...deployed, duration: 1e21, approvedBy: null, status: "s".repeat(20) }]);
  past("ten, 11 asked", "--limit 11", Array.from({ length: 10 }, () => deployed));
  past("ten, 10 asked", "--limit=10", Array.from({ length: 10 }, () => deployed));
  past("a bad time", "", [deployed, { ...deployed, proposedAt: -1e20 }]);
}
