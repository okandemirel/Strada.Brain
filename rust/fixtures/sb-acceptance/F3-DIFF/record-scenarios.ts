// Records F3-DIFF 5: a stored milestone gets a new play-through verdict, is saved and read back.
// Everything is invented.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import { buildCampaignStatus, formatCampaignStatus } from "../../../../src/campaign/campaign-status.js";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { PLAYTHROUGH_VERDICT_REL, readPlaythroughVerdict } from "../../../../src/campaign/playthrough-verdict.js";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/F3-DIFF-scenarios");
const NOW = 1_800_000_000_000;
pin({ now: NOW, seed: 1 });

const campaign = (verdict: unknown) => ({
  id: "c1", chatId: "h", channelType: "web", userId: "u", conversationId: "v", projectRoot: "/p",
  state: "executing", ideaText: "a ferry game", draftAttempts: 0, currentMilestone: 0, createdAt: 1, updatedAt: 2,
  milestones: [{ id: "m1", title: "Ferry", prompt: "p", status: "running", attempts: 1, ...(verdict === undefined ? {} : { playthroughVerdict: verdict }) }],
});
const status = (c: any) => formatCampaignStatus(buildCampaignStatus(c, {
  maxMilestoneAttempts: 3, milestoneTimeBoxMs: 3_600_000, getTask: () => null, listTasks: () => [],
}), NOW);

const row = (id: string, more: object) => ({ id, startAccepted: true, reached: true, actions: 3, frames: { before: 0, after: 1 }, ...more });
const file = (scenarios: unknown, more: object = {}) => JSON.stringify({
  ok: true, reasons: ["r1"], frames: { count: 2, flat: 0, maxMotionShare: 0.5 },
  record: { outcome: "Won", autoStarted: true, actions: 4, scene: "Dock", ...(scenarios === undefined ? {} : { scenarios }) }, ...more,
});
const reached = [
  row("menu-to-game", { fromState: "Menu", toState: "Playing", extra: "dropped" }),
  row("win", { outcome: "Won", reachedOutcome: true }),
  row("lose", { outcome: "Refused", missing: "no lose screen" }),
  row("scene-transition", { transitionCompleted: true, fromScene: "A", toScene: "A" }),
  row("save-load", { saveCompleted: false, loadCompleted: false, actions: 1.5, reason: "  " }),
];
const doubled = [row("win", { outcome: "Won" }), row("win", { outcome: "Lost" }), row("unknown-name", {}), null, 7];

const OLD: Array<[string, unknown]> = [
  ["old reached", { found: true, ok: true, reasons: [], scenarios: [{ id: "menu-to-game", status: "reached", evidence: { fromState: "Menu", frames: { before: 0, after: 1 } } }, { id: "win", status: "refused", reason: "old refusal", note: "kept by nothing" }], outcome: "Won", note: "old" }],
  ["old unknown names", { found: true, ok: false, reasons: ["x"], scenarios: [{ id: "tide-turns", status: "reached" }] }],
  ["old without", { found: true, ok: true, reasons: [] }],
  ["old none", undefined],
];
const NEW: Array<[string, string | null | undefined]> = [
  ["kept", undefined],
  ["new mixed", file(reached)],
  ["new doubled", file(doubled)],
  ["new empty list", file([])],
  ["new no record", JSON.stringify({ ok: false, reasons: [] })],
  ["new unreadable", "{"],
  ["new missing", null],
];

for (const [oldName, old] of OLD) {
  for (const [newName, verdictFile] of NEW) {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "f3s-")));
    const db = join(dir, "campaigns.db");
    const storage = new CampaignStorage(db);
    storage.save(campaign(old) as never);
    const raw = new Database(db);
    const column = () => (raw.prepare("SELECT milestones_json AS j FROM campaigns WHERE id = 'c1'").get() as { j: string }).j;
    const stored = column();
    const verdictPath = join(dir, PLAYTHROUGH_VERDICT_REL);
    mkdirSync(dirname(verdictPath), { recursive: true });
    if (typeof verdictFile === "string") writeFileSync(verdictPath, verdictFile);
    for (const frame of ["frame_00000.png", "frame_00001.png"]) writeFileSync(join(dirname(verdictPath), frame), "x");
    record.case(`${oldName}, ${newName}`, "replace", { stored, file: verdictFile === undefined ? false : verdictFile }, () => {
      const loaded = storage.get("c1")!;
      const before = status(loaded);
      if (verdictFile !== undefined) loaded.milestones[0]!.playthroughVerdict = readPlaythroughVerdict(dir, 0);
      const held = status(loaded);
      storage.save(loaded);
      return { before, held, saved: column(), reread: status(storage.get("c1")) };
    });
    raw.close();
    rmSync(dir, { recursive: true, force: true });
  }
}
record.write();
