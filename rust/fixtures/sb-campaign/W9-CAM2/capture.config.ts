// `npx vitest run -c rust/fixtures/sb-campaign/W9-CAM2/capture.config.ts` from the repository
// root: what the original's tests ask of the exported helpers of campaign-manager.ts.
import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    root: new URL("../../../../", import.meta.url).pathname,
    include: [
      "src/campaign/outage-settle.test.ts", "src/campaign/art-gap-vocabulary.test.ts", "src/campaign/prose-only.test.ts",
      "src/campaign/ledger-closure.test.ts", "src/campaign/requirement-identity-closure.test.ts",
      "src/campaign/requirement-identity-wiring.test.ts", "src/campaign/gdd-discovery.test.ts", "src/campaign/campaign-manager.test.ts",
    ],
    setupFiles: ["rust/fixtures/sb-campaign/W9-CAM2/capture.setup.ts"],
    environment: "node",
    testTimeout: 120_000,
  },
});
