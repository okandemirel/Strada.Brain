// Held-out inputs of `strada learning`, `metrics` and `cross-session`: rows the recordings lack.
import type { Setup } from "./harness.js";

type Add = (name: string, setup: Setup) => void;
type More = Omit<Setup, "argv">;
const words = (line: string): string[] => line.split(" ").filter(Boolean);
const text = (value: string): string => `'${value.replaceAll("'", "''")}'`;

const AT = 1_750_000_000_000;

/** An `instincts` row; a column's value is SQL. */
function rule(id: string, more: Record<string, string | number> = {}): string {
  const row: Record<string, string | number> = {
    id: text(id), name: text(`Rule ${id}`), type: "'correction'", status: "'active'", confidence: 0.5,
    trigger_pattern: "'when'", action: "'then'", context_conditions: "'[]'",
    stats: text('{"timesSuggested":1,"timesApplied":0,"timesFailed":0,"successRate":0,"averageExecutionTimeMs":0}'),
    created_at: AT, updated_at: AT, ...more,
  };
  return `INSERT INTO instincts (${Object.keys(row).join(", ")}) VALUES (${Object.values(row).join(", ")})`;
}
const stats = (more: object): string => text(JSON.stringify({ timesSuggested: 1, timesApplied: 0, timesFailed: 0, successRate: 0, averageExecutionTimeMs: 0, ...more }));
const insert = (table: string, row: Record<string, string | number>): string =>
  `INSERT INTO ${table} (${Object.keys(row).join(", ")}) VALUES (${Object.values(row).join(", ")})`;
const credit = (id: string, n: number, more: Record<string, string | number> = {}): string =>
  insert("instinct_credit_log", { instinct_id: text(id), session_id: text(`s${n}`), task_run_id: text(`r${n}`), success: 0, verdict_score: 0.1,
    source: "'run-verdict'", confidence_before: 0.5, confidence_after: 0.4, status_at: "'active'", timestamp: AT + n * 1000, ...more });
const logged = (id: string, from: string, to: string, reason: string, n: number): string =>
  insert("instinct_lifecycle_log", { instinct_id: text(id), from_status: text(from), to_status: text(to), reason: text(reason),
    confidence_at_transition: 0.4, bayesian_alpha: 2, bayesian_beta: 3, observation_count: 5, timestamp: AT + n });
const shown = (id: string, n: number, judged: boolean): string =>
  insert("instinct_exposure_log", { instinct_id: text(id), session_id: "'s'", task_run_id: text(`r${n}`), shown_at: AT + n * 1000,
    judged_at: judged ? AT + n * 1000 + 5 : "NULL", judged_as: judged ? "'success'" : "NULL" });
const artifact = (id: string, state: string, sources: string, more: Record<string, string | number> = {}): string =>
  insert("runtime_artifacts", { id: text(id), kind: "'skill'", state: text(state), name: text(`Artifact ${id} 😀`), description: "'d'", guidance: "'g'",
    task_types: "'[]'", task_patterns: "'[]'", required_tool_names: "'[]'", required_capabilities: "'[]'", source_instinct_ids: text(sources),
    source_trajectory_ids: "'[]'", stats: "'{}'", created_at: AT, updated_at: AT + 5000, ...more });
const feedback = (n: number, type: string, ids: string): string =>
  insert("feedback", { id: text(`f${n}`), type: text(type), instinct_ids: text(ids), source: "'button'", created_at: AT + n * 500 });

