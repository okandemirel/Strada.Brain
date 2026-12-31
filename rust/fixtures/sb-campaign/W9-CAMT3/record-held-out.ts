// Records held-out-scenarios.json of this folder with the recorder of W9-CAM3/record-settle.ts,
// which reads the held-out scenarios of its own folder: that one read is answered with ours.
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { sep } from "node:path";
import { fileURLToPath } from "node:url";

const ours = fileURLToPath(new URL("./held-out-scenarios.json", import.meta.url));
const read = fs.readFileSync;
fs.readFileSync = ((path: any, ...rest: any[]) =>
  (read as any)(String(path).endsWith(`W9-CAM3${sep}held-out-scenarios.json`) ? ours : path, ...rest)) as typeof fs.readFileSync;
syncBuiltinESMExports();

(globalThis as any).cam3Held = true;
await import("../W9-CAM3/record-settle.js");
