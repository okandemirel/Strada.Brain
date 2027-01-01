// Records held-out-scenarios.json of this folder with the recorder of W9-CAM3/record-settle.ts,
// handed to it in place of the held-out scenarios of its own folder.
import { fileURLToPath } from "node:url";

(globalThis as any).cam3Scenarios = fileURLToPath(new URL("./held-out-scenarios.json", import.meta.url));
(globalThis as any).cam3Held = true;
await import("../W9-CAM3/record-settle.js");
