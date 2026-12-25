// Scenarios where time, overlapping calls or the environment decide, then drawn ones of
// overlapping calls (`SB_SEED` draws others).
import { random } from "../../../crates/sb-replay/node/recorder.mjs";
import type { Exec, Reply, Scenario, Step } from "./world.js";

const A = "https://a.example/";
const B = "https://b.example/";
const act = (input: Record<string, unknown>, chat = "c1"): Exec => ({ exec: input, chat, user: "u1" });
const nav = (url: string, more: Record<string, unknown> = {}, chat = "c1") => act({ action: "navigate", url, ...more }, chat);
const page = (more: Partial<Reply> = {}): Reply => ({ body: "<html>ok</html>", headers: [["content-type", "text/html"]], ...more });
const to = (location: string, more: Partial<Reply> = {}): Reply => ({ status: 302, headers: [["location", location]], ...more });
const text = act({ action: "get_content" });
const minute = 60_000;

export const timed: [string, Scenario][] = [];
const add = (name: string, scenario: Scenario) => timed.push([name, { timed: true, ...scenario }]);

// ── Overlapping calls ───────────────────────────────────────────────────────

const site = { [A]: [page()], [B]: [page()], "https://a.example/two": [page()], "https://a.example/go": [to("/two")] };
add("calls on one session wait for each other or not", {
  net: site,
  steps: [
    { together: [nav(A), nav(B), text, act({ action: "click", selector: "#a" })] },
    { together: [text, act({ action: "screenshot" }), act({ action: "evaluate", script: "1" }), act({ action: "scroll" })] },
  ],
});
add("two navigations on one session, the first held", {
  net: { ...site, [A]: [page({ after: 500 })] },
  hold: { "page.title": 100 },
  steps: [nav(B), { together: [nav(A), nav("https://a.example/two"), text] }, text],
});
add("sessions opened together past the limit", {
  net: site,
  hold: { launch: 20 },
  steps: [
    { together: [1, 2, 3, 4, 5, 6, 7].map((n) => nav(A, {}, `c${n}`)) },
    { together: [1, 6].map((n) => act({ action: "get_content" }, `c${n}`)) },
  ],
});
add("a session closed while its call runs", {
  net: site,
  hold: { "evaluate.script": 1000, "context.close": 50, "browser.close": 50 },
  clicks: { "#in": "http://127.0.0.1/" },
  steps: [nav(A), { together: [act({ action: "evaluate", script: "1" }), act({ action: "click", selector: "#in" }), text] }, { sleep: 100 }, text, nav(A)],
});
add("redirects of two sessions at once", {
  net: { ...site, "https://a.example/away": [to(B, { after: 30 })] },
  steps: [{ together: [nav("https://a.example/go"), nav("https://a.example/away", {}, "c2"), nav("https://a.example/go", {}, "c3")] }],
});
add("a page that forbids itself while others run", {
  net: site,
  pages: { [A]: { then: "http://127.0.0.1/admin" } },
  steps: [{ together: [nav(A), nav(B, {}, "c2")] }, { together: [text, act({ action: "get_content" }, "c2")] }],
});

// ── How far apart calls are ─────────────────────────────────────────────────

const near = (name: string, scenario: Scenario) => add(`microtasks: ${name}`, { counted: true, ...scenario });
near("navigations and clicks", { net: { ...site, "https://a.example/away": [to(B)] }, clicks: { "#go": "https://a.example/go", "#away": "https://a.example/away" }, steps: [nav(A), act({ action: "click", selector: "#go" }), act({ action: "click", selector: "#away" }), { close: 'chat:["c1","u1"]' }] });
near("a page that does not open", { net: site, fail: { newPage: "no page", "context.close": "no" }, steps: [nav(A), nav(A)] });
near("a download that does not start", { net: site, fail: { "evaluate.anchor": "cannot click" }, steps: [nav(A), act({ action: "download", url: "https://a.example/two", downloadPath: "d" })] });
near("sub-resources", {
  net: { [A]: [page()], "https://a.example/s": [{ body: "s" }], "https://a.example/large": [{ body: "0123456789", repeat: 1_200_000 }], "https://a.example/cut": [{ body: "x", slow: 31_000 }], "https://a.example/n": [{ status: 204 }], "https://a.example/in": [to("http://10.0.0.1/")] },
  pages: { [A]: { socket: "wss://a.example/", sub: [...["s", "large", "cut", "n", "in"].map((p) => ({ url: A + p, type: "image" })), { url: A + "cut", type: "xhr", method: "POST" }, { url: "http://127.0.0.1/", type: "image" }] } },
  steps: [nav(A, { headers: { Authorization: "Bearer y" } })],
});
near("documents that are too large", { net: { [A]: [page({ headers: [["content-length", "999999999"]] })], [B]: [to("/big")], "https://b.example/big": [page({ headers: [["content-length", "999999999"]] })] }, steps: [nav(A), nav(B)] });

