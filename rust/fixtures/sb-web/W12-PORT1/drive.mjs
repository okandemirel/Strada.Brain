// Drives the portal of one daemon in a headless Chromium, the same way for the original and the
// port, and keeps for every step what the page shows, its console errors, its requests and the
// kinds of frames on its socket.
//
//   node drive.mjs <original|port> <out.json> [--until <step>]
//
// It needs the built portal (web-portal/dist) and, for the port, the `strada` program
// (`SB_PORT_BINARY`, else rust/target/debug/strada). `SB_BROWSER_EXECUTABLE` names the
// Chromium. Every wait is for a state, up to `SB_PORTAL_WAIT_MS` (60 s).
import { spawnSync } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { freePort, log, prepare, remove, repository, startDaemon } from "./engine.mjs";
import { startSink } from "./sink.mjs";

const [engine, out] = process.argv.slice(2);
if (!["original", "port"].includes(engine) || !out) throw new Error("usage: drive.mjs <original|port> <out.json>");
const until = process.argv.includes("--until") ? process.argv[process.argv.indexOf("--until") + 1] : undefined;
const WAIT = Number(process.env.SB_PORTAL_WAIT_MS ?? 60_000);

const require = createRequire(join(repository, "package.json"));
const { chromium } = await import(pathToFileURL(require.resolve("playwright")).href).then((m) => m.default ?? m);

const sink = await startSink();
const webPort = await freePort();
const dashboardPort = await freePort();
const world = await prepare({ configured: false, sinkUrl: sink.url, webPort, dashboardPort });
const seeded = spawnSync(process.execPath, ["--import", "tsx", join(repository, "rust", "fixtures", "sb-web", "W12-PORT1", "seed-campaign.ts"), join(world.home, "memory", "campaigns.db"), world.project], { cwd: repository, stdio: ["ignore", "ignore", "inherit"] });
if (seeded.status !== 0) throw new Error("the campaign could not be seeded");
const daemon = startDaemon(world, engine);

const preinstalled = "/opt/pw-browsers/chromium";
const executablePath = process.env.SB_BROWSER_EXECUTABLE ?? (existsSync(preinstalled) ? preinstalled : undefined);
const browser = await chromium.launch({ executablePath });
const context = await browser.newContext({
  locale: "en-US",
  timezoneId: "UTC",
  // So tall that the chat's virtual list draws every message: which ones a lower window has drawn
  // is a matter of scroll timing.
  viewport: { width: 1440, height: 16_000 },
});
const origin = `http://127.0.0.1:${webPort}`;

// A machine without a network is still "online" for the portal.
await context.addInitScript(() => Object.defineProperty(Navigator.prototype, "onLine", { get: () => true }));
await context.route((url) => url.hostname !== "127.0.0.1", (route) => route.abort());
// The wizard sends OpenCode's public address; the model here is the local one.
await context.route(`${origin}/api/setup`, async (route) => {
  const request = route.request();
  if (request.method() !== "POST") return route.continue();
  await route.continue({ postData: request.postData().replace("https://opencode.ai/zen/v1", sink.url) });
});

const nothing = () => ({ toasts: [], console: [], requests: [], sent: [], received: [] });
let seen = nothing();
const pending = new Set();
const sockets = [];
const frameType = (data) => {
  try {
    return String(JSON.parse(data).type);
  } catch {
    return "(not json)";
  }
};
await context.routeWebSocket(/.*/, (ws) => {
  const server = ws.connectToServer();
  ws.onMessage((data) => (seen.sent.push(frameType(data)), server.send(data)));
  server.onMessage((data) => (seen.received.push(frameType(data)), ws.send(data)));
  sockets.push({ ws, server });
});

// A toast leaves by itself, so each is kept as it comes.
await context.exposeFunction("sbToast", (shown) => seen.toasts.push(...shown.split("\n")));
await context.addInitScript(() =>
  new MutationObserver((changes) => {
    for (const added of changes.flatMap((change) => [...change.addedNodes])) {
      if (!(added instanceof Element)) continue;
      for (const toast of [added, ...added.querySelectorAll("*")]) if (toast.matches("[data-sonner-toast]")) window.sbToast(toast.innerText);
    }
  }).observe(document, { childList: true, subtree: true }));

