// Two clients over one home's link file, started together, against a token endpoint that refuses
// a refresh token it has already taken: as two processes of the program would meet it.
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.ts";
import { UnityAssetStoreClient } from "../../../../src/agents/tools/unity/asset-store-cloud.ts";

createLogger("error", join(mkdtempSync(join(tmpdir(), "w12-rot-log-")), "log.txt"));
const record = recorder("sb-goals W12-DATA1 rotation");
const LINK = { refreshToken: "rt-first-1234567", identityHost: "https://id.test", packagesHost: "https://pkg.test", clientSecret: "test-secret", createdAt: 1_790_000_000_000 };

for (const clients of [2, 3]) {
  await record.caseAsync(`${clients} clients over one link file`, "clients", { link: LINK, clients }, async () => {
    const home = mkdtempSync(join(tmpdir(), "w12-rot-"));
    mkdirSync(join(home, ".strada"));
    const file = join(home, ".strada", "unity-asset-store.json");
    writeFileSync(file, JSON.stringify(LINK));
    process.env["HOME"] = home;
    let valid = LINK.refreshToken;
    let next = 0;
    const calls: string[] = [];
    const fetchImpl = async (url: string, init?: RequestInit) => {
      if (!url.includes("oauth2/token")) return new Response("[]", { status: 200 });
      const sent = new URLSearchParams(String(init?.body)).get("refresh_token")!;
      if (sent !== valid) {
        calls.push(`refused ${sent}`);
        return new Response("", { status: 412 });
      }
      calls.push(`took ${sent}`);
      valid = `rt-rotated-${++next}000`;
      const answer = JSON.stringify({ access_token: `at-${next}`, refresh_token: valid, expires_in: 3600 });
      // The other client is at the lock while this one waits for its answer.
      await new Promise((resolve) => setTimeout(resolve, 100));
      return new Response(answer, { status: 200 });
    };
    const all = Array.from({ length: clients }, () => new UnityAssetStoreClient({ ...LINK }, fetchImpl, true));
    const done = await Promise.allSettled(all.map((client) => client.listPurchases()));
    return { outcomes: done.map((one) => one.status), calls, file: readFileSync(file, "utf8") };
  });
}
record.write();
