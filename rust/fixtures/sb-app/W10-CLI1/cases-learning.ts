// `strada learning`, `metrics` and `cross-session` over seeded stores.
import type { Setup } from "./harness.js";

type Add = (name: string, setup: Setup) => void;
const words = (line: string): string[] => line.split(" ").filter(Boolean);

const AT = 1_750_000_000_000;
const text = (value: string): string => `'${value.replaceAll("'", "''")}'`;

interface Rule {
  id: string;
  name: string;
  status?: string;
  confidence?: number;
  trigger?: string;
  action?: string;
  type?: string;
  created?: string;
  applied?: number;
  failed?: number;
  cooling?: number;
  hits?: number;
  boot?: number;
}

function rule(r: Rule): string {
  const applied = r.applied ?? 0;
  const failed = r.failed ?? 0;
  const stats = JSON.stringify({ timesSuggested: applied + 1, timesApplied: applied, timesFailed: failed,
    successRate: applied + failed === 0 ? 0 : applied / (applied + failed), averageExecutionTimeMs: 0 });
  const created = r.created ?? String(AT);
  const columns = ["id", "name", "type", "status", "confidence", "trigger_pattern", "action", "context_conditions",
    "stats", "created_at", "updated_at", "bayesian_alpha", "bayesian_beta"];
  const values = [text(r.id), text(r.name), text(r.type ?? "correction"), text(r.status ?? "active"),
    r.confidence ?? 0.5, text(r.trigger ?? "when it happens"), text(r.action ?? "do the thing"), "'[]'",
    text(stats), created, created, applied + 1, failed + 1];
  if (r.cooling !== undefined) {
    columns.push("cooling_started_at");
    values.push(r.cooling);
  }
  if (r.hits !== undefined) {
    columns.push("cross_session_hit_count");
    values.push(r.hits);
  }
  if (r.boot !== undefined) {
    columns.push("origin_boot_count");
    values.push(r.boot);
  }
  return `INSERT INTO instincts (${columns.join(", ")}) VALUES (${values.join(", ")})`;
}

const credit = (instinct: string, n: number, success: number, before: number, after: number): string =>
  `INSERT INTO instinct_credit_log (instinct_id, session_id, task_run_id, success, verdict_score, source, confidence_before, confidence_after, status_at, timestamp) VALUES (${text(instinct)}, 's${n}', 'run-${n}', ${success}, ${success ? 0.9 : 0.1}, 'run-verdict', ${before}, ${after}, 'active', ${AT + n * 1000})`;
const shown = (instinct: string, n: number, judged: string | null): string =>
  `INSERT INTO instinct_exposure_log (instinct_id, session_id, task_run_id, shown_at, judged_at, judged_as) VALUES (${text(instinct)}, 's${n}', 'run-${n}', ${AT + n * 1000}, ${judged === null ? "NULL" : AT + n * 1000 + 5}, ${judged === null ? "NULL" : text(judged)})`;
const logged = (instinct: string, from: string, to: string, reason: string, n: number): string =>
  `INSERT INTO instinct_lifecycle_log (instinct_id, from_status, to_status, reason, confidence_at_transition, bayesian_alpha, bayesian_beta, observation_count, timestamp) VALUES (${text(instinct)}, '${from}', '${to}', ${text(reason)}, 0.4, 2, 3, 5, ${AT + n})`;

const LONG = "x".repeat(130);
const RULES = [
  rule({ id: "i-bad", name: "Prefer the pool", confidence: 0.31, applied: 2, failed: 7, trigger: "allocating in Update()", action: "use the object pool 😀" }),
  rule({ id: "i-good", name: "Null check first", status: "permanent", confidence: 0.97, applied: 30, failed: 1 }),
  rule({ id: "i-new", name: "Fresh idea", status: "proposed", confidence: 0.2, type: "tool_usage" }),
  rule({ id: "i-old", name: "Old habit", status: "deprecated", confidence: 0.1, applied: 1, failed: 9 }),
  rule({ id: "i-long", name: "Long " + LONG, trigger: LONG, action: "😀".repeat(70), confidence: 0.55, cooling: AT }),
  credit("i-bad", 1, 1, 0.5, 0.6),
  credit("i-bad", 2, 0, 0.6, 0.45),
  credit("i-bad", 3, 0, 0.45, 0.31),
  credit("i-good", 4, 1, 0.9, 0.97),
  credit("i-old", 5, 0, 0.2, 0.1),
  shown("i-bad", 1, "success"),
  shown("i-bad", 2, "failure"),
  shown("i-bad", 3, "failure"),
  shown("i-bad", 6, null),
  shown("i-good", 4, "success"),
  shown("i-new", 7, null),
  logged("i-bad", "proposed", "active", "promoted: it worked", 10),
  logged("i-old", "active", "deprecated", "failed too often", 20),
];

