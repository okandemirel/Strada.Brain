//! The schema, its migration and the prepared statements.

use std::collections::HashSet;

use sb_js::json::Value;
use sb_sqlite::{Connection, DbError};

// The text is that of the original: the schema of a fresh file is stored as written here.
pub(super) const SCHEMA_SQL: &str = include_str!("schema.sql");
pub(super) const PARENT_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_id)";

/// The columns a table from before them lacks, in the order they are added.
const MIGRATABLE_COLUMNS: [(&str, &str); 14] = [
    ("conversation_id", "TEXT"),
    ("user_id", "TEXT"),
    ("goal_root_id", "TEXT"),
    ("origin", "TEXT"),
    ("trigger_name", "TEXT"),
    ("force_shared_planning", "INTEGER NOT NULL DEFAULT 0"),
    ("user_content_json", "TEXT"),
    ("attachments_json", "TEXT"),
    ("verification_json", "TEXT"),
    ("workspace_policy", "TEXT"),
    ("cancel_reason", "TEXT"),
    ("supervisor_mode", "TEXT"),
    ("agent_id", "TEXT"),
    ("campaign_id", "TEXT"),
];

pub(super) fn migrate_legacy_schema(c: &Connection) -> Result<(), DbError> {
    let known: HashSet<String> = sb_sqlite::pragma(c, "table_info(tasks)")?
        .iter()
        .filter_map(|column| column.get("name").and_then(Value::as_str))
        .map(|name| name.to_string_lossy())
        .collect();
    for (name, definition) in MIGRATABLE_COLUMNS {
        if !known.contains(name) {
            sb_sqlite::exec(
                c,
                &format!("ALTER TABLE tasks ADD COLUMN {name} {definition}"),
            )?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct Statement {
    pub(super) name: &'static str,
    pub(super) sql: &'static str,
}

// The statements of `prepareStatements`, their text the original's.
pub(super) const INSERT_TASK: Statement = Statement {
    name: "insertTask",
    sql: r#"
        INSERT INTO tasks (
          id, chat_id, channel_type, conversation_id, user_id, goal_root_id,
          title, status, prompt, result, error, origin, trigger_name,
          force_shared_planning, user_content_json, attachments_json,
          created_at, updated_at, completed_at, parent_id, workspace_policy, cancel_reason, supervisor_mode, agent_id,
          campaign_id
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      "#,
};
pub(super) const GET_TASK: Statement = Statement {
    name: "getTask",
    sql: r#"SELECT * FROM tasks WHERE id = ?"#,
};
pub(super) const UPDATE_STATUS: Statement = Statement {
    name: "updateStatus",
    sql: r#"UPDATE tasks SET status = ?, updated_at = ? WHERE id = ?"#,
};
pub(super) const UPDATE_CANCELLED: Statement = Statement {
    name: "updateCancelled",
    sql: r#"UPDATE tasks SET status = ?, cancel_reason = ?, updated_at = ? WHERE id = ?"#,
};
pub(super) const MARK_SUPERSEDED: Statement = Statement {
    name: "markSuperseded",
    sql: r#"UPDATE tasks SET status = ?, cancel_reason = ? WHERE id = ? AND status = ?"#,
};
pub(super) const UPDATE_RESULT: Statement = Statement {
    name: "updateResult",
    sql: r#"UPDATE tasks SET result = ?, status = ?, updated_at = ?, completed_at = ? WHERE id = ?"#,
};
pub(super) const UPDATE_ERROR: Statement = Statement {
    name: "updateError",
    sql: r#"UPDATE tasks SET error = ?, status = ?, updated_at = ?, completed_at = ? WHERE id = ?"#,
};
pub(super) const UPDATE_BLOCKED: Statement = Statement {
    name: "updateBlocked",
    sql: r#"UPDATE tasks SET result = ?, status = ?, updated_at = ?, completed_at = ? WHERE id = ? AND status != 'cancelled'"#,
};
pub(super) const UPDATE_GOAL_ROOT: Statement = Statement {
    name: "updateGoalRoot",
    sql: r#"UPDATE tasks SET goal_root_id = ?, updated_at = ? WHERE id = ?"#,
};
pub(super) const LIST_BY_CHAT_ID: Statement = Statement {
    name: "listByChatId",
    sql: r#"SELECT * FROM tasks WHERE chat_id = ? ORDER BY created_at DESC LIMIT ?"#,
};
pub(super) const FIND_OPEN_QUESTION: Statement = Statement {
    name: "findOpenQuestion",
    sql: r#"SELECT q.* FROM (
          SELECT * FROM tasks WHERE channel_type = ? AND user_id = ?
            AND COALESCE(NULLIF(TRIM(conversation_id), ''), chat_id) = ? AND origin = 'user' AND campaign_id IS NULL
            AND status = 'blocked' AND (instr(result, ?) > 0 OR instr(result, ?) > 0)
          ORDER BY completed_at DESC, rowid DESC LIMIT 1
        ) q WHERE NOT EXISTS (SELECT 1 FROM tasks c WHERE c.parent_id = q.id)"#,
};
pub(super) const LIST_EXECUTING: Statement = Statement {
    name: "listExecuting",
    sql: r#"SELECT * FROM tasks WHERE status = 'executing' ORDER BY updated_at ASC"#,
};
pub(super) const LIST_ACTIVE_BY_CHAT_ID: Statement = Statement {
    name: "listActiveByChatId",
    sql: r#"SELECT * FROM tasks WHERE chat_id = ? AND status IN ('pending', 'planning', 'executing', 'paused', 'waiting_for_input') ORDER BY created_at DESC"#,
};
pub(super) const LIST_RECOVERABLE: Statement = Statement {
    name: "listRecoverable",
    sql: r#"SELECT * FROM tasks WHERE status IN ('blocked', 'failed', 'cancelled') ORDER BY updated_at DESC, created_at DESC LIMIT ?"#,
};
pub(super) const LOAD_INCOMPLETE: Statement = Statement {
    name: "loadIncomplete",
    sql: r#"SELECT * FROM tasks WHERE status IN ('pending', 'planning', 'executing', 'paused', 'waiting_for_input') ORDER BY updated_at DESC, created_at DESC"#,
};
pub(super) const FIND_LATEST_BY_GOAL_ROOT: Statement = Statement {
    name: "findLatestByGoalRoot",
    sql: r#"SELECT * FROM tasks WHERE goal_root_id = ? ORDER BY updated_at DESC, created_at DESC LIMIT 1"#,
};
pub(super) const FIND_LATEST_DESCENDANT: Statement = Statement {
    name: "findLatestDescendant",
    sql: r#"
        WITH RECURSIVE lineage(id) AS (
          SELECT id FROM tasks WHERE id = ?
          UNION
          SELECT t.id FROM tasks t JOIN lineage l ON t.parent_id = l.id
        )
        SELECT * FROM tasks WHERE id IN (SELECT id FROM lineage)
        ORDER BY created_at DESC, updated_at DESC LIMIT 1
      "#,
};
pub(super) const LINEAGE_CONTAINS: Statement = Statement {
    name: "lineageContains",
    sql: r#"
        WITH RECURSIVE lineage(id) AS (
          SELECT id FROM tasks WHERE id = ?
          UNION
          SELECT t.id FROM tasks t JOIN lineage l ON t.parent_id = l.id
        )
        SELECT 1 FROM lineage WHERE id = ? LIMIT 1
      "#,
};
pub(super) const FIND_LATEST_USER_CHAT: Statement = Statement {
    name: "findLatestUserChat",
    sql: r#"SELECT chat_id, channel_type FROM tasks WHERE origin = 'user' ORDER BY created_at DESC LIMIT 1"#,
};
pub(super) const LIST_LIVE_IN_LINEAGE: Statement = Statement {
    name: "listLiveInLineage",
    sql: r#"
        WITH RECURSIVE lineage(id) AS (
          SELECT id FROM tasks WHERE id = ?
          UNION
          SELECT t.id FROM tasks t JOIN lineage l ON t.parent_id = l.id
        )
        SELECT t.* FROM tasks t JOIN lineage l ON t.id = l.id
        WHERE t.status NOT IN ('completed', 'cancelled', 'failed')
      "#,
};
pub(super) const LIST_DELIBERATE_STOPS_IN_LINEAGE: Statement = Statement {
    name: "listDeliberateStopsInLineage",
    sql: r#"
        WITH RECURSIVE lineage(id) AS (
          SELECT id FROM tasks WHERE id = ?
          UNION
          SELECT t.id FROM tasks t JOIN lineage l ON t.parent_id = l.id
        )
        SELECT t.id FROM tasks t JOIN lineage l ON t.id = l.id
        WHERE t.status = 'cancelled' AND t.cancel_reason = 'user'
        LIMIT 1
      "#,
};
pub(super) const FIND_LINEAGE_ROOT: Statement = Statement {
    name: "findLineageRoot",
    sql: r#"
        WITH RECURSIVE up(id, parent_id) AS (
          SELECT id, parent_id FROM tasks WHERE id = ?
          UNION
          SELECT t.id, t.parent_id FROM tasks t JOIN up u ON t.id = u.parent_id
        )
        SELECT id FROM up WHERE parent_id IS NULL LIMIT 1
      "#,
};
pub(super) const INSERT_PROGRESS: Statement = Statement {
    name: "insertProgress",
    sql: r#"INSERT INTO task_progress (task_id, timestamp, message) VALUES (?, ?, ?)"#,
};
pub(super) const TOUCH_TASK: Statement = Statement {
    name: "touchTask",
    sql: r#"UPDATE tasks SET updated_at = ? WHERE id = ?"#,
};
pub(super) const GET_PROGRESS: Statement = Statement {
    name: "getProgress",
    sql: r#"SELECT * FROM task_progress WHERE task_id = ? ORDER BY timestamp ASC"#,
};
pub(super) const STALE_LINEAGE_TASK_IDS: Statement = Statement {
    name: "staleLineageTaskIds",
    sql: r#"
        WITH RECURSIVE tree(root, id) AS (
          SELECT id, id FROM tasks
          WHERE parent_id IS NULL OR parent_id NOT IN (SELECT id FROM tasks)
          UNION
          SELECT tree.root, t.id FROM tasks t JOIN tree ON t.parent_id = tree.id
        ),
        stale(root) AS (
          SELECT tree.root FROM tree JOIN tasks t ON t.id = tree.id
          GROUP BY tree.root
          HAVING MAX(t.updated_at) < ?
            AND SUM(CASE WHEN t.status IN ('completed', 'failed', 'cancelled') THEN 0 ELSE 1 END) = 0
            AND SUM(CASE WHEN t.campaign_id IS NULL THEN 0 ELSE 1 END) = 0
        )
        SELECT id FROM tree WHERE root IN (SELECT root FROM stale)
      "#,
};
pub(super) const GOAL_ROOTS_TO_RETAIN: Statement = Statement {
    name: "goalRootsToRetain",
    sql: r#"
        SELECT DISTINCT goal_root_id FROM tasks
        WHERE goal_root_id IS NOT NULL AND (campaign_id IS NOT NULL OR updated_at >= ?)
      "#,
};
pub(super) const DELETE_PROGRESS_FOR_TASK: Statement = Statement {
    name: "deleteProgressForTask",
    sql: r#"DELETE FROM task_progress WHERE task_id = ?"#,
};
pub(super) const DELETE_TASK: Statement = Statement {
    name: "deleteTask",
    sql: r#"DELETE FROM tasks WHERE id = ?"#,
};
pub(super) const TRIM_PROGRESS: Statement = Statement {
    name: "trimProgress",
    sql: r#"
        DELETE FROM task_progress WHERE id IN (
          SELECT id FROM (
            SELECT id, ROW_NUMBER() OVER (PARTITION BY task_id ORDER BY timestamp DESC, id DESC) AS rn
            FROM task_progress
          ) WHERE rn > ?
        )
      "#,
};

/// In the order they are prepared. Those before the first that cannot be are usable.
pub(super) const STATEMENTS: [Statement; 30] = [
    INSERT_TASK,
    GET_TASK,
    UPDATE_STATUS,
    UPDATE_CANCELLED,
    MARK_SUPERSEDED,
    UPDATE_RESULT,
    UPDATE_ERROR,
    UPDATE_BLOCKED,
    UPDATE_GOAL_ROOT,
    LIST_BY_CHAT_ID,
    FIND_OPEN_QUESTION,
    LIST_EXECUTING,
    LIST_ACTIVE_BY_CHAT_ID,
    LIST_RECOVERABLE,
    LOAD_INCOMPLETE,
    FIND_LATEST_BY_GOAL_ROOT,
    FIND_LATEST_DESCENDANT,
    LINEAGE_CONTAINS,
    FIND_LATEST_USER_CHAT,
    LIST_LIVE_IN_LINEAGE,
    LIST_DELIBERATE_STOPS_IN_LINEAGE,
    FIND_LINEAGE_ROOT,
    INSERT_PROGRESS,
    TOUCH_TASK,
    GET_PROGRESS,
    STALE_LINEAGE_TASK_IDS,
    GOAL_ROOTS_TO_RETAIN,
    DELETE_PROGRESS_FOR_TASK,
    DELETE_TASK,
    TRIM_PROGRESS,
];
