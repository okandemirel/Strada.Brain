// Records the original's speech-to-text surface:
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-speech/W7-SPCH/record.ts rust/fixtures/sb-speech/W7-SPCH/cases.json
// SB_SEED draws other inputs and records them with the cases of heldout-cases.ts alone (the
// held-out fixture, heldout.json, is of SB_SEED=7001).
import { mkdirSync, readdirSync, readFileSync, rmSync, truncateSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { delimiter, join } from "node:path";
import { inJson, pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { standIn } from "../../../crates/sb-replay/node/standin.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";

const seed = process.env["SB_SEED"] === undefined ? undefined : Number(process.env["SB_SEED"]);
const rnd = random(seed ?? 1);
pin({ now: 1_700_000_000_000 });
// The retry jitter.
Math.random = () => 0;

const home = process.env["HOME"]!;
const project = join(home, "proj");
const fake = join(home, "fake-bin");
mkdirSync(join(project, "sub"), { recursive: true });
mkdirSync(join(project, "folder.ogg"), { recursive: true });
mkdirSync(fake, { recursive: true });

// On Windows the stand-ins are `.exe`s that run these scripts, which name their folder with `/`.
const windows = process.platform === "win32";
const shFake = windows ? fake.replaceAll("\\", "/") : fake;
const script = (name: string, body: string) => standIn(fake, name, body.replaceAll(fake, shFake));
script("which", `cat "${fake}/which.out"\nexit $(cat "${fake}/which.code")\n`);
// The original asks `where` on Windows.
if (windows) script("where", `cat "${fake}/which.out"\nexit $(cat "${fake}/which.code")\n`);
script(
  "ffmpeg",
  `for a; do echo "$a" >> "${fake}/ffmpeg.args"; if [ "$p" = "-i" ]; then cp "$a" "${fake}/ffmpeg.in"; fi; p=$a; done
case $(cat "${fake}/ffmpeg.mode") in
  fail) echo boom >&2; exit 1;;
  lines) printf 'one\\n\\ntwo  \\n' >&2; exit 3;;
  signal) kill -9 $$;;
  flood) head -c 1200000 /dev/zero | tr '\\0' x >&2; exit 1;;
  silent) exit 0;;
esac
cp "${fake}/ffmpeg.out" "$p"\n`,
);
process.env["PATH"] = `${fake}${delimiter}${process.env["PATH"]}`;

/** On Windows a path under a marked folder is written with `/`, as `replay.rs` reads it back. */
const slashes = (json: string): string =>
  json.replace(/<(?:home|home-lower|cwd)>[^"]*/g, (path) => path.replaceAll("\\\\", "/"));
const mask = <T>(value: T): T => {
  const text = JSON.stringify(value, (_, v) => (typeof v === "number" && Number.isNaN(v) ? "<NaN>" : v));
  if (text === undefined) return value;
  const masked = text
      // The temporary folder of a conversion, innermost, spelled with `/` or a doubled `\`.
      .replace(/(?:[A-Za-z]:)?(?:\/|\\\\)(?:[^"\\ ]|\\\\)*strada-stt-[A-Za-z0-9]{6}/g, "<stt>")
      .split(inJson(home)).join("<home>")
      .split(inJson(home.toLowerCase())).join("<home-lower>")
      .split(inJson(process.cwd())).join("<cwd>");
  return JSON.parse(windows ? slashes(masked) : masked) as T;
};

let events: unknown[] = [];
/** While a case counts microtasks: how many have passed since the call. */
let tick: number | string | undefined;
const ev = (...item: unknown[]) => events.push(tick === undefined ? item : [tick, ...item]);

createLogger("debug", join(home, "log.txt"));
const logger = getLogger() as unknown as Record<string, (m: string, meta?: object) => void>;
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message, meta) => {
    const kept = meta ? Object.fromEntries(Object.entries(meta).filter(([, v]) => v !== undefined)) : null;
    ev("log", level, message, kept);
  };
}

// ── The optional packages and the pinned transport ──────────────────────────
type World = Record<string, any>;
const state: { world: World } = { world: {} };
const g = globalThis as Record<string, any>;

const settle = (step: any, what: string) => {
  if (step === undefined) throw new Error(`no step left for ${what}`);
  if (step.hang) return new Promise(() => {});
  if (step.reject !== undefined) return Promise.reject(new Error(step.reject));
  if (step.rejectValue !== undefined) return Promise.reject(step.rejectValue);
  return Promise.resolve(step.undefined ? undefined : step.ok);
};

g["__transformers"] = () => {
  const spec = state.world["transformers"];
  ev("import", "transformers");
  if (!spec) throw new Error("not installed");
  const env: Record<string, unknown> = {};
  return {
    env: spec.env === false ? undefined : new Proxy(env, {
      set(_, key, value) {
        ev("env", String(key), value);
        return true;
      },
    }),
    pipeline: spec.pipeline === false ? undefined : (task: string, model: string) => {
      ev("pipeline", task, model);
      return settle(spec.loads.shift(), "load").then(() => (samples: Float32Array | Float64Array) => {
        ev("run", samples.constructor.name, Array.from(samples));
        return settle(spec.runs.shift(), "run");
      });
    },
  };
};

const typed = (kind: string, data: number[]) => (kind === "f64" ? Float64Array.from(data) : Float32Array.from(data));

g["__wavefile"] = () => {
  const spec = state.world["wavefile"];
  ev("import", "wavefile");
  if (!spec) throw new Error("not installed");
  const step = (name: string) => {
    ev("wave", name);
    if (spec.throwAt === name) throw new Error(`${name} failed`);
  };
  class WaveFile {
    private readonly made = spec.queue ? spec.queue.shift() : spec;
    constructor(buffer: Buffer) {
      step("new");
      ev("wave", "bytes", buffer.toString("base64"));
    }
    toBitDepth(depth: string) {
      step(`toBitDepth ${depth}`);
    }
    toSampleRate(rate: number) {
      step(`toSampleRate ${rate}`);
    }
    getSamples() {
      step("getSamples");
      const made = this.made;
      return made.channels ? made.channels.map((c: number[]) => typed(made.kind, c)) : typed(made.kind, made.samples);
    }
  }
  if (spec.shape === "default") return { WaveFile: undefined, default: { WaveFile } };
  if (spec.shape === "none") return { WaveFile: undefined, default: undefined };
  return { WaveFile, default: undefined };
};

g["__policy"] = async (url: string, options: { maxRedirects?: number; signal: AbortSignal }) => {
  ev("policy", url, options.maxRedirects);
  const spec = state.world["policy"].shift();
  const aborted = new Promise<never>((_, reject) => {
    options.signal.addEventListener("abort", () => reject(options.signal.reason), { once: true });
  });
  aborted.catch(() => {});
  if (spec.hang) {
    await aborted.catch((reason) => {
      ev("dispose");
      throw reason;
    });
  }
  if (spec.error !== undefined) {
    // The real one resolves the name first, and closes its agents before it rethrows.
    await null;
    ev("dispose");
    throw new Error(spec.error);
  }
  let left: number = spec.zeros ?? 0;
  let body: ReadableStream<Uint8Array> | Uint8Array | null = spec.body === undefined ? null : new TextEncoder().encode(spec.body);
  if (spec.zeros !== undefined) {
    body = new ReadableStream<Uint8Array>({
      pull(controller) {
        if (left <= 0) return controller.close();
        const size = Math.min(1 << 20, left);
        left -= size;
        controller.enqueue(new Uint8Array(size));
      },
    });
  }
  if (spec.broken !== undefined || spec.stalls) {
    let first = true;
    body = new ReadableStream<Uint8Array>({
      async pull(controller) {
        if (first) controller.enqueue(new TextEncoder().encode("first"));
        else controller.error(spec.stalls ? await aborted.catch((reason) => reason) : new TypeError(spec.broken));
        first = false;
      },
    });
  }
  return {
    response: new Response(body as BodyInit | null, { status: spec.status, headers: spec.headers ?? {} }),
    dispose: async () => void ev("dispose"),
  };
};

const virtual = (source: string) => ({ format: "module", shortCircuit: true, source } as const);
registerHooks({
  resolve(specifier, context, next) {
    const world = /[?&](?:w|fresh)=(\d+)/.exec(context.parentURL ?? "")?.[1];
    if (specifier === "@huggingface/transformers" || specifier === "wavefile") {
      return { url: `sb-fake:${specifier === "wavefile" ? "wavefile" : "transformers"}?w=${world}`, shortCircuit: true };
    }
    if (specifier.endsWith("security/browser-security.js") && context.parentURL?.includes("speech-to-text")) return { url: "sb-fake:policy", shortCircuit: true };
    const found = next(specifier, context);
    // A copy of the program of its own, whose logger nobody has made.
    if (specifier.startsWith(".") && /[?&]fresh=/.test(context.parentURL ?? "")) {
      return { ...found, url: `${found.url.split("?")[0]}?${/fresh=\d+/.exec(context.parentURL!)![0]}`, shortCircuit: true };
    }
    if (world && /(local-stt-engine|incoming-audio-transcription)\.[tj]s/.test(specifier)) {
      return { ...found, url: `${found.url.split("?")[0]}?w=${world}`, shortCircuit: true };
    }
    return found;
  },
  load(url, context, next) {
    if (url.startsWith("sb-fake:policy")) return virtual("export const fetchWithPolicy = (...a) => globalThis.__policy(...a);");
    if (url.startsWith("sb-fake:transformers")) {
      return virtual("const m = globalThis.__transformers(); export const env = m.env; export const pipeline = m.pipeline;");
    }
    if (url.startsWith("sb-fake:wavefile")) {
      return virtual("const m = globalThis.__wavefile(); export const WaveFile = m.WaveFile; export default m.default;");
    }
    return next(url, context);
  },
});

// ── fetch ───────────────────────────────────────────────────────────────────
const wire: Promise<void>[] = [];
globalThis.fetch = (async (url: string, init: RequestInit) => {
  const entry: unknown[] = [...(tick === undefined ? [] : [tick]), "fetch", url, init.method];
  events.push(entry);
  const request = new Request(url, init);
  wire.push(
    request.arrayBuffer().then((bytes) => {
      const headers = [...request.headers].map(([k, v]) => [k, v.replace(/formdata-undici-0\d{11}/, "formdata-undici-0<n>")]);
      entry.push(headers, Buffer.from(bytes).toString("latin1").replace(/formdata-undici-0\d{11}/g, "formdata-undici-0<n>"));
    }),
  );
  // A call the case did not expect is refused at once, without a retry.
  const step = state.world["fetch"]?.shift() ?? { status: 400, body: "no response left" };
  if (step.delay) await new Promise((r) => setTimeout(r, step.delay));
  if (step.error !== undefined) throw new TypeError(step.error);
  return new Response(step.body, { status: step.status ?? 200, headers: step.headers ?? {} });
}) as typeof fetch;

const realTimeout = globalThis.setTimeout;
globalThis.setTimeout = ((fn: () => void, ms?: number, ...rest: unknown[]) =>
  realTimeout(fn, ms === 30_000 ? 5 : ms, ...rest)) as typeof setTimeout;
const realSignal = AbortSignal.timeout.bind(AbortSignal);
AbortSignal.timeout = (ms) => realSignal(ms === 60_000 ? 5 : ms);

// ── Cases ───────────────────────────────────────────────────────────────────
const ENV = ["STT_MODE", "STT_MODEL", "STT_CACHE_DIR", "STT_PROVIDER", "OPENAI_API_KEY", "GROQ_API_KEY", "TMP", "TEMP"];
const ownEnv = { TMPDIR: process.env["TMPDIR"], STRADA_HOME: process.env["STRADA_HOME"] };
/** The recorded cases, or with a seed the drawn ones and those of heldout-cases.ts. */
const wanted = (name: string) => seed === undefined || /^(drawn|held)/.test(name);
const rec = recorder("W7-SPCH");
let worlds = 0;

const b64 = (data: Buffer | string) => Buffer.from(data).toString("base64");

/** A pcm_f32le WAV file as FFmpeg writes it, or nearly. */
function wav(samples: number[], o: { format?: number; bits?: number; magic?: string; size?: number; extra?: number; chunk?: string } = {}) {
  const data = Buffer.alloc(samples.length * 4 + (o.extra ?? 0));
  samples.forEach((s, i) => data.writeFloatLE(s, i * 4));
  const head = Buffer.alloc(44);
  head.write(o.magic ?? "RIFF", 0);
  head.writeUInt32LE(36 + data.length, 4);
  head.write("WAVEfmt ", 8);
  head.writeUInt32LE(16, 16);
  head.writeUInt16LE(o.format ?? 3, 20);
  head.writeUInt16LE(1, 22);
  head.writeUInt32LE(16000, 24);
  head.writeUInt32LE(64000, 28);
  head.writeUInt16LE(4, 32);
  head.writeUInt16LE(o.bits ?? 32, 34);
  head.write(o.chunk ?? "data", 36);
  head.writeUInt32LE(o.size ?? data.length, 40);
  return Buffer.concat([head, data]);
}

async function run(name: string, op: string, input: World, call: (world: World) => Promise<unknown>) {
  if (!wanted(name)) return;
  const world: World = structuredClone(input);
  state.world = world;
  events = [];
  for (const key of ENV) delete process.env[key];
  Object.assign(process.env, ownEnv, JSON.parse(JSON.stringify(world["vars"] ?? {}).replaceAll("<home>", () => inJson(home))));
  writeFileSync(join(fake, "which.out"), world["which"]?.out?.replaceAll("<fake>", fake) ?? (world["which"] === false ? "" : `${fake}/ffmpeg\n`));
  writeFileSync(join(fake, "which.code"), String(world["which"]?.code ?? (world["which"] === false ? 1 : 0)));
  writeFileSync(join(fake, "ffmpeg.mode"), world["ffmpeg"]?.mode ?? "copy");
  writeFileSync(join(fake, "ffmpeg.out"), Buffer.from(world["ffmpeg"]?.out ?? "", "base64"));
  rmSync(join(fake, "ffmpeg.args"), { force: true });
  rmSync(join(fake, "ffmpeg.in"), { force: true });
  await rec.caseAsync(name, op, input, async () => {
    let outcome: unknown;
    try {
      outcome = { ok: await call(world) };
    } catch (error) {
      outcome = { threw: (error as Error).message };
    }
    await Promise.all(wire.splice(0));
    const optional = (file: string, encoding: BufferEncoding) => {
      try {
        return readFileSync(join(fake, file), encoding);
      } catch {
        return null;
      }
    };
    const left = readdirSync(home).filter((f) => f.startsWith("strada-stt-"));
    return mask({ outcome, events, ffmpegArgs: optional("ffmpeg.args", "utf8"), ffmpegIn: optional("ffmpeg.in", "base64"), left: left.length });
  });
}

async function local(name: string, input: World) {
  const id = ++worlds;
  await run(name, "local", input, async (world) => {
    const engine = await import(`../../../../src/core/local-stt-engine.ts?w=${id}`);
    const results = [];
    for (const call of world["calls"]) {
      if (call.vars) Object.assign(process.env, call.vars);
      const audio = Buffer.from(call.audio, "base64");
      if (call.twice) {
        results.push(await Promise.all([engine.transcribeLocal(audio, call.mime), engine.transcribeLocal(audio, call.mime)]));
      } else {
        results.push(await engine.transcribeLocal(audio, call.mime));
      }
    }
    return results;
  });
}

const message = (world: World) => ({
  channelType: "web",
  chatId: "chat-1",
  userId: "user-1",
  timestamp: new Date(0),
  text: world["text"],
  attachments: world["attachments"]?.map((a: World) => ({
    ...a,
    data: a["data"] === undefined ? undefined : Buffer.from(a["data"], "base64"),
  })),
});
const shown = (result: any) => ({ text: result.message.text, shouldDrop: result.shouldDrop, userWarning: result.userWarning ?? null });

async function incoming(name: string, input: World) {
  const id = ++worlds;
  await run(name, "incoming", input, async (world) => {
    const module = await import(`../../../../src/core/incoming-audio-transcription.ts?w=${id}`);
    // Messages that arrive together, or the one the case is.
    if (world["messages"]) {
      return Promise.all(world["messages"].map(async (m: World) => shown(await module.transcribeIncomingAudioMessage(message(m), project))));
    }
    return shown(await module.transcribeIncomingAudioMessage(message(world), project));
  });
}

/** Calls made together, with the number of microtasks before each thing they do and before each settles. */
async function ticks(name: string, input: World) {
  const id = ++worlds;
  await run(name, "ticks", input, async (world) => {
    const engine = await import(`../../../../src/core/local-stt-engine.ts?w=${id}`);
    const module = await import(`../../../../src/core/incoming-audio-transcription.ts?w=${id}`);
    const { SpeechToTextTool } = await import("../../../../src/agents/tools/speech-to-text.js");
    // The packages are imported, and what else is remembered is, before the count begins.
    for (const call of world["warm"] ?? []) await engine.transcribeLocal(Buffer.from(call.audio, "base64"), call.mime);
    events = [];
    tick = 0;
    let left = world["calls"].length;
    const all = world["calls"].map((call: World, at: number) => {
      const made: Promise<unknown> = call["audio"] !== undefined
        ? engine.transcribeLocal(Buffer.from(call["audio"], "base64"), call["mime"])
        : call["input"]
          ? new SpeechToTextTool("invented-openai-key").execute(call["input"], { projectPath: project } as never)
          : module.transcribeIncomingAudioMessage(message(call), project).then(shown);
      return made.then((value) => {
        ev("settled", at, value);
        left--;
      });
    });
    // Where the loader has a say in the number of microtasks, the order alone is the case.
    if (world["order"]) tick = undefined;
    while (left > 0 && tick !== undefined && (tick as number) < 200) {
      await null;
      (tick as number)++;
    }
    // Beyond the count are the calls that had to wait for more than microtasks.
    if (tick !== undefined) tick = "later";
    await Promise.all(all);
    tick = undefined;
    return null;
  });
}

/** Every entry point where `createLogger` has not been called. */
async function noLogger(name: string, input: World) {
  const id = ++worlds;
  await run(name, "noLogger", input, async (world) => {
    const engine = await import(`../../../../src/core/local-stt-engine.ts?fresh=${id}`);
    const module = await import(`../../../../src/core/incoming-audio-transcription.ts?fresh=${id}`);
    const { SpeechToTextTool } = await import(`../../../../src/agents/tools/speech-to-text.ts?fresh=${id}`);
    const results = [];
    for (const call of world["calls"]) {
      try {
        results.push({
          ok: call["audio"] !== undefined
            ? await engine.transcribeLocal(Buffer.from(call["audio"], "base64"), call["mime"])
            : call["input"]
              ? await new SpeechToTextTool("invented-openai-key").execute(call["input"], { projectPath: project } as never)
              : shown(await module.transcribeIncomingAudioMessage(message(call), project)),
        });
      } catch (error) {
        results.push({ threw: (error as Error).message });
      }
    }
    return results;
  });
}

async function tool(name: string, input: World) {
  await run(name, "tool", input, async (world) => {
    const { SpeechToTextTool } = await import("../../../../src/agents/tools/speech-to-text.js");
    const made = new SpeechToTextTool(...(world["args"] as [string]));
    const result = await made.execute(world["input"], { projectPath: world["projectPath"]?.replace("<home>", home) ?? project } as never);
    return result;
  });
}

// ── Files for the tool ──────────────────────────────────────────────────────
for (const [file, content] of [["a.ogg", "ogg-bytes"], ["sub/b.MP3", "mp3-bytes"], ["c.txt", "text"], ["noext", "x"], ["empty.wav", ""]]) {
  writeFileSync(join(project, file!), content!);
}
writeFileSync(join(project, "huge.flac"), "");
truncateSync(join(project, "huge.flac"), 25 * 1024 * 1024 + 1);
writeFileSync(join(home, "outside.ogg"), "outside");

// ── sttMode and ffmpegInputArgs ─────────────────────────────────────────────
const engine = await import("../../../../src/core/local-stt-engine.js");
for (const [i, mode] of [null, "", "  AUTO  ", "Local", "CLOUD\n", "Disabled", "\u00a0cloud\ufeff", "İ", "other"].entries()) {
  if (seed !== undefined) break;
  delete process.env["STT_MODE"];
  if (mode !== null) process.env["STT_MODE"] = mode;
  rec.case(`sttMode ${i}`, "sttMode", { mode }, () => engine.sttMode());
}
delete process.env["STT_MODE"];
const mimes = ["audio/webm", "audio/ogg; codecs=opus", " AUDIO/MP4 ;x", "audio/mpeg", "audio/wav", "audio/x-wav", "audio/flac", "audio/x-unknown", "", ";audio/ogg", "video/mp4", "audio/ogg\u00a0"];
for (const [i, mime] of mimes.entries()) {
  if (seed !== undefined) break;
  rec.case(`ffmpegInputArgs ${i}`, "ffmpegInputArgs", { mime, path: "/in/x" }, () => engine.ffmpegInputArgs(mime, "/in/x"));
}

// ── Local transcription ─────────────────────────────────────────────────────
const f32 = wav([0.5, -0.25, 1, 0.1]);
const heard = (runs: any[], loads: any[] = [{ ok: 1 }]) => ({ transformers: { loads, runs } });
const ogg = { audio: b64("OggS-bytes"), mime: "audio/ogg" };
const riff = { audio: b64("RIFF-bytes"), mime: "audio/wav" };
const ff = { ffmpeg: { out: b64(f32) } };

await local("local: disabled", { vars: { STT_MODE: "disabled" }, calls: [ogg] });
await local("local: cloud", { vars: { STT_MODE: "Cloud " }, calls: [ogg] });
await local("local: no transformers, remembered", { calls: [ogg, ogg] });
await local("local: an unknown mode runs", { vars: { STT_MODE: "whatever" }, calls: [ogg] });
await local("local: ffmpeg path", { ...heard([{ ok: { text: "  hello there  " } }]), ...ff, calls: [ogg] });
await local("local: model and cache dir", { vars: { STT_MODEL: "  my/model ", STT_CACHE_DIR: " rel/../cache " }, ...heard([{ ok: { text: "x" } }]), ...ff, calls: [ogg] });
await local("local: blank model", { vars: { STT_MODEL: "   ", STT_CACHE_DIR: "  " }, ...heard([{ ok: { text: "x" } }]), ...ff, calls: [ogg] });
await local("local: no env export", { transformers: { env: false, loads: [{ ok: 1 }], runs: [{ ok: { text: "y" } }] }, ...ff, calls: [ogg] });
await local("local: no pipeline export", { transformers: { pipeline: false }, ...ff, calls: [ogg, ogg] });
await local("local: load fails then works", { ...heard([{ ok: { text: "second" } }], [{ reject: "network blip" }, { ok: 1 }]), ...ff, calls: [ogg, ogg, ogg] });
await local("local: load rejects with a string", { ...heard([], [{ rejectValue: "plain text" }]), ...ff, calls: [ogg] });
await local("local: two at once share the load", { ...heard([{ ok: { text: "one" } }, { ok: { text: "two" } }]), ...ff, which: false, wavefile: { kind: "f32", samples: [1] }, calls: [{ ...riff, twice: true }] });
await local("local: two at once, load fails", { ...heard([], [{ reject: "no model" }]), wavefile: { kind: "f32", samples: [1] }, calls: [{ ...riff, twice: true }] });
for (const [label, result] of Object.entries<any>({
  "no result": { undefined: true }, "null result": { ok: null }, "no text": { ok: {} }, "null text": { ok: { text: null } },
  "blank text": { ok: { text: " \u00a0\n" } }, "number text": { ok: { text: 5 } }, "object text": { ok: { text: {} } }, "string result": { ok: "s" },
  "array result": { ok: [{ text: "a" }] }, "rejected run": { reject: "model blew up" }, "rejected with a value": { rejectValue: 42 }, "hang": { hang: true },
  "astral": { ok: { text: " 𝒽é𝓁 " } },
})) {
  // The deadline case runs no program, so that a replay can move its clock.
  const how = label === "hang" ? { wavefile: { kind: "f32", samples: [1] }, calls: [riff] } : { calls: [ogg] };
  await local(`local: run ${label}`, { ...heard([result]), ...ff, ...how });
}
await local("local: no ffmpeg, remembered", { ...heard([]), which: false, calls: [ogg, ogg] });
await local("local: which prints nothing", { ...heard([]), which: { out: "  \n", code: 0 }, calls: [ogg] });
await local("local: which prints two", { ...heard([{ ok: { text: "t" } }]), which: { out: "\n  <fake>/ffmpeg \n/nope\n", code: 0 }, ...ff, calls: [ogg] });
await local("local: which names nothing there", { ...heard([]), which: { out: "/nope/ffmpeg\n", code: 0 }, calls: [ogg] });
await local("local: ffmpeg fails", { ...heard([]), ffmpeg: { mode: "fail" }, calls: [ogg] });
await local("local: ffmpeg writes nothing", { ...heard([]), ffmpeg: { mode: "silent" }, calls: [ogg] });
await local("local: unknown type with ffmpeg", { ...heard([]), calls: [{ audio: b64("x"), mime: "audio/x-unknown" }] });
for (const [label, mime] of [["webm", "audio/webm;codecs=opus"], ["mp4", "AUDIO/MP4"], ["mpeg", "audio/mpeg"], ["flac", "audio/flac"]]) {
  await local(`local: ffmpeg ${label}`, { ...heard([{ ok: { text: label } }]), ...ff, calls: [{ audio: b64(label!), mime: mime! }] });
}
const broken: Record<string, Buffer> = {
  short: f32.subarray(0, 43), "header only": wav([]), "not riff": wav([1], { magic: "RIFX" }), pcm16: wav([1], { format: 1 }), "bits 16": wav([1], { bits: 16 }),
  "no data chunk": wav([1, 2], { chunk: "junk" }), "size past the end": wav([1, 2], { size: 4000 }), "size short": wav([1, 2, 3], { size: 8 }),
  "odd size": wav([1, 2], { size: 6 }), "odd tail": wav([1], { extra: 2, size: 4000 }), "zero size": wav([1], { size: 0 }),
  "short without data": wav([], { chunk: "junk" }),
};
for (const [label, out] of Object.entries(broken)) {
  await local(`local: wav ${label}`, { ...heard([{ ok: { text: label } }]), ffmpeg: { out: b64(out) }, calls: [ogg] });
}
const waves: Record<string, World> = {
  mono: { kind: "f32", samples: [0.1, 0.2] }, "mono f64": { kind: "f64", samples: [0.1, 0.2] }, stereo: { kind: "f32", channels: [[0.1, 0.3, 0.5], [0.2, 0.7]] },
  "stereo f64": { kind: "f64", channels: [[0.1, 0.3], [0.2, 0.7, 1]] }, "one channel array": { kind: "f32", channels: [[0.5]] }, "no channels": { kind: "f32", channels: [] },
  "empty samples": { kind: "f32", samples: [] }, "default export": { kind: "f32", samples: [1], shape: "default" }, "no export": { kind: "f32", samples: [1], shape: "none" },
  "ctor throws": { kind: "f32", samples: [1], throwAt: "new" }, "depth throws": { kind: "f32", samples: [1], throwAt: "toBitDepth 32f" },
  "rate throws": { kind: "f32", samples: [1], throwAt: "toSampleRate 16000" }, "samples throw": { kind: "f32", samples: [1], throwAt: "getSamples" },
};
for (const [label, spec] of Object.entries(waves)) {
  await local(`local: wavefile ${label}`, { ...heard([{ ok: { text: label } }]), wavefile: spec, ...ff, calls: [riff] });
}
await local("local: x-wav without ffmpeg", { ...heard([{ ok: { text: "w" } }]), which: false, wavefile: { kind: "f32", samples: [1] }, calls: [{ audio: b64("R"), mime: "Audio/X-WAV; a=b" }] });
await local("local: ogg never goes to wavefile", { ...heard([]), which: false, wavefile: { kind: "f32", samples: [1] }, calls: [ogg] });

// ── The tool ────────────────────────────────────────────────────────────────
const key = ["invented-openai-key"];
const say = (body: unknown, extra: World = {}) => ({ body: typeof body === "string" ? body : JSON.stringify(body), ...extra });
const file = (audio_url: unknown, fetch: World[] = [say({ text: "hi" })], more: World = {}) => ({ args: key, input: { audio_url }, fetch, ...more });

await tool("tool: a local file", file("a.ogg"));
await tool("tool: language", { ...file("a.ogg"), input: { audio_url: "a.ogg", language: "tr" } });
await tool("tool: language with newlines", { ...file("a.ogg"), input: { audio_url: "a.ogg", language: "a\nb\rc\r\nd\ud800" } });
for (const [i, language] of ["", 0, 5, false, true, null, [], ["x", null], {}, { toString: 1 }].entries()) {
  await tool(`tool: language value ${i}`, { ...file("a.ogg"), input: { audio_url: "a.ogg", language } });
}
for (const [i, url] of [undefined, null, "", 0, 5, false, [], ["a.ogg"], {}, { toString: 1 }].entries()) {
  await tool(`tool: audio_url value ${i}`, { args: key, input: url === undefined ? {} : { audio_url: url }, fetch: [say({ text: "v" })] });
}
for (const url of ["sub/b.MP3", "./sub/../a.ogg", "../outside.ogg", "/etc/hosts", ".", "noext", "c.txt", "missing.ogg", "folder.ogg", "huge.flac", "empty.wav", "a.ogg/", "a\u0000.ogg", "x.ogg\u0000", "HTTP://cdn.example.com/v.ogg", "a.ogg/b.ogg", "missing.İ"]) {
  // How a path with a NUL is shown depends on its length: a folder of the same length everywhere.
  await tool(`tool: path ${JSON.stringify(url)}`, file(url, undefined, url.includes("\0") ? { projectPath: "/invented/proj" } : {}));
}
await tool("tool: root project", file("a.ogg", [], { projectPath: "/" }));
await tool("tool: the project itself", file(".", [say({ text: "self" })], { projectPath: "<home>/proj/a.ogg" }));
for (const [i, body] of [
  { text: "" }, { text: "  padded  " }, {}, { text: null }, { text: 5 }, { text: true }, { text: [] }, { text: ["a", "b"] }, { text: {} }, { text: { length: 3 } },
  null, 5, "\"s\"", [], "not json", "", "\ufeff{\"text\":\"bom\"}", "{\"text\":\"\\ud800x\"}", "{\"text\":",
].entries()) {
  await tool(`tool: answer ${i}`, file("a.ogg", [say(body)]));
}
await tool("tool: refused", file("a.ogg", [say("bad key", { status: 401 })]));
await tool("tool: refused with a secret", file("a.ogg", [say(`Bearer ${"sk-" + "ant0123456789abcdefghij0123456789"}`, { status: 400 })]));
await tool("tool: retried then fine", file("a.ogg", [say("busy", { status: 500, headers: { "retry-after": "0.001" } }), say({ text: "after" })]));
await tool("tool: retries run out", file("a.ogg", [1, 2, 3].map(() => say("down", { status: 503, headers: { "retry-after": "0.001" } }))));
await tool("tool: a network failure", file("a.ogg", [{ error: "fetch failed" }, say({ text: "back" })]));
await tool("tool: other endpoint", { args: ["k", "http://localhost:1/v9", "m-1"], input: { audio_url: "a.ogg" }, fetch: [say({ text: "e" })] });

const remote = (url: string, policy: World, fetch: World[] = [say({ text: "far" })]) => ({ args: key, input: { audio_url: url }, policy: [policy], fetch });
await tool("tool: download", remote("https://cdn.example.com/bot123:abc/voice.ogg", { status: 200, body: "remote-bytes" }));
await tool("tool: download refused url", remote("http://cdn.example.com/v.ogg", { status: 200 }));
await tool("tool: download private url", remote("https://127.0.0.1/v.ogg", { status: 200 }));
await tool("tool: download 404", remote("https://cdn.example.com/bot9/v.ogg", { status: 404, body: "no" }));
await tool("tool: download declared too large", remote("https://cdn.example.com/v.ogg", { status: 200, headers: { "content-length": "26214401" }, body: "x" }));
await tool("tool: download declared nonsense", remote("https://cdn.example.com/v.ogg", { status: 200, headers: { "content-length": "nope" }, body: "x" }));
await tool("tool: download grows too large", remote("https://cdn.example.com/v.ogg", { status: 200, zeros: 26 * 1024 * 1024 }));
await tool("tool: download no body", remote("https://cdn.example.com/v.ogg", { status: 204 }));
await tool("tool: download throws", remote("https://cdn.example.com/v.ogg", { error: "getaddrinfo ENOTFOUND cdn.example.com" }));

// ── Incoming messages ───────────────────────────────────────────────────────
const openai = { OPENAI_API_KEY: "invented-openai-key" };
const groq = { GROQ_API_KEY: "invented-groq-key" };
const voice = (over: World = {}) => ({ type: "audio", name: "voice.ogg", mimeType: "audio/ogg", data: b64("OggS-voice"), size: 10, ...over });
const text = (t: string) => say({ text: t });

await incoming("incoming: no attachments", { vars: openai, text: "hello" });
await incoming("incoming: only an image", { vars: openai, text: "", attachments: [{ type: "image", name: "a.png" }] });
for (const mode of ["disabled", " DISABLED "]) {
  await incoming(`incoming: ${mode} no text`, { vars: { STT_MODE: mode }, text: "(Voice Message)", attachments: [voice()] });
  await incoming(`incoming: ${mode} with text`, { vars: { STT_MODE: mode }, text: "note", attachments: [voice()] });
}
const placeholders = ["", "  ", "(voice message)", "[Voice Message]", "VOICE MESSAGE", "(sesli mesaj)", "(Mensaje de voz)", "(Sprachnachricht)", "(음성 메시지)", "(message vocal)", "（语音消息）", "(音声メッセージ)", " (voice message)\u00a0", "(voice  message)", "(SESLİ MESAJ)"];
for (const [i, placeholder] of placeholders.entries()) {
  await incoming(`incoming: placeholder ${i}`, { vars: openai, text: placeholder, attachments: [voice()], fetch: [text("said")] });
  await incoming(`incoming: placeholder ${i} unheard`, { vars: { STT_MODE: "cloud" }, text: placeholder, attachments: [voice()] });
}
await incoming("incoming: text kept beside the transcript", { vars: openai, text: "  look at this  ", attachments: [voice()], fetch: [text("  said  ")] });
await incoming("incoming: no providers", { text: "", attachments: [voice()] });
await incoming("incoming: unknown mode runs nothing", { vars: { ...openai, STT_MODE: "off" }, text: "", attachments: [voice()] });
await incoming("incoming: local mode without the packages", { vars: { ...openai, STT_MODE: "local" }, text: "", attachments: [voice()] });
await incoming("incoming: local wins", { vars: openai, text: "", attachments: [voice()], ...heard([{ ok: { text: " from here " } }]), ...ff });
await incoming("incoming: local empty falls to the api", { vars: openai, text: "", attachments: [voice()], ...heard([{ ok: { text: "" } }]), ...ff, fetch: [text("from there")] });
for (const [label, vars] of Object.entries<any>({
  "groq only": groq, "both": { ...openai, ...groq }, "provider groq": { ...openai, ...groq, STT_PROVIDER: " GROQ " }, "provider openai": { ...openai, ...groq, STT_PROVIDER: "openai" },
  "provider openai without key": { ...groq, STT_PROVIDER: "openai" }, "provider groq without key": { ...openai, STT_PROVIDER: "groq" },
  "provider other": { ...groq, STT_PROVIDER: "azure" }, "provider blank": { ...openai, STT_PROVIDER: "  " }, "empty openai key": { OPENAI_API_KEY: "", ...groq },
})) {
  await incoming(`incoming: ${label}`, { vars, text: "", attachments: [voice()], fetch: [text("ok")] });
}
for (const [label, over] of Object.entries<World>({
  "unsupported type": { mimeType: "text/plain" }, "no type": { mimeType: "" }, "too large for audio": { mimeType: "audio/wav", data: b64("short") },
  "wrong magic": { mimeType: "audio/wav", data: b64("NOPEnope") }, "codec qualified": { mimeType: " Audio/WEBM;codecs=opus " }, "image type": { mimeType: "image/png" },
  "empty data": { data: "" }, "constructor type": { mimeType: "constructor" }, "proto type": { mimeType: "__proto__" },
})) {
  await incoming(`incoming: ${label}`, { vars: openai, text: "", attachments: [voice(over)], fetch: [text("v")] });
}
for (const [label, answer] of Object.entries<World>({
  "blank answer": text("   "), "no text in answer": say({}), "number answer": say({ text: 7 }), "null body": say("null"), "bad json": say("<html>"),
  "api refusal": say("nope", { status: 403 }),
})) {
  await incoming(`incoming: ${label}`, { vars: openai, text: "", attachments: [voice()], fetch: [answer] });
}
const linked = (url: string) => voice({ data: undefined, url });
for (const [label, world] of Object.entries<World>({
  "url": { attachments: [linked("https://files.example.com/v.ogg")], policy: [{ status: 200, body: "b" }], fetch: [text(" u ")] },
  "url blank": { attachments: [linked("https://files.example.com/v.ogg")], policy: [{ status: 200, body: "b" }], fetch: [text("  ")] },
  "url number": { attachments: [linked("https://files.example.com/v.ogg")], policy: [{ status: 200, body: "b" }], fetch: [say({ text: 3 })] },
  "url no text": { attachments: [linked("https://files.example.com/v.ogg")], policy: [{ status: 200, body: "b" }], fetch: [say({})] },
  "url fails": { attachments: [linked("https://files.example.com/v.ogg")], policy: [{ status: 500, body: "b" }] },
  "url unsafe": { attachments: [linked("http://files.example.com/v.ogg")] },
  "url empty": { attachments: [linked("")] },
  "url absent": { attachments: [voice({ data: undefined })] },
  "url in capitals is a path": { attachments: [linked("HTTPS://files.example.com/v.ogg")] },
  "url and data absent with a bad type": { attachments: [voice({ data: undefined, mimeType: "text/plain", url: "https://files.example.com/v" })], policy: [{ status: 200, body: "b" }], fetch: [text("t")] },
})) {
  await incoming(`incoming: ${label}`, { vars: openai, text: "", ...world });
}
const three = [voice({ name: "one.ogg", data: b64("OggS-1") }), { type: "file", name: "f" }, voice({ name: "two.ogg", data: b64("OggS-2") }), voice({ name: "three.ogg", data: b64("OggS-3") }), voice({ name: "four.ogg" })];
await incoming("incoming: three of four, finishing out of order", { vars: { ...openai, STT_MODE: "cloud" }, text: "see", attachments: three, fetch: [say({ text: "A" }, { delay: 30 }), say({ text: "B" }, { delay: 1 }), say({ text: "C" }, { delay: 15 })] });
await incoming("incoming: one of three heard", { vars: { ...openai, STT_MODE: "cloud" }, text: "", attachments: three, fetch: [text(""), text("only"), say("no", { status: 400 })] });
await incoming("incoming: three, packages absent", { vars: openai, text: "", attachments: three, fetch: [text("A"), text("B"), text("C")] });
await incoming("incoming: over the text cap", { vars: openai, text: "p".repeat(100), attachments: [voice()], fetch: [text("q".repeat(15_900))] });
await incoming("incoming: cap inside a pair", { vars: openai, text: "", attachments: [voice()], fetch: [text("a" + "𝒽".repeat(8_100))] });

// ── Drawn inputs ────────────────────────────────────────────────────────────
const pick = <T>(list: T[]) => list[Math.floor(rnd() * list.length)]!;
const pieces = ["", " ", "\n", "(voice message)", "Voice Message", "merhaba", "é𝒽", "\u00a0", "\ufeff", "İ", "x y"];
const draw = () => Array.from({ length: Math.floor(rnd() * 4) }, () => pick(pieces)).join("");
for (let i = 0; i < (seed === undefined ? 60 : 160); i++) {
  const count = 1 + Math.floor(rnd() * 4);
  const attachments = Array.from({ length: count }, (_, n) => {
    const over: World = { name: `${draw()}-${n}`, data: b64(`OggS${draw()}`), mimeType: pick(["audio/ogg", "audio/webm", "audio/flac", "AUDIO/OGG;q", "audio/nope", "audio/mpeg"]) };
    return voice(over);
  });
  const vars = { ...pick<World>([openai, groq, {}]), STT_MODE: pick(["cloud", "cloud", "auto", "local", "Cloud"]) };
  const fetch = attachments.map(() => pick<World>([say({ text: draw() }), say({ text: draw() }), say("no", { status: 400 })]));
  await incoming(`drawn incoming ${i}`, { vars, text: draw(), attachments, fetch });
}
for (let i = 0; i < (seed === undefined ? 30 : 60); i++) {
  const samples = Array.from({ length: Math.floor(rnd() * 5) }, () => rnd() * 2 - 1);
  const out = wav(samples, { size: pick([undefined, samples.length * 4, Math.floor(rnd() * 24)]), extra: pick([0, 0, 1, 4]) });
  const channels = [samples, samples.map(() => rnd())].slice(0, pick([1, 2]));
  const wave = pick([undefined, { kind: pick(["f32", "f64"]), channels }]);
  await local(`drawn local ${i}`, { ...heard([{ ok: { text: draw() } }]), wavefile: wave, ffmpeg: { out: b64(out) }, calls: [pick([ogg, riff])] });
}

if (seed !== undefined) {
  const { record } = await import("./heldout-cases.js");
  // `AbortSignal.timeout` keeps no process alive, as an open socket would.
  setInterval(() => {}, 1_000);
  await record({ local, incoming, tool, ticks, noLogger, wav, b64 });
}

rec.write();
// The optional imports leave hooks; nothing else is pending.
process.exit(0);
