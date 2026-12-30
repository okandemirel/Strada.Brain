// Preloaded into a recorded command: only the fake dashboard on this machine can be reached,
// and the skill registry answers what the case says (`SB_REGISTRY`).
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

const port = Number(process.env["SB_PORT"] ?? 0);
fence(
  (what) => new Error(`sb-replay: no network while recording (${what})`),
  // 1999 is where nothing listens: the refusal there is the system's.
  (to) => ["127.0.0.1", "localhost"].includes(to.host) && [port, 1999].includes(Number(to.port)),
);
globalThis.fetch = async () => {
  const answer = process.env["SB_REGISTRY"];
  if (answer === undefined) throw new TypeError("fetch failed");
  const { status, statusText, body } = JSON.parse(answer);
  return new Response(body, { status, statusText });
};
