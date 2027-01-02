// Records three outputs of the campaign manager that the manager scenarios mask or do not
// reach: the clock text it arms a self-revival with, the dates of waived rows, and its probes
// across dispose().
import { CampaignManager } from "../../../../src/campaign/campaign-manager.js";
import { ledgerLines } from "../../../../src/campaign/scope-report.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-campaign/W12-CAMP1 (outputs)");

const TIMES = [0, 1_800_000_000_000, 1_800_000_000_000 + 43_200_000, 1_800_000_000_000 + 86_399_999, 1_774_746_000_000, -1, 4_102_444_799_999];
for (const zone of ["UTC", "Europe/Istanbul", "America/New_York", "Asia/Kolkata", "Australia/Lord_Howe"]) {
  record.case(`clock in ${zone}`, "clock", { zone, times: TIMES }, () => {
    process.env.TZ = zone;
    return TIMES.map((at) => new Date(at).toLocaleTimeString());
  });
}

const row = (atMs: number) => ({
  rid: "req-1", encoded: "the lamp is lit", label: "G-01", text: "the lamp is lit", section: "Lamps", sectionNumber: "2", line: 3,
  span: { start: 0, end: 15 }, kind: "feature", source: "marked", ownership: [], status: "waived", checks: [],
  waiver: { userId: "u1", atMs, reason: "not in this release" },
});
for (const [name, atMs] of [["the epoch", 0], ["a day's last millisecond", 1_800_057_599_999], ["before the epoch", -1], ["a five-digit year", 253_402_300_800_000], ["a year before zero", -62_198_755_200_000], ["no date at all", 8.64e15 + 1]] as const) {
  const ledger = { version: 1, gddSha256: "abcdef0123456789", gddRevision: 1, rows: [row(atMs)], overflow: { count: 0, sections: [] }, numberingGaps: [], llmAdded: 0 };
  record.case(`waived at ${name}`, "waived", { ledger }, () => ledgerLines(ledger as never));
}

// dispose() waits for the probes already running, and none starts afterwards.
await record.caseAsync("probes across dispose", "probes", {}, async () => {
  const proto = CampaignManager.prototype as unknown as Record<string, (...a: unknown[]) => unknown>;
  const self = {
    disposed: false, eventsAttached: false, runningProbes: new Set(), stopReads: new AbortController(), taskEventListeners: [],
    taskManager: { off() {} }, closeProjectStores() {}, storage: { close() {} },
  };
  const said: string[] = [];
  const probe = (run: () => Promise<unknown>) => proto.probe!.call(self, run) as Promise<unknown>;
  let finish!: () => void;
  const first = probe(() => new Promise<void>((resolve) => (finish = resolve))).then(() => said.push("probe ran"));
  const disposed = (proto.dispose!.call(self) as Promise<void>).then(() => said.push("disposed"));
  await new Promise((resolve) => setImmediate(resolve));
  said.push("probe still running");
  await probe(async () => said.push("a late probe ran")).catch((err: Error) => said.push(err.message));
  finish();
  await Promise.all([first, disposed]);
  await (proto.dispose!.call(self) as Promise<void>).then(() => said.push("disposed again"));
  return said;
});
record.write(process.argv[2]!);
