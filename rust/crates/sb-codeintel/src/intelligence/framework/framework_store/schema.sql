
CREATE TABLE IF NOT EXISTS framework_snapshots (
  package_id TEXT NOT NULL,
  package_name TEXT NOT NULL,
  version TEXT,
  git_hash TEXT,
  snapshot_json TEXT NOT NULL,
  extracted_at INTEGER NOT NULL,
  source_path TEXT NOT NULL,
  source_origin TEXT NOT NULL,
  source_language TEXT NOT NULL,
  file_count INTEGER NOT NULL,
  schema_version INTEGER NOT NULL DEFAULT 1,
  -- Identity is (package, SOURCE, time). Keyed by (package_id, extracted_at)
  -- alone, two sources whose extractions landed in the same millisecond
  -- silently replaced each other through INSERT OR REPLACE — a boot sync that
  -- reads one small package twice does exactly that — and the live pointer
  -- then resolved to a row that no longer existed (r9 finding 26).
  PRIMARY KEY (package_id, source_path, extracted_at)
);

CREATE INDEX IF NOT EXISTS idx_snapshots_package_latest
  ON framework_snapshots(package_id, extracted_at DESC);

-- One machine, several sources (plan 2.13 / U2+M3 / D51): a project's own
-- Strada.Core and a shallow GitHub clone of the same package are DIFFERENT
-- knowledge, and keying only by package let whichever synced last answer for
-- both — including drift compared across two unrelated trees.
CREATE INDEX IF NOT EXISTS idx_snapshots_package_source
  ON framework_snapshots(package_id, source_path, extracted_at DESC);

-- Sync bookkeeping per (package, source). The old framework_metadata is keyed
-- by package alone, so two sources overwrote each other's "last synced".
CREATE TABLE IF NOT EXISTS framework_source_metadata (
  package_id TEXT NOT NULL,
  source_path TEXT NOT NULL,
  source_origin TEXT NOT NULL DEFAULT 'local',
  last_sync_at INTEGER,
  last_version TEXT,
  last_git_hash TEXT,
  last_content_hash TEXT,
  sync_count INTEGER DEFAULT 0,
  PRIMARY KEY (package_id, source_path)
);

-- The source a package is actually INSTALLED from: set only by a local sync,
-- so a git clone can be stored and read, but never presents itself as the
-- project's live framework.
--
-- LEGACY / PACKAGE-WIDE. One row per package cannot describe two projects, so
-- this pointer is only the best-effort answer for a reader with no project
-- identity (getLiveSnapshot / getLatestSnapshot with no source). Bound readers
-- use framework_project_source below. Last writer wins here, by construction.
CREATE TABLE IF NOT EXISTS framework_live_source (
  package_id TEXT PRIMARY KEY,
  source_path TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

-- WHERE A PROJECT GETS A PACKAGE FROM, AND WHETHER THAT IS AN INSTALLATION.
--
-- Origin used to live on the shared rows (every snapshot at a path, plus one
-- package-wide live pointer), and a reader bound only the path — so two
-- projects resolving the SAME physical directory with opposite installation
-- status overwrote each other: the project that explicitly installs the shared
-- framework-cache directory was told "not installed here" as soon as the
-- project that only falls back to it synced, and in the reverse order the
-- fallback project inherited "live" (r10 finding 11). The content is one
-- directory, so no fingerprint, version or git HEAD can carry the difference.
--
-- A real project has at most ONE row per package (it resolves one source path
-- at a time; recordProjectSource drops the others). The UNATTRIBUTED project
-- may hold several — one per source — because that is how a pre-upgrade
-- database's rows arrive.
CREATE TABLE IF NOT EXISTS framework_project_source (
  project_id TEXT NOT NULL,
  package_id TEXT NOT NULL,
  source_path TEXT NOT NULL,
  source_origin TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (project_id, package_id, source_path)
);

CREATE INDEX IF NOT EXISTS idx_project_source_by_source
  ON framework_project_source(package_id, source_path);

CREATE TABLE IF NOT EXISTS framework_metadata (
  package_id TEXT PRIMARY KEY,
  last_sync_at INTEGER,
  last_version TEXT,
  last_git_hash TEXT,
  last_content_hash TEXT,
  sync_count INTEGER DEFAULT 0
);
