// Databases of old shapes, written by Node. Run from the repository root:
//   npx tsx rust/fixtures/sb-records/W4-REC2/record-legacy.ts
import Database from "better-sqlite3";
import { rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
function make(name: string, sql: string) {
  const file = join(here, name);
  rmSync(file, { force: true });
  const db = new Database(file);
  db.exec(sql);
  db.close();
}

const OLD_TASKS = (extra: string) => `
CREATE TABLE tasks (id TEXT PRIMARY KEY, chat_id TEXT NOT NULL, channel_type TEXT NOT NULL,
  title TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', prompt TEXT NOT NULL, result TEXT,
  error TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, completed_at INTEGER${extra});
CREATE TABLE task_progress (id INTEGER PRIMARY KEY AUTOINCREMENT, task_id TEXT NOT NULL,
  timestamp INTEGER NOT NULL, message TEXT NOT NULL);
INSERT INTO tasks (id, chat_id, channel_type, title, status, prompt, created_at, updated_at)
  VALUES ('t1', 'c1', 'cli', 'old title', 'blocked', 'old prompt', 1780000000000, 1780000000000),
         ('t2', 'c1', 'web', 'second', 'executing', 'p', 1780000000001, 1780000000002);
INSERT INTO task_progress (task_id, timestamp, message) VALUES ('t1', 1780000000000, 'first');
`;
// Before the added columns.
make("legacy-tasks.db", OLD_TASKS(", parent_id TEXT"));
// Without `parent_id`, which no migration adds.
make("legacy-noparent.db", OLD_TASKS(""));

const OLD_METRICS = `
CREATE TABLE retrieval_metrics (id TEXT PRIMARY KEY, retrieval_time_ms INTEGER NOT NULL,
  instincts_scanned INTEGER NOT NULL DEFAULT 0, scope_filtered INTEGER NOT NULL DEFAULT 0,
  insights_returned INTEGER NOT NULL DEFAULT 0, recorded_at INTEGER NOT NULL);
CREATE TABLE retrieval_metrics_rollup (day_start INTEGER PRIMARY KEY, retrievals INTEGER NOT NULL,
  retrieval_time_sum INTEGER NOT NULL, instincts_scanned_sum INTEGER NOT NULL,
  insights_returned_sum INTEGER NOT NULL);
CREATE TABLE task_metrics (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, parent_task_id TEXT,
  task_type TEXT NOT NULL, task_description TEXT NOT NULL, completion_status TEXT NOT NULL,
  paor_iterations INTEGER NOT NULL DEFAULT 0, tool_call_count INTEGER NOT NULL DEFAULT 0,
  instinct_ids TEXT NOT NULL DEFAULT '[]', instinct_count INTEGER NOT NULL DEFAULT 0,
  started_at INTEGER NOT NULL, completed_at INTEGER NOT NULL, duration_ms INTEGER NOT NULL);
INSERT INTO retrieval_metrics VALUES ('r1', 10, 2, 1, 1, 1770000000000), ('r2', 30, 4, 0, 2, 1789900000000);
INSERT INTO retrieval_metrics_rollup VALUES (1760000000000, 3, 90, 9, 3);
INSERT INTO task_metrics VALUES
  ('m1', 's1', NULL, 'interactive', 'old', 'success', 2, 3, '["i1","i2"]', 2, 1770000000000, 1770000001000, 1000),
  ('m2', 's1', 'm1', 'subtask', 'sub', 'failure', 1, 1, '["i1"]', 1, 1770000000000, 1770000002000, 2000),
  ('m3', 's2', NULL, 'background', 'new', 'partial', 5, 8, '[]', 0, 1789900000000, 1789900001000, 1000);
`;
make("legacy-metrics.db", OLD_METRICS);
// A table the insert statement cannot be prepared on.
make("legacy-badmetrics.db", "CREATE TABLE task_metrics (id TEXT, session_id TEXT, task_type TEXT, completion_status TEXT, completed_at INTEGER);");
