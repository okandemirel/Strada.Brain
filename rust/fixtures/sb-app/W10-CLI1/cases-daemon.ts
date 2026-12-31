import { TOKEN, type Answer, type Setup } from "./harness.js";

type Add = (name: string, setup: Setup) => void;
const ok = (body: unknown): Answer => ({ status: 200, body });
const say = (status: number, body: unknown): Answer => ({ status, body });
const words = (line: string): string[] => line.split(" ").filter(Boolean);

const AT = 1_790_000_000_000;
const AGENT = {
  id: "0a1b2c3d-1111-2222-3333-444455556666",
  key: "web:room-1",
  channelType: "web",
  chatId: "room-1",
  status: "active",
  createdAt: AT,
  lastActivity: AT + 60_000,
  budgetCapUsd: 5,
  memoryEntryCount: 12,
  budgetUsed: 1.25,
};
const ID = AGENT.id;
// One without the members the CLI fills in itself, and one it only passes on.
const { key: _key, budgetUsed: _used, ...bare } = AGENT;
const SECOND = { ...bare, id: "ffffffff-1111-2222-3333-444455556666", status: "stopped", extra: { z: 1 } };

/** A read: its command, the path it asks, answers that fit, and the dashboard's answer off. */
const READS: Array<[string, string, Array<[string, unknown]>]> = [
  ["status", "/api/daemon", [
    ["full", {
      running: true, configured: true, intervalMs: 60000,
      triggers: [
        { name: "nightly-build", type: "cron", state: "idle", circuitState: "CLOSED", nextRun: "2030-01-01T00:00:00.000Z" },
        { name: "a-very-long-trigger-name-that-fills-the-column", type: "file-watch", state: "disabled", circuitState: "OPEN", nextRun: null },
        { name: "😀 ütf", type: "webhook", state: "running" },
      ],
      budget: { usedUsd: 1.5, limitUsd: 10, pct: 0.15 },
      approvalQueue: [{}, 2],
    }],
    ["bare", { running: false }],
    ["not configured", { running: false, configured: false }],
  ]],
  ["audit", "/api/daemon/audit?limit=20", [
    ["entries", { enabled: true, entries: [
      { timestamp: AT, toolName: "file_write", decision: "approved", decidedBy: "operator", triggerName: "nightly-build" },
      { timestamp: AT + 1000, toolName: "a_tool_with_a_rather_long_name_indeed", decision: "denied", decidedBy: null },
    ] }],
    ["none", { enabled: true, entries: [] }],
    ["off", { enabled: false, reason: "Daemon mode is off" }],
  ]],
  ["config", "/api/config", [
    ["daemon keys", { config: {
      "daemon.heartbeat.intervalMs": 60000, "daemon.budget.dailyBudgetUsd": 5, "daemon.budget.warnPct": 0.8,
      "daemon.security.approvalTimeoutMinutes": 30, "daemon.security.autoApproveTools": ["a", "b"],
      "daemon.timezone": "UTC", "daemon.backoff.baseCooldownMs": 1000, "daemon.triggers.checklistMorningHour": 9,
      "other": 1,
    } }],
    ["no daemon keys", { config: { language: "en" } }],
  ]],
  ["digest --dry-run", "/api/daemon/digest/preview", [
    ["markdown", { enabled: true, markdown: "# Digest\n\n- one 😀\n" }],
    ["off", { enabled: false, reason: "Digest reporting is off" }],
  ]],
  ["notifications", "/api/daemon/notifications?limit=20", [
    ["entries", { enabled: true, entries: [
      { urgency: "high", title: "Budget at 80%", deliveredTo: ["web", "dashboard"], createdAt: AT },
      { urgency: "critical", title: "x".repeat(70), createdAt: AT + 1 },
      { urgency: "silent", title: "😀".repeat(30), deliveredTo: [], createdAt: AT + 2 },
    ] }],
    ["none", { enabled: true, entries: [] }],
    ["off", { enabled: false, reason: "No notification router" }],
  ]],
  ["memory:decay-status", "/api/maintenance", [
    ["tiers", { decay: { enabled: true, tiers: {
      working: { entries: 3, avgScore: 0.5, atFloor: 1, lambda: 0.1 },
      persistent: { entries: 1200, avgScore: 0.98765, atFloor: 0, lambda: 0.001 },
    }, exemptDomains: ["instinct", "analysis"], totalExempt: 4 } }],
    ["off", { decay: { enabled: false, tiers: {} } }],
  ]],
  ["chain:status", "/api/chain-resilience", [
    ["chains", { chains: [
      { name: "read_then_write", steps: 3, rollbackCapable: true, parallelCapable: false, successRate: 0.875, occurrences: 8 },
      { name: "c".repeat(50), steps: 12, rollbackCapable: false, parallelCapable: true, successRate: 1, occurrences: 100 },
    ], config: { rollbackEnabled: true, parallelEnabled: false, maxParallelBranches: 4, compensationTimeoutMs: 30000 } }],
    ["none", { config: { rollbackEnabled: false, parallelEnabled: true, maxParallelBranches: 1, compensationTimeoutMs: 1 } }],
  ]],
  ["agent list", "/api/agents", [
    ["agents", { enabled: true, agents: [AGENT, SECOND] }],
    ["none", { enabled: true }],
    ["off", { enabled: false }],
  ]],
  [`agent status ${ID}`, "/api/agents", [
    ["found", { enabled: true, agents: [AGENT] }],
    ["not found", { enabled: true, agents: [] }],
    ["off", { enabled: false }],
  ]],
  ["delegation:history", "/api/delegations", [
    ["rows", { enabled: true, history: [
      { id: 2, parentAgentId: ID, type: "code_review", tier: "standard", model: "model-a", durationMs: 1234, costUsd: 0.0123, status: "completed", more: true },
      { id: 1, parentAgentId: "p", type: "analysis", tier: "premium", model: "m".repeat(40), durationMs: null, status: "failed" },
    ] }],
    ["none", { enabled: true }],
    ["off", { enabled: false }],
  ]],
  ["delegation:stats", "/api/delegations", [
    ["rows", { enabled: true, stats: [
      { type: "code_review", count: 4, avgDurationMs: 1234.5, avgCostUsd: 0.01234, successRate: 0.75, tierBreakdown: { cheap: 3, standard: 1 } },
    ] }],
    ["none", { enabled: true }],
    ["off", { enabled: false }],
  ]],
  ["delegation:watch", "/api/delegations", [
    ["active", { enabled: true, active: [
      { subAgentId: ID, type: "code_review", startedAt: AT, elapsedMs: 65_000 },
      { subAgentId: "s", type: "analysis", startedAt: AT },
    ] }],
    ["none", { enabled: true }],
    ["off", { enabled: false }],
  ]],
  ["memory:consolidation-status", "/api/consolidation", [
    ["tiers", { enabled: true, perTier: { working: { clustered: 1, pending: 2, total: 3 }, persistent: { clustered: 0, pending: 0, total: 0 } }, lifetimeSavings: 7, totalRuns: 2, totalCostUsd: 0.00421 }],
    ["off", { enabled: false }],
  ]],
  ["memory:consolidation-preview", "/api/consolidation/preview", [
    ["clusters", { enabled: true, clusters: [{ seedId: ID, memberIds: [ID, "b", "c"], avgSimilarity: 0.91234, tier: "working" }], estimatedCostPerCluster: 0.002, totalEstimatedCost: 0.002 }],
    ["none", { enabled: true, clusters: [], estimatedCostPerCluster: 0, totalEstimatedCost: 0 }],
    ["off", { enabled: false }],
  ]],
  ["deploy:status", "/api/deployment", [
    ["stats", { enabled: true, stats: { totalDeployments: 3, successful: 2, failed: 1, lastDeployment: AT, circuitBreakerState: "CLOSED" }, history: [] }],
    ["never", { enabled: true, stats: { totalDeployments: 0, successful: 0, failed: 0, circuitBreakerState: "OPEN" }, history: [] }],
    ["off", { enabled: false }],
  ]],
  ["deploy:history", "/api/deployment", [
    ["rows", { enabled: true, stats: { totalDeployments: 2, successful: 1, failed: 1, circuitBreakerState: "CLOSED" }, history: [
      { proposedAt: AT, status: "completed", duration: 65_000, approvedBy: "operator", note: "n" },
      { proposedAt: AT - 86_400_000, status: "rejected", duration: null },
    ] }],
    ["none", { enabled: true, stats: { totalDeployments: 0, successful: 0, failed: 0, circuitBreakerState: "CLOSED" }, history: [] }],
    ["off", { enabled: false }],
  ]],
];

