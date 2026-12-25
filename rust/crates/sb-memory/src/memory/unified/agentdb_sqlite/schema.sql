
CREATE TABLE IF NOT EXISTS memories (
  id TEXT PRIMARY KEY,
  key TEXT,
  value TEXT NOT NULL,
  metadata TEXT NOT NULL DEFAULT '{}',
  embedding BLOB,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS migration_markers (
  key TEXT PRIMARY KEY,
  completed_at INTEGER NOT NULL,
  metadata TEXT
);

CREATE INDEX IF NOT EXISTS idx_memories_key ON memories(key);
CREATE INDEX IF NOT EXISTS idx_memories_created ON memories(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_memories_updated ON memories(updated_at DESC);

-- The decay pass writes its score here, beside the row: an UPDATE of any
-- memories column rewrites the row's pages, embedding included (~8 KB per row
-- at 1536 dims), and decay moves nearly every score on every pass.
CREATE TABLE IF NOT EXISTS memory_decay (
  id TEXT PRIMARY KEY,
  importance_score REAL NOT NULL,
  decayed_at INTEGER NOT NULL
) WITHOUT ROWID;

-- A row write carries the entry's current score and decayedAt, so any decay
-- state written before it is older and must not override it on load.
CREATE TRIGGER IF NOT EXISTS memory_decay_clear_on_insert AFTER INSERT ON memories
BEGIN DELETE FROM memory_decay WHERE id = NEW.id; END;
CREATE TRIGGER IF NOT EXISTS memory_decay_clear_on_update AFTER UPDATE OF value ON memories
BEGIN DELETE FROM memory_decay WHERE id = NEW.id; END;
CREATE TRIGGER IF NOT EXISTS memory_decay_clear_on_delete AFTER DELETE ON memories
BEGIN DELETE FROM memory_decay WHERE id = OLD.id; END;
