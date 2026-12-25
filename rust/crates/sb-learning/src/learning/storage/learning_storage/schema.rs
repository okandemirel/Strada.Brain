//! The schema of a new database and the migrations of an old one. Every step can run again.

use sb_js::json::Value;

use super::{LearningStorage, Result, rows, sql};

const PROBE_SQL: &str = "INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

const INSTINCT_INDEXES: [&str; 2] = [
    "CREATE INDEX IF NOT EXISTS idx_instincts_status_confidence ON instincts(status, confidence DESC)",
    "CREATE INDEX IF NOT EXISTS idx_instincts_type_status ON instincts(type, status)",
];

impl LearningStorage {
    /// Adds what an older database lacks. A column that is there already makes its `ALTER`
    /// fail, which is ignored.
    pub(super) fn migrate_schema(&self) -> Result<()> {
        let add = |statement: &str| {
            let _ = self.run(statement, Vec::new());
        };
        let _ = self.exec("ALTER TABLE instincts ADD COLUMN embedding TEXT");
        for statement in [
            "ALTER TABLE instincts ADD COLUMN bayesian_alpha REAL DEFAULT 1.0",
            "ALTER TABLE instincts ADD COLUMN bayesian_beta REAL DEFAULT 1.0",
            "ALTER TABLE instincts ADD COLUMN cooling_started_at INTEGER",
            "ALTER TABLE instincts ADD COLUMN cooling_failures INTEGER DEFAULT 0",
        ] {
            let _ = self.exec(statement);
        }
        for statement in [
            "ALTER TABLE instincts ADD COLUMN origin_session_id TEXT",
            "ALTER TABLE instincts ADD COLUMN origin_boot_count INTEGER",
            "ALTER TABLE instincts ADD COLUMN cross_session_hit_count INTEGER DEFAULT 0",
            "ALTER TABLE instincts ADD COLUMN migrated_at INTEGER",
            "ALTER TABLE instincts ADD COLUMN source_trajectory_ids TEXT NOT NULL DEFAULT '[]'",
            "ALTER TABLE instincts ADD COLUMN tags TEXT NOT NULL DEFAULT '[]'",
            "ALTER TABLE trajectories ADD COLUMN chat_id TEXT",
            "ALTER TABLE trajectories ADD COLUMN task_run_id TEXT",
            "ALTER TABLE trajectories ADD COLUMN user_id TEXT",
            "ALTER TABLE trajectories ADD COLUMN project_id TEXT",
        ] {
            add(statement);
        }
        for statement in [
            "CREATE INDEX IF NOT EXISTS idx_trajectories_task_run_id ON trajectories(task_run_id, created_at DESC)",
            "CREATE INDEX IF NOT EXISTS idx_trajectories_chat_task_run_id ON trajectories(chat_id, task_run_id, created_at DESC)",
            "CREATE INDEX IF NOT EXISTS idx_trajectories_owner ON trajectories(user_id, project_id, created_at DESC)",
            sql::INSTINCT_SCOPES,
            "CREATE INDEX IF NOT EXISTS idx_instinct_scopes_path ON instinct_scopes(project_path, instinct_id)",
        ] {
            self.run(statement, Vec::new())?;
        }

        self.migrate_status_constraint()?;
        self.migrate_type_constraint()?;
        self.migrate_verdict_judge_type_constraint()?;

        // Alpha and beta of rows that only have stats; a row whose stats are no JSON leaves
        // every row at the defaults.
        let _ = self.exec(
            "
        UPDATE instincts
        SET bayesian_alpha = (COALESCE(json_extract(stats, '$.timesApplied'), 0) + 1),
            bayesian_beta = (COALESCE(json_extract(stats, '$.timesFailed'), 0) + 1)
        WHERE bayesian_alpha = 1.0 AND bayesian_beta = 1.0
          AND (COALESCE(json_extract(stats, '$.timesApplied'), 0) > 0
               OR COALESCE(json_extract(stats, '$.timesFailed'), 0) > 0)
      ",
        );

        for script in [
            sql::LIFECYCLE_LOG,
            sql::CREDIT_LOG,
            sql::EXPOSURE_LOG,
            sql::WEEKLY_COUNTERS,
        ] {
            self.exec(script)?;
        }

        for statement in [
            "ALTER TABLE instincts ADD COLUMN factor_recency REAL DEFAULT 0.5",
            "ALTER TABLE instincts ADD COLUMN factor_consistency REAL DEFAULT 0.5",
            "ALTER TABLE instincts ADD COLUMN factor_scope_breadth REAL DEFAULT 0.0",
            "ALTER TABLE instincts ADD COLUMN factor_user_validation REAL DEFAULT 0.5",
            "ALTER TABLE instincts ADD COLUMN factor_cross_session REAL DEFAULT 0.0",
            "ALTER TABLE instincts ADD COLUMN trust_level TEXT DEFAULT 'new'",
            "ALTER TABLE instincts ADD COLUMN seed INTEGER DEFAULT 0",
            "ALTER TABLE instinct_scopes ADD COLUMN scope_type TEXT DEFAULT 'project'",
            "ALTER TABLE instinct_scopes ADD COLUMN user_id TEXT",
            "ALTER TABLE runtime_artifacts ADD COLUMN owner_scope TEXT NOT NULL DEFAULT 'unknown'",
            "ALTER TABLE runtime_artifacts ADD COLUMN owner_user_id TEXT",
            "ALTER TABLE runtime_artifacts ADD COLUMN source_evidence_at_close TEXT",
            "ALTER TABLE instinct_credit_log ADD COLUMN exposed_at INTEGER",
            "ALTER TABLE instinct_credit_log ADD COLUMN applied INTEGER NOT NULL DEFAULT 1",
        ] {
            add(statement);
        }

        self.migrate_type_constraint_v2()?;

        for statement in [
            sql::FEEDBACK,
            "CREATE INDEX IF NOT EXISTS idx_feedback_user ON feedback(user_id, created_at)",
            "CREATE INDEX IF NOT EXISTS idx_feedback_type ON feedback(type, created_at)",
            "CREATE INDEX IF NOT EXISTS idx_feedback_instinct ON feedback(instinct_ids)",
            sql::INTERVENTION_LOG,
            "CREATE INDEX IF NOT EXISTS idx_intervention_log_instinct ON intervention_log(instinct_id, created_at)",
            "CREATE INDEX IF NOT EXISTS idx_intervention_log_user ON intervention_log(user_id, created_at)",
        ] {
            self.run(statement, Vec::new())?;
        }
        self.exec(sql::TRUST_SIGNALS)?;
        self.exec(sql::RESPONSE_ATTRIBUTIONS)?;
        self.run(
            "CREATE INDEX IF NOT EXISTS idx_instinct_scopes_type_user ON instinct_scopes(scope_type, user_id, project_path)",
            Vec::new(),
        )?;
        Ok(())
    }

