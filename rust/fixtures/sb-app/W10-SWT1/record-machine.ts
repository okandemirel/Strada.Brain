// The cases of `record.ts` whose text is the machine's own, into `machine.json`.
(globalThis as { swt1Machine?: boolean }).swt1Machine = true;
await import("./record.ts");
