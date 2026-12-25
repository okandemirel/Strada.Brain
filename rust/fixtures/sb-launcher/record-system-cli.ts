// The cases of record-cli.ts whose answer is the system's own.
Object.assign(globalThis, { SB_SYSTEM: true });
await import("./record-cli.ts");
