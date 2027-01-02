// The long background run of `W8-AG2/turn.ts`, cancelled at every call past the 40th that fixture
// stops at, up to the first number the run never reaches. The fixture's name says which third:
// `turn-cancel-1.json` to `-3.json`, each recorded by a process of its own, because what a run is
// sent depends on how many ran before it in the same process.
import { basename } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { TOOLS, call, look, turns } from "../W8-AG2/world.js";

const rec = recorder("W12-NULL1-turn-cancel");

const job = {
  worker: true,
  messages: ["Add a tower to the game"],
  replies: [
    look,
    { text: "Writing.", calls: [call("w1", "file_write", { path: "Tower.cs", content: "class Tower {}" })] },
    { text: "**DONE** added." },
  ],
};

// A hung stream leaves nothing that would keep the process alive: the ceiling's timer does not.
setInterval(() => {}, 1000);

const part = basename(process.env.SB_REPLAY_OUT!).match(/-(\d)\./)![1];
const [from, to] = { "1": [41, 400], "2": [401, 700], "3": [701, 2000] }[part as "1" | "2" | "3"];

for (let k = from!; k <= to!; k++) {
  const input = { chat: `chat-cancel-${k}`, tools: TOOLS, ...job, cancelAt: k };
  const out: any = await turns(input);
  await rec.caseAsync(`a background run cancelled at call ${k}`, "turns", input, async () => out);
  if (!out.trace.some((step: any[]) => step[0] === "cancel")) break;
}
rec.write();
process.exit(0);