const RICH = [
  rule("a", { name: text("Quote's \"rule\"\nin two lines"), stats: stats({ timesApplied: 3, timesFailed: 2.5 }), confidence: 1, bayesian_alpha: 4, bayesian_beta: 3.5,
    source_trajectory_ids: text('["t1","t2"]'), origin_session_id: "'sess'" }),
  ...Array.from({ length: 12 }, (_, n) => credit("a", n, { success: n % 3 === 0 ? 1 : 0, verdict_score: n / 11, confidence_after: 0.9999 })),
  ...Array.from({ length: 11 }, (_, n) => credit("a", 20 + n, { applied: 0, exposed_at: AT + 500 })),
  logged("a", "proposed", "active", "first\nsecond", 1), logged("a", "active", "active", "", 2),
  rule("b", { status: "'deprecated'", stats: stats({ timesApplied: 1, timesFailed: 4 }), seed: 1, updated_at: AT + 9000 }),
  credit("b", 1), credit("b", 60, { exposed_at: AT + 1000 }), credit("b", 61, { exposed_at: AT + 60_000 }), credit("b", 62),
  logged("b", "active", "deprecated", "why not 😀", 30_000),
  rule("c", { status: "'quarantined'", stats: stats({ timesFailed: 1 }) }), artifact("c1", "active", '["c"]'), artifact("c2", "shadow", '["c","a"]'),
  rule("d", { status: "'evolved'", evolved_to: "'a'" }), artifact("d1", "retired", '["d"]', { retired_at: AT + 7_200_000 }), artifact("d2", "rejected", '["d"]'),
  rule("e", { status: "'proposed'", confidence: 0.0005 }),
  rule("f", { type: "'tool_chain'", trigger_pattern: text(`${"a".repeat(119)}😀z`), action: text("İstanbul ẞ TOOL\tx") }),
  feedback(1, "thumbs_up", '["a"]'), feedback(2, "thumbs_down", '["a","b"]'), feedback(3, "correction", '["f"]'), feedback(4, "teaching", '["a"]'), feedback(5, "thumbs_down", "e"),
  shown("a", 1, true), shown("a", 2, false), shown("b", 3, false), shown("e", 4, true), shown("gone", 5, false),
  insert("instinct_scopes", { instinct_id: "'a'", project_path: "'/p one'", created_at: 1 }),
  insert("instinct_scopes", { instinct_id: "'a'", project_path: "'*'", created_at: 2 }),
];

const task = (id: string, status: string, ended: string, more: Record<string, string | number> = {}): string =>
  insert("task_metrics", { id: text(id), session_id: "'chat'", task_type: "'interactive'", task_description: "'t'", completion_status: text(status),
    paor_iterations: 3, tool_call_count: 7, instinct_ids: "'[]'", instinct_count: 0, started_at: ended, completed_at: ended, duration_ms: 1, ...more });
const week = (weeks: number, type: string, count: string | number): string =>
  insert("instinct_weekly_counters", { week_start: `{WEEK-${weeks}}`, event_type: text(type), count });

