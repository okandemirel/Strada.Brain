// Preloaded into the scripts under record: they reach the loopback stub and nothing else.
import { fence } from "../../../../crates/sb-replay/node/fence.mjs";

fence(
  (what) => new Error(`W11-DEV1: no network while recording (${what})`),
  (to) => to.host === "127.0.0.1",
);
globalThis.process.env.W11_DEV1_FENCED = "1";
