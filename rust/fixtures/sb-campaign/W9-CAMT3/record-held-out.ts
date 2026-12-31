// Records held-out-scenarios.json of this folder with the recorder of W9-CAM3/record-settle.ts.
import { fileURLToPath } from "node:url";

(globalThis as any).cam3Held = fileURLToPath(new URL("./held-out-scenarios.json", import.meta.url));
await import("../W9-CAM3/record-settle.js");