    /// Rebuilds `instincts` when its CHECK refuses the status `permanent`.
    fn migrate_status_constraint(&self) -> Result<()> {
        self.rebuild_instincts_unless_accepted(
            "__check_permanent__",
            "error_fix",
            "permanent",
            sql::INSTINCTS_TOOL_CHAIN,
            sql::COPY_INSTINCTS_TOOL_CHAIN,
        )
    }

    /// Rebuilds `instincts` when its CHECK refuses the type `tool_chain`.
    fn migrate_type_constraint(&self) -> Result<()> {
        self.rebuild_instincts_unless_accepted(
            "__check_tool_chain__",
            "tool_chain",
            "proposed",
            sql::INSTINCTS_TOOL_CHAIN,
            sql::COPY_INSTINCTS_TOOL_CHAIN,
        )
    }

    /// Rebuilds `instincts` when its CHECKs refuse a type or status of today.
    fn migrate_type_constraint_v2(&self) -> Result<()> {
        self.rebuild_instincts_unless_accepted(
            "__check_error_pattern__",
            "error_pattern",
            "quarantined",
            sql::INSTINCTS_V2,
            sql::COPY_INSTINCTS_V2,
        )
    }

    /// Writes and removes a probe row of this type and status; when that fails, `instincts` is
    /// made again with `table` and filled with `copy`.
    fn rebuild_instincts_unless_accepted(
        &self,
        id: &str,
        r#type: &str,
        status: &str,
        table: &'static str,
        copy: &'static str,
    ) -> Result<()> {
        let probe = [
            id.into(),
            "__test__".into(),
            r#type.into(),
            status.into(),
            Value::Number(0.5),
            "__test__".into(),
            "__test__".into(),
            "[]".into(),
            "{}".into(),
            Value::Number(0.0),
            Value::Number(0.0),
        ];
        let accepted = self
            .run(PROBE_SQL, probe.to_vec())
            .and_then(|_| self.run("DELETE FROM instincts WHERE id = ?", vec![id.into()]));
        if accepted.is_ok() {
            return Ok(());
        }

        self.pragma("foreign_keys = OFF")?;
        self.pragma("legacy_alter_table = ON")?;
        let migrated = self.transaction(|| {
            self.run("ALTER TABLE instincts RENAME TO instincts_old", Vec::new())?;
            self.run(table, Vec::new())?;
            self.run(copy, Vec::new())?;
            // Where the replaced table still holds these names nothing is created here; the
            // next start creates them.
            for index in INSTINCT_INDEXES {
                self.run(index, Vec::new())?;
            }
            self.recreate_trajectory_instincts_preserving_data()?;
            self.run("DROP TABLE instincts_old", Vec::new())?;
            Ok(())
        });
        self.pragma("legacy_alter_table = OFF")?;
        self.pragma("foreign_keys = ON")?;
        migrated
    }

    fn recreate_trajectory_instincts_preserving_data(&self) -> Result<()> {
        self.exec(sql::TRAJECTORY_INSTINCTS_BACKUP)?;
        self.exec(sql::TRAJECTORY_INSTINCTS_TABLE)?;
        self.exec(sql::TRAJECTORY_INSTINCTS_RESTORE)
    }

    fn migrate_verdict_judge_type_constraint(&self) -> Result<()> {
        let row = self.get(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='verdicts'",
            Vec::new(),
        )?;
        if row.is_some_and(|row| rows::text(&row, "sql").contains("'hybrid'")) {
            return Ok(());
        }
        self.transaction(|| {
            self.run("ALTER TABLE verdicts RENAME TO verdicts_old", Vec::new())?;
            self.exec(sql::VERDICTS)?;
            self.run(
                "
        INSERT INTO verdicts (id, trajectory_id, judge_type, score, dimensions, feedback, created_at)
        SELECT id, trajectory_id, judge_type, score, dimensions, feedback, created_at
        FROM verdicts_old
      ",
                Vec::new(),
            )?;
            self.run("DROP TABLE verdicts_old", Vec::new())?;
            self.run(
                "CREATE INDEX IF NOT EXISTS idx_verdicts_trajectory ON verdicts(trajectory_id)",
                Vec::new(),
            )?;
            Ok(())
        })
    }
}