const page = await context.newPage();
page.setDefaultTimeout(WAIT);
page.on("console", (message) => message.type() === "error" && seen.console.push(message.text()));
page.on("pageerror", (error) => seen.console.push(`uncaught: ${error.message}`));
page.on("request", (request) => pending.add(request));
page.on("requestfailed", (request) => {
  pending.delete(request);
  // A request the next navigation cancels was or was not under way by then.
  if (request.failure()?.errorText !== "net::ERR_ABORTED") seen.requests.push(`${request.method()} ${request.url()} failed`);
});
// An answer ends the wait for a request: where the portal leaves a body unread, `requestfinished`
// never comes.
page.on("response", (response) => {
  pending.delete(response.request());
  seen.requests.push(`${response.request().method()} ${response.url()} ${response.status()}`);
});

// What differs from run to run and from machine to machine.
const MASKS = [
  [new RegExp(encodeURIComponent(world.root).replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "g"), "<root>"],
  [new RegExp(world.root.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "g"), "<root>"],
  [new RegExp(sink.url.replace(/[./]/g, "\\$&"), "g"), "<sink>"],
  [new RegExp(`127\\.0\\.0\\.1:${webPort}`, "g"), "<web>"],
  [/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<id>"],
  [/\b(task|goal|ep|node|sub|tc|msg)([_-])[0-9a-z]*\d[0-9a-z_-]*/g, "$1$2<id>"],
  [/(\/assets\/[\w.-]+?)-[\w-]{8}\.(js|css)/g, "$1.$2"],
  [/\d{1,2}:\d{2}:\d{2}( [AP]M)?/g, "<time>"],
  [/\bjust now\b|\b\d+ ?(?:s|sec|seconds?|m|min|minutes?|h|hours?|d|days?)(?: \d+[mh])? ago\b/gi, "<ago>"],
  [/(UPTIME\n)[^\n]+/g, "$1<uptime>"],
  [/^\d+[smh]( \d+[smh])?$/gm, "<uptime>"],
  [/\b\d+(\.\d+)?ms\b/g, "<ms>"],
  [/^\d+(\.\d+)?s$/gm, "<ms>"],
  [/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{2}\.\.\./g, "<id>..."],
  [/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]\.\.\./g, "<id>..."],
  [/\bWeb [0-9a-f]{4}\b/g, "Web <id>"],
  [new RegExp(`\\b(${webPort}|${dashboardPort})\\b`, "g"), "<port>"],
  [/((?:unity|knowledge):)[0-9a-f]{8}\b/g, "$1<hash>"],
  [/\b\d+ clients? connected\b/g, "<n> clients connected"],
  [/clone-\d+-\d+/g, "clone-<n>"],
];
const mask = (text) => MASKS.reduce((done, [from, to]) => done.replace(from, to), text);
const unique = (list) => [...new Set(list.map(mask))].sort();

const text = () => page.locator("body").innerText();
/** The page without its toasts: they leave by themselves, so what is there is a matter of time.
 * They are a list of their own. */
const lasting = () =>
  page.evaluate(() => {
    const toasts = [...document.querySelectorAll("[data-sonner-toaster]")];
    for (const each of toasts) each.style.display = "none";
    const shown = document.body.innerText;
    for (const each of toasts) each.style.display = "";
    return shown;
  });
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function waitFor(what, test) {
  const end = Date.now() + WAIT;
  for (;;) {
    if (await test().catch(() => false)) return;
    if (Date.now() > end) throw new Error(`no ${what} after ${WAIT} ms; the page shows:\n${await text()}`);
    await sleep(100);
  }
}
const shows = (wanted) => waitFor(JSON.stringify(String(wanted)), async () => (wanted instanceof RegExp ? wanted.test(await text()) : (await text()).includes(wanted)));
const showsNot = (gone) => waitFor(`end of ${JSON.stringify(gone)}`, async () => !(await text()).includes(gone));
/** A frame of this kind has arrived since the last step: a quiet page is not yet a finished one. */
const got = (type) => waitFor(`a ${type} frame`, async () => seen.received.includes(type));
const times = (needle, count) => waitFor(`${count} × ${JSON.stringify(needle)}`, async () => (await text()).split(needle).length > count);

