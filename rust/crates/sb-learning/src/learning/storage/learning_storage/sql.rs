//! The SQL texts, cut byte for byte from `learning-storage.ts`: `sqlite_master` keeps the text of
//! a `CREATE`, indentation and comments included.

/// `SCHEMA_SQL` without the tables that are not ported. The full-text index and its triggers are
/// here although nothing of the port reads them: the Node engine adds the index empty to a store
/// that has none, and its triggers then fail on every row that was written without them.
pub(super) const SCHEMA_SQL: &str = r#"
-- Core instincts table
CREATE TABLE IF NOT EXISTS instincts (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  type TEXT NOT NULL CHECK(type IN ('error_fix', 'tool_usage', 'correction', 'verification', 'optimization', 'tool_chain')),
  status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN ('proposed', 'active', 'deprecated', 'evolved', 'permanent', 'quarantined')),
  confidence REAL NOT NULL DEFAULT 0.0 CHECK(confidence >= 0.0 AND confidence <= 1.0),
  trigger_pattern TEXT NOT NULL,
  action TEXT NOT NULL,
  context_conditions TEXT NOT NULL, -- JSON array
  stats TEXT NOT NULL, -- JSON object
  embedding TEXT, -- JSON-serialized float array for semantic search
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  evolved_to TEXT,
  source_trajectory_ids TEXT NOT NULL DEFAULT '[]', -- JSON array
  tags TEXT NOT NULL DEFAULT '[]', -- JSON array
  bayesian_alpha REAL DEFAULT 1.0,
  bayesian_beta REAL DEFAULT 1.0,
  cooling_started_at INTEGER,
  cooling_failures INTEGER DEFAULT 0
);

-- Trajectories table (experience replay)
CREATE TABLE IF NOT EXISTS trajectories (
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  chat_id TEXT,
  task_run_id TEXT,
  -- ORC-9: the owner replay retrieval is scoped to. NULL on legacy rows.
  user_id TEXT,
  project_id TEXT,
  task_description TEXT NOT NULL,
  steps TEXT NOT NULL, -- JSON array of TrajectoryStep
  outcome TEXT NOT NULL, -- JSON object
  applied_instinct_ids TEXT NOT NULL, -- JSON array
  created_at INTEGER NOT NULL,
  processed INTEGER NOT NULL DEFAULT 0
);

-- Many-to-many: trajectories ↔ instincts
CREATE TABLE IF NOT EXISTS trajectory_instincts (
  trajectory_id TEXT NOT NULL,
  instinct_id TEXT NOT NULL,
  PRIMARY KEY (trajectory_id, instinct_id),
  FOREIGN KEY (trajectory_id) REFERENCES trajectories(id) ON DELETE CASCADE,
  FOREIGN KEY (instinct_id) REFERENCES instincts(id) ON DELETE CASCADE
) WITHOUT ROWID; -- Optimization: no rowid for junction table

-- Error patterns table
CREATE TABLE IF NOT EXISTS error_patterns (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  category TEXT NOT NULL,
  code_pattern TEXT,
  message_pattern TEXT NOT NULL UNIQUE,
  file_patterns TEXT NOT NULL, -- JSON array
  occurrence_count INTEGER NOT NULL DEFAULT 1,
  solution_instinct_id TEXT,
  first_seen INTEGER NOT NULL,
  last_seen INTEGER NOT NULL,
  FOREIGN KEY (solution_instinct_id) REFERENCES instincts(id) ON DELETE SET NULL
);

-- Observations table (raw data for learning)
CREATE TABLE IF NOT EXISTS observations (
  id TEXT PRIMARY KEY,
  type TEXT NOT NULL CHECK(type IN ('tool_use', 'correction', 'error', 'success')),
  session_id TEXT NOT NULL,
  tool_name TEXT,
  input TEXT, -- JSON
  output TEXT,
  success INTEGER,
  error_details TEXT, -- JSON
  correction TEXT,
  timestamp INTEGER NOT NULL,
  processed INTEGER NOT NULL DEFAULT 0
);

-- Verdicts table (trajectory evaluation)
CREATE TABLE IF NOT EXISTS verdicts (
  id TEXT PRIMARY KEY,
  trajectory_id TEXT NOT NULL,
  judge_type TEXT NOT NULL CHECK(judge_type IN ('human', 'automated', 'self', 'hybrid')),
  score REAL NOT NULL CHECK(score >= 0.0 AND score <= 1.0),
  dimensions TEXT NOT NULL, -- JSON
  feedback TEXT,
  created_at INTEGER NOT NULL,
  FOREIGN KEY (trajectory_id) REFERENCES trajectories(id) ON DELETE CASCADE
);

