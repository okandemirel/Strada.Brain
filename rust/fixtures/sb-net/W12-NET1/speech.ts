// `speech-to-text` over Node's own `fetch`, and over a local file that exists and cannot be read.
// `sb-speech/tests/w12_net1_speech.rs` plays the same.
//
// It listens, so it is not run through `record.mjs`; it lets connections to loopback through only.
// Root reads every file, so as root it gives itself up to user 65534 before the unreadable file.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/speech.ts rust/fixtures/sb-net/W12-NET1/speech.json
import { chmodSync, mkdtempSync, openSync, realpathSync, writeFileSync, writeSync } from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1", { listen: true });
const src = "../../../../src";
const { createLogger, getLogger } = await import(`${src}/utils/logger.js`);
const project = realpathSync(mkdtempSync(path.join(os.tmpdir(), "speech-")));
createLogger("error", path.join(project, "log.txt"));
let events: unknown[] = [];
const logger = getLogger() as unknown as Record<string, (m: string, meta?: object) => void>;
for (const level of ["debug", "info", "warn", "error"]) logger[level] = (message, meta) => void events.push(["log", level, message, meta ?? null]);
const { SpeechToTextTool } = await import(`${src}/agents/tools/speech-to-text.js`);
const { transcribeIncomingAudioMessage } = await import(`${src}/core/incoming-audio-transcription.js`);
writeFileSync(path.join(project, "a.ogg"), "OggS invented");
writeFileSync(path.join(project, "b.ogg"), "OggS invented too");
const masked = (value: unknown) => JSON.parse(JSON.stringify(value).replaceAll(project, "{PROJECT}"));

// ── Two calls whose answers come in the other order ────────────────────────
const held: Array<() => void> = [];
const server = http.createServer((request, response) => {
  let body = "";
  request.on("data", (part) => (body += part));
  request.on("end", () => {
    const name = body.includes("invented too") ? "b" : "a";
    events.push(["request", name]);
    held.push(() => {
      events.push(["answer", name]);
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ text: `heard ${name}` }));
    });
    // The first to have come is answered last, and only once the other's is through.
    if (held.length === 2) {
      held[1]!();
      void (async () => {
        while (!events.some((e: any) => e[0] === "settled")) await new Promise((done) => setTimeout(done, 5));
        held[0]!();
      })();
    }
  });
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}/v1`;
const tool = new SpeechToTextTool("invented-openai-key", base, "invented-model");
const call = (name: string) =>
  tool.execute({ audio_url: `${name}.ogg` }, { projectPath: project } as never).then((result: any) => events.push(["settled", name, result.content]));
const first = call("a");
while (!events.some((e: any) => e[0] === "request")) await new Promise((done) => setTimeout(done, 5));
await Promise.all([first, call("b")]);
const overFetch = masked(events);

// ── The turns from the end of a real answer's body to the call's own end ───
// Kept for the record only: the port's body ends at another observable point, so its count is
// not compared.
const json = Response.prototype.json;
let ticks = 0;
let settled = false;
Response.prototype.json = function (this: Response) {
  return json.call(this).then((value: unknown) => {
    const spin = () => {
      if (settled) return;
      ticks++;
      queueMicrotask(spin);
    };
    queueMicrotask(spin);
    return value;
  });
};
held.length = 0;
const alone = tool.execute({ audio_url: "a.ogg" }, { projectPath: project } as never).then(() => void (settled = true));
while (held.length === 0) await new Promise((done) => setTimeout(done, 5));
held[0]!();
await alone;
Response.prototype.json = json;
server.closeAllConnections();
server.close();

// ── A file that is there and cannot be read ────────────────────────────────
writeFileSync(path.join(project, "locked.ogg"), "OggS invented");
chmodSync(path.join(project, "locked.ogg"), 0);
chmodSync(project, 0o755);
const out = openSync(process.argv[2]!, "w");
if (process.getuid!() === 0) {
  process.setgid!(65534);
  process.setuid!(65534);
}
events = [];
const answer = await tool.execute({ audio_url: "locked.ogg" }, { projectPath: project } as never);
const unreadableTool = masked({ content: answer.content, isError: answer.isError, events });
events = [];
process.env["OPENAI_API_KEY"] = "invented-openai-key";
const message = { channelType: "telegram", chatId: "1", userId: "2", text: "", timestamp: new Date(0), attachments: [{ type: "audio", name: "locked.ogg", mimeType: "audio/ogg", url: "locked.ogg" }] };
const heard = await transcribeIncomingAudioMessage(message as never, project);
const unreadableMessage = masked({ shouldDrop: heard.shouldDrop, userWarning: heard.userWarning ?? null, text: heard.message.text, events });

writeSync(out, `${JSON.stringify({ overFetch, ticksAfterBody: ticks, unreadableTool, unreadableMessage }, null, 1)}\n`);
