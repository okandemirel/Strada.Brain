// Times both daemons' boot on the same homes, with one probe from outside for both:
// until the web port answers, until the first chat answer, and the slowest answer of `/health`
// asked every 50 ms from then until the daemon's output stands still (the index being built).
//
//   node boot-time.mjs <repository> <rust strada binary> <empty|vault|history> [runs]
//
// <repository> is an install as it is shipped: `package.json`, `src/`, `dist/` (`npm run build`
// first) and `node_modules`, with the Rust program somewhere under it. Providers are answered
// here, on loopback.
import { spawn, execFileSync } from "node:child_process";
import { appendFileSync, chmodSync, cpSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const [repository, binary, home, runs = "3"] = process.argv.slice(2);
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

const vector = Array.from({ length: 768 }, (_, i) => (i % 7) / 10);
const sink = createServer((request, response) => {
  const chunks = [];
  request.on("data", (chunk) => chunks.push(chunk));
  request.on("end", () => {
    let body;
    if (request.url.includes("embed")) {
      const asked = JSON.parse(Buffer.concat(chunks).toString() || "{}");
      const many = [asked.input ?? asked.prompt ?? ""].flat().length;
      body = { embeddings: Array(many).fill(vector), embedding: vector, data: Array.from({ length: many }, (_, index) => ({ index, embedding: vector })) };
    } else if (request.url.includes("chat")) {
      const message = { role: "assistant", content: "Recorded reply." };
      body = { id: "c1", object: "chat.completion", model: "invented-model", choices: [{ index: 0, message, finish_reason: "stop" }], usage: { prompt_tokens: 10, completion_tokens: 3, total_tokens: 13 }, message, done: true };
    } else {
      body = { models: [{ name: "invented-model" }], data: [{ id: "invented-model" }] };
    }
    response.setHeader("content-type", "application/json");
    response.end(JSON.stringify(body));
  });
});
await new Promise((done) => sink.listen(0, "127.0.0.1", done));
const sinkOrigin = `http://127.0.0.1:${sink.address().port}`;

const freePort = () =>
  new Promise((done) => {
    const server = net.createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => done(port));
    });
  });

const place = realpathSync(mkdtempSync(join(tmpdir(), "sb-boot-")));