-- Runtime self-improvement artifacts
CREATE TABLE IF NOT EXISTS runtime_artifacts (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL CHECK(kind IN ('skill', 'workflow', 'knowledge_patch')),
  state TEXT NOT NULL CHECK(state IN ('shadow', 'active', 'retired', 'rejected')),
  name TEXT NOT NULL,
  description TEXT NOT NULL,
  guidance TEXT NOT NULL,
  task_types TEXT NOT NULL, -- JSON array
  task_patterns TEXT NOT NULL, -- JSON array
  project_world_fingerprint TEXT,
  required_tool_names TEXT NOT NULL, -- JSON array
  required_capabilities TEXT NOT NULL, -- JSON array
  source_instinct_ids TEXT NOT NULL, -- JSON array
  source_trajectory_ids TEXT NOT NULL, -- JSON array
  stats TEXT NOT NULL, -- JSON object
  shadow_activated_at INTEGER,
  promoted_at INTEGER,
  rejected_at INTEGER,
  retired_at INTEGER,
  last_state_reason TEXT,
  -- Round 11 #1: who may be shown this guidance. 'unknown' is the column
  -- default so every row written before this existed starts out reaching
  -- NOBODY until resolveRuntimeArtifactOwnership() can establish an owner.
  owner_scope TEXT NOT NULL DEFAULT 'unknown',
  owner_user_id TEXT,
  -- LRN-15: each source instinct's evidence count (applications + failures)
  -- when the artifact was rejected or retired. JSON object; NULL while open.
  source_evidence_at_close TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

-- Optimized indexes for common queries
CREATE INDEX IF NOT EXISTS idx_instincts_status_confidence ON instincts(status, confidence DESC);
CREATE INDEX IF NOT EXISTS idx_instincts_type_status ON instincts(type, status);
CREATE INDEX IF NOT EXISTS idx_trajectories_session_processed ON trajectories(session_id, processed);
CREATE INDEX IF NOT EXISTS idx_trajectories_created ON trajectories(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_error_patterns_category_count ON error_patterns(category, occurrence_count DESC);
CREATE INDEX IF NOT EXISTS idx_error_patterns_message ON error_patterns(message_pattern);
CREATE INDEX IF NOT EXISTS idx_observations_type_processed ON observations(type, processed);
CREATE INDEX IF NOT EXISTS idx_observations_timestamp ON observations(timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_observations_processed_timestamp ON observations(processed, timestamp ASC);
CREATE INDEX IF NOT EXISTS idx_verdicts_trajectory ON verdicts(trajectory_id);
CREATE INDEX IF NOT EXISTS idx_runtime_artifacts_state_kind ON runtime_artifacts(state, kind, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_runtime_artifacts_updated ON runtime_artifacts(updated_at DESC);

-- Full-text search for message patterns (if available)
CREATE VIRTUAL TABLE IF NOT EXISTS error_patterns_fts USING fts5(
  message_pattern,
  content='error_patterns',
  content_rowid='rowid'
);

-- Triggers to keep FTS index in sync
CREATE TRIGGER IF NOT EXISTS error_patterns_ai AFTER INSERT ON error_patterns BEGIN
  INSERT INTO error_patterns_fts(rowid, message_pattern) VALUES (new.rowid, new.message_pattern);
END;

CREATE TRIGGER IF NOT EXISTS error_patterns_ad AFTER DELETE ON error_patterns BEGIN
  INSERT INTO error_patterns_fts(error_patterns_fts, rowid, message_pattern) VALUES ('delete', old.rowid, old.message_pattern);
END;

CREATE TRIGGER IF NOT EXISTS error_patterns_au AFTER UPDATE ON error_patterns BEGIN
  INSERT INTO error_patterns_fts(error_patterns_fts, rowid, message_pattern) VALUES ('delete', old.rowid, old.message_pattern);
  INSERT INTO error_patterns_fts(rowid, message_pattern) VALUES (new.rowid, new.message_pattern);
END;
"#;

/// The project scopes of an instinct.
pub(super) const INSTINCT_SCOPES: &str = r#"CREATE TABLE IF NOT EXISTS instinct_scopes (
      instinct_id TEXT NOT NULL,
      project_path TEXT NOT NULL,
      created_at INTEGER NOT NULL,
      PRIMARY KEY (instinct_id, project_path),
      FOREIGN KEY (instinct_id) REFERENCES instincts(id) ON DELETE CASCADE
    ) WITHOUT ROWID"#;

/// The lifecycle log.
pub(super) const LIFECYCLE_LOG: &str = r#"
      CREATE TABLE IF NOT EXISTS instinct_lifecycle_log (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        instinct_id TEXT NOT NULL,
        from_status TEXT NOT NULL,
        to_status TEXT NOT NULL,
        reason TEXT NOT NULL,
        confidence_at_transition REAL NOT NULL,
        bayesian_alpha REAL NOT NULL,
        bayesian_beta REAL NOT NULL,
        observation_count INTEGER NOT NULL,
        timestamp INTEGER NOT NULL
      );
      CREATE INDEX IF NOT EXISTS idx_lifecycle_log_instinct ON instinct_lifecycle_log(instinct_id, timestamp DESC);
    "#;

/// The credit ledger.
pub(super) const CREDIT_LOG: &str = r#"
      CREATE TABLE IF NOT EXISTS instinct_credit_log (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        instinct_id TEXT NOT NULL,
        session_id TEXT NOT NULL,
        task_run_id TEXT,
        success INTEGER NOT NULL,
        verdict_score REAL NOT NULL,
        source TEXT NOT NULL,
        confidence_before REAL NOT NULL,
        confidence_after REAL NOT NULL,
        status_at TEXT NOT NULL,
        timestamp INTEGER NOT NULL,
        -- Round 11 #8: when the run was SHOWN the guidance. The timestamp column
        -- is when the credit SETTLED, which since round 10 #14 is a queue hop later.
        exposed_at INTEGER,
        -- WAS THE GUIDANCE ACTUALLY USED? 0 = shown to the run and NOT applied
        -- (the run was repaired some other way). The 6.3 ablation measured this
        -- gap: a rule recalled on a look-alike trigger costs an attempt, leaves
        -- no negative evidence at all, and so keeps misfiring for ever while
        -- findSuspectGuidance cannot see it. Rows written before this column
        -- were all applications, so they default to 1.
        applied INTEGER NOT NULL DEFAULT 1
      );
      CREATE INDEX IF NOT EXISTS idx_credit_log_instinct ON instinct_credit_log(instinct_id, timestamp DESC);
    "#;

/// Every exposure, judged or not.
pub(super) const EXPOSURE_LOG: &str = r#"
      CREATE TABLE IF NOT EXISTS instinct_exposure_log (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        instinct_id TEXT NOT NULL,
        session_id TEXT NOT NULL,
        task_run_id TEXT NOT NULL DEFAULT '',
        -- When the guidance reached the prompt. EARLIEST wins, exactly as the
        -- in-memory exposure does: a mid-run re-retrieval is the same exposure.
        shown_at INTEGER NOT NULL,
        -- NULL = nothing ever judged this exposure. That is the measurement.
        judged_at INTEGER,
        judged_as TEXT
      );
      CREATE UNIQUE INDEX IF NOT EXISTS idx_exposure_unique
        ON instinct_exposure_log(instinct_id, session_id, task_run_id);
      CREATE INDEX IF NOT EXISTS idx_exposure_shown ON instinct_exposure_log(shown_at DESC);
    "#;

/// Weekly counters.
pub(super) const WEEKLY_COUNTERS: &str = r#"
      CREATE TABLE IF NOT EXISTS instinct_weekly_counters (
        week_start INTEGER NOT NULL,
        event_type TEXT NOT NULL CHECK(event_type IN ('promoted', 'deprecated', 'cooling_started', 'cooling_recovered')),
        count INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (week_start, event_type)
      ) WITHOUT ROWID;
    "#;

/// Feedback.
pub(super) const FEEDBACK: &str = r#"CREATE TABLE IF NOT EXISTS feedback (
      id TEXT PRIMARY KEY,
      type TEXT NOT NULL CHECK(type IN ('thumbs_up', 'thumbs_down', 'teaching', 'correction')),
      user_id TEXT,
      instinct_ids TEXT,
      content TEXT,
      scope_type TEXT,
      source TEXT,
      created_at INTEGER NOT NULL
    )"#;

/// Interventions.
pub(super) const INTERVENTION_LOG: &str = r#"CREATE TABLE IF NOT EXISTS intervention_log (
      id TEXT PRIMARY KEY,
      instinct_id TEXT NOT NULL,
      tool_name TEXT NOT NULL,
      tier TEXT NOT NULL,
      action_taken TEXT NOT NULL,
      user_id TEXT,
      created_at INTEGER NOT NULL
    )"#;

/// Human trust signals.
pub(super) const TRUST_SIGNALS: &str = r#"
      CREATE TABLE IF NOT EXISTS instinct_trust_signals (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        instinct_id TEXT NOT NULL,
        user_id TEXT NOT NULL,
        run_key TEXT NOT NULL,
        signal TEXT NOT NULL CHECK(signal IN ('approval', 'rejection')),
        created_at INTEGER NOT NULL
      );
      CREATE UNIQUE INDEX IF NOT EXISTS idx_trust_signal_once
        ON instinct_trust_signals(instinct_id, user_id, run_key, signal);
      CREATE INDEX IF NOT EXISTS idx_trust_signals_instinct ON instinct_trust_signals(instinct_id, id DESC);
    "#;

/// Response attributions.
pub(super) const RESPONSE_ATTRIBUTIONS: &str = r#"
      CREATE TABLE IF NOT EXISTS response_attributions (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        channel TEXT NOT NULL,
        chat_id TEXT NOT NULL,
        message_ref TEXT NOT NULL,
        run_id TEXT,
        requester_user_id TEXT,
        instinct_ids TEXT NOT NULL,
        warned_rules TEXT NOT NULL,
        created_at INTEGER NOT NULL
      );
      CREATE UNIQUE INDEX IF NOT EXISTS idx_response_attr_ref
        ON response_attributions(channel, chat_id, message_ref);
      CREATE INDEX IF NOT EXISTS idx_response_attr_chat ON response_attributions(channel, chat_id, id DESC);
      CREATE INDEX IF NOT EXISTS idx_response_attr_created ON response_attributions(created_at);
    "#;

/// The `instincts` table with every type and status.
pub(super) const INSTINCTS_V2: &str = r#"
        CREATE TABLE instincts (
          id TEXT PRIMARY KEY,
          name TEXT NOT NULL,
          type TEXT NOT NULL CHECK(type IN ('error_fix', 'tool_usage', 'correction', 'verification', 'optimization', 'tool_chain', 'error_pattern', 'workflow_pattern', 'user_teaching', 'seed')),
          status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN ('proposed', 'active', 'deprecated', 'evolved', 'permanent', 'quarantined')),
          confidence REAL NOT NULL DEFAULT 0.0 CHECK(confidence >= 0.0 AND confidence <= 1.0),
          trigger_pattern TEXT NOT NULL,
          action TEXT NOT NULL,
          context_conditions TEXT NOT NULL,
          stats TEXT NOT NULL,
          embedding TEXT,
          created_at INTEGER NOT NULL,
          updated_at INTEGER NOT NULL,
          evolved_to TEXT,
          source_trajectory_ids TEXT NOT NULL DEFAULT '[]',
          tags TEXT NOT NULL DEFAULT '[]',
          bayesian_alpha REAL DEFAULT 1.0,
          bayesian_beta REAL DEFAULT 1.0,
          cooling_started_at INTEGER,
          cooling_failures INTEGER DEFAULT 0,
          origin_session_id TEXT,
          origin_boot_count INTEGER,
          cross_session_hit_count INTEGER DEFAULT 0,
          migrated_at INTEGER,
          factor_recency REAL DEFAULT 0.5,
          factor_consistency REAL DEFAULT 0.5,
          factor_scope_breadth REAL DEFAULT 0.0,
          factor_user_validation REAL DEFAULT 0.5,
          factor_cross_session REAL DEFAULT 0.0,
          trust_level TEXT DEFAULT 'new',
          seed INTEGER DEFAULT 0
        )
      "#;