/** A change: its command, the path it posts to and an answer that fits. */
const POSTS: Array<[string, string, unknown]> = [
  ["trigger nightly-build", "/api/daemon/trigger", { status: "submitted", taskId: "task_1" }],
  ["reset nightly-build", "/api/daemon/circuit/reset", { status: "ok" }],
  [`approve abc-1`, "/api/daemon/approvals/abc-1/approve", { status: "ok" }],
  [`deny abc-1`, "/api/daemon/approvals/abc-1/deny", { status: "ok" }],
  ["budget reset", "/api/daemon/budget/reset", { status: "ok" }],
  ["digest", "/api/daemon/digest/send", { status: "sent" }],
  ["notify --level high --message ping", "/api/daemon/notify", { status: "sent", deliveredTo: ["web"] }],
  [`agent stop ${ID}`, `/api/agents/${ID}/stop`, { status: "ok" }],
  [`agent start ${ID}`, `/api/agents/${ID}/start`, { status: "ok" }],
  [`agent budget set ${ID} 2.5`, `/api/agents/${ID}/budget`, { status: "ok" }],
  ["delegation:tier code_review cheap", "/api/delegations/tier", { status: "ok" }],
  ["memory:consolidation-undo log-7", "/api/consolidation/undo", { status: "ok" }],
  ["memory:consolidate", "/api/consolidation/run", { status: "done", processed: 3, remaining: 0, clustersFound: 2, costUsd: 0.0123 }],
  ["deploy:check", "/api/deployment/check", { ready: true, testPassed: true, gitClean: true, branchMatch: true }],
];