export function learningHeldOut(add: Add): void {
  const cli = (name: string, line: string | string[], more: More = {}): void =>
    add(name, { argv: typeof line === "string" ? words(line) : line, ...more });
  const rich = (line: string | string[], more: More = {}): void =>
    cli(`rich: ${typeof line === "string" ? line : JSON.stringify(line)}`, line, { seed: RICH, ...more });

  for (const args of [
    ["learning", "--json"], ["learning", "help", "retire"], ["learning", "help", "x"], ["learning", "suspect"], ["learning", "leger", "a"], ["learning", "retire", "--reason", "x"],
    ["learning", "retire", "a", "--reson", "x"], ["learning", "retire", "a", "--reason", "x", "--quarantin"], ["learning", "suspects", "--include"], ["learning", "coverage", "--since", "3"],
    ["learning", "coverage", "--since-days"], ["learning", "ledger", "--runs", "3"], ["learning", "search", "-h"], ["learning", "search", "-q"], ["metrics", "--sesion", "x"], ["metrics", "-j"],
    ["metrics", "--json=1"], ["metrics", "--", "--json"], ["cross-session", "--jsn"], ["cross-session", "help"], ["metrics", "help"], ["learning", "retire", "a", "--json", "--reason"],
  ]) cli(`argv ${JSON.stringify(args)}`, args);
  cli("terminal of 90", "learning --help", { columns: 90 });
  cli("terminal of 55", "metrics --help", { columns: 55 });
  cli("terminal of 100, coverage", "learning coverage --help", { columns: 100 });

  for (const id of ["a", "b", "c", "d", "e", "f"]) {
    rich(`learning ledger ${id}`);
    rich(`learning ledger ${id} --json`);
  }
  for (const line of ["learning suspects", "learning suspects --json", "learning suspects --include-retired --limit=2", "learning suspects --include-retired --json",
    "learning ledger a --runs 3", "learning ledger a --runs 1 --json", "learning ledger A", "learning ledger a extra", "learning coverage", "learning coverage --json",
    "learning coverage --since-days 100000", "learning coverage --since-days=.0001", "learning coverage --since-days 1e8d", "learning coverage --since-days 1e400", "learning coverage --since-days 1e9 --json",
    "metrics", "metrics --json", "cross-session", "cross-session --json", "learning suspects --limit 1e3", "learning search rule --limit 1"]) rich(line);
  for (const query of [" RULE ", "quote's", "\nin", "istanbul", "i̇stanbul", "ß", "ẞ", "tool\tx", "😀", "--", "\\", "when"]) {
    if (query !== "--") rich(["learning", "search", query]);
    rich(["learning", "search", "--json", "--", query]);
  }
  rich(["learning", "ledger", ""]);
  rich(["learning", "ledger", "it's"]);
  const after: More = { queries: [
    "SELECT id, status, confidence, evolved_to FROM instincts ORDER BY id", "SELECT instinct_id, from_status, to_status, reason, confidence_at_transition, bayesian_alpha, bayesian_beta, observation_count FROM instinct_lifecycle_log ORDER BY id",
    "SELECT id, state, last_state_reason, source_evidence_at_close FROM runtime_artifacts ORDER BY id", "SELECT event_type, count FROM instinct_weekly_counters ORDER BY event_type",
  ] };
  for (const id of ["a", "b", "c", "d", "e"]) {
    rich(["learning", "retire", id, "--reason", "it's\tnot 😀\u00a0"], after);
    rich(["learning", "retire", "--quarantine", "--actor", "", "--json", "--reason=r=s", id, "more"], after);
  }
  rich(["learning", "retire", "a", "--reason", "\u00a0\ufeff\u2003"], after);
  rich(["learning", "retire", "a", "--reason", "one", "--reason", "two", "--actor=a b"], after);

  // Stored rows nobody meant to write.
  const odd: Array<[string, string[]]> = [
    ["a broken stats", [rule("x", { stats: "'{'" }), rule("y")]], ["null stats", [rule("x", { stats: "'null'" })]], ["empty stats", [rule("x", { stats: "'{}'" })]],
    ["texts in stats", [rule("x", { stats: text('{"timesApplied":"3","timesFailed":"2"}') })]], ["a list for stats", [rule("x", { stats: "'[]'" })]],
    ["null trajectories", [rule("x", { source_trajectory_ids: "'null'" })]], ["an object of trajectories", [rule("x", { source_trajectory_ids: "'{}'" })]],
    ["numbers for trajectories", [rule("x", { source_trajectory_ids: "'[1,null,\"a\"]'" })]], ["a text of trajectories", [rule("x", { source_trajectory_ids: "'\"ab\"'" })]],
    ["empty trajectories", [rule("x", { source_trajectory_ids: "''", tags: "''" })]], ["broken tags", [rule("x", { tags: "'['" })]],
    ["a text for a time", [rule("x", { created_at: "'soon'", updated_at: "'later'" })]], ["a date for a time", [rule("x", { created_at: "'2025-06-15'" })]],
    ["odd counters", [rule("x", { stats: text('{"timesApplied":true,"timesFailed":[1,2]}') }), rule("y", { stats: text('{"timesApplied":{"a":1},"timesFailed":true}') })]],
    ["a counter that is no count", [rule("x", { stats: text('{"timesApplied":null,"timesFailed":"many"}') }), rule("y", { stats: stats({ timesFailed: 4 }) })]],
    ["trajectories with a length", [rule("x", { source_trajectory_ids: text('{"length":"2"}') })]], ["nested trajectories", [rule("x", { source_trajectory_ids: "'[[1,null],{},true]'" })]],
    ["a fraction for a time", [rule("x", { created_at: 1.5 })]],
    ["a time too far", [rule("x", { created_at: 9e15, updated_at: 9e15, status: "'deprecated'" })]], ["a time before Christ", [rule("x", { created_at: -99999999999999, status: "'deprecated'", updated_at: -99999999999999 })]],
    ["zero cooling", [rule("x", { cooling_started_at: 0 })]], ["no alpha", [rule("x", { bayesian_alpha: "NULL", bayesian_beta: "NULL", stats: stats({ timesFailed: 3 }) })]],
    ["a number for a name", [rule("7", { id: 7, name: 7, action: 8.5, trigger_pattern: 1e21 })]], ["an empty name", [rule("x", { name: "''", trigger_pattern: "''", action: "''" })]],
    ["odd credits", [rule("x"), credit("x", 1, { success: 2, verdict_score: 1e21, confidence_before: -1, source: "'?'" }), credit("x", 2, { task_run_id: "NULL", status_at: "'?'", applied: 2 })]],
    ["odd changes", [rule("x"), logged("x", "?", "!", "r", 0), logged("x", "active", "deprecated", "", 1)]],
    ["changes at one time", [rule("x", { status: "'deprecated'" }), logged("x", "active", "deprecated", "one", 5), logged("x", "deprecated", "quarantined", "two", 5), logged("x", "a", "b", "three", 5)]],
    ["artifacts of odd sources", [rule("x", { status: "'deprecated'" }), artifact("1", "active", "x"), artifact("2", "active", '"x"'), artifact("3", "active", '["xx"]'), artifact("4", "active", '["x"]', { stats: "'{'" })]],
    ["equal scores", [rule("p", { stats: stats({ timesFailed: 1 }) }), rule("q", { stats: stats({ timesFailed: 1 }) }), rule("o", { stats: stats({ timesFailed: 1 }), confidence: 0.9 })]],
  ];
  for (const [name, seed] of odd) {
    const id = seed[0]!.includes("(7,") ? "7" : seed.length > 2 && name === "equal scores" ? "p" : "x";
    for (const line of [`learning ledger ${id}`, `learning ledger ${id} --json`, "learning suspects --include-retired", "learning suspects --json", "learning search r", "cross-session", "metrics"]) {
      cli(`${name}: ${line}`, line, { seed, migrated: true });
    }
  }

  const cross = [
    ...Array.from({ length: 12 }, (_, n) => rule(`n${n}`, { cross_session_hit_count: 100 - n, origin_boot_count: n % 3, confidence: n / 11, created_at: `{NOW-${[7.9, 8.1, 30.9, 31.1, 90.9, 91.1][n % 6]}d}` })),
    rule("long", { name: text(`${"n".repeat(39)}😀tail`), cross_session_hit_count: 1234567, confidence: 0.125, created_at: "{NOW-0d}" }),
    rule("late", { cross_session_hit_count: 1.5, origin_boot_count: "'x'", created_at: 9e15 }),
    insert("instinct_scopes", { instinct_id: "'n1'", project_path: "''", created_at: 1 }), insert("instinct_scopes", { instinct_id: "'gone'", project_path: "'/x'", created_at: 1 }),
    insert("instinct_scopes", { instinct_id: "'n1'", project_path: "'/x'", created_at: 1 }),
  ];
  for (const flags of ["", " --json"]) {
    cli(`cross-session of many${flags}`, `cross-session${flags}`, { seed: ["PRAGMA foreign_keys = OFF", ...cross], migrated: true });
    cli(`cross-session, no scopes table${flags}`, `cross-session${flags}`, { seed: ["DROP TABLE instinct_scopes", rule("x")], migrated: true });
    cli(`cross-session, a migrations table of its own${flags}`, `cross-session${flags}`, { seed: ["DROP TABLE migrations", rule("x")], migrated: true });
    cli(`cross-session extra${flags}`, `cross-session${flags} more`, { queries: ["SELECT name FROM migrations"] });
  }

  const metrics = [
    rule("a"), rule("b", { cooling_started_at: 5, status: "'permanent'" }), rule("c", { status: "'quarantined'" }), rule("d", { status: "'evolved'", cooling_started_at: 0 }),
    task("1", "success", "{NOW-0.01d}", { instinct_ids: "'[\"a\"]'", instinct_count: 3 }), task("2", "success", "{NOW-0.5d}", { paor_iterations: 4 }),
    task("3", "failure", "{NOW-1.5d}", { session_id: "'other'", paor_iterations: 1.25, tool_call_count: 0 }), task("4", "partial", "{NOW-100d}", { instinct_count: 1 }), task("5", "partial", "9e15"),
    week(0, "cooling_recovered", 5), week(0, "promoted", 1.5), week(2, "deprecated", 2), week(2, "promoted", 0), week(3, "cooling_started", 7), week(4, "promoted", 99),
  ];
  const measured = (line: string | string[]): void => cli(`measured: ${typeof line === "string" ? line : JSON.stringify(line)}`, line, { seed: metrics });
  for (const line of ["metrics", "metrics --json", "metrics --since 1d", "metrics --since 720m --json", "metrics --since=24h --session other", "metrics --since 0m", "metrics --since 00001d", "metrics --session chat --session other --json",
    "metrics --since 99999999999d", "metrics --since 104249991d", "metrics --since 104249992d", "metrics --since 19000d", "metrics --since 1D", "metrics --since 1.5d", "metrics --since 1d2h", "metrics --since d", "metrics --session --json",
    "metrics more --since 1w"]) measured(line);
  for (const since of [" 1d", "1d\n", "٣d", "1d ", "\"q\""]) measured(["metrics", "--since", since]);
  measured(["metrics", "--session", "o'ther"]);
  cli("metrics of old counters alone", "metrics", { seed: [week(3, "promoted", 4), week(3, "cooling_recovered", 1)] });
  cli("metrics with no counters table", "metrics", { seed: ["DROP TABLE instinct_weekly_counters", rule("a"), task("1", "success", "{NOW-1d}")] });
  cli("metrics with no configuration and an odd window", "metrics --since x", { env: null });
  cli("learning with no configuration and an odd limit", "learning suspects --limit x", { env: null });
  cli("a provider that is not there", "learning suspects", { env: "PROVIDER_CHAIN=nosuch\nDASHBOARD_PORT=70000\n" });
}
