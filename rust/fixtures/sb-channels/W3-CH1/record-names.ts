// Attachment names with half a surrogate pair, and file paths of every type:
// `record.mjs record-names.ts <out>`.
import type { Case } from "./scenarios.js";

const jpg = Buffer.from([0xff, 0xd8, 0xff, 0xe0]).toString("base64");
const D = (...steps: unknown[][]) => steps.map((s) => ({ do: s }));
const hubMember = { name: "telegram", claims: "digits", caps: [] as string[] };
const webMember = { name: "web", claims: "web-", caps: ["sendAttachment"] };
const NAMES = ["a\ud83d.png", "\udca1", "", "\ud83d\udca1 kule.png"];
const PATHS: unknown[] = ["photos/a\ud83d.jpg", "\udca1/", "/", "", "a/b/\ud83d\udca1.ogg", "plain", 0, 7, false, true, null];

const chat = { id: 123, type: "private", first_name: "U" };
const from = { id: 123, is_bot: false, first_name: "U" };
const message = (extra: object) => ({ message: { message_id: 5, date: 1_700_000_000, chat, from, ...extra } });
const KINDS: [string, object][] = [
  ["photo", { photo: [{ file_id: "f" }] }],
  ["video", { video: { file_id: "f", mime_type: "video/mp4" } }],
  ["voice", { voice: { file_id: "f" } }],
  ["document", { document: { file_id: "f", file_name: "d\ud83d.jpg", mime_type: "image/jpeg" } }],
];

(globalThis as any).ownCases = [
  ...NAMES.map((name): Case => [
    `hub name ${JSON.stringify(name)}`,
    "hub",
    {
      members: [hubMember, webMember],
      memory: true,
      steps: D(
        ["sendAttachment", "1", { type: "image", name, url: "https://x.invalid/a" }],
        ["sendAttachment", "1", { type: "file", name, size: 2048 }],
        ["sendAttachment", "1", { type: "file", name }],
        ["sendAttachment", "web-1", { type: "file", name }],
      ),
    },
  ]),
  ...KINDS.flatMap(([kind, extra]) =>
    PATHS.map((path): Case => [
      `telegram ${kind} at ${JSON.stringify(path)}`,
      "telegram",
      {
        files: { [String(path).toWellFormed()]: { data: jpg, mimeType: kind === "voice" ? "audio/ogg" : "image/jpeg" } },
        responses: { getFile: [{ ok: true, result: { file_id: "f", file_unique_id: "u", file_path: path } }] },
        steps: D(["connect"], ["push", message(extra)], ["advance", 10], ["disconnect"]),
      },
    ]),
  ),
] satisfies Case[];
await import("./record.js");
