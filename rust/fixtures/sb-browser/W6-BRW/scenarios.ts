// The scenarios `record.ts` runs: fixed ones for each behaviour, then ones drawn from a seed
// (`SB_SEED` draws others).
import { random } from "../../../crates/sb-replay/node/recorder.mjs";
import type { Scenario, Step } from "./world.js";

const A = "https://a.example/";
const nav = (url: string, more: Record<string, unknown> = {}, chat = "c1", user = "u1"): Step => ({
  exec: { action: "navigate", url, ...more },
  chat,
  user,
});
const act = (input: Record<string, unknown>, chat = "c1", user = "u1"): Step => ({ exec: input, chat, user });
const ok = (body = "<html>ok</html>", headers: [string, string][] = [["content-type", "text/html"]]) => [
  { body, headers },
];
const to = (location: string, status = 302, setCookie: string[] = []) => [
  { status, headers: [["location", location]] as [string, string][], setCookie },
];

const fixed: [string, Scenario][] = [];
const add = (name: string, scenario: Scenario) => fixed.push([name, scenario]);

add("navigate a page and close", {
  net: { [A]: ok() },
  pages: { [A]: { title: "Home" } },
  steps: [nav(A), { close: 'chat:["c1","u1"]' }, { close: "nobody" }, { dispose: true }],
});
add("every action before a navigation", {
  steps: [
    ...["click", "type", "fill", "select", "scroll", "screenshot", "evaluate", "wait", "get_content", "download"].map(
      (action) => act({ action, selector: "#a", text: "t", value: "v", option: "o", script: "1", url: A }),
    ),
    ...["click", "type", "fill", "select", "evaluate", "download", "navigate"].map((action) => act({ action })),
    act({ action: "hover" }),
    act({}),
  ],
});
add("every action on a page", {
  net: { [A]: ok() },
  content: "line one\nline two",
  result: { a: 1, b: ["x", null, true] },
  download: { name: "report.txt", chunks: ["ab", "cd"] },
  steps: [
    nav(A),
    act({ action: "click", selector: "#a" }),
    act({ action: "type", selector: "#a", text: "hello" }),
    act({ action: "type", selector: "#a" }),
    act({ action: "fill", selector: "#a", value: "" }),
    act({ action: "fill", selector: "#a" }),
    act({ action: "select", selector: "#a", option: "two" }),
    act({ action: "select", selector: "#a" }),
    act({ action: "scroll" }),
    act({ action: "scroll", direction: "up", amount: 20 }),
    act({ action: "scroll", direction: "left" }),
    act({ action: "scroll", direction: "right", amount: "7" }),
    act({ action: "scroll", direction: "sideways", amount: 0 }),
    act({ action: "screenshot" }),
    act({ action: "screenshot", fullPage: true }),
    act({ action: "evaluate", script: "document.title" }),
    act({ action: "evaluate", script: "const a = 1; return a;" }),
    act({ action: "wait" }),
    act({ action: "wait", waitFor: "#later" }),
    act({ action: "wait", waitFor: "#later", timeout: 5 }),
    act({ action: "wait", amount: 25 }),
    act({ action: "get_content" }),
    act({ action: "download", url: "https://a.example/f" }),
    act({ action: "download", url: "https://a.example/f", downloadPath: "out/sub/f.bin" }),
    act({ action: "download", url: "https://a.example/f", downloadPath: "out" }),
    act({ action: "download", url: "https://a.example/f", downloadPath: "../outside" }),
    act({ action: "download", url: "http://127.0.0.1/f" }),
    { exec: { action: "download", url: "https://a.example/f" }, chat: "c1", user: "u1", readOnly: true },
  ],
});
add("failures of the browser's calls", {
  net: { [A]: ok() },
  fail: {
    "page.click": "page.click: Timeout 30000ms exceeded.",
    "page.type": "no type",
    "page.fill": "no fill",
    "page.selectOption": "no option",
    "evaluate.scroll": "no scroll",
    "evaluate.script": "page.evaluate: Error: boom",
    "evaluate.innerText": "no text",
    "page.screenshot": "no picture",
    "page.content": "no content",
    "page.waitForSelector": "no selector",
    "page.waitForTimeout": "no wait",
    "waitForEvent": "no download",
    "context.close": "close failed",
  },
  steps: [
    nav(A),
    ...["click", "type", "fill", "select", "scroll", "screenshot", "evaluate", "get_content", "download"].map((action) =>
      act({ action, selector: "#a", text: "t", value: "v", option: "o", script: "1", url: A }),
    ),
    act({ action: "wait", waitFor: "#x" }),
    act({ action: "wait", amount: 1 }),
    { close: 'chat:["c1","u1"]' },
    act({ action: "click", selector: "#a" }),
  ],
});
for (const [name, fail] of [
  ["launch", "browserType.launch: nothing to launch"],
  ["newContext", "browser.newContext: viewport.width: expected integer, got string"],
  ["newPage", "no page"],
  ["page.goto", "page.goto: Timeout 30000ms exceeded."],
  ["page.title", "no title"],
] as const) {
  add(`navigate when ${name} fails`, {
    net: { [A]: ok() },
    fail: { [name]: fail },
    steps: [nav(A), act({ action: "get_content" }), nav(A)],
  });
}
add("targets that are refused", {
  dns: { "inside.example": ["10.0.0.1"], "mixed.example": ["93.184.216.34", "127.0.0.1"], "gone.example": null, "none.example": [] },
  steps: [
    "http://127.0.0.1/",
    "http://2130706433/",
    "http://[::1]/",
    "http://169.254.169.254/latest",
    "http://localhost:3000/",
    "http://inside.example/",
    "https://mixed.example/",
    "https://gone.example/",
    "https://none.example/",
    "file:///etc/passwd",
    "ftp://a.example/",
    "data:text/html,x",
    "not a url",
    "",
    "https://user:pw@a.example/",
    "http://a.example:22/",
  ].map((url) => nav(url)),
});
add("more sessions than are allowed", {
  net: { [A]: ok() },
  steps: [
    ...[1, 2, 3, 4, 5, 6].map((n) => nav(A, {}, `c${n}`)),
    { close: 'chat:["c1","u1"]' },
    nav(A, {}, "c6"),
    { dispose: true },
  ],
});
add("keys of a session", {
  net: { [A]: ok() },
  steps: [
    { exec: { action: "navigate", url: A }, session: "s\"1", user: "u" },
    { exec: { action: "get_content" }, session: "s\"1" },
    { exec: { action: "get_content" }, chat: "s\"1", user: "u" },
    { exec: { action: "navigate", url: A } },
    { exec: { action: "get_content" } },
    { dispose: true },
  ],
});
// On the clock of `clock.ts`: the answer holds the seconds left, which a slow run would lower.
add("the rate limit", {
  timed: true,
  net: { [A]: ok() },
  steps: [...Array.from({ length: 62 }, () => act({ action: "get_content" })), act({ action: "get_content" }, "c2")],
});
add("redirect to another origin", {
  net: { [A]: to("https://b.example/land"), "https://b.example/land": ok("there") },
  steps: [nav(A, { headers: { Authorization: "Bearer x" } }), nav("https://b.example/land")],
});
add("redirect on the origin", {
  net: {
    [A]: to("/next", 302, ["sid=1; Path=/; HttpOnly; Secure; SameSite=Lax"]),
    "https://a.example/next": ok("landed"),
  },
  steps: [nav(A, { headers: { "x-token": "t" } }), act({ action: "get_content" })],
});
add("redirects on the origin that do not settle", {
  net: {
    [A]: to("/1"),
    "https://a.example/1": to("/2"),
    "https://a.example/2": to("/3"),
    "https://a.example/3": to("/4"),
    "https://a.example/4": to("/5"),
    "https://a.example/5": to("/6"),
    "https://a.example/6": to("/"),
  },
  steps: [nav(A)],
});
add("a redirect that changes on the second visit", {
  net: {
    [A]: to("/1"),
    "https://a.example/1": [{ status: 302, headers: [["location", "/2"]] }],
    "https://a.example/2": [...to("/3"), ...ok("end")],
    "https://a.example/3": to("/4"),
    "https://a.example/4": to("/5"),
    "https://a.example/5": to("/6"),
    "https://a.example/6": ok("six"),
  },
  steps: [nav(A), nav("https://a.example/6")],
});
add("redirect into the inside", {
  dns: { "inside.example": ["192.168.0.1"] },
  net: { [A]: to("http://inside.example/x") },
  steps: [nav(A), act({ action: "get_content" }), nav(A)],
});
add("a redirect without a location and error statuses", {
  net: {
    [A]: [{ status: 302, body: "stay" }],
    "https://a.example/500": [{ status: 500, body: "bad" }],
    "https://a.example/204": [{ status: 204 }],
    "https://a.example/fail": [{ fail: "socket hang up" }],
  },
  steps: [nav(A), nav("https://a.example/500"), nav("https://a.example/204"), nav("https://a.example/fail")],
});
add("credentials and cookies of sub-resources", {
  net: {
    [A]: [{ body: "page", setCookie: ["a=1; Domain=a.example; Path=/", "bad", "__Host-x=1", "s=2; Secure; Max-Age=0"] }],
    "https://a.example/img": ok("img", [["content-type", "image/png"]]),
    "https://a.example/go": to("https://cdn.example/lib", 302, ["g=3; Path=/"]),
    "https://cdn.example/lib": ok("lib"),
    "https://a.example/post": to("/img", 303),
    "https://a.example/big": [{ body: "0123456789", repeat: 600000 }],
    "https://a.example/declared": [{ body: "x", headers: [["content-length", "999999999"]] }],
  },
  pages: {
    [A]: {
      sub: [
        { url: "https://a.example/img", type: "image" },
        { url: "https://a.example/go", type: "script", referer: A },
        { url: "https://a.example/post", type: "xhr", method: "POST", post: "k=v" },
        { url: "https://a.example/big", type: "fetch" },
        { url: "https://a.example/declared", type: "stylesheet" },
        { url: "https://cdn.example/other", type: "image" },
        { url: "data:image/png;base64,AAAA", type: "image" },
        { url: "blob:https://a.example/1", type: "fetch" },
        { url: "ws://a.example/", type: "other" },
        { url: "http://127.0.0.1/pixel", type: "image" },
        { url: "file:///etc/passwd", type: "image" },
      ],
    },
  },
  jar: [{ name: "j", value: "jv", domain: "a.example", path: "/", expires: -1, sameSite: "Lax" }],
  steps: [nav(A, { headers: { Authorization: "Bearer y", Cookie: "own=1" } })],
});
add("a sub-resource redirected into the inside", {
  net: { [A]: ok(), "https://a.example/s": to("http://10.0.0.1/") },
  pages: { [A]: { sub: [{ url: "https://a.example/s", type: "script" }] } },
  steps: [nav(A), act({ action: "get_content" })],
});
add("a page that opens a socket", {
  net: { [A]: ok() },
  pages: { [A]: { socket: "wss://a.example/live" } },
  steps: [nav(A)],
});
add("a popup", { net: { [A]: ok() }, pages: { [A]: { popup: "yes" } }, steps: [nav(A)] });
add("a page that sends itself inside", {
  net: { [A]: ok() },
  pages: { [A]: { then: "http://127.0.0.1/admin" } },
  steps: [nav(A), act({ action: "get_content" })],
});
add("clicks that navigate", {
  net: {
    [A]: ok(),
    "https://a.example/two": ok("two"),
    "https://a.example/moved": to("/two"),
    "https://a.example/away": to("https://b.example/"),
  },
  clicks: {
    "#two": "https://a.example/two",
    "#moved": "https://a.example/moved",
    "#away": "https://a.example/away",
    "#in": "http://127.0.0.1/",
  },
  steps: [
    nav(A),
    act({ action: "click", selector: "#two" }),
    act({ action: "click", selector: "#moved" }),
    act({ action: "click", selector: "#away" }),
    act({ action: "click", selector: "#in" }),
    act({ action: "get_content" }),
  ],
});
add("a restart whose load fails", {
  net: { [A]: [{ status: 302, headers: [["location", "/n"]] }], "https://a.example/n": [{ fail: "reset" }] },
  steps: [nav(A), act({ action: "get_content" })],
});
add("input of other types", {
  net: { [A]: ok() },
  result: 3.5,
  steps: [
    { exec: { action: "navigate", url: A, viewport: { width: 10, height: 20 }, timeout: 0 }, chat: "c1", user: "u1" },
    act({ action: "click", selector: 7 }),
    act({ action: "type", selector: "#a", text: 0 }),
    act({ action: "fill", selector: "#a", value: false }),
    act({ action: "select", selector: "#a", option: ["x", "y"] }),
    act({ action: "screenshot", fullPage: "yes" }),
    act({ action: "wait", amount: "5" }),
    act({ action: "evaluate", script: 12 }),
    nav(A, { headers: {} }),
    nav(A, { timeout: null }),
    act({ action: 3 }),
  ],
});
for (const [name, result] of [
  ["text", "héllo 𝔸"],
  ["nothing", undefined],
  ["null", null],
  ["a number", 1e21],
  ["a long text", "x".repeat(20000)],
] as const) {
  add(`evaluate returns ${name}`, { net: { [A]: ok() }, result, steps: [nav(A), act({ action: "evaluate", script: "v" })] });
}
add("a long page text", {
  net: { [A]: ok() },
  content: "y".repeat(9999) + "𝔸" + "z".repeat(5000),
  steps: [nav(A), act({ action: "get_content" })],
});
add("scripts that are refused", {
  net: { [A]: ok() },
  steps: [
    nav(A),
    ...[
      "fetch('https://x.example')",
      "new XMLHttpRequest()",
      "document.cookie",
      "localStorage.x",
      "eval('1')",
      "new Function('x')",
      "window.open('x')",
      "import('x')",
      "navigator.sendBeacon('x')",
      "new WebSocket('ws://x')",
      "document.write('x')",
      "location.href = 'x'",
      "sessionStorage",
      "indexedDB.open('x')",
      "setTimeout('x', 1)",
      "window['fe' + 'tch']('x')",
      "  ",
    ].map((script) => act({ action: "evaluate", script })),
  ],
});
add("a download with a name of its own", {
  net: { [A]: ok() },
  download: { name: "../../etc/pass wd?.txt", chunks: ["data"] },
  steps: [nav(A), act({ action: "download", url: "https://a.example/f", downloadPath: "out" }), act({ action: "download", url: "https://a.example/f", downloadPath: "." })],
});
add("a download whose stream fails", {
  net: { [A]: ok() },
  download: { name: "f", chunks: ["part"], error: "stream broke" },
  steps: [nav(A), act({ action: "download", url: "https://a.example/f", downloadPath: "exists.txt" })],
});
add("a download fetched without the browser", {
  net: {
    [A]: ok(),
    "https://a.example/f": [{ body: "bytes", headers: [["content-disposition", 'attachment; filename="n.txt"']] }],
    "https://a.example/r": to("/f"),
    "https://a.example/e": [{ status: 404, body: "no" }],
    "https://a.example/h": [{ body: "x", headers: [["content-length", "99999999"]] }],
    "https://a.example/n": [{ status: 204 }],
    "https://a.example/s": [{ status: 302 }],
    "https://a.example/in": to("http://127.0.0.1/"),
    "https://a.example/ex": to("/y?document.cookie"),
    "https://a.example/loop": to("/loop"),
  },
  fail: { "evaluate.anchor": "cannot click" },
  steps: [
    nav(A),
    ...["f", "r", "e", "", "h", "n", "s", "in", "ex", "loop"].map((p) => act({ action: "download", url: `https://a.example/${p}`, downloadPath: `got-${p}` })),
    act({ action: "download", url: "https://a.example/f", downloadPath: "exists.txt" }),
  ],
});

