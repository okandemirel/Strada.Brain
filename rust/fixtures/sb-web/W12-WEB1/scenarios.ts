// Text that is not well formed at the web channel's edge. Recorded by
// ../W10-WEB1/record.ts (its second argument), replayed by tests/w10_web1_scenarios.rs.
// All data is invented.

type Step = Record<string, any>;
const join = (name: string): Step[] => [{ open: name, until: name }, { send: name, json: { type: "session_init" }, until: name }];
const send = (name: string, json: unknown): Step => ({ send: name, json });
const call = (method: string, ...args: unknown[]): Step => ({ call: method, args });
const message = (name: string, text: unknown, extra: object = {}): Step => send(name, { type: "message", text, ...extra });
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJ";
const file = (name: unknown, mimeType: unknown, data: unknown) => ({ name, mimeType, data });
const LONG = "n".repeat(254) + "\u{1F600}.png";

export const scenarios = [
  {
    name: "attachment names in",
    steps: [
      ...join("a"),
      message("a", "one", { attachments: [file("a\ud800b.png", "image/png", PNG)] }),
      message("a", "two", { attachments: [file(LONG, "image/png", PNG)] }),
      message("a", "three", { attachments: [file("\udc00/x\\y:z.png", "image/png", PNG)] }),
      message("a", "four", { attachments: [file("r\ud800.png", "image/png", "!!!")] }),
      message("a", "five", { attachments: [file(["\ud800"], "image/png", "")] }),
    ],
  },
  {
    name: "attachment names out",
    steps: [
      ...join("a"),
      call("sendAttachment", "{{a.chatId}}", { type: "image", name: "s\ud800.png", mimeType: "image/png", dataText: "png bytes", size: 2048 }),
      call("sendAttachment", "{{a.chatId}}", { type: "file", name: "f\udc00.txt", dataText: "text" }),
      call("sendAttachment", "{{a.chatId}}", { type: "file", name: "none\ud83d" }),
      { http: "GET {{href}} HTTP/1.1" },
    ],
  },
  {
    name: "feedback message refs",
    setup: { feedback: true },
    steps: [
      ...join("a"),
      send("a", { type: "feedback", feedbackType: "thumbs_up", messageId: "m\ud800" }),
      send("a", { type: "feedback", feedbackType: "thumbs_down", messageId: "m".repeat(99) + "\u{1F600}" }),
    ],
  },
  {
    name: "refusals quote the text as written",
    setup: { resolver: {} },
    steps: [
      ...join("a"),
      ...join("b"),
      message("b", "/daemon stop\ud800"),
      message("b", "  /model   pin \udc00x  "),
      message("b", "/autonomous on \ud83d"),
      message("b", "/daemon \ud800 stop"),
      send("b", { type: "provider_switch", provider: " p\ud800\"q\udc00 " }),
      send("b", { type: "provider_switch", provider: "\ud800" }),
      { open: "c", until: "c" },
      message("c", "/daemon stop\ud800"),
      message("c", "/model pin \udc00"),
      message("a", "/daemon status\ud800"),
    ],
  },
];

// The steps whose sender is answered: each waits for that answer, however slow the machine.
const ANSWERED: Record<string, number[]> = {"attachment names in":[5,6],"refusals quote the text as written":[5,6,8,9,12]};
for (const scenario of scenarios) {
  for (const at of ANSWERED[scenario.name] ?? []) scenario.steps[at] = { ...scenario.steps[at], until: scenario.steps[at]!.send };
}
