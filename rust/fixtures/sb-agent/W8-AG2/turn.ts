// Whole turns of the orchestrator: handleMessage with a scripted provider, tools and channel.
// A case records what reaches the channel, what each provider call was sent, which tools ran,
// what memory was given and the session file.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { TOOLS, call, look, turns } from "./world.js";

const rec = recorder("W8-AG2-turn");

const scenarios: Array<[string, any]> = [
  ["plain answer", { messages: ["How many towers are there?"], replies: [{ text: "**DONE** three towers." }] }],
  ["read then answer", {
    messages: ["Look at the tower class"],
    replies: [
      { text: "Reading it.", calls: [call("c1", "file_read", { path: "Tower.cs" })] },
      { text: "**DONE** it is an empty class." },
    ],
  }],
  ["read, write, shell and batch", {
    messages: ["Add a tower to the game"],
    replies: [
      { text: "Plan.", calls: [call("r1", "file_read", { path: "Tower.cs" }), call("r2", "file_read", { path: "Wall.cs" })] },
      { text: "Writing.", calls: [call("w1", "file_write", { path: "Tower.cs", content: "class Tower { int hp; }" })] },
      { text: "Building.", calls: [call("s1", "shell_exec", { command: "dotnet build" })] },
      { text: "Batch.", calls: [call("b1", "batch_execute", { operations: [{ tool: "file_write", input: { path: "Wall.cs", content: "class Wall {}" } }] })] },
      { text: "**DONE** added and built." },
    ],
  }],
  ["a destructive command is reviewed and refused", {
    messages: ["Clean the folder"],
    replies: [
      look,
      { text: "Cleaning.", calls: [call("d1", "shell_exec", { command: "rm -rf /" })] },
      { text: '{"decision":"reject","reason":"too broad"}' },
      { text: "**DONE** I left it." },
    ],
  }],
  ["a write the user refuses", {
    requireConfirmation: true,
    confirm: "No",
    files: ["Tower.cs", "Wall.cs"],
    messages: ["Change the tower"],
    replies: [
      look,
      { text: "Writing.", calls: [call("w1", "file_delete", { path: "Tower.cs" })] },
      { text: "**DONE** nothing changed." },
    ],
  }],
  ["a write the user allows", {
    requireConfirmation: true,
    confirm: "Yes",
    files: ["Tower.cs", "Wall.cs"],
    messages: ["Change the tower"],
    replies: [
      look,
      { text: "Writing.", calls: [call("w1", "file_delete", { path: "Tower.cs" })] },
      { text: "**DONE** changed." },
    ],
  }],
  ["a plan asked for is shown first", {
    messages: ["Show me your plan before you add a tower"],
    replies: [{ text: "1. read the class\n2. add the tower\n3. build" }],
  }],
  ["a plan is shown and approved", {
    confirm: "Approve",
    messages: ["Add a tower"],
    replies: [
      look,
      { text: "", calls: [call("p1", "show_plan", { summary: "Add a tower", steps: ["edit the class", "build"] })] },
      { text: "**DONE** added." },
    ],
  }],
  ["a question is asked", {
    confirm: "Stone",
    messages: ["Add a wall"],
    replies: [
      look,
      { text: "", calls: [call("q1", "ask_user", { question: "Which material?", options: ["Stone", "Wood"], context: "the wall" })] },
      { text: "**DONE** a stone wall." },
    ],
  }],
  ["a plan in self-managed mode is reviewed", {
    messages: ["Add a tower"],
    replies: [
      look,
      { text: "", calls: [call("p1", "show_plan", { summary: "Add a tower", steps: ["edit the class"] }), call("q1", "ask_user", { question: "Proceed?" })] },
      { text: "**DONE** added." },
    ],
  }],
  ["a switch of provider mid turn", {
    messages: ["Add a tower"],
    replies: [
      { text: "", calls: [call("x1", "file_read", { path: "Tower.cs" }), call("x2", "no_such_tool", {})] },
      { throws: "socket hang up" },
      { text: "**DONE** read." },
    ],
  }],
  ["the provider refuses", {
    messages: ["Add a tower"],
    replies: [{ throws: "400 content policy violation" }],
  }],
  ["two messages in one chat", {
    messages: ["How many towers?", "And walls?"],
    replies: [{ text: "**DONE** three." }, { text: "**DONE** three." }, { text: "**DONE** three." }, { text: "**DONE** two." }],
  }],
];

// A chat of its own per case: the log ring is the process's, and the verifier reads it by chat.
const job = {
  worker: true,
  messages: ["Add a tower to the game"],
  replies: [
    look,
    { text: "Writing.", calls: [call("w1", "file_write", { path: "Tower.cs", content: "class Tower {}" })] },
    { text: "**DONE** added." },
  ],
};
scenarios.push(["a background run", job]);
for (let k = 1; k <= 40; k++) scenarios.push([`a background run cancelled at call ${k}`, { ...job, cancelAt: k }]);