/** Until no request is open and neither the page nor what arrives has changed for a while. */
async function settle() {
  let last = "";
  let since = Date.now();
  const end = Date.now() + WAIT;
  while (Date.now() < end) {
    const now = mask(await text()) + seen.received.length + seen.requests.length;
    if (now !== last || pending.size > 0) {
      last = now;
      since = Date.now();
    } else if (Date.now() - since >= 3_000) return;
    await sleep(200);
  }
  throw new Error(`the page did not settle within ${WAIT} ms (open: ${[...pending].map((r) => r.url())}; frames ${seen.received.slice(-8)}; requests ${seen.requests.slice(-8)}):\n${await text()}`);
}

// A turn that runs long says that it still works; whether one does is a matter of time. Its entry
// in the activity feed is taken out, and out of the feed's count.
function steady(shown) {
  let beats = 0;
  // The real-tree guardian takes its first round on a clock of its own.
  shown = shown.replace(/^Real-tree guardian — .*$/gm, "Real-tree guardian <state>");
  const kept = shown.replace(/\n<time>\n+PROGRESS NARRATIVE(\n+goal_<id>)?\n+Stage: working\.[^\n]*/g, () => ((beats += 1), ""));
  return kept.replace(/\b(\d+)(?= activity events captured)/g, (count) => String(count - beats));
}
function lines(name, shown) {
  const found = steady(mask(shown)).split("\n").map((line) => line.trimEnd()).filter((line) => line !== "");
  // The log page lists what several parts of the daemon wrote side by side.
  if (name !== "page: logs") return found;
  // The real-tree guardian's first round and the indexer's pass over the sources come on clocks of
  // their own, and with them their lines and the counts.
  const kept = found.filter((line) => !/^(<time>|INFO|WARN|ERROR|DEBUG)$|^Real-tree guardian could not verify|\[chunker\]/.test(line));
  return [...new Set(kept.map((line) => line.replace(/^(all|debug|info|warn|error) \(\d+\)$/i, "$1 (<n>)")))].sort();
}
// The progress line streams only when a turn takes long enough, so its frames are kept only
// where the script holds the answer.
const progress = (name, taken) => (name === "chat: an answer held back" ? taken : { ...taken, received: taken.received.filter((type) => !type.startsWith("stream_")) });
// Whether the model list is old enough to be asked for again after a reconnect is a matter of time.
const refetched = (name, taken) => (name !== "connection: dropped" ? taken : { ...taken, requests: taken.requests.filter((line) => !/\/api\/providers\/models /.test(line)) });
// A refused canvas read is tried again on a timer, which can fire after the canvas was left.
const retried = (name, taken) => {
  const late = name === "mode: Code" ? taken.requests.filter((line) => /GET \S+\/api\/canvas\/\S+ 403$/.test(line)) : [];
  if (late.length === 0) return taken;
  return { ...taken, console: taken.console.filter((line) => !/status of 403/.test(line)), requests: taken.requests.filter((line) => !late.includes(line)) };
};
// How many requests are refused while the daemon starts, and while the wizard hands its port to
// the app, is a matter of time.
const handedOver = (name, taken) => {
  if (name === "first start") return { ...taken, requests: taken.requests.filter((line) => !/\/ failed$/.test(line)) };
  if (name !== "setup: saved, the app is up") return taken;
  return {
    ...taken,
    console: taken.console.filter((line) => !/Failed to load resource/.test(line)),
    requests: taken.requests.filter((line) => !/\/(health|api\/setup\/status) |\/ failed$/.test(line)),
  };
};

const steps = [];
class Enough extends Error {}
async function step(name, act) {
  await act();
  await settle();
  const taken = retried(name, refetched(name, progress(name, handedOver(name, seen))));
  seen = nothing();
  steps.push({
    name,
    shows: lines(name, await lasting()),
    toasts: unique(taken.toasts),
    console: unique(taken.console),
    requests: unique(taken.requests),
    sent: unique(taken.sent),
    received: unique(taken.received),
  });
  process.stderr.write(`[${engine}] ${name}\n`);
  if (name === until) throw new Enough();
}

