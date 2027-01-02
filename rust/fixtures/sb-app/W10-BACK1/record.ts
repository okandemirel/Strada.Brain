// Records two things the change of engine rests on, as the original does them:
//  - which lines of `ps` the Node engine's `status`, `kill` and `restart` take for a runtime
//    (`AutoUpdater.parsePsRuntimeProcesses`), the Rust daemon's among them;
//  - what the learning store holds and does when it is opened on a file that has the full-text
//    index of error patterns, and on one that has none but holds patterns.
// SB_SEED draws further inputs, for the checker.
import Database from "better-sqlite3";
import { join } from "node:path";
import { AutoUpdater } from "../../../../src/core/auto-updater.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

pin({ now: 1_800_000_000_000, seed: 7 });
const record = recorder("sb-app/W10-BACK1");
const draw = random(Number(process.env.SB_SEED ?? 1));
const pick = <T>(from: readonly T[]): T => from[Math.floor(draw() * from.length)] as T;

const ROOTS = ["/opt/strada", "/home/u/My Projects/strada brain", "/srv/ş/app", "C:\\strada"];
const NAMES = [
  (r: string) => `strada ${r}/dist/index.js`,
  (r: string) => `node ${r}/dist/index.js`,
  (r: string) => `node --import tsx ${r}/src/index.ts`,
  (r: string) => `${r}/bin/strada`,
  (_: string) => "strada",
  (r: string) => `strada ${r}/dist/index.json`,
];
const TAILS = [
  "start", "start --channel web --daemon", "cli", "supervise --channel web", "status", "kill",
  "restart", "startx", "", "daemon start",
];
const lines = (count: number) =>
  Array.from({ length: count }, (_, i) =>
    `${pick(["", " ", "  "])}${1000 + i * 7} ${pick(NAMES)(pick(ROOTS))} ${pick(TAILS)}`.trimEnd());

// The command line the Rust daemon shows, with each thing it may stay up for.
for (const [i, tail] of ["start --channel web --daemon", "cli", "supervise --channel web"].entries()) {
  const output = `  41 strada /opt/strada/dist/index.js ${tail}\n`;
  record.case(`rust daemon ${i}`, "ps", output, () => AutoUpdater.parsePsRuntimeProcesses(output));
}
for (let i = 0; i < 12; i++) {
  const output = lines(1 + Math.floor(draw() * 8)).join("\n") + pick(["", "\n"]);
  record.case(`ps listing ${i}`, "ps", output, () => AutoUpdater.parsePsRuntimeProcesses(output));
}

const MESSAGES = [
  "Error: file not found: a.txt", "CS0103: The name 'x' does not exist", "unknown error",
  "ş — İnvalid “quoted” thing", "x".repeat(200), "a OR b AND c*",
];
const pattern = (message: string, n: number) => ({
  id: `error_${n}`, name: "unknown pattern", category: "unknown", codePattern: undefined,
  messagePattern: message, filePatterns: n % 2 ? ["a.cs"] : [], occurrenceCount: 1,
  firstSeen: 1_800_000_000_000 + n, lastSeen: 1_800_000_000_000 + n,
});
/** The table as it is before any full-text index: what a store written without one holds. */
const TABLE = `CREATE TABLE error_patterns (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, category TEXT NOT NULL, code_pattern TEXT,
  message_pattern TEXT NOT NULL UNIQUE, file_patterns TEXT NOT NULL,
  occurrence_count INTEGER NOT NULL DEFAULT 1, solution_instinct_id TEXT,
  first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL)`;

function learning(written: string[], upserts: string[], indexed: boolean) {
  const file = join(process.env.TMPDIR as string, `learning-${Math.floor(Math.random() * 1e9)}.db`);
  if (!indexed) {
    const raw = new Database(file);
    raw.exec(TABLE);
    const insert = raw.prepare(
      "INSERT INTO error_patterns VALUES (?, 'unknown pattern', 'unknown', NULL, ?, '[]', 1, NULL, 1, 1)");
    written.forEach((message, i) => insert.run(`error_old_${i}`, message));
    raw.close();
  }
  const storage = new LearningStorage(file);
  storage.initialize();
  if (indexed) written.forEach((m, i) => storage.upsertErrorPattern(pattern(m, i) as never));
  const done = upserts.map((message, i) => {
    try {
      storage.upsertErrorPattern(pattern(message, 100 + i) as never);
      return "counted";
    } catch (error) {
      return String((error as Error).message);
    }
  });
  storage.close();
  const db = new Database(file, { readonly: true });
  const result = {
    done,
    schema: db.prepare(
      "SELECT name, sql FROM sqlite_master WHERE name LIKE 'error_patterns\\_%' ESCAPE '\\' ORDER BY name").all(),
    counts: db.prepare(
      "SELECT message_pattern AS message, occurrence_count AS count FROM error_patterns ORDER BY rowid").all(),
    found: db.prepare(
      "SELECT rowid AS row FROM error_patterns_fts WHERE error_patterns_fts MATCH 'error' ORDER BY rowid").all(),
  };
  db.close();
  return result;
}

for (let i = 0; i < 8; i++) {
  const written = [...new Set(Array.from({ length: 1 + Math.floor(draw() * 3) }, () => pick(MESSAGES)))];
  const upserts = [pick(written), pick(MESSAGES)];
  const indexed = i % 2 === 0;
  record.case(`learning ${indexed ? "indexed" : "without the index"} ${i}`, "learning",
    { written, upserts, indexed }, () => learning(written, upserts, indexed));
}
record.write();
