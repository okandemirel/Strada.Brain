
        CREATE TABLE framework_snapshots_migrated (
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
          PRIMARY KEY (package_id, source_path, extracted_at)
        );
        INSERT OR IGNORE INTO framework_snapshots_migrated
          (package_id, package_name, version, git_hash, snapshot_json, extracted_at,
           source_path, source_origin, source_language, file_count, schema_version)
          SELECT package_id, package_name, version, git_hash, snapshot_json, extracted_at,
                 source_path, source_origin, source_language, file_count, schema_version
          FROM framework_snapshots;
        DROP TABLE framework_snapshots;
        ALTER TABLE framework_snapshots_migrated RENAME TO framework_snapshots;
      