// ── Calls that hang ─────────────────────────────────────────────────────────

for (const timeout of [undefined, 0, 10, 5000, 7000, -1, "20", null, 3e9]) {
  add(`a script held six seconds, timeout ${timeout}`, {
    net: site,
    hold: { "evaluate.script": 6000 },
    result: "late",
    steps: [nav(A), act({ action: "evaluate", script: "1", ...(timeout === undefined ? {} : { timeout }) }), { sleep: 7000 }],
  });
}
add("a script that fails after its timeout", {
  net: site,
  hold: { "evaluate.script": 6000 },
  fail: { "evaluate.script": "late failure" },
  steps: [nav(A), act({ action: "evaluate", script: "1" }), { sleep: 2000 }, act({ action: "evaluate", script: "1", timeout: 6500 })],
});
add("a script whose own error says timed out", {
  net: site,
  fail: { "evaluate.script": "page.evaluate: Error: request timed out" },
  steps: [nav(A), act({ action: "evaluate", script: "1" })],
});
add("documents that do not come in time", {
  net: { [A]: [page({ after: 40_000 })], [B]: [page({ slow: 40_000 })], "https://a.example/two": [page({ after: 29_000, slow: 500 })], "https://a.example/go": [to("/two", { after: 2000 })] },
  steps: [nav(A), nav(B), nav("https://a.example/two"), nav("https://a.example/go")],
});
add("sub-resources that do not come in time", {
  net: { [A]: [page()], "https://a.example/a": [{ body: "x", after: 31_000 }], "https://a.example/b": [{ body: "x", slow: 31_000 }], "https://a.example/c": [{ body: "0123456789", repeat: 300_000, slow: 16_000 }] },
  pages: { [A]: { sub: ["a", "b", "c"].map((p) => ({ url: A + p, type: "image" })) } },
  steps: [nav(A, { headers: { Authorization: "Bearer y" } })],
});
add("downloads that do not come in time", {
  net: { [A]: [page()], "https://a.example/a": [{ body: "x", after: 31_000 }], "https://a.example/b": [{ body: "x", slow: 31_000 }], "https://a.example/c": [{ body: "x", after: 20_000, slow: 6000 }] },
  fail: { waitForEvent: "page.waitForEvent: Timeout 30000ms exceeded" },
  steps: [nav(A), ...["a", "b", "c"].map((p) => act({ action: "download", url: A + p, downloadPath: `got-${p}` }))],
});
add("a name that resolves late", {
  net: site,
  hold: { "dns a.example": 45_000 },
  steps: [nav(A), nav(B)],
});
add("calls held and then refused", {
  net: site,
  hold: { "page.goto": 200, "page.click": 100, "page.content": 5, allHeaders: 3, "context.cookies": 3 },
  fail: { "page.click": "page.click: Timeout 100ms exceeded." },
  steps: [{ together: [nav(A), nav(B, {}, "c2")] }, act({ action: "click", selector: "#a" }), text],
});

add("a download that never starts", {
  net: site,
  steps: [nav(A), act({ action: "download", url: "https://a.example/f", downloadPath: "f" }), text],
});

// ── What ages ───────────────────────────────────────────────────────────────

