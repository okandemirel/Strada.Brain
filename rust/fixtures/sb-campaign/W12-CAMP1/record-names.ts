// Attachment names holding lone surrogates: what the task row keeps, what the campaign intake
// answers, and what the also-offered line says. Every name and text is invented.
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";
import { detectCampaignIntent, alsoOffered } from "../../../../src/campaign/campaign-intake.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-campaign/W12-CAMP1 (attachment names)");
let cases = 0;
const call = (op: string, input: unknown, run: () => unknown) => record.case(`${op} ${cases++}`, op, input, run);
const HIGH = "\ud800";
const LOW = "\udc00";
const NAMES = [
  `Lantern${HIGH}_GDD.md`,
  `${LOW}notes.txt`,
  `a${HIGH}`,
  `Moor ${LOW} design.pdf`,
  `plain_GDD.md`,
  `pair\ud83d\ude00_GDD.md`,
];

const db = join(tmpdir(), "names.db");
const storage = new TaskStorage(db);
storage.initialize();
const raw = new Database(db);
for (const [i, name] of NAMES.entries()) {
  const id = `task_${i}`;
  storage.save({
    id, chatId: "chat-1", channelType: "cli", title: "t", status: "pending", prompt: "p", progress: [],
    attachments: [{ type: "document", name, url: "https://example.invalid/x" }], createdAt: 1, updatedAt: 1,
  } as never);
  const row = raw.prepare("SELECT attachments_json AS a FROM tasks WHERE id = ?").get(id) as { a: string };
  call("stored", { name }, () => row.a);
  call("loaded", { json: row.a }, () => storage.load(id)!.attachments![0]!.name);
}
raw.close();
storage.close();

const DESIGN = "# Lantern Moor\n\n## Overview\n" + "A keeper lights lanterns across the moor each night. ".repeat(8);
const OTHER = "# Notes\n\n" + "These are notes about the moor and its lanterns and fog. ".repeat(8);
const CAPTIONS = ["", "Build the game from this GDD", "build this", "summarize this", "don't use the notes, build the game"];
const GROUPS = [
  [[`Lantern${HIGH}_GDD.md`, DESIGN]],
  [[`${LOW}Moor.md`, DESIGN], [`notes${HIGH}.txt`, OTHER]],
  [[`A${HIGH}_GDD.md`, DESIGN], [`B${LOW}_GDD.md`, DESIGN], [`C${HIGH}_GDD.md`, DESIGN]],
  [[`scan${HIGH}.png`, "x"]],
  [[`Lantern${HIGH}_GDD.md`, "too short"]],
] as const;
for (const group of GROUPS) {
  for (const caption of CAPTIONS) {
    const message = {
      channelType: "cli", chatId: "c", userId: "u", text: caption, timestamp: 0,
      attachments: group.map(([name, body]) => ({ type: "document", name, data: Buffer.from(body as string, "utf8") })),
    };
    call("intent", { caption, files: group.map(([name, body]) => ({ name, body })) }, () => detectCampaignIntent(message as never));
  }
}
call("alsoOffered", { others: NAMES }, () => alsoOffered("attached", NAMES));
record.write();
