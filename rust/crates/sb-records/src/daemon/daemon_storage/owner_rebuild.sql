
      CREATE TABLE budget_owners (
        owner_host TEXT NOT NULL DEFAULT '',
        owner_pid INTEGER NOT NULL,
        owner_generation TEXT NOT NULL,
        heartbeat_at INTEGER NOT NULL,
        registered_seq INTEGER,
        registered_at INTEGER,
        PRIMARY KEY (owner_host, owner_pid)
      );
      INSERT INTO budget_owners (owner_host, owner_pid, owner_generation, heartbeat_at, registered_seq, registered_at)
        SELECT owner_host, owner_pid, owner_generation, heartbeat_at, registered_seq, registered_at
        FROM temp.owner_key_rebuild;
      DROP TABLE temp.owner_key_rebuild;
    