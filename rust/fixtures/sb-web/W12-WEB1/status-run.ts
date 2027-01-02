// Campaign rows as SQL values, and what `strada status` of the original prints of them: used by
// `status.ts` and `status-held-out.ts`.
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";

export const NOW = 1_800_000_000_000;
pin({ now: NOW });

const COLUMNS = "id, chat_id, channel_type, user_id, project_root, state, milestones_json, current_milestone, created_at, updated_at, last_error, auto_revive_at";
export const ladder = (items: string) => `'${items}'`;
const TWO = ladder('[{"title":"Weather cycle","status":"green"},{"title":"Trade caravans","status":"running"}]');
export const row = (id: string, over: Partial<Record<string, string>> = {}) => {
  const values: Record<string, string> = {
    id: `'${id}'`, chat_id: "'c'", channel_type: "'cli'", user_id: "'u'", project_root: "'/proj'", state: "'executing'",
    milestones_json: TWO, current_milestone: "1", created_at: String(NOW - 10_000), updated_at: String(NOW - 120_000),
    last_error: "NULL", auto_revive_at: "NULL", ...over,
  };
  return `INSERT INTO campaigns (${COLUMNS}) VALUES (${COLUMNS.split(", ").map((c) => values[c]).join(", ")})`;
};
export const one = (name: string, over: Partial<Record<string, string>>) => ({ name, statements: [row("a", over)] });

type Case = { name: string; statements: string[] };

export async function record(cases: Case[]) {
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