/// The rows of the replaced table.
pub(super) const COPY_INSTINCTS_V2: &str = r#"
        INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, embedding, created_at, updated_at, evolved_to, source_trajectory_ids, tags, bayesian_alpha, bayesian_beta, cooling_started_at, cooling_failures, origin_session_id, origin_boot_count, cross_session_hit_count, migrated_at, factor_recency, factor_consistency, factor_scope_breadth, factor_user_validation, factor_cross_session, trust_level, seed)
        SELECT id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, embedding, created_at, updated_at, evolved_to,
               COALESCE(source_trajectory_ids, '[]'), COALESCE(tags, '[]'),
               COALESCE(bayesian_alpha, 1.0), COALESCE(bayesian_beta, 1.0), cooling_started_at, COALESCE(cooling_failures, 0),
               origin_session_id, origin_boot_count, COALESCE(cross_session_hit_count, 0), migrated_at,
               COALESCE(factor_recency, 0.5), COALESCE(factor_consistency, 0.5), COALESCE(factor_scope_breadth, 0.0),
               COALESCE(factor_user_validation, 0.5), COALESCE(factor_cross_session, 0.0),
               COALESCE(trust_level, 'new'), COALESCE(seed, 0)
        FROM instincts_old
      "#;

/// The links, set aside.
pub(super) const TRAJECTORY_INSTINCTS_BACKUP: &str = r#"
      DROP TABLE IF EXISTS temp.trajectory_instincts_backup;
      CREATE TEMP TABLE trajectory_instincts_backup AS
      SELECT trajectory_id, instinct_id
      FROM trajectory_instincts;
    "#;

