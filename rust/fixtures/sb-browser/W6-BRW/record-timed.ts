// Records the scenarios of `timed.ts`.
import { record } from "./run.js";
import { timed } from "./timed.js";

await record("sb-browser/timed", timed);
