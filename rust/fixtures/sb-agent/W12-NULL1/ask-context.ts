// What `ask_user` given a list as `context` hands to a channel, and what each channel of the
// original does with it.
import { format } from "node:util";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { AskUserTool } from "../../../../src/agents/tools/ask-user.js";
import { CLIChannel } from "../../../../src/channels/cli/repl.js";
import { TelegramChannel } from "../../../../src/channels/telegram/bot.js";
import { createConfirmationBlocks } from "../../../../src/channels/slack/blocks.js";
import { EmbedBuilder } from "discord.js";

createLogger("error", "/dev/null");
pin({ now: 1_800_000_000_000, seed: 5 });
const rec = recorder("W12-NULL1-ask-context");

const contexts: [string, unknown][] = [
  ["two texts", ["first part", "second part"]],
  ["empty", []],
  ["one empty text", [""]],
  ["mixed", ["a", 1, null, true, -1.5, { b: 2, "c d": "e" }, ["f", ["g", ["h"]]]]],
  ["holes of nothing", [null, null]],
  ["seven short", ["a", "b", "c", "d", "e", "f", "g"]],
  ["quotes and breaks", ["it's", "line\nbreak"]],
  ["long", ["x".repeat(90), "y"]],
  ["many", Array.from({ length: 230 }, (_, i) => `n${i}`)],
];

const outcome = async (work: () => unknown) => {
  try {
    return { ok: await work() };
  } catch (error: any) {
    return { thrown: String(error.name), message: String(error.message) };
  }
};

for (const [label, context] of contexts) {
  let request: any;
  await new AskUserTool().execute({ question: "q", context }, {
    chatId: "1",
    channel: { requestConfirmation: async (r: any) => ((request = r), "Continue"), connect() {} },
  } as never);
  rec.case(`${label}: request`, "request", context, () => ({
    question: request.question,
    details: JSON.stringify(request.details),
  }));

  const printed: string[] = [];
  const cli = new CLIChannel() as any;
  cli.rl = { prompt() {} };
  cli.showConfirmationPrompt = () => cli.pendingConfirmation.finalize("Continue");
  cli.showUserPrompt = () => {};
  const log = console.log;
  console.log = (...parts: unknown[]) => printed.push(format(...parts));
  await cli.requestConfirmation(request);
  console.log = log;
  rec.case(`${label}: cli`, "cli", context, () => printed);

  const sent: string[] = [];
  const telegram = new TelegramChannel("123456:invented", {} as never) as any;
  telegram.bot.api.sendMessage = async (_chat: number, text: string) => {
    sent.push(text);
    throw new Error("stop here");
  };
  await telegram.requestConfirmation(request);
  rec.case(`${label}: telegram`, "telegram", context, () => sent);

  const slack = await outcome(() =>
    createConfirmationBlocks(request.question, request.details, "p", request.options));
  rec.case(`${label}: slack`, "slack", context, () => (slack.thrown ? slack : "blocks"));

  const discord = await outcome(() =>
    new EmbedBuilder().addFields({ name: "Details", value: request.details }).toJSON());
  rec.case(`${label}: discord`, "discord", context, () =>
    discord.thrown ? discord : JSON.stringify(discord.ok));
}
rec.write();
