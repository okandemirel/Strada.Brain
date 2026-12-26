// `strada status` over invented memory folders: the files, what the health address answers and
// the lines printed.
import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";

const NOW = 1_800_000_000_000;
pin({ now: NOW });

interface Health { url?: string; status?: number; body?: string; refuse?: string }
interface Case { name: string; files: Record<string, string>; database?: boolean; health: Health }

const bench = (name: string, over: Record<string, unknown>) => [name, over];
const cases: Case[] = [
  { name: "nothing on disk", files: {}, health: {} },
  {
    name: "benches, ceilings and updates",
    files: {
      "provider-health.json": JSON.stringify({
        entries: [
          bench("openai", { status: "down", consecutiveFailures: 1, cooldownUntil: NOW + 3_600_000, lastError: "quota\n  exhausted" }),
          bench("kimi", { status: "down", consecutiveFailures: 40, cooldownUntil: NOW - 1000, lastError: "401" }),
          bench("deepseek", { status: 7, consecutiveFailures: "2", cooldownUntil: NOW + 90_000_000, lastError: "x".repeat(99) + "\u{1F600}tail" }),
          bench("groq", { status: "degraded", consecutiveFailures: 2, cooldownUntil: NOW + 3_600_000 }),
          bench("qwen", {}),
        ],
      }),
      "context-ceilings.json": JSON.stringify({
        zeta: { ceiling: 45600, observedTokens: 57000, learnedAt: NOW - 600_000 },
        alpha: { ceiling: 100.5 },
        broken: { ceiling: "9" },
        "7": { ceiling: 7, learnedAt: NOW + 5 },
      }),
      "auto-update.json": JSON.stringify([
        { at: NOW - 5_000_000, kind: "installed", from: "1.0.0", to: "1.1.0" },
        { at: NOW - 60_000, kind: "failed", from: "1.1.0", to: "1.2.0", detail: "build failed" },
      ]),
      "auto-update-hold.json": JSON.stringify({ version: "1.2.0", reason: "rolled back", at: NOW - 30_000, until: NOW + 86_400_000 }),
    },
    health: { url: "http://127.0.0.1:1/health", status: 200, body: '{"status":"ok","uptime":5400}' },
  },
  {
    name: "unreadable files",
    files: { "provider-health.json": "{", "context-ceilings.json": "[", "campaigns.db": "not a database", "auto-update.json": "{}" },
    health: { url: "http://x/health", status: 503, body: "" },
  },
  { name: "health is not json", files: { "provider-health.json": "{}" }, health: { url: "http://x/health", status: 200, body: "<html>" } },
  { name: "health refused", files: { "provider-health.json": '{"entries":[]}' }, health: { url: "http://x/health", refuse: "connect ECONNREFUSED " + "y".repeat(150) } },
  { name: "health body without fields", files: {}, health: { url: "http://x/health", status: 200, body: "{}" } },
  { name: "campaigns", files: {}, database: true, health: {} },
];

async function main() {
  const { gatherStatusReport, renderStatusReport } = await import("../../../../src/core/status-report.js");
  const { CampaignStorage } = await import("../../../../src/campaign/campaign-storage.js");

  const campaign = (id: string, over: object) => ({
    id, chatId: "chat", channelType: "cli", userId: "u", projectRoot: "/proj", state: "executing", draftAttempts: 0,
    milestones: [
      { id: "m1", title: "Weather cycle", prompt: "p", status: "green" },
      { id: "m2", title: "Trade caravans", prompt: "p", status: "running" },
    ],
    currentMilestone: 1, createdAt: NOW - 3_600_000, updatedAt: NOW - 120_000, ...over,
  });
  const database = join(mkdtempSync(join(tmpdir(), "db-")), "campaigns.db");
  const storage = new CampaignStorage(database);
  storage.save(campaign("cmp_active", {}) as never);
  storage.save(campaign("cmp_empty", { milestones: [], currentMilestone: 0, updatedAt: NOW - 200_000_000 }) as never);
  storage.save(campaign("cmp_failed", { state: "failed", lastError: "NOT DELIVERED " + "z".repeat(150), autoReviveAt: NOW + 900_000, updatedAt: NOW - 60_000 }) as never);
  storage.save(campaign("cmp_done", { state: "done", updatedAt: NOW - 7_200_000 }) as never);
  storage.close();
  copyFileSync(database, new URL("./campaigns.db", import.meta.url));

  const out = [];
  for (const c of cases) {
    const dir = mkdtempSync(join(tmpdir(), "status-"));
    mkdirSync(dir, { recursive: true });
    for (const [name, text] of Object.entries(c.files)) writeFileSync(join(dir, name), text);
    if (c.database) copyFileSync(database, join(dir, "campaigns.db"));
    const fetchImpl = (async () => {
      if (c.health.refuse) throw new Error(c.health.refuse);
      return new Response(c.health.body, { status: c.health.status });
    }) as typeof fetch;
    let lines: string[] | undefined;
    let error: string | undefined;
    try {
      const report = await gatherStatusReport({ memoryDbPath: dir, installRoot: dir, now: NOW, healthUrl: c.health.url, fetchImpl });
      lines = renderStatusReport(report).map((line) => line.split(dir).join("<DIR>"));
    } catch (thrown) {
      error = (thrown as Error).message.split(dir).join("<DIR>");
    }
    out.push({ ...c, lines, error });
  }
  writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify({ now: NOW, cases: out }, null, 1) + "\n");
}

void main();
