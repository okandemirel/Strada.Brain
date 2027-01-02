// Records `strada status` of the original over campaign rows nothing writes: each case is the
// statements that make its rows, and the lines printed. From the repository root:
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-web/W12-WEB1/status.ts \
//     rust/fixtures/sb-web/W12-WEB1/status.json
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";

const NOW = 1_800_000_000_000;
pin({ now: NOW });

const COLUMNS = "id, chat_id, channel_type, user_id, project_root, state, milestones_json, current_milestone, created_at, updated_at, last_error, auto_revive_at";
const ladder = (items: string) => `'${items}'`;
const TWO = ladder('[{"title":"Weather cycle","status":"green"},{"title":"Trade caravans","status":"running"}]');
const row = (id: string, over: Partial<Record<string, string>> = {}) => {
  const values: Record<string, string> = {
    id: `'${id}'`, chat_id: "'c'", channel_type: "'cli'", user_id: "'u'", project_root: "'/proj'", state: "'executing'",
    milestones_json: TWO, current_milestone: "1", created_at: String(NOW - 10_000), updated_at: String(NOW - 120_000),
    last_error: "NULL", auto_revive_at: "NULL", ...over,
  };
  return `INSERT INTO campaigns (${COLUMNS}) VALUES (${COLUMNS.split(", ").map((c) => values[c]).join(", ")})`;
};
const one = (name: string, over: Partial<Record<string, string>>) => ({ name, statements: [row("a", over)] });

const cases = [
  ...["-1", "2", "7", "1.5", "'1'", "'x'", "''", "X'31'", "9e999", "-0.0"].map((at) => one(`milestone index ${at}`, { current_milestone: at })),
  ...["{", "{}", "null", '"text"', "7", "[]", "[null]", "[7]", '["x"]', "[[]]", "[{}]", '[{"title":5,"status":true}]', '[{"title":"","status":""}]',
    '[{"title":["a","b"],"status":{"k":1}}]', '[{"title":null,"status":null}]', '[{"title":0,"status":0}]', '[{"spec":{"title":"nested"}}]',
    '[{"title":"\\ud800 half","status":"\\udc00"}]', '[{"title":{},"status":[]}]'].map((json) => one(`ladder ${json}`, { milestones_json: ladder(json), current_milestone: "0" })),
  ...["X'5b5d'", "5"].map((json) => one(`ladder column ${json}`, { milestones_json: json })),
  ...["''", "'Executing'", "'unknown'", "5", "X'00'"].map((state) => one(`state ${state}`, { state })),
  ...["5", "''", "X'2f70'"].map((root) => one(`project root ${root}`, { project_root: root })),
  ...["'later'", "''", "X'31'", "1.5", "9e999", "-9e999", String(NOW + 90_000_000)].map((at) => one(`updated ${at}`, { updated_at: at })),
  { name: "last terminal odd error", statements: [row("a", { state: "'done'", last_error: "5" })] },
  { name: "last terminal empty error", statements: [row("a", { state: "'stopped'", last_error: "''" })] },
  ...["5", "1.5", "''", "'x'", "X'6162'", "'\u{1F600}' || printf('%.200c', 'z')"].map((error) => one(`last error ${error}`, { state: "'done'", last_error: error })),
  ...["0", "-1", "'soon'", "''", "X'31'", "1.5", "9e999"].map((at) => one(`auto revive ${at}`, { state: "'failed'", auto_revive_at: at, last_error: "'boom'" })),
  // A ladder of two in a blob: X'5b7b7d2c7b7d5d' is `[{},{}]`.
  one("ladder blob of two", { milestones_json: "X'5b7b7d2c7b7d5d'" }),
  ...["X'61'", "NULL", "''", "1.5"].map((id) => one(`id ${id}`, { id })),
  ...["pending_coverage_gaps", "plan_coverage", "independent_review", "verified_sessions", "requirements_json"].flatMap((column) =>
    ["X'5b5d'", "X'7b'", "5", "'{'", "'null'", "'{}'", "'[1]'", "'7'", `'{"rows":null}'`, `'{"version":1,"rows":[null]}'`].map((value) => ({
      name: `${column} ${value}`,
      statements: [row("a"), `UPDATE campaigns SET ${column} = ${value}`],
    })),
  ),
  { name: "odd id", statements: [row("a", { id: "7" })] },
  { name: "two good one odd", statements: [row("a"), row("b", { created_at: "'soon'" }), row("c", { created_at: "NULL || 'x'" , milestones_json: "'x'" })] },
];

async function main() {
  const { gatherStatusReport, renderStatusReport } = await import("../../../../src/core/status-report.js");
  const { CampaignStorage } = await import("../../../../src/campaign/campaign-storage.js");
  const out = [];
  for (const c of cases) {
    const dir = mkdtempSync(join(tmpdir(), "status-"));
    const path = join(dir, "campaigns.db");
    new CampaignStorage(path).close();
    const db = new Database(path);
    let refused: string | undefined;
    for (const statement of c.statements) {
      try { db.exec(statement); } catch (error) { refused = (error as Error).message; }
    }
    db.close();
    let lines: string[] | undefined;
    let error: string | undefined;
    try {
      const report = await gatherStatusReport({ memoryDbPath: dir, installRoot: dir, now: NOW });
      lines = renderStatusReport(report).filter((line) => /^(Last c|C)ampaign/.test(line)).map((line) => line.split(dir).join("<DIR>"));
    } catch (thrown) {
      error = (thrown as Error).message.split(dir).join("<DIR>");
    }
    out.push({ ...c, ...(refused ? { refused } : {}), lines, error });
  }
  writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify({ now: NOW, cases: out }) + "\n");
}

void main();
