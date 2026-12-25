
CREATE TABLE IF NOT EXISTS task_metrics (
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  parent_task_id TEXT,
  task_type TEXT NOT NULL CHECK(task_type IN ('interactive', 'background', 'subtask')),
  task_description TEXT NOT NULL,
  completion_status TEXT NOT NULL CHECK(completion_status IN ('success', 'failure', 'partial')),
  paor_iterations INTEGER NOT NULL DEFAULT 0,
  tool_call_count INTEGER NOT NULL DEFAULT 0,
  instinct_ids TEXT NOT NULL DEFAULT '[]',
  instinct_count INTEGER NOT NULL DEFAULT 0,
  started_at INTEGER NOT NULL,
  completed_at INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_task_metrics_session ON task_metrics(session_id, completed_at DESC);
CREATE INDEX IF NOT EXISTS idx_task_metrics_type_status ON task_metrics(task_type, completion_status);
CREATE INDEX IF NOT EXISTS idx_task_metrics_completed ON task_metrics(completed_at DESC);

CREATE TABLE IF NOT EXISTS retrieval_metrics (
  id TEXT PRIMARY KEY,
  retrieval_time_ms INTEGER NOT NULL,
  candidates_loaded INTEGER NOT NULL DEFAULT 0,
  instincts_scanned INTEGER NOT NULL DEFAULT 0,
  scope_filtered INTEGER NOT NULL DEFAULT 0,
  insights_returned INTEGER NOT NULL DEFAULT 0,
  recorded_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_retrieval_metrics_recorded ON retrieval_metrics(recorded_at DESC);

-- FND-23: raw rows older than the retention period are folded into these
-- per-UTC-day totals before they are deleted, so every aggregate still covers
-- all time. Sums, not averages, so rolled and raw rows combine exactly.
CREATE TABLE IF NOT EXISTS task_metrics_rollup (
  day_start INTEGER NOT NULL,
  session_id TEXT NOT NULL,
  task_type TEXT NOT NULL,
  completion_status TEXT NOT NULL,
  task_count INTEGER NOT NULL,
  paor_iterations_sum INTEGER NOT NULL,
  tool_call_sum INTEGER NOT NULL,
  tasks_with_instincts INTEGER NOT NULL,
  instinct_count_sum INTEGER NOT NULL,
  PRIMARY KEY (day_start, session_id, task_type, completion_status)
);

CREATE TABLE IF NOT EXISTS instinct_usage_rollup (
  instinct_id TEXT PRIMARY KEY,
  usage_count INTEGER NOT NULL,
  success_count INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS retrieval_metrics_rollup (
  day_start INTEGER PRIMARY KEY,
  retrievals INTEGER NOT NULL,
  retrieval_time_sum INTEGER NOT NULL,
  candidates_loaded_sum INTEGER NOT NULL DEFAULT 0,
  instincts_scanned_sum INTEGER NOT NULL,
  insights_returned_sum INTEGER NOT NULL
);
