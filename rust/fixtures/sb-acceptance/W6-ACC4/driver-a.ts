// The Node half of the evidence database checks in `sb-acceptance/tests/replay_w6a.rs`: writes a
// ledger with the original, or reads one, and says what the file holds. One request a line.
import { createInterface } from "node:readline";
import Database from "better-sqlite3";
import { EvidenceLedger, describeLedgerRow } from "../../../../src/campaign/evidence-ledger.js";

const binding = (runId: string, over: object = {}) => ({
  campaignId: "c1", generation: 1, milestoneId: "m1", attemptId: "a ü😀", runId, kind: "player-build",
  medium: ["player", "device"], revision: "a".repeat(40), dirty: false, ...over,
});

const holds = (file: string) => {
  const db = new Database(file);
  try {
    const master = db.prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name").all() as { type: string; name: string }[];
    const tables = master.filter((m) => m.type === "table").map(({ name }) => ({
      name,
      info: db.prepare(`PRAGMA table_info(${name})`).all(),
      rows: (db.prepare(`SELECT rowid AS rowid_, * FROM ${name} ORDER BY rowid`).all() as Record<string, unknown>[])
        .map((row) => Object.fromEntries(Object.entries(row).map(([k, v]) =>
          // The one column each side stamps from its own clock.
          [k, k === "received_at" && v !== null ? "stamped" : Buffer.isBuffer(v) ? [...v] : v]))),
      types: db.prepare(`SELECT ${(db.prepare(`PRAGMA table_info(${name})`).all() as { name: string }[])
        .map((c) => `typeof(${c.name}) AS ${c.name}`).join(", ")} FROM ${name} ORDER BY rowid`).all(),
    }));
    return { journal: db.pragma("journal_mode", { simple: true }), master, tables };
  } finally {
    db.close();
  }
};

for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line) as { do: "write" | "read"; db: string };
  const ledger = new EvidenceLedger(request.db);
  if (request.do === "write") {
    ledger.issue({ issuedAt: 3, binding: binding("run-a", { target: "Android" }) } as never);
    ledger.issue({ issuedAt: 1.5, binding: binding("run-b", { medium: "editor", kind: "compile" }) } as never);
    // The receipt at the cap, one past it, and under it in code units but over it in bytes.
    const big = [["run-d", "y".repeat(262144)], ["run-e", "y".repeat(262145)], ["run-f", "😀".repeat(131072)]] as const;
    for (const [run] of big) ledger.issue({ issuedAt: 4, binding: binding(run) } as never);
    ledger.issue({ issuedAt: 2, binding: binding("run-c", { generation: 2.5, attemptId: "" }) } as never);
    ledger.settle("run-a", "{\"a\":\"😀\"}", { admitted: true } as never);
    ledger.settle("run-b", undefined, { admitted: false, refusal: "EVIDENCE_MISSING", detail: `${"d".repeat(499)}😀tail` } as never);
    for (const [run, bytes] of big) ledger.settle(run, bytes, { admitted: true } as never);
  }
  const rows = ledger.forMilestone("c1", "m1").map((row) => ({ says: describeLedgerRow(row), state: row.state }));
  ledger.close();
  console.log(JSON.stringify({ rows, holds: holds(request.db) }));
}