const pick = (next: () => number) => <T>(items: T[]) => items[Math.floor(next() * items.length)]!;

function drawn(seed: number): [string, Scenario][] {
  const next = random(seed);
  const one = pick(next);
  const origins = ["https://a.example", "https://b.example", "http://a.example", "https://A.example:443"];
  const paths = ["/", "/x", "/x/y", "/x?q=1", "/x#f", "/%2e%2e/z"];
  const url = () => one(origins) + one(paths);
  const cookie = () =>
    `${one(["a", "b", "__Secure-c"])}=${one(["1", "", "v w"])}` +
    one(["", "; Path=/x", "; Domain=a.example", "; Domain=example", "; Domain=b.example"]) +
    one(["", "; Secure", "; HttpOnly", "; SameSite=Strict", "; SameSite=None", "; Max-Age=100", "; Expires=Wed, 01 Jan 2070 00:00:00 GMT"]);
  const reply = () =>
    next() < 0.4
      ? { status: one([301, 302, 303, 307, 308]), headers: [["location", one([url(), "/x", "y", "//b.example/z", "http://10.1.1.1/"])]] as [string, string][], setCookie: [cookie()] }
      : { status: one([200, 200, 404]), body: one(["", "a", "é𝔸"]), setCookie: next() < 0.5 ? [cookie(), cookie()] : [] };
  return Array.from({ length: 80 }, (_, n) => {
    const net: NonNullable<Scenario["net"]> = {};
    const pages: NonNullable<Scenario["pages"]> = {};
    for (const o of ["https://a.example", "https://b.example", "http://a.example"]) {
      for (const p of paths) if (next() < 0.7) net[new URL(o + p).href] = [reply()];
    }
    const start = url();
    pages[start] = {
      title: "t",
      sub: Array.from({ length: Math.floor(next() * 5) }, () => ({
        url: url(),
        type: one(["image", "script", "fetch", "xhr", "document"]),
        method: one(["GET", "GET", "POST"]),
        post: one([undefined, "p=1"]),
        referer: one([undefined, start, "https://b.example/"]),
      })),
    };
    const headers = one([undefined, { Authorization: "Bearer k" }, { "X-A": "1", cookie: "z=1" }]);
    const jar = next() < 0.5 ? [{ name: "j", value: "1", domain: one(["a.example", ".a.example"]), path: one(["/", "/x"]), secure: next() < 0.5, sameSite: one(["Strict", "Lax", "None"]), expires: -1 }] : [];
    return [
      `drawn ${n}`,
      { net, pages, jar, steps: [nav(start, headers ? { headers } : {}), nav(url()), act({ action: "get_content" })] },
    ] as [string, Scenario];
  });
}

export const scenarios: [string, Scenario][] = [...fixed, ...drawn(Number(process.env["SB_SEED"] ?? 20261225))];