const GROUPS = ["", "agent", "budget", "agent budget"];
const LEAVES = [
  "status", "start", "stop", "trigger", "reset", "audit", "approve", "deny", "config", "budget reset", "digest",
  "notifications", "notify", "memory:decay-status", "chain:status", "agent list", "agent status", "agent stop",
  "agent start", "agent budget set", "delegation:history", "delegation:stats", "delegation:watch", "delegation:tier",
  "memory:consolidation-status", "memory:consolidation-preview", "memory:consolidate", "memory:consolidation-undo",
  "deploy:status", "deploy:history", "deploy:check", "job",
];

export function daemonCases(add: Add): void {
  const cli = (name: string, line: string | string[], setup: Omit<Setup, "argv"> = {}): void =>
    add(name, { argv: ["daemon", ...(typeof line === "string" ? words(line) : line)], ...setup });

  // Commander's own answers: help of every command, and what it refuses.
  for (const group of GROUPS) {
    cli(`help daemon ${group}`, `${group} --help`);
    cli(`bare daemon ${group}`, group);
    cli(`unknown under daemon ${group}`, `${group} nosuch`);
  }
  for (const leaf of LEAVES) cli(`help daemon ${leaf}`, `${leaf} --help`);
  for (const line of [
    "help", "help audit", "help agent", "help nosuch", "stats", "trigger", "reset", "approve", "job", "agent status",
    "agent budget set", "agent budget set x", "delegation:tier code_review", "status extra", "status --nope",
    "audit --limit", "audit --lim 5", "notify", "notify --level high", "notify --message hi", "notify --level",
    "notify --nope", "trigger --nope", "notify --level high --help",
  ]) {
    cli(`parse ${line}`, line);
  }
  for (const columns of [40, 60, 100]) {
    cli(`help on a terminal of ${columns}`, "--help", { columns, errColumns: columns });
    cli(`audit help on a terminal of ${columns}`, "audit --help", { columns, errColumns: columns });
  }

  // Every read and change with no way to the daemon.
  for (const [line] of READS) {
    cli(`${line} with no dashboard`, line);
    cli(`${line} with nothing listening`, line, { dashboard: "closed" });
  }
  for (const [line] of POSTS) {
    cli(`${line} with no dashboard and no credential`, line);
    cli(`${line} with no credential`, line, { dashboard: "closed" });
    cli(`${line} with nothing listening`, line, { dashboard: "closed", credential: "ok" });
  }
  cli("job with no dashboard", "job 0123456789abcdef");
  cli("start says it cannot", "start");
  cli("stop says it cannot", "stop");
  cli("status with no configuration", "status", { env: null });
  cli("reset with no configuration", "reset x", { env: null });
  cli("status over a disabled dashboard with a token", "status", { env: "WEBSOCKET_DASHBOARD_AUTH_TOKEN=abc\n" });

  // Reads against the fake dashboard.
  for (const [line, path, answers] of READS) {
    for (const [name, body] of answers) {
      cli(`${line}: ${name}`, line, { dashboard: { [`GET ${path}`]: [ok(body)] } });
      if (/^(memory:decay|memory:consolidation|chain|agent|delegation:(history|stats)|deploy)/.test(line)) {
        cli(`${line} --json: ${name}`, `${line} --json`, { dashboard: { [`GET ${path}`]: [ok(body)] } });
      }
    }
    const [name, body] = answers[0]!;
    cli(`${line}: ${name}, with a dashboard token`, line, {
      env: "WEBSOCKET_DASHBOARD_AUTH_TOKEN=dash-token\n",
      dashboard: { [`GET ${path}`]: [ok(body)] },
    });
    cli(`${line}: unexpected shape`, line, { dashboard: { [`GET ${path}`]: [ok({ nothing: true })] } });
    cli(`${line}: not an object`, line, { dashboard: { [`GET ${path}`]: [ok("[1]")] } });
    cli(`${line}: refused`, line, { dashboard: { [`GET ${path}`]: [say(403, { error: "no entry" })] } });
  }
  const status = (answer: Answer): Setup["dashboard"] => ({ "GET /api/daemon": [answer] });
  cli("status: 401", "status", { dashboard: status(say(401, {})) });
  cli("status: 500 with text", "status", { dashboard: status(say(500, "boom")) });
  cli("status: not JSON", "status", { dashboard: status(ok("<html>")) });
  cli("status: dropped", "status", { dashboard: status({ drop: true }) });
  cli("status: wildcard bind", "status", { env: "BIND_HOST=0.0.0.0\n", dashboard: status(ok({ running: true })) });

  const list = (query: string, body: unknown): Setup["dashboard"] => ({ [`GET ${query}`]: [ok(body)] });
  const none = { enabled: true, entries: [] };
  for (const [name, args, query] of [
    ["5", ["--limit", "5"], "limit=5"], ["=5", ["--limit=5"], "limit=5"], ["abc", ["--limit", "abc"], "limit=20"],
    ["0", ["--limit", "0"], "limit=20"], ["-3", ["--limit", "-3"], "limit=-3"], ["7.9", ["--limit", "7.9"], "limit=7"],
    ["twice", ["--limit", "1", "--limit", "2"], "limit=2"], ["a flag", ["--limit", "--level"], "limit=20"],
    ["huge", ["--limit", "1e3"], "limit=1"],
  ] as Array<[string, string[], string]>) {
    cli(`audit --limit ${name}`, ["audit", ...args], { dashboard: list(`/api/daemon/audit?${query}`, none) });
    cli(`notifications --limit ${name}`, ["notifications", ...args], { dashboard: list(`/api/daemon/notifications?${query}`, none) });
  }
  for (const level of ["silent", "LOW", "High", "nope", "", "a b&c"]) {
    cli(`notifications --level ${level}`, ["notifications", "--level", level], {
      dashboard: list(`/api/daemon/notifications?limit=20&level=${level.toLowerCase()}`, none),
    });
  }
  const delegations = { enabled: true, history: [
    { id: 3, parentAgentId: "p", type: "analysis", tier: "cheap", model: "m", status: "completed" },
    { id: 2, parentAgentId: "p", type: "code_review", tier: "cheap", model: "m", status: "completed" },
    { id: 1, parentAgentId: "p", type: "analysis", tier: "cheap", model: "m", status: "completed" },
  ] };
  for (const args of [["--limit", "1"], ["--type", "analysis"], ["--type", "nope"], ["--limit", "0"], ["--limit", "-1"],
    ["--limit", "x"], ["--type", "analysis", "--limit", "1", "--json"]]) {
    cli(`delegation:history ${args.join(" ")}`, ["delegation:history", ...args], { dashboard: list("/api/delegations", delegations) });
  }
  const history = { enabled: true, stats: { totalDeployments: 3, successful: 3, failed: 0, circuitBreakerState: "CLOSED" },
    history: [3, 2, 1].map((n) => ({ proposedAt: AT + n, status: `s${n}` })) };
  for (const limit of ["1", "0", "-1", "x", "2"]) {
    cli(`deploy:history --limit ${limit}`, ["deploy:history", "--limit", limit], { dashboard: list("/api/deployment", history) });
  }
  for (const id of ["not-a-uuid", "0A1B2C3D-1111-2222-3333-444455556666", "../x"]) {
    cli(`agent status ${id}`, ["agent", "status", id], { dashboard: list("/api/agents", { enabled: true, agents: [AGENT] }) });
    cli(`agent stop ${id}`, ["agent", "stop", id], { dashboard: {}, credential: "ok" });
    cli(`agent start ${id}`, ["agent", "start", id], { dashboard: {}, credential: "ok" });
    cli(`agent budget set ${id}`, ["agent", "budget", "set", id, "1"], { dashboard: {}, credential: "ok" });
  }
  for (const amount of ["0", "-5", "abc", "1e2", "0.1.2", "Infinity", "3usd", ""]) {
    cli(`agent budget set amount ${amount}`, ["agent", "budget", "set", ID, amount], {
      dashboard: { [`POST /api/agents/${ID}/budget`]: [ok({ status: "ok" })] }, credential: "ok",
    });
  }
  for (const [type, tier] of [["nope", "cheap"], ["code_review", "nope"], ["code_review", "local"], ["x y", "premium"]]) {
    cli(`delegation:tier ${type} ${tier}`, ["delegation:tier", type!, tier!], {
      dashboard: { "POST /api/delegations/tier": [ok({ status: "ok" })] }, credential: "ok",
    });
  }
  for (const level of ["nope", "HIGH", ""]) {
    cli(`notify --level ${level}`, ["notify", "--level", level, "--message", "m"], {
      dashboard: { "POST /api/daemon/notify": [ok({ status: "sent" })] }, credential: "ok",
    });
  }

  // Changes against the fake dashboard.
  for (const [line, path, body] of POSTS) {
    const route = (answer: Answer): Omit<Setup, "argv"> => ({ dashboard: { [`POST ${path}`]: [answer] }, credential: "ok" });
    cli(`${line}: done`, line, route(ok(body)));
    cli(`${line}: unexpected shape`, line, route(ok({ nothing: 1 })));
    cli(`${line}: refused`, line, route(say(409, { error: "not now" })));
    cli(`${line}: forbidden`, line, route(say(403, { error: "operator token" })));
    cli(`${line}: dropped`, line, route({ drop: true }));
    cli(`${line} with --force`, `${line} --force`, route(ok(body)));
  }
  const post = (path: string, answer: Answer, more: Omit<Setup, "argv"> = {}): Omit<Setup, "argv"> =>
    ({ dashboard: { [`POST ${path}`]: [answer] }, credential: "ok", ...more });
  const trigger = "/api/daemon/trigger";
  for (const [name, answer] of [
    ["approval", ok({ status: "approval" })],
    ["refused inside", ok({ status: "refused", reason: "circuit open" })],
    ["not found inside", ok({ status: "not_found" })],
    ["404", say(404, { status: "not_found" })],
    ["409", say(409, { status: "refused", reason: "disabled" })],
    ["500", say(500, { error: "x" })],
  ] as Array<[string, Answer]>) {
    cli(`trigger answered ${name}`, "trigger nightly-build", post(trigger, answer));
  }
  cli("trigger a name with a quote", ["trigger", "a'b \"c\" 😀"], post(trigger, ok({ status: "approval" })));
  cli("digest not delivered", "digest", post("/api/daemon/digest/send", ok({ status: "not_delivered", reason: "no channel" })));
  cli("digest not delivered, no reason", "digest", post("/api/daemon/digest/send", ok({ status: "not_delivered" })));
  cli("notify missed", "notify --level low --message m",
    post("/api/daemon/notify", ok({ status: "sent", deliveredTo: [], missed: "web is down" })));
  cli("notify older answer", "notify --level low --message m", post("/api/daemon/notify", ok({ status: "sent" })));
  cli("agent stop --force done", `agent stop ${ID} --force`, post(`/api/agents/${ID}/stop`, ok({ status: "ok" })));
  cli("reset with a dashboard token", "reset n", post("/api/daemon/circuit/reset", ok({ status: "ok" }), { env: "WEBSOCKET_DASHBOARD_AUTH_TOKEN=dash-token\n" }));
  for (const [name, credential] of [
    ["invalid JSON", "{"], ["short token", '{"baseUrl":"http://127.0.0.1:<port>","pid":1,"token":"short"}'],
    ["ftp", `{"baseUrl":"ftp://x","pid":1,"token":"${TOKEN}"}`], ["a folder", "dir"],
    ["elsewhere", `{"baseUrl":"http://127.0.0.1:1999","pid":1,"token":"${TOKEN}"}`],
  ]) {
    cli(`reset with a credential that is ${name}`, "reset n", {
      dashboard: { "POST /api/daemon/circuit/reset": [ok({ status: "ok" })] }, credential: credential!,
    });
  }

  // Deploy check: the question, the proposal and what each answer says.
  const check = "/api/deployment/check";
  const ready = { ready: true, testPassed: true, gitClean: true, branchMatch: true };
  for (const [name, body] of [
    ["ready", ready],
    ["not ready", { ready: false, reason: "tests failed", testPassed: false, gitClean: true, branchMatch: false }],
    ["not ready, no reason", { ready: false, reason: null, testPassed: false, gitClean: false, branchMatch: false }],
    ["proposed", { ...ready, proposed: true }],
    ["proposal refused", { ...ready, proposed: false, proposalRefused: "circuit open" }],
    ["not proposed", { ...ready, proposed: false }],
    ["off", { enabled: false }],
  ] as Array<[string, unknown]>) {
    for (const flags of ["", " --execute", " --execute --force"]) {
      cli(`deploy:check${flags}: ${name}`, `deploy:check${flags}`, post(check, ok(body)));
    }
  }

  // Jobs: a change that outlasts one answer.
  const job = "0123456789abcdef";
  const run = "/api/consolidation/run";
  const looks = `GET /api/daemon/jobs/${job}`;
  const record = (state: string, more: object = {}): Answer => ok({ id: job, kind: "consolidation", state, startedAt: AT, ...more });
  const result = { status: "done", processed: 3, remaining: 1, clustersFound: 2, costUsd: 0.5 };
  const waiting = (looked: Answer[], more: Omit<Setup, "argv"> = {}): Omit<Setup, "argv"> =>
    ({ dashboard: { [`POST ${run}`]: [say(202, { jobId: job })], [looks]: looked }, credential: "ok", ...more });
  cli("job waited: done", "memory:consolidate", waiting([record("running"), record("done", { result })]));
  cli("job waited on a terminal", "memory:consolidate", waiting([record("done", { result })], { errColumns: 100 }));
  cli("job waited: failed", "memory:consolidate", waiting([record("failed", { error: "disk full" })]));
  cli("job waited: failed without a reason", "memory:consolidate", waiting([record("failed")]));
  cli("job waited: odd result", "memory:consolidate", waiting([record("done", { result: { nothing: 1 } })]));
  cli("job waited: odd job", "memory:consolidate", waiting([ok({ nothing: 1 })]));
  cli("job waited: refused", "memory:consolidate", waiting([say(404, { error: "no such job" })]));
  cli("job waited: unreachable", "memory:consolidate", waiting([{ drop: true }]));
  cli("job waited: two misses then done", "memory:consolidate", waiting([{ drop: true }, { drop: true }, record("done", { result })]));
  cli("job waited: misses reset", "memory:consolidate",
    waiting([{ drop: true }, { drop: true }, record("running"), { drop: true }, { drop: true }, record("done", { result })]));
  cli("job waited: interrupted", "memory:consolidate", waiting([record("running")], { interrupt: true }));
  cli("job waited: interrupted on a terminal", "memory:consolidate", waiting([record("running")], { interrupt: true, errColumns: 100 }));
  cli("job already running", "memory:consolidate", post(run, say(409, { error: "already running", jobId: job })));
  cli("job already running, no id", "memory:consolidate", post(run, say(409, { error: "already running" })));
  cli("deploy check as a job", "deploy:check --execute", {
    dashboard: { [`POST ${check}`]: [say(202, { jobId: job })], [looks]: [record("done", { result: { ...ready, proposed: true } })] },
    credential: "ok",
  });

  // `daemon job <id>`.
  for (const [name, answer] of [
    ["running", record("running")],
    ["done", record("done", { finishedAt: AT + 65_000, result: { b: 1, a: [1, "x"] } })],
    ["done without a result", record("done", { finishedAt: AT })],
    ["failed", record("failed", { finishedAt: AT + 5, error: "boom" })],
    ["odd", ok({ id: job })],
    ["unknown", say(404, { error: "no such job" })],
  ] as Array<[string, Answer]>) {
    cli(`job: ${name}`, ["job", job], { dashboard: { [looks]: [answer] } });
  }
  cli("job: upper case id", ["job", job.toUpperCase()], { dashboard: { [looks]: [record("running")] } });
  cli("job: not an id", ["job", "zz"], { dashboard: {} });
  cli("job: a path", ["job", "../../x"], { dashboard: {} });
}
