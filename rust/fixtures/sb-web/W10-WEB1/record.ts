// Records the original's web channel: what its sockets and HTTP clients receive, what it hands
// the message handler, the workspace bus and the feedback port, and what it logs.
//
// It listens on loopback, so it is not run through `record.mjs`, which refuses that. It cuts the
// network off but for 127.0.0.1 itself. Run it from the repository root with a scrubbed
// environment:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 \
//     node --import tsx rust/fixtures/sb-web/W10-WEB1/record.ts rust/fixtures/sb-web/W10-WEB1/transcripts.json
import dns from "node:dns";
import net from "node:net";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { EventEmitter } from "node:events";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createHash } from "node:crypto";

const childProcess = createRequire(import.meta.url)("node:child_process");
const listen = net.Server.prototype.listen;
const lookup = dns.lookup;
fence((what: string) => new Error(`sb-replay: no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");
// Listening looks the address up, which is allowed for the loopback literal alone.
dns.lookup = ((host: string, ...rest: any[]) => {
  if (host !== "127.0.0.1") throw new Error(`sb-replay: no network while recording (lookup ${host})`);
  return (lookup as any)(host, ...rest);
}) as never;
net.Server.prototype.listen = function (this: net.Server, ...args: any[]) {
  return (listen as any).apply(this, args);
} as never;
syncBuiltinESMExports();

const repository = resolve(import.meta.dirname, "../../../..");
const out = resolve(process.argv[2]!);
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-web-")));
process.chdir(root);

const src = pathToFileURL(resolve(repository, "src")).href;
await import(`${src}/core/database-backup.js`);
const { createLogger, getLogRingBuffer, getLogger } = await import(`${src}/utils/logger.js`);
createLogger("debug", join(root, "record.log"));
const { WebChannel } = await import(`${src}/channels/web/channel.js`);

type Step = Record<string, any>;

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
const SETTLE = 120;

/** A raw client: what it receives is cut into the response head and the frames. */
class Client {
  buffer = Buffer.alloc(0);
  got: string[] = [];
  upgraded = false;
  socket: net.Socket;
  constructor(port: number) {
    this.socket = net.connect({ port, host: "127.0.0.1" });
    this.socket.on("data", (chunk) => {
      this.buffer = Buffer.concat([this.buffer, chunk]);
      this.parse();
    });
    this.socket.on("end", () => this.got.push("eof"));
    this.socket.on("error", () => this.got.push("error"));
  }
  parse() {
    if (!this.upgraded) {
      const end = this.buffer.indexOf("\r\n\r\n");
      if (end < 0) return;
      const head = this.buffer.subarray(0, end + 4).toString("latin1");
      this.got.push(`head:${head}`);
      this.buffer = this.buffer.subarray(end + 4);
      if (!head.startsWith("HTTP/1.1 101")) return;
      this.upgraded = true;
    }
    for (;;) {
      if (this.buffer.length < 2) return;
      const opcode = this.buffer[0]! & 0x0f;
      let length = this.buffer[1]! & 0x7f;
      let at = 2;
      if (length === 126) {
        if (this.buffer.length < 4) return;
        length = this.buffer.readUInt16BE(2);
        at = 4;
      } else if (length === 127) {
        if (this.buffer.length < 10) return;
        length = Number(this.buffer.readBigUInt64BE(2));
        at = 10;
      }
      if (this.buffer.length < at + length) return;
      const payload = this.buffer.subarray(at, at + length);
      this.buffer = this.buffer.subarray(at + length);
      if (opcode === 1) this.got.push(`text:${payload.toString()}`);
      else if (opcode === 8) {
        this.got.push(`close:${payload.length >= 2 ? payload.readUInt16BE(0) : ""}:${payload.subarray(2).toString()}`);
        // Answer the close as a browser does.
        this.socket.write(frame(8, payload));
      } else if (opcode === 9) {
        this.got.push("ping");
      } else this.got.push(`op${opcode}:${payload.toString("hex")}`);
    }
  }
}

/** A masked client frame. */
function frame(opcode: number, payload: Buffer, fin = true): Buffer {
  const length = payload.length;
  const head =
    length < 126 ? Buffer.from([0, 0x80 | length]) : length < 65536 ? Buffer.from([0, 0xfe, length >> 8, length & 255]) : Buffer.alloc(10);
  if (length >= 65536) {
    head[1] = 0xff;
    head.writeBigUInt64BE(BigInt(length), 2);
  }
  head[0] = (fin ? 0x80 : 0) | opcode;
  const mask = Buffer.from([1, 2, 3, 4]);
  const body = Buffer.from(payload);
  for (let i = 0; i < body.length; i++) body[i]! ^= mask[i & 3]!;
  return Buffer.concat([head, mask, body]);
}

/** One HTTP exchange: everything the server sends until it closes, chunks listed apart. */
function exchange(port: number, request: Buffer): Promise<any> {
  return new Promise((done) => {
    const socket = net.connect({ port, host: "127.0.0.1" });
    let data = Buffer.alloc(0);
    const finish = () => {
      clearTimeout(timer);
      socket.destroy();
      const end = data.indexOf("\r\n\r\n");
      if (end < 0) return done({ head: data.toString("latin1") });
      const head = data.subarray(0, end + 4).toString("latin1");
      let rest = data.subarray(end + 4);
      // A large body stands as its digest.
      const short = (bytes: Buffer) =>
        bytes.length > 4000 ? `sha256:${createHash("sha256").update(bytes).digest("hex")} ${bytes.length}` : bytes.toString("latin1");
      if (!/transfer-encoding: chunked/i.test(head)) return done({ head, body: short(rest) });
      const chunks: string[] = [];
      for (;;) {
        const line = rest.indexOf("\r\n");
        const size = parseInt(rest.subarray(0, line).toString(), 16);
        if (line < 0 || !size) break;
        chunks.push(short(rest.subarray(line + 2, line + 2 + size)));
        rest = rest.subarray(line + 2 + size + 2);
      }
      done({ head, chunks, tail: rest.toString("latin1") });
    };
    const timer = setTimeout(finish, 3000);
    socket.on("data", (chunk) => (data = Buffer.concat([data, chunk])));
    socket.on("close", finish);
    socket.on("error", () => {});
    socket.write(request);
  });
}

/**
 * Bytes as they are, in `parts` a moment apart, then a half close when `end` is set: everything
 * the server sends within `hold` ms and whether it closed.
 */
function rawExchange(port: number, parts: Buffer[], end: boolean, hold: number): Promise<any> {
  return new Promise((done) => {
    const socket = net.connect({ port, host: "127.0.0.1", allowHalfOpen: true });
    let data = Buffer.alloc(0);
    let closed = false;
    const finish = () => {
      clearTimeout(timer);
      socket.destroy();
      // A long run of one character stands as its length.
      done({ raw: data.toString("latin1").replace(/([a-z])\1{99,}/g, (run, char) => `<${char} x ${run.length}>`), closed });
    };
    const timer = setTimeout(finish, hold);
    const over = () => ((closed = true), finish());
    socket.on("data", (chunk) => (data = Buffer.concat([data, chunk])));
    socket.on("end", over);
    socket.on("error", over);
    void (async () => {
      for (const [index, part] of parts.entries()) {
        if (index > 0) await sleep(40);
        socket.write(part);
      }
      if (end) socket.end();
    })();
  });
}

/** `{{a.chatId}}`, `{{port}}`, `{{rep:x:100}}`. */
function fill(value: any, vars: Record<string, string>): any {
  if (typeof value === "string") {
    return value.replace(/\{\{([^}]+)\}\}/g, (_, name: string) => {
      if (name.startsWith("rep:")) {
        const [, piece, times] = name.split(":");
        return piece!.repeat(Number(times));
      }
      return vars[name] ?? `{{${name}}}`;
    });
  }
  if (Array.isArray(value)) return value.map((item) => fill(item, vars));
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, fill(item, vars)]));
  }
  return value;
}

/** No npm runs: a check's child is this stand-in, which plays the named outcome. */
function fakeSpawn(mode: string, event: (value: unknown) => void) {
  childProcess.spawn = ((command: string, args: string[], options: any) => {
    event({ spawn: command, args, cwd: options.cwd, env: Object.keys(options.env).sort(), timeout: options.timeout, killSignal: options.killSignal });
    const child = Object.assign(new EventEmitter(), {
      stdout: new EventEmitter(),
      stderr: new EventEmitter(),
      kill: (signal: string) => (event({ kill: signal }), true),
    });
    const lines = (n: number) => Array.from({ length: n }, (_, i) => `line ${i}\r\n`).join("");
    setTimeout(() => {
      if (mode === "error") {
        child.emit("error", new Error("spawn npm ENOENT"));
        child.emit("close", -2, null);
        return;
      }
      if (mode === "signal") return child.emit("close", null, "SIGTERM");
      if (mode === "killed") return child.emit("close", null, "SIGKILL");
      if (mode === "long") {
        child.stdout.emit("data", Buffer.from(lines(30) + "é".repeat(40000)));
        child.stdout.emit("data", Buffer.from("never kept"));
        child.stderr.emit("data", Buffer.from("x".repeat(5000)));
        return child.emit("close", 1, null);
      }
      if (mode === "silent") return child.emit("close", 0, null);
      if (args[1] === "test") {
        child.stderr.emit("data", Buffer.from("failing line\n"));
        return child.emit("close", 3, null);
      }
      child.stdout.emit("data", Buffer.from(`fake npm ${args.join(" ")}\nbuilt\n`));
      child.emit("close", 0, null);
    }, 400);
    return child;
  }) as never;
  syncBuiltinESMExports();
}

async function run(scenario: any): Promise<unknown[]> {
  const setup = scenario.setup ?? {};
  const dir = join(root, String(scenario.name).replace(/[^a-z0-9]+/gi, "-"));
  mkdirSync(join(dir, "static", "assets"), { recursive: true });
  for (const [name, text] of Object.entries<string>(setup.files ?? {})) writeFileSync(join(dir, name), text);
  process.chdir(dir);
  process.env["PATH"] = "/usr/bin:/bin";
  process.env["WEB_TRUSTED_ORIGINS"] = setup.env?.WEB_TRUSTED_ORIGINS ?? "";
  process.env["SECRET_API_KEY"] = "not-for-children";

  let events: unknown[] = [];
  const event = (value: unknown) => events.push(value);
  fakeSpawn(setup.npm ?? "ok", event);

  // The dashboard the proxy forwards to.
  const dashboard = net.createServer((socket) => {
    let data = "";
    socket.on("error", () => {});
    socket.on("data", (chunk) => {
      data += chunk.toString("latin1");
      const end = data.indexOf("\r\n\r\n");
      if (end < 0) return;
      const length = Number(/content-length: (\d+)/i.exec(data)?.[1] ?? 0);
      if (data.length < end + 4 + length) return;
      const [line, ...headers] = data.slice(0, end).split("\r\n");
      const kept = headers.filter((h) => /^(authorization|origin|referer|x-strada|content-type|content-length|cache-control|pragma|accept:)/i.test(h)).map((h) => h.toLowerCase().startsWith("x-") ? h : h).sort();
      event({ dashboard: line, headers: kept, body: data.length > end + 4 + 200 ? `${data.length - end - 4} bytes` : data.slice(end + 4) });
      const reply = /reply=(\w+)/.exec(line!)?.[1];
      if (reply !== undefined) {
        const canned = setup.replies[reply];
        if (canned !== "hang") socket.end(Buffer.from(fill(canned, { dashboardPort: String((dashboard.address() as net.AddressInfo).port) }), "latin1"));
        return;
      }
      const status = /status=(\d+)/.exec(line!)?.[1] ?? "200";
      const body = '{"from":"dashboard"}';
      socket.end(`HTTP/1.1 ${status} X\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n${body}`);
    });
  });
  await new Promise<void>((done) => dashboard.listen(0, "127.0.0.1", done));
  const dashboardPort = setup.noDashboard ? 1 : (dashboard.address() as net.AddressInfo).port;

  const channel = new WebChannel(0, dashboardPort, {
    bindHost: "127.0.0.1",
    ...(setup.token ? { dashboardAuthToken: setup.token } : {}),
    ...(setup.trustedOrigins ? { trustedOrigins: setup.trustedOrigins } : {}),
    ...(setup.allowedHosts ? { allowedHosts: setup.allowedHosts } : {}),
  }) as any;
  // The packaged directory holds only the placeholder; a built portal elsewhere in the
  // checkout must not take its place.
  channel.staticDir = setup.packagedStatic ? `${repository}/src/channels/web/static` : (setup.staticDir ?? join(dir, "static"));

  if (setup.handler !== "none") {
    channel.onMessage(async (msg: any) => {
      event({
        handler: {
          channelType: msg.channelType,
          chatId: msg.chatId,
          conversationId: msg.conversationId,
          userId: msg.userId,
          text: msg.text.length > 200 ? `${msg.text.length} units: ${msg.text.slice(-120)}` : msg.text,
          attachments: msg.attachments?.map((a: any) => ({ type: a.type, name: a.name, mimeType: a.mimeType, size: a.size, data: a.data.toString("base64") })) ?? null,
        },
      });
      if (setup.slow) {
        await sleep(setup.slow);
        event({ handled: msg.text });
      }
      if (msg.text.includes("FAIL") || setup.handler === "fail") throw new Error("request timed out while asking the provider");
    });
  }
  if (setup.bus !== "none") {
    channel.setWorkspaceBusEmitter((name: string, payload: unknown) => {
      event({ bus: name, payload });
      return setup.bus === "subscribed" ? true : undefined;
    });
  }
  if (setup.resolver) {
    channel.setTaskOwnerResolver(async (taskId: string) => {
      event({ resolve: taskId });
      if (setup.slow) await sleep(setup.slow);
      if (setup.resolver[taskId] === "throw") throw new Error("store is down");
      const owner = setup.resolver[taskId];
      return owner === undefined ? null : (vars[owner] ?? owner);
    });
  }
  if (setup.provider) {
    channel.setBuildStatusProvider(async ({ measure }: { measure: boolean }) => {
      event({ provider: measure });
      if (setup.slow) await sleep(setup.slow);
      if (setup.provider === "fail") throw new Error("measurement failed");
      return { measured: measure, gate: "green" };
    });
  }
  channel.setFeedbackHandler({
    recordResponse: (chatId: string, messageRef: string, attribution: unknown) => event({ recordResponse: chatId, messageRef, attribution }),
    react: (type: string, target: unknown, userId: string, source: string) => (event({ react: type, target, userId, source }), true),
  });
  if (setup.postSetup) {
    channel.setPostSetupBootstrapHandler(async (context: any) => event({ bootstrap: context }));
  }

  await channel.connect();
  const port: number = channel.server.address().port;
  const vars: Record<string, string> = { port: String(port), root: dir, dashboardPort: String(dashboardPort) };
  const clients: Record<string, Client> = {};
  const streams: string[] = [];
  const transcript: unknown[] = [];
  let marks = 0;
  const mark = () => getLogger().info(`~mark~${scenario.name}~${++marks}`);
  mark();

  const capture = () => {
    for (const [name, client] of Object.entries(clients)) {
      for (const item of client.got) {
        if (!item.startsWith("text:")) continue;
        let parsed: any;
        try {
          parsed = JSON.parse(item.slice(5));
        } catch {
          continue;
        }
        if (parsed.type === "connected") {
          for (const key of ["chatId", "reconnectToken", "profileId", "profileToken"]) {
            if (parsed[key]) vars[`${name}.${key}`] = parsed[key];
          }
        }
        if (parsed.type === "confirmation") vars["confirmId"] = parsed.confirmId;
        if (parsed.type === "attachment") vars["href"] = parsed.href;
        if (parsed.messageId) vars[`${name}.messageId`] = parsed.messageId;
      }
    }
  };

  const api = async (method: string, args: any[]) => {
    switch (method) {
      case "sendAttachment": {
        const [chatId, spec] = args;
        const attachment = { ...spec, ...(spec.dataText !== undefined ? { data: Buffer.from(spec.dataText) } : {}) };
        delete attachment.dataText;
        return channel.sendAttachment(chatId, attachment);
      }
      case "requestConfirmation":
        void channel.requestConfirmation(args[0]).then((answer: string) => event({ confirmed: answer }));
        return;
      case "startStreamingMessage": {
        const id = await channel.startStreamingMessage(args[0]);
        vars["streamId"] = id;
        streams.push(id);
        return;
      }
      case "sendMarkdownDelivered":
        return event({ delivered: await channel.sendMarkdownDelivered(args[0], args[1]) });
      case "claimsChatId":
        return event({ claims: channel.claimsChatId(args[0]) });
      case "instanceStandingOf":
        return event({ standing: channel.instanceStandingOf(args[0]) ?? null });
      case "broadcastRaw":
        return channel.broadcastRaw(typeof args[0] === "string" ? args[0] : JSON.stringify(args[0]));
      case "disconnect":
        return channel.disconnect();
      default:
        return channel[method](...args);
    }
  };

  for (const [index, raw] of (scenario.steps as Step[]).entries()) {
    const step = fill(raw, vars);
    if (step.open !== undefined) {
      const client = new Client(port);
      clients[step.open] = client;
      const headers: Record<string, string> = {
        Host: `127.0.0.1:${port}`,
        Upgrade: "websocket",
        Connection: "Upgrade",
        "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==",
        "Sec-WebSocket-Version": "13",
        ...step.headers,
      };
      client.socket.write(`GET ${step.path ?? "/ws"} HTTP/1.1\r\n${Object.entries(headers).map(([k, v]) => `${k}: ${v}\r\n`).join("")}\r\n`);
    } else if (step.send !== undefined) {
      const text = step.text ?? JSON.stringify(step.json);
      clients[step.send]!.socket.write(frame(1, Buffer.from(text)));
    } else if (step.burst !== undefined) {
      clients[step.burst]!.socket.write(Buffer.concat(step.frames.map((f: any) => frame(1, Buffer.from(typeof f === "string" ? f : JSON.stringify(f))))));
    } else if (step.bytes !== undefined) {
      clients[step.bytes]!.socket.write(Buffer.from(step.hex, "hex"));
    } else if (step.frame !== undefined) {
      clients[step.frame]!.socket.write(frame(step.opcode, Buffer.from(step.text ?? ""), step.fin ?? true));
    } else if (step.drop !== undefined) {
      clients[step.drop]!.socket.destroy();
    } else if (step.http !== undefined) {
      const body = Buffer.from(step.body ?? "");
      const lines = [step.http, ...(step.headers ?? []), ...(step.noHost ? [] : [`Host: ${step.host ?? `127.0.0.1:${port}`}`]), ...(step.body === undefined ? [] : [`Content-Length: ${body.length}`]), "Connection: close"];
      events.push({ response: await exchange(port, Buffer.concat([Buffer.from(`${lines.join("\r\n")}\r\n\r\n`, "latin1"), body])) });
      if (step.saveStatus) vars[step.saveStatus] = "";
    } else if (step.raw !== undefined) {
      const parts = (Array.isArray(step.raw) ? step.raw : [step.raw]).map((part: string) => Buffer.from(part, "latin1"));
      events.push({ response: await rawExchange(port, parts, step.end === true, step.hold ?? 700) });
    } else if (step.call !== undefined) {
      try {
        await api(step.call, step.args ?? []);
      } catch (error: any) {
        event({ threw: error.message });
      }
    }
    await sleep(step.wait ?? SETTLE);
    capture();
    const got = Object.fromEntries(Object.entries(clients).map(([name, client]) => [name, client.got.splice(0)]).filter(([, list]) => (list as string[]).length));
    mark();
    const ring = getLogRingBuffer();
    const at = (n: number) => ring.findLastIndex((entry: any) => entry.message === `~mark~${scenario.name}~${n}`);
    const logs = ring.slice(at(marks - 1) + 1, at(marks)).map((entry: any) => [entry.level, entry.message, entry.meta ?? null]);
    transcript.push({ step: index, got, events: events.splice(0), logs });
  }

  for (const client of Object.values(clients)) client.socket.destroy();
  await channel.disconnect().catch(() => {});
  dashboard.close();
  process.chdir(root);
  return mask(transcript, { root: dir, port: String(port), dashboardPort: String(dashboardPort) });
}

/** Replaces what differs from run to run, by first appearance. */
function mask(transcript: unknown[], vars: Record<string, string>): unknown[] {
  const table = (kind: string) => {
    const seen = new Map<string, string>();
    return (value: string) => seen.get(value) ?? (seen.set(value, `<${kind}${seen.size + 1}>`), `<${kind}${seen.size}>`);
  };
  const uuid = table("uuid");
  const secret = table("secret");
  const file = table("file");
  const text = (value: string) =>
    value
      .split(vars["root"]!).join("<ROOT>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, uuid)
      .replace(/(?<![A-Za-z0-9_-])[A-Za-z0-9_-]{43}(?=x?(?![A-Za-z0-9_-]))/g, secret)
      .replace(/(?<=\/attachments\/|attachment \\?")[A-Za-z0-9_-]{24}/g, file)
      .replace(new RegExp(`(?<=:|port=|Port":)${vars["port"]}(?![0-9])`, "g"), "<PORT>")
      .replace(new RegExp(`(?<=:|Port":)${vars["dashboardPort"]}(?![0-9])`, "g"), "<DASHBOARD>")
      .replace(/Date: [^\r\n]*GMT/g, "Date: <DATE>")
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<ISO>")
      .replace(/(timestamp":)\d{13}/g, "$1<NOW>")
      .replace(/(?:[0-9a-f]+\r\n(?=\{"status":"[a-z]+","timestamp"))?(\{"status":"[a-z]+","timestamp":"<ISO>","channel":"web","uptime":)[0-9.]+/g, "$1<UPTIME>")
      .replace(/(uptime":)[0-9.]+/g, "$1<UPTIME>");
  const walk = (value: any, key?: string): any => {
    if (typeof value === "string") return text(value);
    if (key === "dashboardPort" && value === Number(vars["dashboardPort"])) return "<DASHBOARD>";
    if (key === "timestamp" && typeof value === "number") return "<NOW>";
    if (Array.isArray(value)) return value.map((item) => walk(item));
    if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, item]) => [k, walk(item, k)]));
    return value;
  };
  return walk(JSON.parse(JSON.stringify(transcript)));
}

const { scenarios } = await import(pathToFileURL(resolve(repository, process.argv[3] ?? "rust/fixtures/sb-web/W10-WEB1/scenarios.ts")).href);
const record = recorder("sb-web/W10-WEB1");
for (const scenario of scenarios) {
  const transcript = await run(scenario);
  record.case(scenario.name, "scenario", scenario, () => transcript);
}
record.write(out);
try {
  rmSync(root, { recursive: true, force: true });
} catch (error) {
  // Windows removes neither the current folder nor an open log.
  if (process.platform !== "win32") throw error;
}
process.exit(0);