const click = (name, options) => page.getByRole("button", { name, ...options }).first().click({ timeout: WAIT });
const composer = () => page.getByRole("textbox", { name: /^Send a message\.\.\./ }).first();
// The portal moves to the monitor by itself when a request is split among workers.
async function send(message) {
  await click("Chat", { exact: true });
  await composer().fill(message, { timeout: WAIT });
  await composer().press("Enter");
}
const visit = (path) => async () => {
  await page.goto(origin + path);
};

let failure;
try {
  await step("first start", async () => {
    for (const end = Date.now() + 3 * WAIT; ; await sleep(250)) {
      try {
        await page.goto(`${origin}/`);
        break;
      } catch (error) {
        if (Date.now() > end) throw new Error(`the daemon does not serve: ${error.message}`);
      }
    }
    await shows("Get Started");
  });
  await step("setup: providers", async () => {
    await click("Get Started");
    await shows("AI Providers");
    await page.getByText("Claude", { exact: true }).first().click();
    await page.getByText("OpenCode", { exact: true }).click();
    await page.locator("input[type=password]").fill(`sk-${"invented-key-for-a-recording"}`);
  });
  await step("setup: project", async () => {
    await click("Next");
    await shows("Unity Project");
    await page.locator("input[type=text]").first().fill(world.project);
    await click("Validate");
  });
  await step("setup: channel", async () => {
    await click("Next");
    await shows("Channel & Settings");
    await page.getByText("Enabled", { exact: true }).first().click();
  });
  await step("setup: review", async () => {
    await click("Next");
    await shows("Review & Save");
  });
  await step("setup: saved, the app is up", async () => {
    await click("Save Configuration");
    await waitFor("the app", async () => (await text()).includes("Connected") && !(await text()).includes("Review & Save"));
    await shows("Welcome to Strada");
  });
  await step("chat: a streamed answer", async () => {
    await send("Say hello");
    await shows("It streams in pieces.");
    await showsNot("Stop\n");
    await got("markdown");
  });
  // The portal gets the answer whole; while the model's stream is held it shows the progress line.
  await step("chat: an answer held back", async () => {
    await send("[[hold]] tell me something long");
    await waitFor("the held call", async () => sink.held.length > 0);
    await shows("Stage:");
  });
  await step("chat: stopped", async () => {
    await click("Stop generating");
    await waitFor("no stop button", async () => (await page.getByRole("button", { name: "Stop generating" }).count()) === 0);
    sink.release();
  });
  await step("chat: asked again", async () => {
    await send("Say hello again");
    await times("It streams in pieces.", 2);
    await got("markdown");
  });
  await step("upload: files chosen", async () => {
    await page.locator("input[type=file]").first().setInputFiles([
      { name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("Invented notes: the player jumps twice.\n") },
      { name: "dot.png", mimeType: "image/png", buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64") },
      { name: "plan.docx", mimeType: "application/vnd.openxmlformats-officedocument.wordprocessingml.document", buffer: Buffer.from("PK invented") },
    ]);
    await shows("notes.txt");
  });
  await step("upload: sent", async () => {
    await send("Read the attached files");
    await times("It streams in pieces.", 3);
    await got("supervisor:complete");
    await got("markdown");
    await shows("100%");
  });
  await step("goal: submitted", async () => {
    sink.arm();
    await send("/goal build a small platformer [[hold]]");
    await shows("Goal submitted");
    await waitFor("the held call", async () => sink.held.length > 0);
  });
  await step("monitor: a running goal", async () => {
    await click("Monitor", { exact: true });
    await shows("Executing");
  });
  await step("monitor: kanban", async () => {
    await click("Kanban");
  });
  await step("monitor: the goal is done", async () => {
    sink.release();
    await shows("100%");
    await got("markdown");
  });
  await step("monitor: a second goal running", async () => {
    sink.arm();
    await send("/goal build a pause menu [[hold]]");
    await waitFor("the held call", async () => sink.held.length > 0);
    await click("Monitor", { exact: true });
    await shows("Executing");
  });
  await step("monitor: its node picked", async () => {
    await page.locator(".react-flow__node").first().click({ timeout: WAIT });
  });
  await step("monitor: stopped", async () => {
    await click("Close", { exact: true });
    await click("Cancel", { exact: true });
  });
  await step("monitor: what stopping left", async () => {
    sink.release();
    await shows("100%");
    await got("markdown");
  });
  await step("campaign card", async () => {
    await page.goto(`${origin}/admin/dashboard`);
    await shows("campaign_seeded");
    await shows("SYSTEM HEALTH");
  });
  await step("campaign card: measured", async () => {
    await click("Measure now");
    await shows("Measure now");
  });
  await step("settings", async () => {
    await page.goto(`${origin}/admin/settings`);
    await shows("TODAY'S BREAKDOWN");
  });
  for (const section of ["Providers", "Agents", "Daemon", "Unity MCP", "Voice", "Persona", "Learning", "Rate Limits", "Routing", "Advanced"]) {
    await step(`settings: ${section}`, async () => {
      await click(new RegExp(`${section}$`));
    });
  }
  await step("settings: autonomy switched on", async () => {
    await page.locator("main button").filter({ hasText: /^$/ }).first().click({ timeout: WAIT });
    await shows("Autonomous mode enabled");
  });
  await step("settings: a budget changed", async () => {
    await click(/Budget$/);
    await shows("TODAY'S BREAKDOWN");
    await click("Unlimited");
    await page.locator("main input").first().fill("7");
    await click("Save");
    await shows("Budget settings updated");
  });
  for (const path of ["config", "tools", "channels", "sessions", "logs", "identity", "personality", "memory", "vaults", "office", "skills"]) {
    await step(`page: ${path}`, visit(`/admin/${path}`));
  }
  await step("page: setup, once configured", visit("/setup"));
  await step("page: one that is not there", visit("/nowhere"));
  await step("page: chat, read again", async () => {
    await page.goto(`${origin}/`);
    await shows("Connected");
    await shows("Say hello again");
  });
  for (const mode of ["Canvas", "Code", "Vaults"]) {
    await step(`mode: ${mode}`, async () => {
      await click(mode, { exact: true });
    });
  }
  await step("connection: dropped", async () => {
    await click("Chat", { exact: true });
    await shows("Connected");
    const open = sockets.splice(0);
    for (const { ws, server } of open) {
      await server.close({ code: 1001 }).catch(() => {});
      await ws.close({ code: 1001 }).catch(() => {});
    }
    await waitFor("a new socket", async () => sockets.length > 0);
    await shows("Connected");
  });
  await step("connection: used after the drop", async () => {
    await send("Say hello after the drop");
    await shows("Say hello after the drop");
    await waitFor("an answer after it", async () => /after the drop[\s\S]*It streams in pieces\./.test(await text()));
    await got("markdown");
  });
} catch (error) {
  if (!(error instanceof Enough)) failure = error;
}

// What the model was asked for what a person sent: the message and what an upload added to it.
// The daemon's own prompts (plans, decompositions) are not kept.
const PERSON = ["Say hello", "[[hold]]", "Read the attached files", "build a "];
const asked = sink.requests
  .filter((request) => request.method === "POST")
  .map((request) => mask(request.last.split("\n\n[Turn context")[0].split("\n\n## ")[0]))
  .filter((message) => PERSON.some((start) => message.startsWith(start)));
writeFileSync(out, `${JSON.stringify({ steps, asked: [...new Set(asked)].sort() }, null, 2)}\n`);
if (failure) {
  process.stderr.write(`${failure.stack}\n--- page\n${await text().catch(() => "?")}\n--- daemon\n${daemon.output().slice(-4000)}\n--- log\n${log(world).split("\n").filter((line) => /warn|error/i.test(line)).slice(-40).join("\n")}\n`);
}
await browser.close();
await daemon.stop();
await sink.close();
remove(world);
process.exit(failure ? 1 : 0);