// `repository` is the install both start from: what is indexed of it is in `<repository>/.strada`,
// which goes with each fresh home, so that every run builds its indexes.
function fresh() {
  rmSync(join(repository, ".strada"), { recursive: true, force: true });
  const root = join(place, "root");
  rmSync(root, { recursive: true, force: true });
  mkdirSync(join(root, "project", "Assets"), { recursive: true });
  mkdirSync(join(root, "project", "ProjectSettings"), { recursive: true });
  writeFileSync(join(root, "project", "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.1f1\n");
  mkdirSync(join(root, "home", "fakes"), { recursive: true });
  for (const name of ["claude", "codex", "gh", "npm", "dotnet"]) writeFileSync(join(root, "home", "fakes", name), `#!/bin/sh\nexit ${name === "npm" ? 0 : 1}\n`);
  cpSync(join(import.meta.dirname, "../W10-BOOT2/fake-git.sh"), join(root, "home", "fakes", "git"));
  for (const name of ["claude", "codex", "gh", "npm", "dotnet", "git"]) chmodSync(join(root, "home", "fakes", name), 0o755);
  return root;
}

function environment(root, web, vault) {
  return {
    PATH: `${root}/home/fakes:${dirname(process.execPath)}:/usr/bin:/bin`,
    HOME: `${root}/home`,
    USERPROFILE: `${root}/home`,
    STRADA_HOME: `${root}/home/.strada`,
    TMPDIR: place,
    TZ: "UTC",
    LANG: "en_US.UTF-8",
    UNITY_PROJECT_PATH: `${root}/project`,
    PROVIDER_CHAIN: "ollama",
    OLLAMA_BASE_URL: sinkOrigin,
    OLLAMA_MODEL: "invented-model",
    EMBEDDING_PROVIDER: "ollama",
    RAG_ENABLED: "false",
    DASHBOARD_ENABLED: "false",
    LOG_LEVEL: "info",
    MEMORY_DB_PATH: `${root}/home/memory`,
    WEB_CHANNEL_PORT: String(web),
    FRAMEWORK_PROMPT_MAX_CHARS: "2000",
    STRADA_SOURCE_CHECKOUT: "false",
    STRADA_VAULT_ENABLED: String(vault),
    STRADA_VAULT_SELF_ENABLED: String(vault),
  };
}

async function start(engine, root, web, vault, talk) {
  const args = ["start", "--channel", "web"];
  const began = performance.now();
  const env = environment(root, web, vault);
  const child =
    engine === "node"
      ? spawn(process.execPath, [join(repository, "dist/index.js"), ...args], { cwd: join(root, "project"), env })
      : spawn(binary, args, { cwd: join(root, "project"), env: { ...env, STRADA_ENGINE: "rust" } });
  let output = "";
  let grew = performance.now();
  for (const stream of [child.stdout, child.stderr])
    stream.on("data", (d) => {
      // Each piece of output with the seconds it came after the start, for a profile by hand.
      if (process.env.SB_BOOT_LOG) appendFileSync(process.env.SB_BOOT_LOG, String(d).replace(/^/gm, `${((performance.now() - began) / 1000).toFixed(3)} `));
      output += d;
      grew = performance.now();
    });
  let exited = false;
  child.on("exit", () => (exited = true));
  const since = () => (performance.now() - began) / 1000;
  const giveUp = (what) => {
    if (exited || since() > 900) throw new Error(`${engine}: ${what}\n${output.slice(-3000)}`);
  };
  try {
    return await talk({ since, giveUp, quiet: () => (performance.now() - grew) / 1000, output: () => output });
  } finally {
    child.kill("SIGTERM");
    for (let waited = 0; !exited && waited < 60_000; waited += 50) await pause(50);
    if (!exited) child.kill("SIGKILL");
  }
}

async function open(web) {
  return new Promise((done) => {
    const socket = new WebSocket(`ws://127.0.0.1:${web}/ws`, { headers: { origin: `http://127.0.0.1:${web}` } });
    const got = [];
    socket.addEventListener("message", (m) => got.push(String(m.data)));
    socket.addEventListener("open", () => done({ socket, got }));
    socket.addEventListener("error", () => done(undefined));
  });
}

async function measure(engine, root, vault) {
  const web = await freePort();
  return start(engine, root, web, vault, async ({ since, giveUp, quiet, output }) => {
    let connection;
    while (!(connection = await open(web))) {
      giveUp("the port never answered");
      await pause(20);
    }
    const port = since();
    let slowest = 0;
    let stop = false;
    const probing = (async () => {
      while (!stop) {
        const asked = performance.now();
        try {
          await (await fetch(`http://127.0.0.1:${web}/health`)).arrayBuffer();
          const took = performance.now() - asked;
          if (process.env.SB_BOOT_LOG && took > 200) appendFileSync(process.env.SB_BOOT_LOG, `${since().toFixed(3)} SLOW /health ${took.toFixed(0)}ms\n`);
          slowest = Math.max(slowest, took);
        } catch {}
        await pause(50);
      }
    })();
    const { socket, got } = connection;
    socket.send('{"type":"session_init"}');
    while (!got.some((f) => f.includes("profileToken"))) {
      giveUp("no identity");
      await pause(20);
    }
    socket.send('{"type":"message","text":"What does this project hold?","clientMessageId":"m1"}');
    while (!got.some((f) => f.includes("Recorded reply."))) {
      giveUp("no answer");
      await pause(20);
    }
    const answer = since();
    // Every vault that was registered says when its index is built. That takes minutes for an
    // install with all of `src/`, so it is waited for only when asked (`SB_BOOT_INDEX=1`); without
    // it `/health` is asked for twenty seconds of the indexing.
    const built = () => output().split("async init complete").length - 1;
    const whole = process.env.SB_BOOT_INDEX === "1";
    while (whole ? built() < Number(/"vaults":(\d+)/.exec(output())?.[1] ?? Infinity) : since() < answer + 20) {
      giveUp("an index was never built");
      await pause(50);
    }
    const index = since();
    stop = true;
    await probing;
    socket.close();
    return { port, answer, slowest, index };
  });
}

const vault = home === "vault";
const prepared = join(place, "prepared");
if (home === "history") {
  // A home the original wrote: three chat turns.
  const root = fresh();
  const web = await freePort();
  await start("node", root, web, false, async ({ giveUp }) => {
    let connection;
    while (!(connection = await open(web))) {
      giveUp("port");
      await pause(20);
    }
    const { socket, got } = connection;
    socket.send('{"type":"session_init"}');
    for (let i = 0; i < 3; i++) {
      while (!got.some((f) => f.includes("profileToken"))) await pause(20);
      const before = got.filter((f) => f.includes("Recorded reply.")).length;
      socket.send(JSON.stringify({ type: "message", text: `Question ${i}`, clientMessageId: `h${i}` }));
      while (got.filter((f) => f.includes("Recorded reply.")).length === before) {
        giveUp("answer");
        await pause(20);
      }
    }
    await pause(3000);
    socket.close();
  });
  cpSync(root, prepared, { recursive: true });
}
for (const engine of (process.env.SB_BOOT_ENGINES ?? "node,rust").split(",")) {
  for (let run = 0; run < Number(runs); run++) {
    const root = fresh();
    if (home === "history") cpSync(prepared, root, { recursive: true, force: true });
    const { port, answer, slowest, index } = await measure(engine, root, vault);
    console.log(`${home} ${engine} run ${run}: port ${port.toFixed(2)}s answer ${answer.toFixed(2)}s slowest /health ${slowest.toFixed(0)}ms ${process.env.SB_BOOT_INDEX === "1" ? "indexes built" : "probed until"} ${index.toFixed(1)}s`);
  }
}
rmSync(place, { recursive: true, force: true });
sink.close();