/// The links table anew.
pub(super) const TRAJECTORY_INSTINCTS_TABLE: &str = r#"
      DROP TABLE IF EXISTS trajectory_instincts;
      CREATE TABLE trajectory_instincts (
        trajectory_id TEXT NOT NULL,
        instinct_id TEXT NOT NULL,
        PRIMARY KEY (trajectory_id, instinct_id),
        FOREIGN KEY (trajectory_id) REFERENCES trajectories(id) ON DELETE CASCADE,
        FOREIGN KEY (instinct_id) REFERENCES instincts(id) ON DELETE CASCADE
      ) WITHOUT ROWID;
    "#;

/// The links whose ends exist.
pub(super) const TRAJECTORY_INSTINCTS_RESTORE: &str = r#"
      INSERT OR IGNORE INTO trajectory_instincts (trajectory_id, instinct_id)
      SELECT backup.trajectory_id, backup.instinct_id
      FROM trajectory_instincts_backup AS backup
      INNER JOIN trajectories ON trajectories.id = backup.trajectory_id
      INNER JOIN instincts ON instincts.id = backup.instinct_id;

      DROP TABLE IF EXISTS temp.trajectory_instincts_backup;
    "#;

/// The `verdicts` table with `hybrid`.
pub(super) const VERDICTS: &str = r#"
        CREATE TABLE verdicts (
          id TEXT PRIMARY KEY,
          trajectory_id TEXT NOT NULL,
          judge_type TEXT NOT NULL CHECK(judge_type IN ('human', 'automated', 'self', 'hybrid')),
          score REAL NOT NULL CHECK(score >= 0.0 AND score <= 1.0),
          dimensions TEXT NOT NULL,
          feedback TEXT,
          created_at INTEGER NOT NULL,
          FOREIGN KEY (trajectory_id) REFERENCES trajectories(id) ON DELETE CASCADE
        )
      "#;

