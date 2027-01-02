// `strada learning` over rows whose time columns hold text, as only a damaged database has them.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { run, type Setup } from "../../sb-app/W10-CLI1/harness.js";

const record = recorder("sb-goals W12-DATA1 ledger");
const AT = 1_750_000_000_000;
const q = (value: string | number): string => (typeof value === "number" ? String(value) : `'${value.replaceAll("'", "''")}'`);
const insert = (table: string, row: Record<string, string | number | null>): string =>
  `INSERT INTO ${table} (${Object.keys(row).join(", ")}) VALUES (${Object.values(row).map((v) => (v === null ? "NULL" : q(v))).join(", ")})`;
const rule = (id: string, more: Record<string, string | number> = {}) =>
  insert("instincts", {
    id, name: `Rule ${id}`, type: "correction", status: "active", confidence: 0.5, trigger_pattern: "when", action: "then", context_conditions: "[]",
    stats: JSON.stringify({ timesSuggested: 1, timesApplied: 0, timesFailed: 0, successRate: 0, averageExecutionTimeMs: 0 }),
    created_at: AT, updated_at: AT, ...more,
  });
const credit = (id: string, n: number, more: Record<string, string | number | null> = {}) =>
  insert("instinct_credit_log", { instinct_id: id, session_id: `s${n}`, task_run_id: `r${n}`, success: 0, verdict_score: 0.1, source: "run-verdict",
    confidence_before: 0.5, confidence_after: 0.4, status_at: "active", timestamp: AT + n * 1000, ...more });
const logged = (id: string, to: string, n: number, more: Record<string, string | number> = {}) =>
  insert("instinct_lifecycle_log", { instinct_id: id, from_status: "active", to_status: to, reason: `step ${n}`, confidence_at_transition: 0.4,
    bayesian_alpha: 2, bayesian_beta: 3, observation_count: 5, timestamp: AT + n, ...more });
const feedback = (n: number, id: string, created: string | number) =>
  insert("feedback", { id: `f${n}`, type: "thumbs_down", instinct_ids: JSON.stringify([id]), source: "button", created_at: created });
const scope = (id: string, path: string, created: string | number) => insert("instinct_scopes", { instinct_id: id, project_path: path, created_at: created });
const artifact = (id: string, source: string, more: Record<string, string | number> = {}) =>
  insert("runtime_artifacts", { id, kind: "skill", state: "retired", name: id, description: "d", guidance: "g", task_types: "[]", task_patterns: "[]",
    required_tool_names: "[]", required_capabilities: "[]", source_instinct_ids: JSON.stringify([source]), source_trajectory_ids: "[]", stats: "{}",
    created_at: AT, updated_at: AT + 5000, ...more });
const shown = (id: string, n: number, at: string | number) =>
  insert("instinct_exposure_log", { instinct_id: id, session_id: "s", task_run_id: `r${n}`, shown_at: at, judged_at: null, judged_as: null });

// None of these is a number SQLite would store as one.
const WORDS = ["soon", "2027-01-02T03:04:05Z", "2020-06-07", "12abc", "", " ", "İstanbul 😀"];

const seeds: Array<[string, string[]]> = [];
for (const [i, word] of WORDS.entries()) {
  const gone = { status: "deprecated" };
  seeds.push(
    [`updated_at ${i}`, [rule("a", { ...gone, updated_at: word }), credit("a", 1), credit("a", 2, { exposed_at: AT + 10_000_000 }), feedback(1, "a", AT)]],
    [`lifecycle timestamp ${i}`, [rule("a", gone), logged("a", "deprecated", 1, { timestamp: word }), logged("a", "active", 2), credit("a", 1), credit("a", 2, { exposed_at: AT + 10_000_000 })]],
    [`credit timestamp ${i}`, [rule("a", gone), credit("a", 1, { timestamp: word }), credit("a", 2), credit("a", 3, { applied: 0, timestamp: word }), logged("a", "deprecated", 900_000)]],
    [`credit exposed_at ${i}`, [rule("a"), credit("a", 1, { applied: 0, exposed_at: word }), credit("a", 2)]],
    [`credit timestamp alone ${i}`, [rule("a"), credit("a", 1, { timestamp: word })]],
    [`feedback created_at ${i}`, [rule("a", gone), feedback(1, "a", word), feedback(2, "a", AT + 7), logged("a", "deprecated", 900_000)]],
    [`scope created_at ${i}`, [rule("a"), scope("a", "/p", word), scope("a", "*", 2)]],
    [`artifact times ${i}`, [rule("a", gone), logged("a", "deprecated", 1), credit("a", 0), artifact("x", "a", { retired_at: word, rejected_at: AT + 9_000_000 }), artifact("y", "a", { updated_at: word })]],
    [`artifact after a text ${i}`, [rule("a", { ...gone, updated_at: word }), credit("a", 1), artifact("x", "a", { retired_at: AT + 9_000_000 })]],
  );
}
seeds.push(
  ["texts that compare as texts", [rule("a", { status: "deprecated", updated_at: "b" }), feedback(1, "a", "a"), feedback(2, "a", "c")]],
  ["texts that compare the other way", [rule("a", { status: "deprecated", updated_at: "z" }), feedback(1, "a", "a")]],
  ["shown_at", [rule("a"), shown("a", 1, "soon"), shown("a", 2, AT)]],
);

const COMMANDS = ["learning ledger a", "learning ledger a --json", "learning suspects --include-retired", "learning suspects --include-retired --json"];
const queued: Array<[string, Setup]> = [];
for (const [name, seed] of seeds) {
  const commands = name === "shown_at" ? ["learning coverage", "learning coverage --json"] : COMMANDS;
  for (const line of commands) queued.push([`${name}: ${line}`, { argv: line.split(" "), seed }]);
}
const done: unknown[] = new Array(queued.length);
let next = 0;
await Promise.all(
  Array.from({ length: 4 }, async () => {
    while (next < queued.length) {
      const at = next++;
      done[at] = await run(queued[at]![1]).catch((error: unknown) => {
        throw new Error(`${queued[at]![0]}: ${String(error)}`);
      });
    }
  }),
);
queued.forEach(([name, setup], at) => record.case(name, "cli", [setup], () => done[at]));
record.write();
