// Preloaded into every recording: nothing may leave the machine while a case is recorded.
import { fence, inherit } from "./fence.mjs";

const refused = (what) => new Error(`sb-replay: no network while recording (${what})`);
fence(refused);
globalThis.fetch = () => {
  throw refused("fetch");
};
inherit(import.meta.url);
