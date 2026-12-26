// Puts stand-ins in place of the original's logger, media download and Bolt while it is recorded.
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
  export const downloadMedia = (url, options) => globalThis.__download(url, options);
`);
const bolt = data(`
  export class App { constructor(options) { return globalThis.__app(options); } }
`);

registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "@slack/bolt") return { url: bolt, shortCircuit: true };
    const found = next(specifier, context);
    if (found.url.endsWith("/src/utils/logger.ts")) return { url: logger, shortCircuit: true };
    if (found.url.endsWith("/src/utils/media-processor.ts")) return { url: media(found.url), shortCircuit: true };
    return found;
  },
});
