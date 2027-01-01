// The repository's vitest configuration with the recording's setup file added.
import { defineConfig, mergeConfig } from "vitest/config";
import { fileURLToPath } from "node:url";
import base from "../../../../vitest.config.js";

export default mergeConfig(
  base,
  defineConfig({
    test: { setupFiles: [fileURLToPath(new URL("./record-setup.ts", import.meta.url))], fileParallelism: false },
  }),
);
