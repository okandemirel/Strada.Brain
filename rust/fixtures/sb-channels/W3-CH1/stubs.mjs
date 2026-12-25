// Puts stand-ins in place of the original's logger and media download while it is recorded.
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

registerHooks({
  resolve(specifier, context, next) {
    const found = next(specifier, context);
    if (found.url.endsWith("/src/utils/logger.ts")) return { url: logger, shortCircuit: true };
    if (found.url.endsWith("/src/utils/media-processor.ts")) return { url: media(found.url), shortCircuit: true };
    return found;
  },
});
