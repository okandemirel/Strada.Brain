// `npx vitest run -c rust/fixtures/sb-campaign/W9-CAM1/capture.config.ts` from the repository
// root: the original's tests, recorded as they run.
import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    root: new URL("../../../../", import.meta.url).pathname,
    include: [
      "src/campaign/campaign-attached-design.test.ts", "src/campaign/campaign-attached-design-many.test.ts",
      "src/campaign/campaign-intake.test.ts", "src/campaign/campaign-intake-request.test.ts",
      "src/campaign/campaign-planner.test.ts", "src/campaign/campaign-planner-parse.test.ts",
      "src/campaign/campaign-planner-structure.test.ts", "src/campaign/campaign-planner-usage.test.ts",
      "src/campaign/coverage-audit-retry.test.ts",
      // The case W3-CH2 left for intake.
      "src/channels/discord/bot.attachments.test.ts",
      // The case W3-CH3 left for intake.
      "src/channels/slack/__tests__/app.attachments.test.ts",
      "src/channels/teams/channel.attachments.test.ts",
      // Cases W6-ACC1 left for the planner.
      "src/campaign/requirement-identity.test.ts", "src/campaign/requirement-identity-closure.test.ts",
    ],
    setupFiles: ["rust/fixtures/sb-campaign/W9-CAM1/capture.setup.ts"],
    environment: "node",
    testTimeout: 120_000,
  },
});