export function learningCases(add: Add): void {
  const cli = (name: string, line: string | string[], setup: Omit<Setup, "argv"> = {}): void =>
    add(name, { argv: typeof line === "string" ? words(line) : line, ...setup });
  const seeded = (name: string, line: string | string[], more: Omit<Setup, "argv"> = {}): void =>
    cli(name, line, { seed: RULES, ...more });

  const SUBS = ["suspects", "search", "coverage", "ledger", "retire"];
  cli("help learning", "learning --help");
  cli("bare learning", "learning");
  cli("unknown under learning", "learning nosuch");
  for (const sub of SUBS) cli(`help learning ${sub}`, `learning ${sub} --help`);
  for (const line of ["learning search", "learning ledger", "learning retire", "learning retire i-bad",
    "learning retire i-bad --reason", "learning suspects --limit", "learning suspects extra"]) {
    cli(`parse ${line}`, line);
  }
  cli("help learning on a terminal of 60", "learning retire --help", { columns: 60, errColumns: 60 });

  for (const line of ["learning suspects", "learning suspects --json", "learning coverage", "learning coverage --json"]) {
    cli(`${line} on an empty store`, line);
    seeded(line, line);
    cli(`${line} with no configuration`, line, { env: null });
  }
  seeded("suspects include retired", "learning suspects --include-retired");
  seeded("suspects include retired json", "learning suspects --include-retired --json");
  for (const value of ["1", "0", "-2", "abc", "2.9", "3x", ""]) {
    seeded(`suspects limit '${value}'`, ["learning", "suspects", "--limit", value]);
    seeded(`search limit '${value}'`, ["learning", "search", "o", "--limit", value]);
    seeded(`ledger runs '${value}'`, ["learning", "ledger", "i-bad", "--runs", value]);
  }
  for (const value of ["1", "0.5", "100000", "0", "-1", "abc", "1e9", ""]) {
    seeded(`coverage since-days '${value}'`, ["learning", "coverage", "--since-days", value]);
  }
  seeded("coverage since-days json", "learning coverage --since-days 100000 --json");
  for (const value of ["o", "POOL", "nothing at all", "😀", "x", "%", "_", "", "when"]) {
    seeded(`search '${value}'`, ["learning", "search", value]);
    seeded(`search '${value}' json`, ["learning", "search", value, "--json"]);
  }
  cli("search with no configuration", "learning search a", { env: null });
  cli("ledger with no configuration", "learning ledger a", { env: null });
  cli("retire with no configuration", "learning retire a --reason r", { env: null });
  for (const id of ["i-bad", "i-good", "i-new", "i-old", "i-long", "nope"]) {
    seeded(`ledger ${id}`, ["learning", "ledger", id]);
    seeded(`ledger ${id} json`, ["learning", "ledger", id, "--json"]);
  }
  const after = ["SELECT id, status, confidence FROM instincts ORDER BY id",
    "SELECT instinct_id, from_status, to_status, reason FROM instinct_lifecycle_log ORDER BY id"];
  for (const id of ["i-bad", "i-old", "i-good", "nope"]) {
    for (const flags of [[], ["--json"], ["--quarantine"], ["--quarantine", "--json"]]) {
      seeded(`retire ${id} ${flags.join(" ")}`, ["learning", "retire", id, "--reason", "  it misleads  ", ...flags], { queries: after });
    }
  }
  seeded("retire by another", ["learning", "retire", "i-bad", "--reason", "r", "--actor", "the lead"], { queries: after });
  seeded("retire with a blank reason", ["learning", "retire", "i-bad", "--reason", "   "], { queries: after });

  // metrics
  const DAY_AGO = "{NOW-1d}";
  const task = (id: string, session: string, type: string, status: string, ended: string, ids: string[]): string =>
    `INSERT INTO task_metrics (id, session_id, task_type, task_description, completion_status, paor_iterations, tool_call_count, instinct_ids, instinct_count, started_at, completed_at, duration_ms) VALUES (${text(id)}, ${text(session)}, '${type}', 'a task', '${status}', 3, 7, ${text(JSON.stringify(ids))}, ${ids.length}, ${ended} - 1000, ${ended}, 1000)`;
  const WEEK = 7 * 86_400_000;
  const weekStart = Math.floor(Date.now() / WEEK) * WEEK;
  const METRICS = [
    ...RULES,
    task("t1", "chat-a", "interactive", "success", DAY_AGO, ["i-bad", "i-good"]),
    task("t2", "chat-a", "background", "failure", "{NOW-3d}", []),
    task("t3", "chat-b", "interactive", "partial", "{NOW-40d}", ["i-good"]),
    task("t4", "chat-b", "subtask", "success", DAY_AGO, []),
    `INSERT INTO instinct_weekly_counters (week_start, event_type, count) VALUES (${weekStart}, 'promoted', 2), (${weekStart}, 'cooling_started', 1), (${weekStart - WEEK}, 'deprecated', 4)`,
  ];
  const withMetrics = (name: string, line: string | string[]): void => cli(name, line, { seed: METRICS });
  cli("help metrics", "metrics --help");
  cli("help cross-session", "cross-session --help");
  cli("parse metrics extra", "metrics extra");
  cli("parse metrics --since", "metrics --since");
  cli("parse cross-session --nope", "cross-session --nope");
  for (const flags of ["", "--json"]) {
    cli(`metrics ${flags} on an empty store`, `metrics ${flags}`);
    withMetrics(`metrics ${flags}`, `metrics ${flags}`);
    for (const since of ["1d", "7d", "2h", "30m", "90d", "100000000d", "soon", "1y", "-1d", "0d"]) {
      withMetrics(`metrics --since ${since} ${flags}`, `metrics --since ${since} ${flags}`);
    }
    for (const session of ["chat-a", "chat-b", "nobody"]) {
      withMetrics(`metrics --session ${session} ${flags}`, `metrics --session ${session} ${flags}`);
    }
    cli(`metrics ${flags} with no configuration`, `metrics ${flags}`, { env: null });
    cli(`cross-session ${flags} with no configuration`, `cross-session ${flags}`, { env: null });
    cli(`cross-session ${flags} on an empty store`, `cross-session ${flags}`);
  }
  withMetrics("metrics --since empty", ["metrics", "--since", ""]);
  withMetrics("metrics --session empty", ["metrics", "--session", ""]);

  const CROSS = [
    rule({ id: "c1", name: "Seen often", hits: 9, boot: 1, confidence: 0.875, created: "{NOW-2d}" }),
    rule({ id: "c2", name: "A name that goes on for far longer than the column allows 😀😀", hits: 3, boot: 2, confidence: 0.005, created: "{NOW-20d}" }),
    rule({ id: "c3", name: "Never", boot: 2, created: "{NOW-60d}" }),
    rule({ id: "c4", name: "Ancient", created: "{NOW-200d}", hits: 1, confidence: 1 }),
    `INSERT INTO instinct_scopes (instinct_id, project_path, created_at) VALUES ('c1', '*', 1), ('c2', '/a', 1), ('c2', '/b', 1), ('c3', '/a', 1)`,
  ];
  for (const flags of ["", "--json"]) {
    cli(`cross-session ${flags}`, `cross-session ${flags}`, { seed: CROSS, migrated: true });
    cli(`cross-session ${flags} before its migration`, `cross-session ${flags}`, { seed: [rule({ id: "c5", name: "Plain" })] });
  }
  cli("metrics over a database that is a folder", "metrics", { files: { ".strada/.strada-memory/learning.db": "dir" } });
  cli("cross-session over a database that is a folder", "cross-session", { files: { ".strada/.strada-memory/learning.db": "dir" } });
  cli("learning over a database that is not one", "learning suspects", { files: { ".strada/.strada-memory/learning.db": "not a database, not at all" } });
  cli("metrics over a database that is not one", "metrics", { files: { ".strada/.strada-memory/learning.db": "not a database, not at all" } });
}
