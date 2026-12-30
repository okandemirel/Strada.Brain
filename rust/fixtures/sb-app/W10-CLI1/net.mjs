// Preloaded into a recorded command: only the fake dashboard on this machine can be reached,
// and the skill registry answers what the case says (`SB_REGISTRY`).
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

const port = Number(process.env["SB_PORT"] ?? 0);
fence(
  (what) => new Error(`sb-replay: no network while recording (${what})`),
  (to) => ["127.0.0.1", "localhost"].includes(to.host) && Number(to.port) === port,
);
globalThis.fetch = async () => {
  const answer = process.env["SB_REGISTRY"];
  if (answer === undefined) throw new TypeError("fetch failed");
  const { status, statusText, body } = JSON.parse(answer);
  return new Response(body, { status, statusText });
};
