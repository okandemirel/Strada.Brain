// record.config.ts for the held-out runs, which are not under src/.
import { defineConfig, mergeConfig } from "vitest/config";
import { fileURLToPath } from "node:url";
import base from "./record.config.js";

const here = (name: string): string => fileURLToPath(new URL(name, import.meta.url));

const merged = mergeConfig(base, defineConfig({}));
merged.test!.include = [here("./heldout-whole.ts"), here("./heldout-seats.ts")];
export default merged;
