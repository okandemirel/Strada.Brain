// More text that is not well formed at the web channel's edge, of the kinds `scenarios.ts` has.
// Recorded by ../W10-WEB1/record.ts (its second argument). All data is invented.

type Step = Record<string, any>;
const join = (name: string): Step[] => [{ open: name, until: name }, { send: name, json: { type: "session_init" }, until: name }];
const send = (name: string, json: unknown): Step => ({ send: name, json });
const call = (method: string, ...args: unknown[]): Step => ({ call: method, args });
const message = (name: string, text: unknown, extra: object = {}): Step => send(name, { type: "message", text, ...extra });
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJ";
const file = (name: unknown, mimeType: unknown, data: unknown) => ({ name, mimeType, data });

export const scenarios = [
  {
    name: "more attachment names in",
    steps: [
      ...join("a"),
      message("a", "one", { attachments: [file("", "image/png", PNG), file("\ud83d", "image/png", PNG), file("\u{1F600}|\ud83d?.png", "image/png", PNG)] }),
      message("a", "two", { attachments: [file(`${"\u{1F600}".repeat(127)}\u{1F601}.png`, "image/png", PNG), file(5, "image/png", PNG)] }),
      message("a", "three", { attachments: [file("x\ud800.exe", "application/x-msdownload", PNG)] }),
      message("a", "/model \ud800", { attachments: [file("n\udc00.png", "image/png", PNG)] }),
    ],
  },
  {
    name: "more attachment names out",
    steps: [
      ...join("a"),
      call("sendAttachment", "{{a.chatId}}", { type: "video", name: "v](\ud800).mp4", mimeType: "video/mp4", dataText: "x", size: 0 }),
      call("sendAttachment", "{{a.chatId}}", { type: "image", name: "\udc00", dataText: "x" }),
      call("sendAttachment", "{{a.chatId}}", { type: "image", name: "", url: "https://example.invalid/\ud800" }),
      call("sendAttachment", "nobody", { type: "file", name: "\ud800", dataText: "x" }),
    ],
  },
  {
    name: "more feedback message refs",
    setup: { feedback: true },
    steps: [
      ...join("a"),
      send("a", { type: "feedback", feedbackType: "thumbs_up", messageId: `${"\ud800".repeat(100)}x` }),
      send("a", { type: "feedback", feedbackType: ["thumbs_up"], messageId: " \udc00\ud800 " }),
      send("a", { type: "feedback", feedbackType: "thumbs_up", messageId: ["\ud800"] }),
      send("a", { type: "feedback", feedbackType: "thumbs_up\ud800", messageId: "m" }),
      send("a", { type: "feedback\ud800", feedbackType: "thumbs_up", messageId: "m" }),
    ],
  },
  {
    name: "more refusals quote the text as written",
    setup: { resolver: { mine: "b.chatId", theirs: "a.chatId", broken: "throw" } },
    steps: [
      ...join("a"),
      ...join("b"),
      message("b", "/model \"\ud800\" \"q\""),
      message("b", "/model \ufffd\ud800 \ufffd"),
      message("b", "/MODEL\u3000pin\n\udc00\u{1F600}\ud83d"),
      message("b", "/bütçe set \ud800"),
      message("b", "/cancel theirs \ud800"),
      message("b", "/goal cancel broken x\udc00"),
      message("b", "/goal cancel unknown \ud83d"),
      message("b", "/cancel mine \ud800"),
      message("b", "/cancel \ud800"),
      message("b", "durumu ne \ud800 x"),
      message("b", "iptal et task_9 \ud800"),
      send("b", { type: "provider_switch", provider: ["p\ud800", null, ["\udc00"]] }),
      send("b", { type: "provider_switch", provider: 5 }),
      { send: "b", text: `{"type":"provider_switch","provider":${"[".repeat(4000)}5${"]".repeat(4000)}}` },
      send("b", { type: "provider_switch", provider: { toString: 1 } }),
      send("b", { type: "provider_switch", provider: "\ufffd \ud800\u3000" }),
      send("a", { type: "provider_switch", provider: "on\ud800e", model: "\udc00m" }),
      message("a", "/model pin \ud800"),
      { open: "c", until: "c" },
      message("c", "/goal cancel theirs \ud800"),
      message("c", "/cancel \ud800 x"),
      message("c", "/model \"\ud800\""),
      message("c", "durumu ne \ud800 x"),
      message("c", "task status\ud800  y\udc00"),
      message("c", "ne durumdasin \ud83d"),
      message("c", "cancel task task_9 please"),
      send("c", { type: "provider_switch", provider: "\ud800" }),
    ],
  },
];

// The steps whose sender is answered: each waits for that answer, however slow the machine.
const ANSWERED: Record<string, number[]> = {"more attachment names in":[4],"more refusals quote the text as written":[4,5,6,7,8,9,10,15,16,17,19,23,24,25,26,27,28,29,30]};
for (const scenario of scenarios) {
  for (const at of ANSWERED[scenario.name] ?? []) scenario.steps[at] = { ...scenario.steps[at], until: scenario.steps[at]!.send };
}
