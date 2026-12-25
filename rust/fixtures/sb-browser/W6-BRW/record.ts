// Records `src/agents/tools/browser-automation.ts` at its public surface, in the scenarios of
// `scenarios.ts`.
import { record } from "./run.js";
import { scenarios } from "./scenarios.js";

await record("sb-browser/scenarios", scenarios);
