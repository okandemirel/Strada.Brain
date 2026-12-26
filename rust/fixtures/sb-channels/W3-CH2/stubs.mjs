// Puts stand-ins in place of discord.js's client and REST, of the logger and of the media
// download while the original is recorded. The builders and the option resolver stay the real ones.
import { registerHooks } from "node:module";

const data = (source) => "data:text/javascript," + encodeURIComponent(source);
const logger = data(`
  const at = (level) => (message, meta) => globalThis.__log(level, message, meta);
  const one = { info: at("info"), warn: at("warn"), error: at("error"), debug: at("debug") };
  export const getLogger = () => one;
  export const getLoggerSafe = () => one;
`);
const media = (real) => data(`
  export * from ${JSON.stringify(real + "?real")};
  export const downloadMedia = (url) => globalThis.__download(url);
`);
const discord = (real) => data(`
  export * from ${JSON.stringify(real + "?real")};
  import * as all from ${JSON.stringify(real + "?real")};
  const d = all.default ?? all;
  export const Client = function (options) { return globalThis.__client(options); };
  export const REST = function (options) { return globalThis.__rest(options); };
  export const { GatewayIntentBits, Partials, Events, EmbedBuilder, ButtonBuilder, ButtonStyle,
    ActionRowBuilder, ThreadChannel, TextChannel, Message, Routes, SlashCommandBuilder,
    PermissionFlagsBits, CommandInteractionOptionResolver } = d;
`);

registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "discord.js" && context.parentURL?.endsWith("/src/channels/discord/bot.ts")) {
      return { url: discord(next(specifier, context).url), shortCircuit: true };
    }
    const found = next(specifier, context);
    if (found.url.endsWith("/src/utils/logger.ts")) return { url: logger, shortCircuit: true };
    if (found.url.endsWith("/src/utils/media-processor.ts")) return { url: media(found.url), shortCircuit: true };
    return found;
  },
});
