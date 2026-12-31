// Records held-out-scenarios.json with the recorder of record-settle.ts. The recording runs in a
// scrubbed environment, so the choice of scenarios is a global.
(globalThis as any).cam3Held = true;
await import("./record-settle.js");
