// Writes, with better-sqlite3, databases of the daemon as earlier versions left them.
import { rmSync } from "node:fs";
import { join } from "node:path";
import Database from "better-sqlite3";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { here } from "./world.js";

function write(name: string, sql: string) {
  const file = join(here, name);
  rmSync(file, { force: true });
  const db = new Database(file);
  db.exec(sql);
  db.close();
}

const entries = `
CREATE TABLE budget_entries (id INTEGER PRIMARY KEY AUTOINCREMENT, cost_usd REAL NOT NULL, model TEXT, tokens_in INTEGER, tokens_out INTEGER, trigger_name TEXT, timestamp INTEGER NOT NULL);
INSERT INTO budget_entries (cost_usd, model, timestamp) VALUES (1.25, 'm-old', 1789999000000), (0.5, NULL, 1789000000000);
CREATE TABLE digest_state (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at INTEGER NOT NULL);
INSERT INTO digest_state VALUES ('last', 'x', 5);
`;

// The oldest wallet: owners keyed by pid alone, no host, no claim order, and the residue of an
// interrupted rebuild beside them.
write("legacy-wallet.db", `${entries}
CREATE TABLE budget_reservations (id TEXT PRIMARY KEY, source TEXT NOT NULL, source_id TEXT, estimate_usd REAL NOT NULL, charged_usd REAL NOT NULL DEFAULT 0, owner_pid INTEGER NOT NULL, created_at INTEGER NOT NULL, last_activity_at INTEGER);
INSERT INTO budget_reservations VALUES ('r-old', 'daemon', NULL, 2.0, 0.5, 41, 1789000000000, NULL);
CREATE TABLE budget_owners (owner_pid INTEGER PRIMARY KEY, owner_generation TEXT NOT NULL, heartbeat_at INTEGER NOT NULL);
INSERT INTO budget_owners VALUES (41, 'gen-live', 1789000000000), (42, 'gen-two', 1789000001000);
CREATE TABLE budget_owners_v2 (owner_host TEXT, owner_pid INTEGER, owner_generation TEXT, heartbeat_at INTEGER, registered_at INTEGER);
INSERT INTO budget_owners_v2 VALUES (NULL, 41, 'gen-stale', 1, 2), ('far', 41, 'gen-far', 3, 4);
CREATE TABLE notification_buffer (id INTEGER PRIMARY KEY AUTOINCREMENT, urgency TEXT NOT NULL, title TEXT NOT NULL, message TEXT NOT NULL, action_hint TEXT, source_event TEXT, created_at INTEGER NOT NULL);
INSERT INTO notification_buffer (urgency, title, message, created_at) VALUES ('low', 'old', 'held', 7);
CREATE TABLE project_history (id TEXT PRIMARY KEY, kind TEXT NOT NULL, project_id TEXT NOT NULL, summary TEXT NOT NULL, payload TEXT NOT NULL, recorded_at INTEGER NOT NULL);
INSERT INTO project_history VALUES ('hist_milestone_000000abcd_00000000', 'milestone', 'P', 'before scopes', '{"a":1}', 1790000000500);
`);

// A crash after the old registry was dropped: the new one is empty and the leftover has all.
write("legacy-leftover.db", `
CREATE TABLE budget_owners (owner_host TEXT NOT NULL DEFAULT '', owner_pid INTEGER NOT NULL, owner_generation TEXT NOT NULL, heartbeat_at INTEGER NOT NULL, PRIMARY KEY (owner_host, owner_pid));
CREATE TABLE budget_owners_v2 (owner_host TEXT, owner_pid INTEGER, owner_generation TEXT, heartbeat_at INTEGER, registered_seq INTEGER);
INSERT INTO budget_owners_v2 VALUES ('h', 7, 'gen-kept', 11, 3), (NULL, 8, 'gen-other', 12, NULL);
`);

// A project_history whose insert cannot be prepared: the statements before it stay usable.
write("legacy-partial.db", `
CREATE TABLE project_history (id TEXT PRIMARY KEY, recorded_at INTEGER NOT NULL, project_id TEXT, owner_scope TEXT, owner_user_id TEXT);
`);

recorder("sb-records/W4-REC1/legacy").write();