// A turn short enough for every call of it to be a cancel point, the last ones past its end.
const short = { ...job, messages: ["How many towers are there?"], replies: [look, { text: "**DONE** one tower class." }] };
scenarios.push(["a short background run", short]);
for (let k = 1; k <= 21; k++) scenarios.push([`a short background run cancelled at call ${k}`, { ...short, cancelAt: k }]);

const stream = (world: object) => ({ streaming: true, messages: ["Look at the tower class"], ...world });
scenarios.push(
  ["a stream answers", stream({ replies: [{ text: "**DONE** three towers." }] })],
  ["an empty streamed answer", stream({ replies: [{}, { text: "**DONE** three towers." }] })],
  ["a failing stream falls back", stream({ replies: [{ throws: "socket hang up" }, { text: "**DONE** three towers." }] })],
  ["a refused stream is not retried", stream({ replies: [{ throws: "429 rate limit" }, { text: "**DONE** unused." }] })],
  ["a hung stream ends", stream({ replies: [{ hang: true }, { text: "**DONE** three towers." }] })],
  ["a hard timeout with a short session falls back", stream({
    compact: true,
    tools: [{ name: "file_read", content: "class Tower {}\n".repeat(6000) }],
    replies: [
      { text: "", calls: [call("r1", "file_read", { path: "Tower.cs" })] },
      { text: "", calls: [call("r2", "file_read", { path: "Wall.cs" })] },
      { text: "", calls: [call("r3", "file_read", { path: "Gate.cs" })] },
      { throws: "stream hard-timeout after 600000ms with no output" },
      { text: "**DONE** read all three." },
    ],
  })],
);

scenarios.push(
  ["rows of a turn that used tools", { records: true, messages: ["Look at the tower class"], replies: [look, { text: "**DONE** it is an empty class." }] }],
  ["rows of a plain answer", { records: true, messages: ["How many towers are there?"], replies: [{ text: "**DONE** three." }] }],
  ["rows of a background run", { ...job, records: true }],
);

const reads = [
  { name: "slow_read", readOnly: true, after: "fast_read" },
  { name: "fast_read", readOnly: true },
  { name: "bad_read", readOnly: true, throws: "disk gone" },
];
scenarios.push(
  ["parallel reads finish out of order", { tools: reads, messages: ["Look around"], replies: [
    { text: "", calls: [call("s1", "slow_read"), call("f1", "fast_read")] }, { text: "**DONE** looked." }] }],
  ["one parallel read fails while another waits", { tools: reads, messages: ["Look around"], replies: [
    { text: "", calls: [call("s1", "slow_read"), call("b1", "bad_read"), call("f1", "fast_read")] }, { text: "**DONE** looked." }] }],
  ["a plan the user asked for is approved", { requireConfirmation: true, confirm: "Approve", messages: ["Show me your plan before you add a tower"], replies: [
    look, { text: "", calls: [call("p1", "show_plan", { summary: "Add a tower", steps: ["edit the class", "build"] })] }, { text: "**DONE** added." }] }],
  ["a plan the user asked for is rejected", { requireConfirmation: true, confirm: "Reject", messages: ["Show me your plan before you add a tower"], replies: [
    look, { text: "", calls: [call("p1", "show_plan", { summary: "Add a tower", steps: ["edit the class", "build"] })] }, { text: "**DONE** nothing." }] }],
  ["a background run shows a plan and asks", { ...job, replies: [
    look, { text: "", calls: [call("p1", "show_plan", { summary: "Add", steps: ["edit"] }), call("q1", "ask_user", { question: "Proceed?", options: ["Yes", "No"] })] }, { text: "**DONE** added." }] }],
  ["a delete the chat cannot be asked about", { requireConfirmation: true, confirm: "Yes", cannotConfirm: true, files: ["Tower.cs"], messages: ["Change the tower"], replies: [
    look, { text: "", calls: [call("w1", "file_delete", { path: "Tower.cs" })] }, { text: "**DONE** nothing changed." }] }],
  ["two messages sent together", { concurrent: true, messages: ["How many towers?", "And walls?"], replies: [
    { text: "**DONE** three." }, { text: "**DONE** three." }] }],
);

// A hung stream leaves nothing that would keep the process alive: the ceiling's timer does not.
setInterval(() => {}, 1000);

for (const [i, [name, world]] of scenarios.entries()) {
  const input = { chat: `chat-${i + 1}`, tools: TOOLS, ...world };
  await rec.caseAsync(name, "turns", input, () => turns(input));
}
rec.write();
process.exit(0);
