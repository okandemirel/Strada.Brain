// Inputs drawn from a seed after the port was written: `SB_SEED=<n> record.mjs record.ts <out>`.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";
import type { Case } from "./types.js";

export function heldout(seed: number): Case[] {
  const next = random(seed);
  const int = (n: number) => Math.floor(next() * n);
  const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
  const many = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));
  const chance = (p: number) => next() < p;
  const cases: Case[] = [];
  const add = (op: string, input: unknown) => cases.push([`${op} ${cases.length}`, op, input]);

  const atoms = [
    "a", "word ", " ", "\n", "\n\n", "\n\n\n", "#", "# ", "## ", "1.", "12.", ">", "> ", "```", "```cs\n", "<!--", "spoiler", "-->",
    "<!-- /spoiler -->", "<!-- spoiler -->", "---", "***", "___", "-", "*", "_", "`", ".", "  ", "\t", "\u00a0", "\ufeff", "\u2028", "\r\n", "$1", "$&",
    "😀", "é", "İ", "ß",
  ];
  const text = (n: number) => many(int(n), () => pick(atoms)).join("");
  const sized = () => pick([
    () => text(12),
    () => text(12),
    () => text(12),
    () => text(40),
    () => text(40),
    () => pick(["", " ", "ok", "Hello"]),
    () => pick(["x", "ab ", "line\n", "para\n\n", "😀", "End. "]).repeat(pick([1999, 2001, 4100]) / 2),
  ])();

  for (let i = 0; i < 200; i++) add("format", { text: text(30) });
  for (let i = 0; i < 120; i++) {
    add("truncate", { text: text(20), max: pick([-2, 0, 1, 2, 3, 4, 5, 7, 10, 20, 3.5, 2000]), ellipsis: chance(0.6) });
  }

  for (let i = 0; i < 80; i++) {
    const config = {
      requestsPerSecond: pick([1, 3, 10, 50, 1000]),
      minDelayMs: pick([0, 1, 10, 20, 100]),
      burstSize: pick([0, 1, 2, 3, 5]),
      cooldownMs: pick([0, 100, 1000]),
    };
    const steps = many(4 + int(14), () => {
      const step = pick([
        () => ["acquire"], () => ["acquire"], () => ["acquire"], () => ["acquire"],
        () => ["advance", pick([1, 10, 99, 100, 333, 1000])],
        () => ["limit", pick([null, 0, 1, 250, 2000])],
        () => (chance(0.3) ? ["dispose"] : ["acquire"]),
      ])();
      return chance(0.5) ? { do: step, now: true } : { do: step };
    });
    cases.push([`limiter ${cases.length}`, "limiter", { config, steps }]);
  }

  const channelIds = ["c1", "c2", "t", "v", "n", "m"];
  const channels = () => ({
    c1: pick(["text", "text", "text", "thread", "dm", "voice", "nontext", "missing"]),
    c2: "text", t: "thread", v: "voice", n: "nontext", m: "missing",
  });
  const failure = () => pick<unknown>([
    "ok", "ok", "boom", "Unknown Message", "hang",
    { message: "You are being rate limited", status: 429, retryAfter: pick([0, 50, 700, 3000]) },
    { message: "429", status: 429 },
    { message: "Missing Permissions", status: 403 },
  ]);
  const plans = () => {
    const keys = ["send:c1", "send:c2", "send:t", "edit:m1", "edit:m2", "typing:c1", "fetch:c1", "put", "login", "destroy",
      "reply:d1", "reply:d2", "idefer:i1", "iedit:i1", "iedit:i2", "ireply:i1", "iupdate:i1", "thread:c1", "reaction.fetch:d9", "member:y"];
    const made: Record<string, unknown[]> = {};
    for (let i = int(4); i > 0; i--) made[pick(keys)] = many(1 + int(3), failure);
    return made;
  };

  const user = () => pick(["u1", "u1", "u1", "u2", "stranger"]);
  const where = () => pick(["c1", "c1", "c1", "c2", pick(channelIds), "zz"]);
  const roles = () => pick<string[] | undefined>([undefined, [], ["r1"], ["zz", "r1"], ["zz"]]);
  const option = (name: string, type: number, value: unknown) => ({ name, type, value });
  const command = () => {
    const [name, options] = pick<() => [string, object[]]>([
      () => ["ask", [option("question", 3, text(8) || "q")]],
      () => ["analyze", []],
      () => ["generate", [option("type", 3, pick(["module", "system"])), option("name", 3, "N"), ...(chance(0.5) ? [option("description", 3, text(5))] : [])]],
      () => ["autonomous", [option("action", 3, pick(["on", "off", "status"])), ...(chance(0.5) ? [option("hours", 4, pick([0, 1, 168]))] : [])]],
      () => ["model", [option("action", 3, pick(["list", "reset", "opal"])), ...(chance(0.5) ? [option("model", 3, pick(["", "m-1"]))] : [])]],
      () => ["search", [option("query", 3, "pool"), ...(chance(0.5) ? [option("type", 3, "code")] : [])]],
      () => ["status", []],
      () => ["help", []],
      () => ["thread", [option("topic", 3, pick(["Design", "t".repeat(120), ""])), ...(chance(0.5) ? [option("initial_message", 3, sized())] : [])]],
      () => [pick(["ask", "generate", "search", "nothing", "reload"]), chance(0.5) ? [] : [option("question", pick([3, 4]), pick<unknown>([null, 1, "s"]))]],
    ])();
    return { command: name, options };
  };
  const file = () => {
    const name = pick(["a.png", "g.pdf", "c.mp4", "a.zip", "s.mp3", "t.txt"]);
    const contentType = pick(["image/png", "application/pdf", "video/mp4", "application/zip", "audio/mpeg", "text/plain", null]);
    return { name, contentType, url: chance(0.9) ? `https://cdn.invalid/${name}` : "", size: pick([1, 1000, 99999999999]) };
  };
  const png = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0]).toString("base64");
  const pdf = Buffer.from("%PDF-1.4 invented").toString("base64");
  const downloads = () => {
    const made: Record<string, object> = {};
    for (const [name, type] of [["a.png", "image/png"], ["g.pdf", "application/pdf"]]) {
      if (chance(0.7)) made[`https://cdn.invalid/${name}`] = { data: pick([png, pdf]), mimeType: type };
    }
    return made;
  };

  for (let i = 0; i < 260; i++) {
    let messages = 0;
    let interactions = 0;
    let confirms = 0;
    let streams = 0;
    const step = (): unknown[] => pick<() => unknown[]>([
      () => ["connect"],
      () => ["disconnect"],
      () => ["health"],
      () => ["advance", pick([1, 99, 100, 200, 1000, 2000, 5000, 31000, 121000])],
      () => ["advance", pick([100, 1000])],
      () => ["advance", 100],
      () => ["sendText", where(), sized()],
      () => ["sendText", where(), sized()],
      () => ["sendMarkdown", where(), sized(), chance(0.5) ? `run-${int(3)}` : null],
      () => ["typing", where()],
      () => ["createThread", where(), pick(["T", "t".repeat(130), ""]), pick([null, 60, 1440])],
      () => ["sendInThread", pick(["t", "c1", "m", "zz"]), sized(), chance(0.5)],
      () => (confirms++, ["confirm", where(), pick(["Proceed?", text(6)]), many(int(4), () => pick(["Yes", "No", "", "o".repeat(90), "😀".repeat(45)])), pick([null, "", "why", "d".repeat(1100)]), pick([null, "u1", ""])]),
      () => {
        // The ids of confirmations count every random id drawn, so a click guesses one.
        const n = String(1 + int(6)).padStart(8, "0");
        return ["interaction", { type: "button", id: `i${1 + (interactions++ % 2)}`, channel: where(), user: user(), roles: roles(), customId: pick([`confirm_${n}0000:${int(3)}`, "confirm_000000010000:0", "confirm_000000010000:1", "nothing", "a:b:c", ""]) }];
      },
      () => (streams++, ["startStream", where()]),
      () => ["update", int(Math.max(1, streams)), sized()],
      () => ["finalize", int(Math.max(1, streams)), sized()],
      () => {
        const files = chance(0.25) ? many(1 + int(2), file) : undefined;
        return ["message", {
          id: `d${1 + (messages++ % 3)}`, channel: where(), author: user(), roles: roles(), bot: chance(0.05),
          content: pick(["hello", "", "/x", "  hi ", sized()]), at: int(1000),
          ...(chance(0.2) ? { reference: "d0" } : {}),
          ...(files ? { attachments: files } : {}),
          ...(chance(0.1) ? { noTyping: true } : {}),
          ...(chance(0.1) ? { textBased: false } : {}),
        }];
      },
      () => ["interaction", { type: "chat", id: `i${1 + (interactions++ % 2)}`, channel: pick(["c1", "c1", "c2"]), user: user(), roles: roles(), ...command() }],
      () => ["interaction", { type: "chat", id: `i${1 + (interactions++ % 2)}`, channel: pick(["c1", "c2"]), user: "u1", ...command() }],
      () => ["reaction", {
        message: "d9", channel: where(), user: pick(["u1", "x", "y", "stranger"]), emoji: pick(["👍", "👎", "thumbsup", "thumbsdown", "🎉", null]),
        ...(chance(0.3) ? { partial: true } : {}), ...(chance(0.1) ? { bot: true } : {}),
        ...(chance(0.5) ? { guild: true, cached: chance(0.5) ? { x: ["r1"] } : {}, members: { y: pick([["r1"], ["no"]]) } } : {}),
      }],
      () => ["release", pick(["send:c1", "send:t", "login", "handler", "handler", "edit:m1", "iedit:i1", "typing:c1"]), ...(chance(0.3) ? ["closed"] : [])],
      () => pick<() => unknown[]>([
        () => ["ready"], () => ["invalidated"], () => ["error", "socket hang up"], () => ["warn", "slow"],
        () => ["shardDisconnect", pick([null, 1000, 4004]), 0], () => ["shardReconnecting", 0], () => ["shardResume", 0, int(9)],
        () => ["claims", pick(["81384788765712384", "1203456789012345678", "-1", "x", "123456789012345678901"])],
      ])(),
    ])();
    const steps = many(4 + int(14), () => (chance(0.25) ? { do: step(), now: true } : { do: step() }));
    if (chance(0.6)) steps.unshift({ do: ["connect"] });
    add("scenario", {
      channels: channels(),
      plans: plans(),
      downloads: downloads(),
      steps,
      handler: many(int(4), () => pick(["ok", "throw:boom", "throw:ECONNREFUSED", "send:pong", "markdown:**b**", "hang"])),
      ...(chance(0.1) ? { noHandler: true } : {}),
      ...(chance(0.1) ? { feedback: false } : {}),
      ...(chance(0.3) ? { commands: true, guildId: pick(["g1", ""]) } : {}),
      ...(chance(0.1) ? { user: pick([null, { id: "app1", tag: null }]) } : {}),
      ...(chance(0.1) ? { ping: pick([-1, 0, 12.5, 1234]) } : {}),
      ...(chance(0.05) ? { ready: false } : {}),
    });
  }
  return cases;
}
