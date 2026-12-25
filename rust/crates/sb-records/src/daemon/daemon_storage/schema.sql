
CREATE TABLE IF NOT EXISTS budget_entries (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  cost_usd REAL NOT NULL,
  model TEXT,
  tokens_in INTEGER,
  tokens_out INTEGER,
  trigger_name TEXT,
  timestamp INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS approval_queue (
  id TEXT PRIMARY KEY,
  tool_name TEXT NOT NULL,
  params TEXT NOT NULL,
  trigger_name TEXT,
  status TEXT NOT NULL DEFAULT 'pending',
  created_at INTEGER NOT NULL,
  decided_at INTEGER,
  decided_by TEXT,
  expires_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  tool_name TEXT NOT NULL,
  params_summary TEXT,
  decision TEXT NOT NULL,
  decided_by TEXT,
  trigger_name TEXT,
  timestamp INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS circuit_breaker_state (
  trigger_name TEXT PRIMARY KEY,
  state TEXT NOT NULL DEFAULT 'CLOSED',
  consecutive_failures INTEGER NOT NULL DEFAULT 0,
  last_failure_time INTEGER,
  cooldown_ms INTEGER NOT NULL DEFAULT 60000,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS daemon_state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_budget_timestamp ON budget_entries(timestamp);
CREATE INDEX IF NOT EXISTS idx_approval_status ON approval_queue(status);
CREATE INDEX IF NOT EXISTS idx_audit_timestamp ON audit_log(timestamp);


CREATE TABLE IF NOT EXISTS notification_buffer (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  -- The chat that owns it: a quiet-hours drain reaches the chat that asked,
  -- not the fallback (Codex round 8 #9).
  chat_id TEXT,
  channel_type TEXT,
  urgency TEXT NOT NULL,
  title TEXT NOT NULL,
  message TEXT NOT NULL,
  action_hint TEXT,
  source_event TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_notif_buffer_urgency ON notification_buffer(urgency);

CREATE TABLE IF NOT EXISTS trigger_fire_history (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  trigger_name TEXT NOT NULL,
  result TEXT NOT NULL,
  duration_ms INTEGER,
  task_id TEXT,
  timestamp INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_fire_history_trigger ON trigger_fire_history(trigger_name, timestamp DESC);

CREATE TABLE IF NOT EXISTS notification_history (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  urgency TEXT NOT NULL,
  title TEXT NOT NULL,
  message TEXT NOT NULL,
  delivered_to TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_notif_history_time ON notification_history(created_at DESC);

CREATE TABLE IF NOT EXISTS deployment_log (
  id TEXT PRIMARY KEY,
  proposed_at INTEGER NOT NULL,
  approved_at INTEGER,
  approved_by TEXT,
  agent_id TEXT,
  status TEXT NOT NULL DEFAULT 'proposed',
  script_output TEXT,
  duration INTEGER,
  error TEXT
);
CREATE INDEX IF NOT EXISTS idx_deployment_log_ts ON deployment_log(proposed_at DESC);
CREATE INDEX IF NOT EXISTS idx_deployment_log_status ON deployment_log(status);

CREATE TABLE IF NOT EXISTS budget_config (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

-- PENDING LIABILITY (Codex 2026-09-17 round 8 #2). A reservation lived only
-- in the reserving process, so a crash between "provider charged us" and "the
-- usage callback recorded it" left the wallet believing neither the
-- reservation nor the spend had happened. The row is written BEFORE the work
-- is dispatched; the next boot reconciles rows whose owner is gone.
CREATE TABLE IF NOT EXISTS budget_reservations (
  id TEXT PRIMARY KEY,
  source TEXT NOT NULL,
  source_id TEXT,
  estimate_usd REAL NOT NULL,
  charged_usd REAL NOT NULL DEFAULT 0,
  owner_pid INTEGER NOT NULL,
  -- WHOSE PID (Codex round 12 #2): two machines can share one wallet, and pid
  -- 123 elsewhere is a different process. NULL means this host, which is how
  -- every single-machine install behaved before the column existed.
  owner_host TEXT,
  created_at INTEGER NOT NULL,
  -- Where this claim sits in the durable claim order (round 13 #1).
  claim_seq INTEGER,
  last_activity_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_budget_reservations_owner ON budget_reservations(owner_pid);

-- OWNER LIVENESS (Codex 2026-09-17 round 10 #7). A budget process used to be
-- able to prove only ITS OWN identity alive, so a second live process's
-- reservation was classified dead, reconciled, and its headroom handed out
-- twice. Every process that touches the wallet registers its incarnation here
-- and refreshes the heartbeat as it works. One row per PID, because a PID
-- hosts one process at a time: a row naming a DIFFERENT generation with a
-- fresh heartbeat is therefore proof that the older incarnation exited.
-- A missing or stale row proves nothing and must not be read as death.
-- A MONOTONIC CLAIM ORDER, which a wall clock is not (Codex round 13 #1).
-- A reboot or an NTP step can move registered_at/created_at backwards, and
-- then a PREDECESSOR's registration looked later than a live successor's claim
-- and "proved" it dead. AUTOINCREMENT keeps its high-water mark in
-- sqlite_sequence, so a row taken here is after every row taken before it, for
-- the life of the database — across reboots and across clock changes.
CREATE TABLE IF NOT EXISTS budget_claim_seq (
  id INTEGER PRIMARY KEY AUTOINCREMENT
);

CREATE TABLE IF NOT EXISTS budget_owners (
  -- (host, pid) IS THE IDENTITY (Codex round 13 #2). Keyed by pid alone, two
  -- machines sharing one wallet overwrote each other's liveness evidence: host
  -- A's successor registration proved an old reservation dead, host B
  -- heartbeat the same pid NUMBER, and the proof was gone. '' means "host not
  -- recorded", which is how every single-machine install behaved before.
  owner_host TEXT NOT NULL DEFAULT '',
  owner_pid INTEGER NOT NULL,
  owner_generation TEXT NOT NULL,
  heartbeat_at INTEGER NOT NULL,
  -- Where this registration sits in the durable claim order.
  registered_seq INTEGER,
  -- WHEN THIS INCARNATION TOOK THE PID. A later generation on a pid PROVES the
  -- earlier one exited, and that proof must not expire with a heartbeat
  -- (Codex round 11 #5): an idle replacement used to turn definite
  -- supersession back into "unknown", and the superseded owner's liability
  -- then held headroom for ever.
  registered_at INTEGER,
  PRIMARY KEY (owner_host, owner_pid)
);

CREATE TABLE IF NOT EXISTS settings_overrides (
  key TEXT NOT NULL,
  scope TEXT NOT NULL DEFAULT 'global',
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (key, scope)
);

-- DURABLE PROJECT HISTORY (plan 6.6). "Show me that decision and that build"
-- used to be answerable only by whatever the browser still held: the web
-- channel replays cached monitor state and buffered frames, and the tasks
-- database records tasks but never which decision was taken, on which build, by
-- whom. This table is the server-side answer, and it is APPEND ONLY: rows are
-- inserted and read, never updated or deleted, so a restart or a device change
-- cannot rewrite what was decided.
--
-- PERMISSION SCOPE IS A COLUMN, NOT A VIEW. 'user' rows reach the identity in
-- owner_user_id / owner_profile_id (plus anyone named in shared_with), 'shared'
-- rows reach every caller of the project, and 'unknown' — the default, so every
-- row written without provable attribution starts there — reaches NOBODY. The
-- gate is applied in SQL before any LIMIT (see listProjectHistoryRows): a filter
-- after the LIMIT would let one person's events eat another person's page.
--
-- VERSION BINDING lives in campaign_revision / commit_sha, so a recalled
-- decision or delivery names the build it refers to.
CREATE TABLE IF NOT EXISTS project_history (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  project_id TEXT NOT NULL,
  owner_scope TEXT NOT NULL DEFAULT 'unknown',
  owner_user_id TEXT,
  owner_profile_id TEXT,
  -- Comma-joined identities this row was EXPLICITLY shared with. Matched with
  -- instr() against ',' || value || ',' so 'bob' never matches 'bobby'.
  shared_with TEXT,
  campaign_revision TEXT,
  commit_sha TEXT,
  summary TEXT NOT NULL,
  payload TEXT NOT NULL,
  recorded_at INTEGER NOT NULL
);
-- The indexes over these columns are created AFTER the ALTER migration below,
-- because an older project_history table does not have the columns yet.