add("sessions left alone are closed", {
  net: site,
  steps: [nav(A), { sleep: 20 * minute }, nav(A, {}, "c2"), { sleep: 9 * minute }, { sleep: 7 * minute }, text, act({ action: "get_content" }, "c2"), { sleep: 60 * minute }, act({ action: "get_content" }, "c2")],
});
add("a session in use is not closed", {
  net: site,
  steps: [nav(A), { sleep: 29 * minute }, text, { sleep: 29 * minute }, text, { sleep: 36 * minute }, text],
});
add("sessions left alone whose browsers do not close", {
  net: site,
  hold: { "context.close": 400_000 },
  fail: { "browser.close": "stuck" },
  steps: [nav(A), nav(A, {}, "c2"), { sleep: 36 * minute }, { together: [text, act({ action: "get_content" }, "c2")] }, { sleep: 20 * minute }, text],
});
add("no session is closed after the tool is disposed", {
  net: site,
  steps: [nav(A), { dispose: true }, nav(A), { sleep: 60 * minute }, text],
});
for (const after of [59_000, 60_000, 60_002]) {
  add(`the kept document of a redirect after ${after} ms`, {
    net: { "https://a.example/go": [to("/two", { setCookie: ["s=1"] })], "https://a.example/two": [page({ body: "first" }), page({ body: "second" })] },
    hold: { "page.goto": after },
    steps: [nav("https://a.example/go")],
  });
}
add("the rate limit passes", {
  net: site,
  steps: [
    { together: Array.from({ length: 30 }, () => text) },
    { sleep: 40_000 },
    { together: Array.from({ length: 31 }, () => text) },
    { sleep: 19_000 },
    text,
    { sleep: 1001 },
    { together: [text, act({ action: "get_content" }, "c2")] },
    { sleep: 10 * minute },
    text,
  ],
});

// ── Files while other calls run ─────────────────────────────────────────────

const got = act({ action: "download", url: "https://a.example/f", downloadPath: "d" });
const inside = act({ action: "download", url: "https://a.example/f", downloadPath: "e/f/" });
const files = { ...site, "https://a.example/f": [{ body: "bytes" }] };
const file = { name: "n", chunks: ["1", "2"] };
add("a download asked for with the navigation it needs", { loose: true, net: files, download: file, steps: [{ together: [nav(A), got] }, { together: [inside, nav(B, {}, "c2"), act({ action: "screenshot" })] }] });
add("a download asked for before the navigation it needs", { loose: true, net: files, download: file, steps: [{ together: [got, nav(A)] }] });
add("a refused path asked for with a navigation", { loose: true, net: files, steps: [{ together: [nav(A), act({ action: "download", url: A, downloadPath: "../x" }), act({ action: "download", url: A, downloadPath: ["\0"] }), act({ action: "download", url: A, downloadPath: ["d"] })] }] });
add("a download fetched without the browser while others run", { loose: true, net: files, fail: { waitForEvent: "none" }, steps: [{ together: [nav(A), got, nav(B, {}, "c2")] }, { together: [inside, act({ action: "download", url: "https://a.example/f", downloadPath: "g" }), text] }] });

// ── The environment ─────────────────────────────────────────────────────────

const everything: Step[] = [
  { together: [nav(A), nav(A, {}, "c2"), nav(A, {}, "c3")] },
  act({ action: "screenshot" }),
  act({ action: "download", url: "https://a.example/f", downloadPath: "f" }),
  act({ action: "download", url: "https://a.example/h", downloadPath: "h" }, "c2"),
];
const big = { name: "f", chunks: ["0123456789abcdef"], repeat: 1.2 * 65536 };
for (const [name, env] of [
  ["zeros", { BROWSER_TIMEOUT_MS: "0", BROWSER_SCREENSHOT_MAX_SIZE_MB: "0", BROWSER_DOWNLOAD_MAX_SIZE_MB: "0", BROWSER_MAX_CONCURRENT: "0" }],
  ["ones", { BROWSER_TIMEOUT_MS: "1", BROWSER_SCREENSHOT_MAX_SIZE_MB: "1", BROWSER_DOWNLOAD_MAX_SIZE_MB: "1", BROWSER_MAX_CONCURRENT: "1" }],
  ["no numbers", { BROWSER_TIMEOUT_MS: "soon", BROWSER_SCREENSHOT_MAX_SIZE_MB: "", BROWSER_DOWNLOAD_MAX_SIZE_MB: "big", BROWSER_MAX_CONCURRENT: "many" }],
  ["odd numbers", { BROWSER_TIMEOUT_MS: " 0x10", BROWSER_SCREENSHOT_MAX_SIZE_MB: "-1", BROWSER_DOWNLOAD_MAX_SIZE_MB: "1.9mb", BROWSER_MAX_CONCURRENT: "2.7 or so" }],
  ["a visible browser", { BROWSER_HEADLESS: "false" }],
  ["another word for visible", { BROWSER_HEADLESS: "FALSE" }],
  ["an empty word for visible", { BROWSER_HEADLESS: "" }],
] as [string, Record<string, string>][]) {
  const net = { ...site, "https://a.example/f": [{ body: "bytes", after: 5 }], "https://a.example/h": [{ body: "x", after: 5, headers: [["content-length", "1572864"]] as [string, string][] }] };
  add(`the environment holds ${name}`, { env, net, download: big, steps: everything });
  add(`the environment holds ${name}, no browser download`, { env, net, fail: { waitForEvent: "none" }, steps: everything });
}

