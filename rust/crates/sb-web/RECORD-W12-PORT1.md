# W12-PORT1: the portal in a real browser on both engines

- Start: Sat Jan  2 11:48:55 UTC 2027

## Items

| id | ended | proof |
|---|---|---|
| M6.3 | test added: the port, started as `STRADA_ENGINE=rust strada start --channel web` starts it, was driven in a real (headless Chromium) browser on Linux and macOS and showed what the original shows. Not on Windows: the Rust engine has no Windows build (`scripts/native-binary.mjs`, `handOff`, refuses `win32`), so only the original was driven there. | `rust/crates/sb-app/tests/portal_browser.rs`; runs below |
| W10-WEB1.1 | test added: chat, file upload and the monitor board are steps of the same journey. Closes the "Opening the portal in a real browser" line under "Waiting" in `RECORD-W10-WEB1.md`. | steps `chat: *`, `upload: *`, `goal: submitted`, `monitor: *` |
| F187.1 | test added: chat, monitor and settings on the Rust daemon. | steps `settings*`, and the above |

No difference between the original and the port was found in the journey, so no product code
changed.

## The journey

`rust/fixtures/sb-web/W12-PORT1/drive.mjs`, 54 steps, the same script for both daemons, each in a
throwaway install and home with a local model endpoint (`sink.mjs`):

first start, the setup wizard to the running app; a chat answer; an answer held back, stopped,
asked again; three files chosen (one refused) and sent; a goal on the monitor board (DAG,
Kanban, done); a second goal, its node inspected, Cancel; the campaign card and "Measure now";
every settings section, autonomy switched on, a budget changed; every admin page, `/setup` once
configured, a page that is not there; the Canvas, Code and Vaults modes; the socket dropped, a new
one, and a message after it.

Each step keeps the page's text, its console errors, its requests (method, address, status), the
kinds of socket frames sent and received, and the file keeps what the model was asked for what a
person sent. Ids, times, durations, ports and folders are masked; what is a matter of time (the
progress stream of a slow turn, notices that leave by themselves, what is refused while the wizard
hands its port over, the order of the daemon's log page) is left out, each at its place in
`drive.mjs` with the reason.

What it does not do: any browser but Chromium; approving a campaign (the card shows a seeded one,
`seed-campaign.ts`); editing on the canvas or in the code panel; voice.

## Run it

    npm ci && npm --prefix web-portal ci && npm --prefix web-portal run build
    cd rust && cargo test -p sb-app --test portal_browser -- --ignored

The test is ignored by default: it needs the built portal, `node_modules` and a Chromium
(`SB_BROWSER_EXECUTABLE`, else `/opt/pw-browsers/chromium`, else Playwright's own).
`SB_PORTAL_ORIGINAL=<file>` compares with a side of the original taken on the same machine
(`node drive.mjs original <file>`). The original's recording is `portal.json(.zst)` (`record.ts`,
Node 26.15.0).
