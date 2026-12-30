// The scripts `record.ts` runs: fixed ones, and ones drawn from a seed.
type Step = Record<string, unknown>;
export type Script = [name: string, op: string, input: Step];

const user = (content: unknown) => ({ role: "user", content });
const call = (id: string, name: string, input: Step = {}) => ({ id, name, input });
const result = (tool_use_id: string, content: string, is_error?: boolean) => ({ type: "tool_result", tool_use_id, content, ...(is_error === undefined ? {} : { is_error }) });
const TOOL = { name: "file_read", description: "reads", input_schema: { type: "object", properties: {} } };
const chat = (system: string, messages: unknown[] = [user("hi")], tools: unknown[] = []) => ({ do: "chat", system, messages, tools });
const stream = (system: string, messages: unknown[] = [user("hi")], tools: unknown[] = []) => ({ do: "stream", system, messages, tools });
const provider = (name: string, steps: Step[], config?: Step): Script => [name, "provider", { ...(config === undefined ? {} : { config }), steps }];
const channel = (name: string, config: Step, steps: Step[], preset = "custom", randoms: number[] = [0.123456789, 0.5, 0, 0.999999999999, 1e-9, 0.25]): Script =>
  [name, "channel", { preset, config, steps, randoms }];
const custom = (more: Step = {}) => ({ channelType: "web", name: "w", ...more });