// ── Odd input ───────────────────────────────────────────────────────────────

const odd: unknown[] = [null, 0, -0, 1.5, "", "0", "é𝔸\ud800", true, [], ["#a"], {}, { a: 1 }];
for (const [i, value] of odd.entries()) {
  add(`input ${i} of another type`, {
    net: site,
    result: value,
    download: { name: "n", chunks: ["d"] },
    steps: [
      nav(A, { viewport: value }),
      ...(["selector", "text", "value", "option", "script", "direction", "amount", "timeout", "waitFor", "fullPage", "url", "downloadPath", "action", "headers"] as const).flatMap((key) =>
        ["navigate", "click", "type", "fill", "select", "scroll", "evaluate", "wait", "screenshot", "download"]
          .filter((action) => ({ headers: ["navigate"], url: ["navigate", "download"], downloadPath: ["download"], script: ["evaluate"], direction: ["scroll"], amount: ["scroll", "wait"], timeout: ["navigate", "wait", "evaluate"], waitFor: ["wait"], fullPage: ["screenshot"], text: ["type"], value: ["fill"], option: ["select"], selector: ["click", "type"], action: ["wait"] } as Record<string, string[]>)[key]!.includes(action))
          .filter((action) => key !== "downloadPath" || i !== 6) // The path is a file name, which is UTF-8.
          .map((action) => act({ url: A, downloadPath: "d", selector: "#a", text: "t", value: "v", option: "o", script: "1", action, [key]: value }, `c${i}`)),
      ),
      text,
    ].map((step, at) => ("exec" in step ? { ...step, user: `u${Math.floor(at / 40)}` } : step)).map((step) => ({ ...step, chat: "c1", user: "u1" })),
  });
}
add("header names of a record", {
  net: { [A]: [page({ headers: [["10", "ten"], ["b", "1"], ["2", "two"], ["__proto__", "p"], ["constructor", "c"], ["b", "2"]] })] },
  pages: { [A]: { sub: [{ url: A, type: "image" }] } },
  steps: [nav(A, { headers: { "10": "x", b: "y", "2": "z", Authorization: "Bearer q" } })],
});
for (const [name, content] of [
  ["wide characters across the limit", "𝔸".repeat(9000)],
  ["a pair on the limit", "a".repeat(9999) + "𝔸𝔸"],
  ["a lone half", "\udc00" + "b".repeat(10_001)],
  ["exactly the limit", "c".repeat(10_000)],
] as const) {
  add(`page text: ${name}`, { net: site, content, result: content, steps: [nav(A), text, act({ action: "evaluate", script: "1" })] });
}
for (const [name, more] of [
  ["exactly the limit", { repeat: 65536 }],
  ["just over it", { repeat: 65536, chunks: ["0123456789abcdef", ""] }],
] as const) {
  add(`a download of a megabyte: ${name}`, {
    env: { BROWSER_DOWNLOAD_MAX_SIZE_MB: "1" },
    net: site,
    download: { name: "f", chunks: more.repeat === 65536 && "chunks" in more ? ["0123456789abcdef", "0"] : ["0123456789abcdef"], repeat: 65536 },
    steps: [nav(A), act({ action: "download", url: "https://a.example/f", downloadPath: "f" })],
  });
}
for (const name of ["", ".", "..", "/", "a/b\\c.txt", "é𝔸.txt", ".env", "x".repeat(300), "a\u0000b"]) {
  add(`a download the site names ${JSON.stringify(name).slice(0, 20)}`, {
    net: { ...site, "https://a.example/f": [{ body: "again" }] },
    download: { name, chunks: ["data"] },
    steps: [nav(A), act({ action: "download", url: "https://a.example/f", downloadPath: "new/" }), act({ action: "download", url: "https://a.example/f", downloadPath: "." })],
  });
}

