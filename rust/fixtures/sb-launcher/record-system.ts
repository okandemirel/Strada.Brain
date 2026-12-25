// The cases of record.ts whose answer is the system's own.
Object.assign(globalThis, { SB_SYSTEM: true });
await import("./record.ts");