pub(super) const INSTINCTS_TOOL_CHAIN: &str = r#"
        CREATE TABLE instincts (
          id TEXT PRIMARY KEY,
          name TEXT NOT NULL,
          type TEXT NOT NULL CHECK(type IN ('error_fix', 'tool_usage', 'correction', 'verification', 'optimization', 'tool_chain')),
          status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN ('proposed', 'active', 'deprecated', 'evolved', 'permanent')),
          confidence REAL NOT NULL DEFAULT 0.0 CHECK(confidence >= 0.0 AND confidence <= 1.0),
          trigger_pattern TEXT NOT NULL,
          action TEXT NOT NULL,
          context_conditions TEXT NOT NULL,
          stats TEXT NOT NULL,
          embedding TEXT,
          created_at INTEGER NOT NULL,
          updated_at INTEGER NOT NULL,
          evolved_to TEXT,
          source_trajectory_ids TEXT NOT NULL DEFAULT '[]',
          tags TEXT NOT NULL DEFAULT '[]',
          bayesian_alpha REAL DEFAULT 1.0,
          bayesian_beta REAL DEFAULT 1.0,
          cooling_started_at INTEGER,
          cooling_failures INTEGER DEFAULT 0,
          origin_session_id TEXT,
          origin_boot_count INTEGER,
          cross_session_hit_count INTEGER DEFAULT 0,
          migrated_at INTEGER
        )
      "#;

pub(super) const COPY_INSTINCTS_TOOL_CHAIN: &str = r#"
        INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, embedding, created_at, updated_at, evolved_to, source_trajectory_ids, tags, bayesian_alpha, bayesian_beta, cooling_started_at, cooling_failures, origin_session_id, origin_boot_count, cross_session_hit_count, migrated_at)
        SELECT id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, embedding, created_at, updated_at, evolved_to,
               COALESCE(source_trajectory_ids, '[]'), COALESCE(tags, '[]'),
               COALESCE(bayesian_alpha, 1.0), COALESCE(bayesian_beta, 1.0), cooling_started_at, COALESCE(cooling_failures, 0),
               origin_session_id, origin_boot_count, COALESCE(cross_session_hit_count, 0), migrated_at
        FROM instincts_old
      "#;
