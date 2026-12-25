
CREATE INDEX IF NOT EXISTS idx_project_history_recent ON project_history(recorded_at DESC);
CREATE INDEX IF NOT EXISTS idx_project_history_owner ON project_history(owner_scope, owner_user_id, recorded_at DESC);
CREATE INDEX IF NOT EXISTS idx_project_history_project ON project_history(project_id, recorded_at DESC);
