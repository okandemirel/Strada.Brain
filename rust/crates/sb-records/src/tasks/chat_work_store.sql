
CREATE TABLE IF NOT EXISTS chat_task (task_id TEXT PRIMARY KEY, root TEXT NOT NULL, sender TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS chat_lineage (root TEXT PRIMARY KEY, closed TEXT, ledger TEXT);
CREATE TABLE IF NOT EXISTS chat_trust (
  project TEXT NOT NULL, person TEXT NOT NULL, kind TEXT NOT NULL, streak INTEGER NOT NULL,
  PRIMARY KEY (project, person, kind)
);
-- What a task's operations of an earnable kind were approved by, until the task ends.
CREATE TABLE IF NOT EXISTS chat_task_use (
  task_id TEXT NOT NULL, project TEXT NOT NULL, person TEXT NOT NULL, kind TEXT NOT NULL,
  yes INTEGER NOT NULL, paths TEXT NOT NULL
);
-- What was changed under a yes or by trust, so that undoing it in the change review counts.
CREATE TABLE IF NOT EXISTS chat_trust_path (
  project TEXT NOT NULL, person TEXT NOT NULL, kind TEXT NOT NULL, path TEXT NOT NULL,
  PRIMARY KEY (project, person, kind, path)
);
