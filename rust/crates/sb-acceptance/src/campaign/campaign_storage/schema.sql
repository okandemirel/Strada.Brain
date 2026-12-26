
CREATE TABLE IF NOT EXISTS campaigns (
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  channel_type TEXT NOT NULL,
  user_id TEXT NOT NULL,
  conversation_id TEXT,
  project_root TEXT NOT NULL,
  state TEXT NOT NULL,
  idea_text TEXT,
  gdd_path TEXT,
  gdd_text TEXT,
  draft_task_id TEXT,
  draft_attempts INTEGER NOT NULL DEFAULT 0,
  milestones_json TEXT NOT NULL DEFAULT '[]',
  current_milestone INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  last_error TEXT
);
CREATE INDEX IF NOT EXISTS idx_campaigns_state ON campaigns(state);
CREATE INDEX IF NOT EXISTS idx_campaigns_chat ON campaigns(chat_id, state);
CREATE TABLE IF NOT EXISTS campaign_acceptance (
  campaign_id TEXT NOT NULL,
  milestone_id TEXT NOT NULL,
  path TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  source BLOB NOT NULL,
  meta_json TEXT NOT NULL,
  written_at INTEGER NOT NULL,
  PRIMARY KEY (campaign_id, path)
);
CREATE TABLE IF NOT EXISTS campaign_judgements (
  seq INTEGER PRIMARY KEY,
  campaign_id TEXT NOT NULL,
  milestone_id TEXT NOT NULL,
  attempt_key TEXT NOT NULL,
  at INTEGER NOT NULL,
  mode TEXT NOT NULL,
  green INTEGER NOT NULL,
  state TEXT,
  basis TEXT,
  revision TEXT NOT NULL,
  reasons_json TEXT NOT NULL,
  caveats_json TEXT NOT NULL,
  input_json TEXT NOT NULL,
  input_sha256 TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_campaign_judgements_attempt
  ON campaign_judgements(campaign_id, milestone_id, attempt_key, at);
CREATE TRIGGER IF NOT EXISTS campaign_judgements_no_update BEFORE UPDATE ON campaign_judgements
BEGIN SELECT RAISE(ABORT, 'campaign_judgements is append-only'); END;
CREATE TRIGGER IF NOT EXISTS campaign_judgements_no_delete BEFORE DELETE ON campaign_judgements
BEGIN SELECT RAISE(ABORT, 'campaign_judgements is append-only'); END;
-- WHAT THE SYSTEM DECIDED THAT THE DOCUMENT DID NOT SAY.
-- Measured 2026-10-14: a campaign resolves ambiguity by mandate ("do not ask
-- the person") and kept no record of having done so, so a delivered game
-- carried choices nobody could find, let alone change. Append-only, like the
-- judgements beside it: an assumption that is revised is a second row, and
-- what the delivery actually assumed stays readable afterwards.
CREATE TABLE IF NOT EXISTS campaign_assumptions (
  seq INTEGER PRIMARY KEY,
  campaign_id TEXT NOT NULL,
  milestone_id TEXT,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL,
  what TEXT NOT NULL,
  value TEXT NOT NULL,
  why TEXT NOT NULL,
  source TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_campaign_assumptions_campaign
  ON campaign_assumptions(campaign_id, at);
CREATE UNIQUE INDEX IF NOT EXISTS idx_campaign_assumptions_once
  ON campaign_assumptions(campaign_id, kind, what, value);
CREATE TRIGGER IF NOT EXISTS campaign_assumptions_no_update BEFORE UPDATE ON campaign_assumptions
BEGIN SELECT RAISE(ABORT, 'campaign_assumptions is append-only'); END;
CREATE TRIGGER IF NOT EXISTS campaign_assumptions_no_delete BEFORE DELETE ON campaign_assumptions
BEGIN SELECT RAISE(ABORT, 'campaign_assumptions is append-only'); END;
