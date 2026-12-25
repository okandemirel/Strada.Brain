// The hand-picked cases of the held-out fixture, chosen by the checker of the port after reading
// it. record.ts runs them when SB_SEED is set.
type World = Record<string, any>;
type Op = (name: string, input: World) => Promise<void>;

interface Harness {
  local: Op;
  incoming: Op;
  tool: Op;
  ticks: Op;
  noLogger: Op;
  wav: (samples: number[], options?: World) => Buffer;
  b64: (data: Buffer | string) => string;
}

export async function record({ local, incoming, tool, ticks, noLogger, wav, b64 }: Harness): Promise<void> {
  const say = (body: unknown, extra: World = {}) => ({ body: typeof body === "string" ? body : JSON.stringify(body), ...extra });
  const heard = (runs: any[], loads: any[] = [{ ok: 1 }]) => ({ transformers: { loads, runs } });
  const sound = b64(wav([0.25, -0.5]));
  const ff = { ffmpeg: { out: sound } };
  const ogg = { audio: b64("OggS-held"), mime: "audio/ogg" };
  const riff = { audio: b64("RIFF-held"), mime: "audio/wav" };
  const one = { kind: "f32", samples: [0.75] };
  const none = { kind: "f32", samples: [] };

  // ── Local transcription ───────────────────────────────────────────────────
  // Names every object has are found in the tables of types too.
  for (const mime of ["constructor", " Constructor;a=b", "__proto__", "toString", "valueOf", "hasOwnProperty"]) {
    await local(`held local: type ${JSON.stringify(mime)}`, { ...heard([{ ok: { text: "t" } }]), ...ff, calls: [{ audio: b64("x"), mime }] });
  }
  for (const mime of ["audio/ogg;", "audio/ogg ; codecs=opus;x", "\ufeffaudio/webm", "audio/ogg\u0085", "audio/x-wav\t", "audio /ogg", "AUDIO/FLAC\u2003;"]) {
    await local(`held local: type ${JSON.stringify(mime)}`, { ...heard([{ ok: { text: "t" } }]), ...ff, calls: [{ audio: b64("x"), mime }] });
  }
  for (const mode of ["lines", "signal", "flood"]) {
    await local(`held local: ffmpeg ${mode}`, { ...heard([]), ffmpeg: { mode, out: sound }, calls: [ogg] });
  }
  await local("held local: which names a file that cannot run", { ...heard([]), which: { out: "<fake>/which.out\n", code: 0 }, calls: [ogg] });
  await local("held local: which names a folder", { ...heard([]), which: { out: "<fake>\n", code: 0 }, calls: [ogg] });
  await local("held local: which prints a path and fails", { ...heard([]), which: { out: "<fake>/ffmpeg\n", code: 2 }, calls: [ogg] });
  await local("held local: which prints a carriage return", { ...heard([{ ok: { text: "t" } }]), which: { out: "<fake>/ffmpeg\r\n<fake>/other\r\n", code: 0 }, ...ff, calls: [ogg] });
  for (const [i, vars] of [
    { TMPDIR: "<home>/nope" }, { TMPDIR: "<home>/outside.ogg" }, { TMPDIR: "<home>/" }, { TMPDIR: "<home>//" }, { TMPDIR: "<home>/proj/.." }, { TMPDIR: "", TMP: "<home>" },
    { TMPDIR: "", TMP: "", TEMP: "<home>/nope2" },
  ].entries()) {
    await local(`held local: temporary folder ${i}`, { vars, ...heard([{ ok: { text: "t" } }]), ...ff, calls: [ogg] });
  }
  for (const [i, vars] of [
    { STT_CACHE_DIR: "~/models" }, { STT_CACHE_DIR: "/a/./b/../../c//d/" }, { STT_CACHE_DIR: "." }, { STT_CACHE_DIR: "\u0085" }, { STT_CACHE_DIR: "\u00a0/x\u00a0" },
    { STRADA_HOME: "<home>/elsewhere" }, { STRADA_HOME: "" }, { STRADA_HOME: "  " }, { STT_MODEL: "\u0085m" }, { STT_MODEL: "\ufeff m n \n" },
  ].entries()) {
    await local(`held local: settings ${i}`, { vars, ...heard([{ ok: { text: "t" } }]), wavefile: one, calls: [riff] });
  }
  for (const [i, STT_MODE] of ["", "\u0085disabled", "\tcloud", "cloud local", "DİSABLED", "K"].entries()) {
    await local(`held local: mode ${i}`, { vars: { STT_MODE }, ...heard([{ ok: { text: "t" } }]), wavefile: one, calls: [riff] });
  }
  for (const [i, text] of ["\ud800", " \udc00x ", "\ufeffa\u2028", "\u0085", "\u180e", "0", "a\u0000", "\u200b"].entries()) {
    await local(`held local: text ${i}`, { ...heard([{ ok: { text } }]), wavefile: one, calls: [riff] });
  }
  for (const [i, result] of [{ ok: { text: false } }, { ok: { text: ["a"] } }, { ok: 0 }, { ok: "" }, { ok: { Text: "a" } }, { rejectValue: null }, { rejectValue: "" }, { rejectValue: false }, { rejectValue: "\ud800 x" }, { reject: "" }].entries()) {
    await local(`held local: result ${i}`, { ...heard([result]), wavefile: one, calls: [riff] });
  }
  await local("held local: three loads fail, then one works for two", {
    ...heard([{ ok: { text: "a" } }, { ok: { text: "b" } }, { ok: { text: "c" } }], [{ reject: "1" }, { rejectValue: 2 }, { ok: 1 }]), wavefile: one,
    calls: [{ ...riff, twice: true }, riff, { ...riff, twice: true }, riff],
  });
  await local("held local: one of two runs fails", { ...heard([{ reject: "x" }, { ok: { text: "b" } }]), wavefile: one, calls: [{ ...riff, twice: true }] });
  await local("held local: two at once without the packages", { calls: [{ ...ogg, twice: true }] });
  await local("held local: mode changes between calls", {
    ...heard([{ ok: { text: "a" } }, { ok: { text: "b" } }]), wavefile: one, calls: [{ ...riff, vars: { STT_MODE: "cloud" } }, { ...riff, vars: { STT_MODE: "local", STT_MODEL: "late" } }, { ...riff, vars: { STT_MODEL: "later" } }],
  });
  const waves: Record<string, World> = {
    "an empty first channel": { kind: "f32", channels: [[], [1]] }, "an empty second channel": { kind: "f32", channels: [[1, 0.1], []] },
    "three channels": { kind: "f64", channels: [[1], [0.1], [9]] }, "large values": { kind: "f32", channels: [[3e38, 1e-45], [3e38, 1e-45]] },
    "wide values": { kind: "f64", channels: [[1.7e308, 0.1], [-1.7e308, 0.2]] },
  };
  for (const [label, wavefile] of Object.entries(waves)) {
    await local(`held local: wavefile ${label}`, { ...heard([{ ok: { text: label } }]), wavefile, calls: [riff] });
  }
  await local("held local: wavefile fails and ffmpeg is absent", { ...heard([]), wavefile: { ...one, throwAt: "getSamples" }, which: false, calls: [riff, riff] });
  const list = Buffer.concat([wav([], { chunk: "LIST", size: 12 }), Buffer.from("INFOdataXXXX"), wav([0.5]).subarray(36)]);
  const files: Record<string, Buffer> = {
    "data inside another chunk": list, "data at the last place": Buffer.concat([wav([1], { chunk: "junk" }), Buffer.from("data\u0004\u0000\u0000\u0000x")]),
    "data one past the last place": Buffer.concat([wav([1], { chunk: "junk" }), Buffer.from("data\u0004\u0000\u0000\u0000")]),
    "size of all ones": wav([1, 2], { size: 0xffffffff }), "size of three": wav([1], { size: 3 }), "extensible format": wav([1], { format: 0xfffe }),
    "lower-case riff": wav([1], { magic: "riff" }), "sixty-four bits": wav([1], { bits: 64 }), "data twice": Buffer.concat([wav([0.5]), wav([1]).subarray(36)]), empty: Buffer.alloc(0),
  };
  for (const [label, out] of Object.entries(files)) {
    await local(`held local: file with ${label}`, { ...heard([{ ok: { text: label } }]), ffmpeg: { out: b64(out) }, calls: [ogg] });
  }

  // ── The tool ──────────────────────────────────────────────────────────────
  const key = ["invented-openai-key"];
  const file = (audio_url: unknown, fetch: World[] = [say({ text: "hi" })], more: World = {}) => ({ args: key, input: { audio_url }, fetch, ...more });
  for (const [i, url] of [
    " a.ogg", "a.ogg ", "sub//b.MP3", "c.txt/../a.ogg", "sub/..", "..", "../proj/a.ogg", "../proj2/a.ogg", "../PROJ/x.txt", "file:///a.ogg", "ftp://h/x.ogg", "https:/x.ogg", "http:x.mp3", "a\\b.ogg",
    "x.ΑΣ", "x.Σ", "x.ＭＰ３", "x.", ".ogg", "x.ogg.", "x.mp3\n", "x. ogg", `${"n".repeat(300)}.ogg`, "~/a.ogg", "%61.ogg",
    "x.\ud800", "x.O\ud800GG", "\ud800.ogg", "a\ud800\u0000.ogg", "it's\u0000.ogg", "\"it's\"\u0000.ogg", "a\nb\u0000.ogg",
    `a\n${"l".repeat(50)}\u0000.ogg`, `a\n${"l".repeat(80)}\u0000.ogg`, `${"l".repeat(140)}\u0000.ogg`, `${"m\n".repeat(70)}\u0000.ogg`, "x.\udbf6\udc00", "x\udbf6\udc00\u0000.ogg",
  ].entries()) {
    await tool(`held tool: path ${i} ${JSON.stringify(url).slice(0, 30)}`, file(url, undefined, url.includes("\0") ? { projectPath: "/invented/proj" } : {}));
  }
  for (const [i, url] of [1e21, 0.1, true, [["a.ogg"]], ["a", ".ogg"], [null], [null, "x.ogg"], ["a", ["x.\ud800"]], "null", { audio: "a.ogg" }, [{}]].entries()) {
    await tool(`held tool: url value ${i}`, file(url));
  }
  for (const [i, language] of ["\u0000", " ", 1e21, -1, [[]], [[], []], "ü\"q\"", "\r\r\n\n", "\ud83d\ude00\ude00", { valueOf: 1 }].entries()) {
    await tool(`held tool: language value ${i}`, { ...file("a.ogg"), input: { audio_url: "a.ogg", language } });
  }
  await tool("held tool: no url and a language that has no text", { args: key, input: { language: { toString: 1, valueOf: 2 } }, fetch: [] });
  for (const [i, projectPath] of ["<home>/proj/", "<home>/proj/../proj/.", "<home>/proj/sub", "", "rel", "<home>/nothing"].entries()) {
    await tool(`held tool: project ${i}`, file("a.ogg", undefined, { projectPath }));
  }
  for (const [i, args] of [["k", "http://localhost:1/v9/", "m\r\nn"], ["k ", "http://localhost:1", "\ud800é"], ["\tk\n", "http://localhost:1/a b", ""], ["é", "http://localhost:1/?q=", "m\"n"]].entries()) {
    await tool(`held tool: made with ${i}`, { args, input: { audio_url: "a.ogg" }, fetch: [say({ text: "e" })] });
  }
  for (const [i, body] of [
    { text: { length: "7" } }, { text: { length: null } }, { text: false }, { text: "\u0000\ud83d" }, { text: "a", error: 1 }, { TEXT: "a" }, [{ text: "a" }], true, "0", " {\"text\":\"spaced\"}\n",
    "{\"text\":\"a\",\"text\":\"b\"}", "{'text':1}", "{\"text\":\"a\"}x", "{\"text\":\"\u0001\"}", "undefined", "<html><body>gateway</body></html>", "{\"__proto__\":{\"text\":\"p\"}}", "{\"text\":01}", "\ufeff\ufeff{}",
  ].entries()) {
    await tool(`held tool: answer ${i}`, file("a.ogg", [say(body)]));
  }
  const soon = { "retry-after": "0.001" };
  await tool("held tool: an answer with no body", file("a.ogg", [{ status: 204 }]));
  await tool("held tool: 201 and text", file("a.ogg", [say({ text: "made" }, { status: 201 })]));
  await tool("held tool: 404 with no body", file("a.ogg", [{ status: 404 }]));
  await tool("held tool: 404 with an empty body", file("a.ogg", [say("", { status: 404 })]));
  await tool("held tool: overloaded", file("a.ogg", [say("later", { status: 529 })]));
  await tool("held tool: redirected", file("a.ogg", [say("moved", { status: 302, headers: { location: "https://x.example.com" } })]));
  await tool("held tool: a long refusal", file("a.ogg", [say(`${"é".repeat(1499)}𝒽 the end`, { status: 422 })]));
  await tool("held tool: rate limited, then fine", file("a.ogg", [say("slow", { status: 429, headers: soon }), say({ text: "ok" })]));
  await tool("held tool: rate limited to the end", file("a.ogg", [1, 2, 3].map((n) => say(`slow ${n}`, { status: 429, headers: soon }))));
  await tool("held tool: quota used up", file("a.ogg", [say("{\"error\":{\"message\":\"weekly limit\"}}", { status: 429, headers: { "retry-after": "279094" } })]));
  await tool("held tool: refused, down, then refused", file("a.ogg", [say("x", { status: 502, headers: soon }), say("no", { status: 400 })]));

  const remote = (url: string, policy: World, fetch: World[] = [say({ text: "far" })]) => ({ args: key, input: { audio_url: url }, policy: [policy], fetch });
  const cdn = "https://cdn.example.com/v.ogg";
  for (const [i, url] of [
    "https://", "https://[::1]/v.ogg", "https://[2001:db8::1]/v", "https://10.0.0.1/v", "https://0x7f.1/v", "https://localhost./v", "https://a.localhost/v", "http://api.telegram.org.evil.example.com/v",
    "https://metadata.google.internal/v", "https://x y/v", "http://127.0.0.1/bot1:a/v.ogg", "https://169.254.169.254/bot/bot//bot2/v", "https://127.0.0.1/bot\ud800/a\udc00",
  ].entries()) {
    await tool(`held tool: refused url ${i}`, remote(url, { status: 200 }));
  }
  for (const [i, url] of ["https://cdn.example.com:8443/bot1/x?y=/bot2/#f", "https://cdn.example.com/bot", "https://cdn.example.com/bot//bot7/bot8/", "https://CDN.example.com/robot1/a"].entries()) {
    await tool(`held tool: url in the log ${i}`, remote(url, { status: 404, body: "" }));
  }
  for (const [i, length] of ["26214400", "26214400.9", "26214401abc", " +26214402", "0x1900001", "1e9", "-26214402", "9".repeat(24), "", "5, 26214402", "Infinity"].entries()) {
    await tool(`held tool: declared length ${i}`, remote(cdn, { status: 200, headers: { "content-length": length }, body: "x" }));
  }
  for (const status of [201, 206, 299, 300, 304, 400, 503]) {
    await tool(`held tool: download answered ${status}`, remote(cdn, { status, ...(status === 304 ? {} : { body: "part" }) }));
  }
  await tool("held tool: a refused download that is too large", remote(cdn, { status: 500, headers: { "content-length": "99999999" }, body: "x" }));
  await tool("held tool: a download of nothing", remote(cdn, { status: 200, body: "" }));
  await tool("held tool: one byte too many", remote(cdn, { status: 200, zeros: 25 * 1024 * 1024 + 1 }));
  await tool("held tool: a body that breaks", remote(cdn, { status: 200, broken: "terminated" }));
  await tool("held tool: a download that does not answer", remote(cdn, { hang: true }));
  await tool("held tool: a body that stalls", remote(cdn, { status: 200, stalls: true }));
  await tool("held tool: a download that throws a secret", remote(cdn, { error: `Bearer ${"sk-" + "ant0123456789abcdefghij0123456789"}` }));
  await tool("held tool: downloaded, then no answer to read", remote(cdn, { status: 200, body: "b" }, [say("oops")]));

  // ── Incoming messages ─────────────────────────────────────────────────────
  const openai = { OPENAI_API_KEY: "invented-openai-key" };
  const cloud = { ...openai, STT_MODE: "cloud" };
  const voice = (over: World = {}) => ({ type: "audio", name: "voice.ogg", mimeType: "audio/ogg", data: b64("OggS-voice"), size: 10, ...over });
  const linked = (url: string, over: World = {}) => voice({ data: undefined, url, ...over });
  const text = (t: string, extra: World = {}) => say({ text: t }, extra);

  await incoming("held incoming: an empty list", { vars: openai, text: "", attachments: [] });
  await incoming("held incoming: disabled wins over nothing to hear", { vars: { STT_MODE: "disabled" }, text: "", attachments: [{ type: "video", name: "v" }] });
  await incoming("held incoming: data and a url", { vars: openai, text: "", attachments: [voice({ url: "https://files.example.com/v.ogg" })], fetch: [text("data")] });
  await incoming("held incoming: declared larger than it is", { vars: openai, text: "", attachments: [voice({ size: 1e12 })], fetch: [text("fine")] });
  for (const [i, url] of [" https://files.example.com/v.ogg", "https:files.example.com/v.ogg", "\nhttps://files.example.com/v", "HTTPS://files.example.com/../v.wav", "data:audio/ogg,x", "a.ogg", "https://localhost/v.ogg"].entries()) {
    await incoming(`held incoming: link ${i}`, { vars: openai, text: "", attachments: [linked(url)] });
  }
  for (const [i, mimeType] of [undefined, null, "audio/ogg, audio/ogg", "audio/mp3", "audio/x-m4a", "audio/mp4", "video/webm", "application/octet-stream", "__PROTO__", "Constructor "].entries()) {
    await incoming(`held incoming: type ${i}`, { vars: openai, text: "note", attachments: [voice({ mimeType })], fetch: [text("v")] });
  }
  for (const [i, words] of ["voice message.", "[VOICE MESSAGE]\u2028", "(VOİCE MESSAGE)", "（語音消息）", "(MESSAGE VOCAL)", "\u200b", "\ud800", "\u0085", "0", "(음성 메시지)".normalize("NFD")].entries()) {
    await incoming(`held incoming: words ${i}`, { vars: cloud, text: words, attachments: [voice()], fetch: [text("said")] });
    await incoming(`held incoming: words ${i} unheard`, { vars: { STT_MODE: "cloud" }, text: words, attachments: [voice()] });
  }
  for (const [i, vars] of [
    { ...openai, STT_PROVIDER: "\u0085groq" }, { STT_PROVIDER: "groq", GROQ_API_KEY: "" }, { OPENAI_API_KEY: " ", GROQ_API_KEY: "g" }, { OPENAI_API_KEY: "k \n" }, { STT_PROVIDER: "OpenAI\t", OPENAI_API_KEY: "\u00e9" },
    { ...openai, STT_PROVIDER: "" }, { STT_MODE: "\u00a0Cloud", GROQ_API_KEY: "g" },
  ].entries()) {
    await incoming(`held incoming: settings ${i}`, { vars, text: "", attachments: [voice()], fetch: [text("ok")] });
  }
  await incoming("held incoming: names in the text", { vars: cloud, text: "  a\n", attachments: [voice({ name: "" }), voice({ name: "x\ny:" })], fetch: [text(" 1 "), text("2\n")] });
  await incoming("held incoming: two, one of a refused type", { vars: cloud, text: "", attachments: [voice({ name: "bad", mimeType: "text/plain" }), voice({ name: "good" })], fetch: [text("g")] });
  await incoming("held incoming: two, one a picture", { vars: cloud, text: "", attachments: [{ type: "image", name: "p" }, voice({ name: "good" })], fetch: [text("g")] });
  await incoming("held incoming: links side by side", {
    vars: cloud, text: "", attachments: [1, 2, 3].map((n) => linked(`https://files.example.com/${n}.ogg`, { name: `${n}` })), policy: [1, 2, 3].map((n) => ({ status: 200, body: `b${n}` })), fetch: [text("A"), text("B"), text("C")],
  });
  await incoming("held incoming: links that fail side by side", {
    vars: cloud, text: "t", attachments: [1, 2, 3].map((n) => linked(`https://files.example.com/${n}.ogg`, { name: `${n}` })), policy: [{ status: 500 }, { error: "gone" }, { status: 204 }], fetch: [text("C")],
  });
  await incoming("held incoming: five calls for three permits", {
    vars: cloud, messages: [
      { text: "m1", attachments: [voice({ name: "1", data: b64("OggS-1") }), voice({ name: "2", data: b64("OggS-2") }), voice({ name: "3", data: b64("OggS-3") })] },
      { text: "", attachments: [voice({ name: "4", data: b64("OggS-4") }), voice({ name: "5", data: b64("OggS-5") })] },
    ],
    fetch: [text("A", { delay: 120 }), text("B", { delay: 40 }), text("C", { delay: 80 }), text("D", { delay: 100 }), say("no", { status: 400, delay: 10 })],
  });

  // ── Microtasks ────────────────────────────────────────────────────────────
  const warm = [riff];
  const wavVoice = (name: string, over: World = {}) => voice({ name, data: b64("RIFF\u0000\u0000\u0000\u0000WAVE"), mimeType: "audio/wav", ...over });
  const run = (text: string) => ({ ok: { text } });
  // The warm call hears nothing, so that the model is not loaded by it.
  const cold = (queue: World[], runs: any[], loads: any[] = [{ ok: 1 }], more: World = {}) => ({ ...heard(runs, loads), wavefile: { queue: [none, ...queue] }, warm, ...more });
  await ticks("held ticks: local, loading the model", cold([one], [run("a")], undefined, { calls: [riff] }));
  await ticks("held ticks: local, two at once", cold([one, one], [run("a"), run("b")], undefined, { calls: [riff, riff] }));
  await ticks("held ticks: local, the model there", { ...heard([run("w"), run("a")]), wavefile: { queue: [one, one] }, warm, calls: [riff] });
  await ticks("held ticks: local, a load that fails for two", cold([one, one], [], [{ reject: "no" }], { calls: [riff, riff] }));
  await ticks("held ticks: local, no pipeline export", { transformers: { pipeline: false }, wavefile: { queue: [none, one, one] }, warm, calls: [riff, riff] });
  await ticks("held ticks: local, a run that fails", cold([one], [{ reject: "no" }], undefined, { calls: [riff] }));
  await ticks("held ticks: local, nothing heard", cold([one, none], [run(" ")], undefined, { calls: [riff, riff] }));
  await ticks("held ticks: local, no ffmpeg", { ...heard([]), which: false, warm: [ogg], calls: [ogg] });
  await ticks("held ticks: local, no packages", { warm: [ogg], calls: [ogg] });
  await ticks("held ticks: local, switched off", { vars: { STT_MODE: "disabled" }, calls: [ogg] });
  await ticks("held ticks: incoming, switched off", { vars: { STT_MODE: "disabled" }, calls: [{ text: "", attachments: [voice()] }, { text: "x" }] });
  await ticks("held ticks: incoming, a mode that runs nothing", { vars: { STT_MODE: "off" }, calls: [{ text: "", attachments: [voice()] }] });
  await ticks("held ticks: incoming, refused beside heard", cold([one], [run("a")], undefined, { calls: [{ text: "", attachments: [voice({ name: "bad", mimeType: "text/plain" }), wavVoice("good")] }] }));
  await ticks("held ticks: incoming, three heard here", cold([one, one, one], [run("a"), run(""), run("c")], undefined, { calls: [{ text: "", attachments: [wavVoice("1"), wavVoice("2"), wavVoice("3")] }] }));
  await ticks("held ticks: incoming, here and at the api", cold([one, none, one], [run("a"), { reject: "no" }], undefined, {
    vars: openai, calls: [{ text: "", attachments: [wavVoice("1"), wavVoice("2"), wavVoice("3")] }], fetch: [say("no", { status: 400, delay: 5 }), say("no", { status: 400, delay: 20 })],
  }));
  await ticks("held ticks: incoming, a load that fails, then a load that works", cold([one, one], [run("late")], [{ reject: "no" }, { ok: 1 }], {
    calls: [{ text: "", attachments: [wavVoice("1")] }, { text: "", attachments: [linked("nowhere", { name: "l" }), voice({ name: "bad", mimeType: "x" }), wavVoice("2")] }],
  }));
  await ticks("held ticks: incoming, links that go nowhere", { vars: cloud, calls: [{ text: "", attachments: [linked("http://files.example.com/v"), linked("")] }] });
  await ticks("held ticks: incoming, a link beside a clip", cold([one, none], [run("")], undefined, {
    order: true, vars: openai, fetch: [say("no", { status: 400, delay: 5 })], calls: [{ text: "", attachments: [linked("HTTPS://files.example.com/v.txt"), wavVoice("2"), linked("HTTPS://files.example.com/v.txt")] }, riff],
  }));
  // A file call takes a turn of the event loop, and what needs microtasks alone is done before it.
  await ticks("held ticks: local, no temporary folder beside a clip heard", {
    ...heard([run("a")]), wavefile: { queue: [one] }, vars: { TMPDIR: "<home>/nope" }, warm: [ogg], calls: [ogg, riff],
  });
  await ticks("held ticks: tool, a missing file beside a clip heard", { ...heard([run("w"), run("a")]), wavefile: { queue: [one] }, warm: [ogg], ...ff, calls: [{ input: { audio_url: "missing.ogg" } }, riff] });
  await ticks("held ticks: incoming, the api at once", { vars: cloud, calls: [{ text: "", attachments: [voice()] }], fetch: [say("no", { status: 400, delay: 5 })] });
  await ticks("held ticks: tool, refused before any call", { calls: [{ input: {} }, { input: { audio_url: "https://127.0.0.1/v" } }] });

  // ── No logger ─────────────────────────────────────────────────────────────
  const every = [
    ogg, ogg, { text: "", attachments: [voice()] }, { text: "", attachments: [linked("https://files.example.com/v.ogg")] }, { text: "", attachments: [linked("")] }, { text: "hello" },
    { input: { audio_url: "a.ogg" } }, { input: {} },
  ];
  await noLogger("held no logger: without the packages", { vars: openai, calls: every });
  await noLogger("held no logger: with the packages", { vars: openai, ...heard([run("a")]), wavefile: one, calls: every });
  await noLogger("held no logger: without wavefile", { vars: openai, ...heard([run("a")]), calls: every });
  await noLogger("held no logger: cloud", { vars: cloud, calls: every });
  await noLogger("held no logger: switched off", { vars: { STT_MODE: "disabled" }, calls: every });
}
