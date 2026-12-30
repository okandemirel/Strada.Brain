// Writes ledger.json, the requirement ledger make-scenarios.py puts into scenarios:
// node --import tsx <this file> <ledger.json>
import { writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { buildLedger } from "../../../../src/campaign/requirement-ledger.js";
const gdd = "# Lighthouse\n\n## 3. Loop\n\n- G-01: The keeper must light the lamp within 10 seconds of nightfall.\n- G-02: The lamp must burn for exactly 90 seconds per flask.\n- G-03: Three wrecks must end the run.\n\n## 7.4 Shop\n\n- G-04: The shop must sell 5 lamp oils at 20 coins each.\n- G-05: The keeper must never enter the water.\n\n## 9. Mood\n\n- G-06: The night should feel lonely and beautiful.\n";
const sha = createHash("sha256").update(gdd).digest("hex");
const built: any = buildLedger({ gddText: gdd, gddSha256: sha, gddRevision: 1 } as any, [
 { id: "m1", title: "Sprint 1 — core loop", prompt: "Build the loop.", coveredSections: ["3. Loop"], status: "running" },
 { id: "m2", title: "Sprint 2 — ending", prompt: "Build the ending.", coveredSections: ["7.4 Shop"], status: "pending" }] as any, { atMs: 1_700_000_000_000 } as any);
writeFileSync(process.argv[2]!, JSON.stringify(built.ledger, null, 1) + "\n");