export const fixed: Script[] = [
  provider("runs out of the queue and repeats the default", [
    { do: "queue", response: { text: "one" } },
    { do: "queueMany", responses: [{ toolCalls: [call("t1", "file_read", { path: "a" })], stopReason: "tool_use" }, { text: "three", usage: { inputTokens: 1, outputTokens: 2, totalTokens: 3 } }] },
    chat("a"), chat("b", [user("x")], [TOOL]), chat("c"), chat("d"),
    { do: "setDefault", response: { text: "after" } },
    chat("e"), { do: "dump" },
  ]),
  provider("configured name, no streaming, default response", [chat("s"), { do: "dump" }], { name: "p", streaming: false, defaultResponse: { text: "d", stopReason: "max_tokens" } }),
  provider("handlers answer in order, keep their place and throw", [
    { do: "handler", name: "first", when: "one", reply: { text: "from first", toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } } },
    { do: "handler", name: "second", when: "", reply: { text: "from second", toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 2, outputTokens: 2, totalTokens: 4 } } },
    chat("one"), chat("two"),
    { do: "handler", name: "first", when: "two", throw: "scripted failure" },
    chat("two"), chat("one"), stream("two"), stream("three"), { do: "dump" },
  ]),
  provider("streams chunks word by word", [
    { do: "queue", response: { text: "a  b c " } }, stream("s"),
    { do: "queue", response: { text: "" } }, stream("s"),
    { do: "queue", response: { text: " \ud83d\ude00 z\ud800" } }, stream("s"),
    stream("s"), { do: "dump" },
  ]),
  provider("a spy that rejects fails the call after it was recorded", [
    { do: "queueMany", responses: [{ text: "x" }, { text: "y" }, { text: "z w" }] },
    { do: "rejectSpy", spy: "chat", message: "once only", once: true },
    chat("a"), chat("b"),
    { do: "rejectSpy", spy: "stream", message: "always", once: false },
    stream("c"), stream("d"), { do: "dump" },
  ]),
  provider("calls side by side", [
    { do: "queueMany", responses: [{ text: "a b c" }, { text: "d" }, { text: "e f" }, { text: "g" }] },
    { do: "together", calls: [stream("1"), chat("2"), stream("3"), chat("4")] }, { do: "dump" },
  ]),
  provider("tool call flow", [
    { do: "toolFlow", toolCalls: [call("t1", "file_read", { path: "A.cs" })], final: "done" },
    { do: "toolFlow", toolCalls: [call("t2", "code_search")], final: "done2", intermediate: "" },
    chat("1"), chat("2", [user([result("t1", "contents")])]), chat("3"), chat("4"), chat("5", [user([result("t2", "no", true), result("zz", "stray"), result("t1", "again")])]), chat("6"),
    { do: "queries", names: ["file_read", "code_search", "dotnet_build", "<unrequested>"] }, { do: "dump" },
  ]),
  provider("recovery and multi tool flows, a reused id, nothing called", [
    { do: "queries", names: ["x"] },
    { do: "recovery", first: call("a", "build"), second: call("a", "fix"), final: "ok" },
    { do: "multi", sequences: [{ toolCalls: [call("b", "read"), call("c", "read")], responseText: "r" }], final: "f" },
    chat("1"), chat("2"), chat("3"), chat("4", [user([result("a", "first", false)]), { role: "assistant", content: "" }, user("plain")]),
    chat("5", [user([result("b", "B"), { type: "text", text: "t" }, result("c", "C", true)])]), chat("6"),
    { do: "queries", names: ["build", "fix", "read"] },
    { do: "clear" }, { do: "queries", names: ["build"] }, chat("7"), { do: "dump" },
  ]),

  channel("sends, captures and queries", custom(), [
    { do: "sendText", chatId: "a", text: "hello world" }, { do: "sendText", chatId: "b", text: "bye" },
    { do: "sendMarkdown", chatId: "a", text: "**hello**" }, { do: "sendMarkdown", chatId: "a", text: "" },
    { do: "queries", chatId: "a", text: "hello" }, { do: "queries", chatId: "b", text: "" }, { do: "queries", chatId: "", text: "bye" },
    { do: "typing", chatId: "a" }, { do: "attachment", chatId: "a", attachment: { type: "file", name: "f.txt", size: 3 } },
    { do: "dump" }, { do: "clear" }, { do: "dump" },
  ]),
  channel("plays incoming messages", custom(), [
    { do: "incoming", chatId: "c", text: "early" },
    { do: "onMessage" },
    { do: "incoming", chatId: "c", text: "one" },
    { do: "incoming", chatId: "c", text: "two", userId: "", attachments: [{ type: "image", name: "p" }], replyTo: "m1" },
    { do: "onMessage", throw: "handler failed" },
    { do: "incoming", chatId: "c", text: "three" },
    { do: "healthy" }, { do: "disconnect" }, { do: "healthy" }, { do: "incoming", chatId: "c", text: "late" }, { do: "connect" }, { do: "healthy" },
  ]),
  channel("confirmations", custom({ autoConfirm: false }), [
    { do: "assertConfirmation" },
    { do: "confirm", request: { chatId: "c1", question: "Delete the file?", options: ["Yes", "No"] } },
    { do: "confirm", request: { chatId: "c2", question: "Run it?", options: [], details: "d" } },
    { do: "assertConfirmation" }, { do: "assertConfirmation", question: "Delete" }, { do: "assertConfirmation", question: "" , chatId: "" },
    { do: "assertConfirmation", question: "absent" }, { do: "assertConfirmation", chatId: "c2" }, { do: "assertConfirmation", question: "Run", chatId: "c9" },
    { do: "rejectSpy", spy: "confirm", message: "user left", once: true },
    { do: "confirm", request: { chatId: "c3", question: "q", options: ["a"] } }, { do: "confirm", request: { chatId: "c3", question: "q", options: ["a"] } },
    { do: "dump" },
  ]),
  channel("streams", custom({ supportsStreaming: true }), [
    { do: "startStream", chatId: "a" }, { do: "startStream", chatId: "b" }, { do: "startStream", chatId: "c" }, { do: "startStream", chatId: "d" }, { do: "startStream", chatId: "e" },
    { do: "updateStream", chatId: "a", stream: 0, text: "he" }, { do: "updateStream", chatId: "a", stream: 0, text: "hello" },
    { do: "updateStream", chatId: "zz", stream: 9, text: "lost" }, { do: "finalizeStream", chatId: "a", stream: 0, text: "hello!" },
    { do: "finalizeStream", chatId: "zz", stream: 9, text: "lost" }, { do: "updateStream", chatId: "b", stream: 1, text: "" }, { do: "dump" },
  ]),
  channel("a channel with no capabilities", custom({ supportsStreaming: false, supportsRichMessaging: false, supportsInteractivity: false }), [
    { do: "startStream", chatId: "a" }, { do: "typing", chatId: "a" }, { do: "attachment", chatId: "a", attachment: { type: "file", name: "f" } },
    { do: "confirm", request: { chatId: "c", question: "q", options: [] } }, { do: "sendText", chatId: "a", text: "t" }, { do: "dump" },
  ]),
  channel("the telegram preset", {}, [{ do: "startStream", chatId: "a" }, { do: "dump" }], "telegram"),
  channel("the discord preset with overrides", { name: "n", supportsStreaming: false, autoConfirm: false }, [{ do: "confirm", request: { chatId: "c", question: "q", options: [] } }, { do: "dump" }], "discord"),
  channel("rejecting spies and calls side by side", custom(), [
    { do: "rejectSpy", spy: "sendText", message: "send failed", once: false },
    { do: "rejectSpy", spy: "typing", message: "typing failed", once: true },
    { do: "together", calls: [{ do: "sendText", chatId: "a", text: "1" }, { do: "sendMarkdown", chatId: "a", text: "2" }, { do: "sendText", chatId: "a", text: "3" }] },
    { do: "typing", chatId: "a" }, { do: "typing", chatId: "a" }, { do: "dump" },
  ]),

  ["ledger: campaign calls are booked and counted", "ledger", {
    providers: [{ name: "claude", replies: [{ text: "a", usage: [1000, 200] }, { text: "b", usage: [50, 7] }], streaming: false }],
    steps: [
      { do: "chat", purpose: "plan", ownerless: "chat" },
      { do: "expect", expected: { purpose: "plan", provider: "claude", calls: [{ inputTokens: 1000, outputTokens: 200 }] } },
      { do: "text", purpose: "plan", ownerless: "chat" },
      { do: "expect", expected: { purpose: "plan", provider: "claude", calls: [{ inputTokens: 1000, outputTokens: 200 }, { inputTokens: 50, outputTokens: 7 }] } },
      { do: "expect", expected: { purpose: "other", provider: "claude", calls: [{ inputTokens: 1000, outputTokens: 200 }, { inputTokens: 50, outputTokens: 7 }] } },
      { do: "expect", expected: { purpose: "plan", provider: "claude", calls: [] } },
    ],
  }],
  ["ledger: a run's calls, a streaming provider, throws and missing usage", "ledger", {
    providers: [
      { name: "openai", replies: [{ text: "s1", usage: [10, 2] }, { text: "s2" }, { throw: "down" }, { text: "s3", usage: [0, 0] }], streaming: true },
      { name: "kimi", replies: [] as unknown[], streaming: false },
    ],
    steps: [
      { do: "text", purpose: "run" }, { do: "text", purpose: "run" }, { do: "text", purpose: "run" }, { do: "text", purpose: "own", ownerless: "daemon" }, { do: "text", purpose: "own", ownerless: "agent" },
      { do: "chat", purpose: "x", ownerless: "chat" }, { do: "direct" }, { do: "directStream" },
      { do: "chat", provider: 1, purpose: "empty", ownerless: "chat" }, { do: "direct", provider: 1 },
      { do: "uninstall" }, { do: "text", purpose: "after" },
    ],
  }],
  ["helpers: vector store", "helpers", { steps: [
    { do: "semantic" }, { do: "search", k: 3 }, { do: "add", payload: { a: 1 } }, { do: "add", payload: "two" }, { do: "add", payload: null }, { do: "add", payload: [4] },
    { do: "search", k: 2 }, { do: "search", k: -1 }, { do: "search", k: -9 }, { do: "search", k: 1.7 }, { do: "search", k: "NaN" }, { do: "search", k: 99 },
    { do: "remove", id: 2 }, { do: "remove", id: 42 }, { do: "search", k: 99 }, { do: "clear" }, { do: "add", payload: 0 }, { do: "search", k: 99 },
  ] }],
  ["helpers: placeholder store", "helpers", { semantic: false, steps: [{ do: "semantic" }] }],
  ["helpers: samples", "helpers", { steps: [
    { do: "embed", texts: ["a", "b"] }, { do: "embed", texts: [] }, { do: "vault" }, { do: "identity" }, { do: "goalTree", task: "build it" },
    { do: "tool", name: "grep" }, { do: "tool", name: "x", result: { content: "c", isError: true } }, { do: "context" },
    { do: "provider" }, { do: "provider", response: { text: "t", stopReason: "max_tokens", toolCalls: [call("1", "n")] } }, { do: "channel" },
  ] }],

  ["probe: every step passes", "probe", { replies: {}, requests: [
    { messages: [{ role: "user", content: "Say ready." }] },
    { messages: [{ role: "user", content: "use it" }], tools: [TOOL] },
    { messages: [{ role: "user", content: "x" }, { role: "tool", content: "ok" }], tools: [TOOL] },
    { messages: [{ role: "user", content: "Answer with a JSON object." }] },
    { messages: [{ role: "user", content: [{ type: "text", text: "Write a C# static class" }] }] },
    { messages: [], tools: [] },
    { messages: [{ role: "user" }] },
  ] }],
  ["probe: overrides", "probe", { replies: {
    answers: { status: 429, error: "slow down" }, tool: { toolArguments: null, finish: "length" }, closing: { status: 500 },
    structured: { status: 200, text: "" }, csharp: { toolArguments: "raw" },
  }, requests: [
    { messages: [{ role: "user", content: "a" }] }, { messages: [], tools: {} }, { messages: [{ role: "tool" }] },
    { messages: [{ role: "u", content: "JSON object" }] }, { messages: [{ role: "u", content: "C# static class" }] },
  ] }],
  ["probe: bad requests", "probe", { replies: { answers: { status: 700 } }, requests: [
    null, "not json", "null", "5", "{}", { messages: 3 }, { messages: null }, { messages: [null] }, { messages: [{ role: "user", content: "x" }] },
  ] }],

  ["http: response", "http", { steps: [
    { do: "state" }, { do: "json" }, { do: "writeHead", status: 200, headers: { "a": "1", "b": "2" } }, { do: "writeHead", status: 404 },
    { do: "writeHead", status: 201, headers: { "a": "3" } }, { do: "end", data: "{\"x\":[1,\"y\"]}" }, { do: "json" }, { do: "end", data: "" }, { do: "end" },
    { do: "state" }, { do: "end", data: "oops" }, { do: "json" }, { do: "state" },
  ] }],
  ["http: requests", "http", { steps: [
    { do: "req", kind: "mock", body: "{\"a\":\"ğ\"}" }, { do: "req", kind: "mock", body: "" }, { do: "req", kind: "mock" },
    { do: "req", kind: "chunked", chunks: [[1, 2], [], [3]] }, { do: "req", kind: "chunked", chunks: [] },
    { do: "stream", body: "çé" }, { do: "stream", body: "", address: "10.0.0.7" },
  ] }],
  ["http: waiting", "http", { steps: [{ do: "wait" }, { do: "wait", after: 3 }] }],
  ["http: waiting too short", "http", { steps: [{ do: "wait", after: 80 }] }],
  ["http: split", "http", { steps: [
    { do: "split", text: "Çalışma → 漢字 🎮", characters: ["ş", "漢", "🎮"] }, { do: "split", text: "kişilik ş", characters: ["ş", "ş"] },
    { do: "split", text: "abc", characters: ["a"] }, { do: "split", text: "abc", characters: ["ş"] }, { do: "split", text: "ş", characters: [""] },
    { do: "split", text: "日本", characters: ["本", "日"] }, { do: "split", text: "plain", characters: [] }, { do: "split", text: "xx→", characters: ["x→"] },
  ] }],

  ...[
    ["<test-run id=\"2\" result=\"Passed\" total=\"3\" passed=\"3\" failed=\"0\">", "plain"],
    ["<?xml version=\"1.0\"?>\n<test-run\n result=\"Failed(Child)\" total=\" 12abc\" passed=\"-0\" failed=\"x\">", "odd numbers"],
    ["<test-suite result=\"Passed\"/>", "no run element"], ["<test-runner total=\"1\">", "another element"],
    ["<test-run>", "bare"], ["<test-run-x total=\"4\">", "a hyphen is a boundary"], ["<test-run a-total=\"7\" total=\"8\">", "first boundary wins"],
    ["<test-run totalx=\"9\" result=\"\">", "another attribute"], ["<test-run total=\"1e3\" passed=\"99999999999999999999\">", "large"], ["", "empty"],
  ].map(([xml, name]): Script => [`nunit: ${name}`, "pure", { fn: "nunit", xml }]),
  ["fakeKey joins", "pure", { fn: "fakeKey", prefix: "ab-", body: " cd\n" }],
  ["missing local fixture", "pure", { fn: "missingLocalFixture", name: "run.json", what: "a private run" }],
  ["permission denied", "pure", { fn: "permissionDenied", syscall: "open", target: "/a b/c" }],
  ...[["/a", "/a"], ["/a/b", "/a"], ["/ab", "/a"], ["/a", "/a/"], ["/a/b", "/a/"], ["/x", "/"], ["", ""], ["/a", ""]]
    .map(([candidate, root]): Script => [`under ${candidate} ${root}`, "pure", { fn: "isAtOrUnder", candidate, root }]),
  ["probe constants", "pure", { fn: "probeConstants" }],
];