// ── Drawn ───────────────────────────────────────────────────────────────────

function drawn(seed: number): [string, Scenario][] {
  const next = random(seed);
  const one = <T>(items: T[]) => items[Math.floor(next() * items.length)]!;
  const paths = ["", "x", "x/y", "x/z", "go"];
  const url = () => one([A, A, B]) + one(paths);
  // No two waits of one length: which of two timers due at once is first is not the port's to say.
  let apart = 0;
  const wait = () => {
    const ms = one([undefined, undefined, 5, 10, 100, 31_000]);
    return ms === undefined ? undefined : ms + 7 * ++apart;
  };
  const reply = (): Reply => {
    const slow = { after: wait(), slow: wait(), setCookie: one([[], [], [`k${one([1, 2])}=${one([1, 2])}; Path=/x`]]) };
    return next() < 0.4 ? to(one(["/x", "/x/y", "z", B, "http://10.0.0.2/"]), slow) : page({ ...slow, status: one([200, 200, 404, 204]) });
  };
  const call = (): Exec => {
    const chat = one(["c1", "c1", "c2", "c3"]);
    return next() < 0.5
      ? nav(url(), one([{}, { headers: { Authorization: "Bearer d" } }]), chat)
      : act(one<Record<string, unknown>>([
          { action: "get_content" },
          { action: "click", selector: one(["#two", "#in", "#away"]) },
          { action: "evaluate", script: "1", timeout: one([5, 50, 6000]) },
          { action: "wait", amount: 1 },
        ]), chat);
  };
  // Alone, because a file takes the original real time.
  const file = () => act(one<Record<string, unknown>>([{ action: "download", url: url(), downloadPath: one(["d", "e/"]) }, { action: "screenshot" }]), one(["c1", "c2"]));
  // A page that sends itself to itself would run for ever without the clock moving.
  const sends = (from: string, then: string) => ({ [from]: { then: from === then ? "http://127.0.0.1/" : then } });
  const lone = (): Step => (next() < 0.2 ? file() : next() < 0.8 ? { together: Array.from({ length: 1 + Math.floor(next() * 4) }, call) } : { sleep: one([1, 100, 31_000, 2_000_000]) });
  const mixed = (): Step => ({ together: Array.from({ length: 2 + Math.floor(next() * 3) }, () => (next() < 0.4 ? file() : call())) });
  return Array.from({ length: 50 }, (_, n): [string, Scenario] => {
    const loose = n >= 40;
    const net: NonNullable<Scenario["net"]> = {};
    for (const o of [A, B]) for (const p of paths) net[o + p] = [reply(), reply()];
    const hold: Record<string, number> = {};
    for (const name of ["launch", "newPage", "page.goto", "page.title", "evaluate.script", "context.close", "browser.close", "dns a.example", "context.cookies", "page.waitForLoadState"]) {
      const ms = wait();
      if (next() < 0.4 && ms !== undefined) hold[name] = ms % 7000;
    }
    const steps = Array.from({ length: 5 }, loose ? mixed : lone);
    const sub = [{ url: url(), type: one(["image", "script"]) }, { url: url(), type: "document" }].slice(0, Math.floor(next() * 3));
    return [`drawn ${seed} ${n}`, {
      timed: true, ...(loose ? { loose } : {}), net, hold, steps,
      pages: { [url()]: { sub }, ...sends(url(), one(["http://127.0.0.1/", B, A + "x"])) },
      clicks: { "#two": A + "x", "#in": "http://127.0.0.1/", "#away": B },
      fail: one<Record<string, string>>([{}, {}, { newPage: "no page" }, { waitForEvent: "no download" }]),
      download: { name: "n", chunks: ["1", "2"] },
    }];
  });
}
timed.push(...drawn(Number(process.env.SB_SEED ?? 11)));
