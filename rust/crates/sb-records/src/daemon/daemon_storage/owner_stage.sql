
      DROP TABLE IF EXISTS temp.owner_key_rebuild;
      CREATE TEMP TABLE owner_key_rebuild (
        owner_host TEXT NOT NULL DEFAULT '',
        owner_pid INTEGER NOT NULL,
        owner_generation TEXT NOT NULL,
        heartbeat_at INTEGER NOT NULL,
        registered_seq INTEGER,
        registered_at INTEGER,
        PRIMARY KEY (owner_host, owner_pid)
      );
    