/** Random provider and channel scripts. */
export function drawn(next: () => number): Script[] {
  const int = (n: number): number => Math.floor(next() * n);
  const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
  const many = <T>(n: number, make: () => T): T[] => Array.from({ length: n }, make);
  const words = () => many(int(4), () => pick(["a", "b", "", "ğ", "🎮", "Plan:"])).join(" ");
  const ids = ["i", "j", "k"];
  const names = ["read", "write"];
  const chatId = () => pick(["a", "b", ""]);
  const scripts: Script[] = [];
  for (let n = 0; n < 40; n++) {
    const message = () => pick([
      () => user(words()),
      () => user(many(int(3), () => result(pick(ids), words(), pick([true, false, undefined])))),
      () => ({ role: "assistant", content: words() }),
    ])();
    const turn = () => ({ system: pick(["", "one", "two"]), messages: many(int(3), message), tools: [] });
    const step = (): Step => pick<() => Step>([
      () => ({ do: "queue", response: pick([{ text: words() }, { toolCalls: many(int(3), () => call(pick(ids), pick(names))), stopReason: "tool_use" }, {}]) }),
      () => ({ do: "setDefault", response: { text: words() } }),
      () => ({ do: "handler", name: pick(["h", "g"]), when: pick(["one", "two", "never"]), ...(next() < 0.3 ? { throw: "no" } : { reply: { text: words(), toolCalls: [], stopReason: "end_turn", usage: { inputTokens: int(9), outputTokens: 1, totalTokens: 9 } } }) }),
      () => ({ do: "rejectSpy", spy: pick(["chat", "stream"]), message: "boom", once: next() < 0.7 }),
      () => ({ do: "chat", ...turn() }), () => ({ do: "chat", ...turn() }),
      () => ({ do: "stream", ...turn() }),
      () => ({ do: "together", calls: many(2 + int(3), () => ({ do: pick(["chat", "stream"]), ...turn() })) }),
      () => ({ do: "queries", names: [pick(names)] }),
      () => ({ do: "clear" }),
    ])();
    scripts.push(provider(`drawn provider ${n}`, [...many(3 + int(10), step), { do: "dump" }]));
  }
  for (let n = 0; n < 40; n++) {
    const spy = () => pick(["sendText", "sendMarkdown", "typing", "attachment", "confirm", "startStream", "updateStream", "finalizeStream"]);
    const step = (): Step => pick<() => Step>([
      () => ({ do: "onMessage", ...(next() < 0.3 ? { throw: "bad" } : {}) }),
      () => ({ do: "incoming", chatId: chatId(), text: words() }),
      () => ({ do: pick(["connect", "disconnect", "healthy", "clear"]) }),
      () => ({ do: pick(["sendText", "sendMarkdown"]), chatId: chatId(), text: words() }),
      () => ({ do: "typing", chatId: chatId() }),
      () => ({ do: "attachment", chatId: chatId(), attachment: { type: pick(["file", "audio"]), name: words() } }),
      () => ({ do: "confirm", request: { chatId: chatId(), question: words(), options: many(int(3), words) } }),
      () => ({ do: "startStream", chatId: chatId() }),
      () => ({ do: pick(["updateStream", "finalizeStream"]), chatId: chatId(), stream: int(3), text: words() }),
      () => ({ do: "rejectSpy", spy: spy(), message: "boom", once: next() < 0.7 }),
      () => ({ do: "queries", chatId: chatId(), text: pick(["a", "", "ğ"]) }),
      () => ({ do: "assertConfirmation", question: pick([undefined, "a", "zz"]), chatId: pick([undefined, "a", "zz"]) }),
    ])();
    const flag = () => pick([true, false, undefined]);
    const config = custom({ supportsStreaming: flag(), supportsRichMessaging: flag(), supportsInteractivity: flag(), autoConfirm: flag() });
    scripts.push(channel(`drawn channel ${n}`, config, [...many(4 + int(12), step), { do: "dump" }], "custom", many(8, next)));
  }
  // Appended last: the draws above keep their values.
  for (let n = 0; n < 40; n++) {
    const tokens = () => pick([0, 1, 7, 1000, 123456]);
    const reply = () => pick<() => Step>([
      () => ({ text: words(), usage: [tokens(), tokens()] }),
      () => ({ text: words(), usage: [tokens(), tokens()] }),
      () => ({ text: words() }),
      () => ({ throw: "down" }),
    ])();
    const providers = many(1 + int(2), () => ({ name: pick(["claude", "openai", "kimi", "ollama", "nobody"]), replies: many(1 + int(4), reply), streaming: next() < 0.4 }));
    const used = providers.map(() => 0);
    let billed: { inputTokens: number; outputTokens: number }[] = [];
    let purposes: string[] = [];
    const steps = many(2 + int(8), (): Step => {
      const provider = int(providers.length);
      const p = providers[provider]!;
      const what = pick(["chat", "text", "text", "text", "direct", "expect", "expect"]);
      if (what === "expect") {
        const calls = billed.map((c) => ({ ...c }));
        const wrong = pick(["none", "none", "tokens", "more", "fewer", "purpose", "provider"]);
        if (wrong === "tokens" && calls.length > 0) calls[0]!.outputTokens += 1;
        if (wrong === "more") calls.push({ inputTokens: 0, outputTokens: 0 });
        if (wrong === "fewer") calls.pop();
        return { do: "expect", expected: { purpose: wrong === "purpose" ? "z" : (purposes[0] ?? "p"), provider: wrong === "provider" ? "openai" : p.name, calls } };
      }
      const purpose = pick(["p", "q"]);
      const ownerless = pick(["chat", "chat", "chat", "daemon", "agent", undefined]);
      const scripted: Step = p.replies[Math.min(used[provider]!, p.replies.length - 1)]!;
      const reaches = !(what === "chat" && p.streaming) && !(what === "direct" && p.streaming);
      if (reaches) used[provider]! += 1;
      if (what !== "direct" && reaches && scripted.usage !== undefined && (scripted.usage[0] > 0 || scripted.usage[1] > 0)) {
        billed.push({ inputTokens: scripted.usage[0], outputTokens: scripted.usage[1] });
        purposes.push(purpose);
      }
      return { do: what, provider, purpose, ...(ownerless === undefined ? {} : { ownerless }) };
    });
    scripts.push([`drawn ledger ${n}`, "ledger", { providers, steps }]);
  }
  return scripts;
}
