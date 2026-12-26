// Records what the HEARTBEAT.md parser answers for invented files: the definitions and the
// warnings.
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { parseHeartbeatFile, parseNaturalTime } from "../../../../src/daemon/heartbeat-parser.js";
import * as logging from "../../../../src/utils/logger.js";

const rec = recorder("W9-DMN1");
const seed = Number(process.env.SB_SEED ?? 1);
const next = random(seed);
const pick = <T>(list: T[]): T => list[Math.floor(next() * list.length)]!;
const int = (low: number, high: number) => low + Math.floor(next() * (high - low + 1));

const logger = logging.createLogger("warn", process.env.SB_LOG_FILE ?? "/dev/null");
logger.silent = false;
for (const transport of logger.transports) transport.silent = true;
let warnings: string[] = [];
logger.warn = ((message: string) => { warnings.push(message); return logger; }) as typeof logger.warn;

const config = { morningHour: 7, afternoonHour: 13, eveningHour: 21 };
const json = (value: unknown) => JSON.parse(JSON.stringify(value, (_, v) => (typeof v === "number" && !Number.isFinite(v) ? { $js: String(v) } : v)));
let n = 0;
const file = (content: string, custom: boolean = false) =>
  rec.case(`file ${n++}`, "file", { content, custom }, () => {
    warnings = [];
    const defs = parseHeartbeatFile(content, custom ? config : undefined);
    return { defs: json(defs), warnings };
  });
const time = (text: string) => rec.case(`time ${n++}`, "time", { text }, () => parseNaturalTime(text, config) ?? null);

for (const text of [
  "", "   ", "every morning", "Every  Afternoon", "every evening please", "daily", "DAILY standup", "every hour", "every 5 min", "every 15 minutes",
  "every 0 minutes", "every 007 mins", "every 5 minutess", "weekly on monday", "weekly on Sunday", "weekly on funday", "weekly on constructor",
  "weekly on __proto__", "weekly on toString", "weekly on hasOwnProperty", "weekly on valueOf", "weekly on _monday", "everymorning", "every\tmorning",
  "every\nmorning", "every\u00a0morning", "every morningé", "éevery morning", "every ١ minutes", "every ５ minutes", "hourly", "weekly  on  friday.",
  "\ufeffdaily\u2028", "every morning every 5 min", "DAİLY", "every \u212Aour",
]) time(text);

const doc = (...sections: string[]) => `# Heartbeat\n\nSome text\n\n${sections.join("\n\n")}\n`;
const s = (heading: string, ...lines: string[]) => [`### ${heading}`, ...lines].join("\n");

file("");
file("   \n ");
file("no headings at all\n- cron: * * * * *");
file(doc(s("Morning Report", "- cron: 0 9 * * *", "- action: report"), s("Morning  report!", "- cron: 0 9 * * *", "- action: again")));
file(doc(s("Broken", "- type: cron", "- cron: nope", "- action: x"), s("broken", "- cron: * * * * *", "- action: fixed")));
file(doc(s("  ", "- cron: * * * * *"), s("!!!", "- cron: * * * * *"), s("-a-", "- cron: * * * * *", "- action: y"), s("ÄÖ Straße 2", "- cron: @daily", "- action: z")));
file(doc(s("Nothing"), s("Odd", "- type: deploy", "- action: x"), s("Odd2", "- type: Cron", "- action: x"), s("Proto", "- type: constructor")));
file(doc(s("A", "- cron: * * * * *"), s("B", "- type: cron", "- action: x"), s("C", "- type: file-watch", "- action: x"), s("D", "- type: file-watch", "- path: ./src"), s("E", "- type: checklist"), s("F", "- type: webhook")));
file(doc(s("Shared", "- cron: * * * * *", "- action: x", "- timeout: 30", "- enabled: FALSE", "- cooldown: 60")));
file(doc(s("Shared2", "- cron: * * * * *", "- action: x", "- timeout: abc", "- enabled: yes", "- cooldown: 1e3")));
file(doc(s("Shared3", "- cron: * * * * *", "- action: x", "- timeout: -0", "- enabled: true", "- cooldown: 0x10", "- timeout: 9")));
file(doc(s("Case", "-   CRON:    */5 * * * *   ", "  - Action:   spaced   out  ")));
file(doc(s("Watch", "- type: file-watch", "- path: ./src", "- action: look", "- pattern: **/*.ts", "- debounce: 250ms", "- recursive: False", "- ignore: a, ,b,, c ")));
file(doc(s("Watch2", "- type: file-watch", "- path: /tmp/x", "- action: look", "- ignore: ,", "- recursive: TRUE", "- debounce: x")));
file(doc(s("List", "- type: checklist", "- action: do", "- [ ] 🔴 first (every morning)", "  more detail", "  and more", "- [x] 🟢 second (daily)", "- [X] 🟡 third ( weekly on friday )  ", "- [ ] fourth 🟢🔴 (not a time)", "- [ ] (every hour)", "- [ ] fifth (a) (every 5 min)", "- [ ] sixth (nested (daily))", "-  [ ]  seventh", "-[ ] no", "- [] no", "- [y] no", "  - [ ] indented (daily)", "    continuation", "\t\tdeep", " one space"), ), true);
file(doc(s("Emoji", "- type: checklist", "- action: do", "- [ ] 🔵 blue 😀 (daily)", "- [ ] 🔶 half 🟰 stripped", "- [ ] 🟠🟣 other", "- [ ] 🔴🔴 twice 🟡")));
file(doc(s("Hook", "- type: webhook", "- action: handle", "- cooldown: 5")));
file(doc(s("CRLF", "- cron: 0 9 * * *", "- action: x")).replace(/\n/g, "\r\n"));
file(doc(s("CR", "- cron: 0 9 * * *", "- action: x")).replace(/\n/g, "\r"));
file("### First\n- cron: * * * * *\n- action: x\n#### Sub\n### Second\r\n- cron: * * * * *\r\n- action: y\n ### not\n###no\n####  no\n### \n");
file("\ufeff### Bom\n- cron: * * * * *\n- action: x");
file("x\u2028### After a separator\u2028- cron: * * * * *\n- action: x\u2029### Third\n- cron: * * * * *\n- action: y");
file(doc(s("İstanbul KELVİN \u212A", "- cron: * * * * *", "- action: x")));
file(doc(s("Sep", "- type:\u00a0webhook", "- action:\u3000wide\u3000", "- cooldown:\ufeff7")));
file(doc(s("Empty values", "- cron: * * * * *", "- action:   ", "- action: second")));

// Lines drawn at random from what a file is made of.
const pieces = ["### ", "#### ", "- ", "  ", "\t", "type", "cron", "action", "path", "pattern", "debounce", "recursive", "ignore", "timeout", "enabled", "cooldown", ": ", ":", "file-watch", "checklist", "webhook", "[ ]", "[x]", "🔴", "🟡", "🟢", "(daily)", "(every 3 min)", "(", ")", "* * * * *", "0 9 * * 1", "bad", "true", "false", "12", " ", "Ab", "é", ",", "\r", "-", "weekly on tuesday"];
for (let i = 0; i < 1500; i++) {
  const lines: string[] = [];
  for (let l = int(1, 12); l > 0; l--) {
    const shape = int(0, 5);
    if (shape === 0) lines.push(`### ${pick(["One", "Two", "one!", "Three ü", "", "--"])}`);
    else if (shape === 1) lines.push(`- type: ${pick(["cron", "file-watch", "checklist", "webhook", "other"])}`);
    else if (shape === 2) lines.push(`- ${pick(["cron", "action", "path", "pattern", "debounce", "recursive", "ignore", "timeout", "enabled", "cooldown", "Action"])}: ${pick(["* * * * *", "do it", "true", "False", "5", "5s", "-1", "", "a,b", "  ", "0 25 * * *", "@daily"])}`);
    else if (shape === 3) lines.push(`${pick(["", "  "])}- [${pick([" ", "x", "X"])}] ${pick(["🔴 ", "🟡 ", "🟢 ", ""])}task ${pick(["(daily)", "(every evening)", "(weekly on saturday)", "(x)", "()", "( )", "", "(every 2 minutes) "])}`);
    else lines.push(Array.from({ length: int(1, 6) }, () => pick(pieces)).join(""));
  }
  file(lines.join("\n"), next() < 0.3);
}
// Whole sections, so that most of them make a trigger.
for (let i = 0; i < 400; i++) {
  const sections: string[] = [];
  for (let k = int(1, 4); k > 0; k--) {
    const type = pick(["cron", "file-watch", "checklist", "webhook"]);
    const lines = next() < 0.2 && type === "cron" ? [] : [`- type: ${type}`];
    lines.push(`- action: ${pick(["do it", "look 🔴", "a - b: c", "x"])}`);
    if (type === "cron") lines.push(`- cron: ${pick(["* * * * *", "0 9 * * 1-5", "@hourly", "0 0 31 2 *", "0 0 L * *", "61 * * * *", "* * * * * *", "0 0 * * 7"])}`);
    if (type === "file-watch") lines.push(`- path: ${pick(["./src", "/a b", "."])}`);
    for (const field of ["pattern", "debounce", "recursive", "ignore", "timeout", "enabled", "cooldown"]) {
      if (next() < 0.25) lines.push(`- ${field}: ${pick(["5", "0", "-3", "07s", "1.5", "true", "FALSE", "x,y , z", "*.md", " 9 "])}`);
    }
    if (type === "checklist") {
      for (let t = int(0, 4); t > 0; t--) {
        lines.push(`- [${pick([" ", "x"])}] ${pick(["🔴 ", "🟡 ", "🟢 ", "", "🔴🟢 "])}${pick(["call", "ship it", "a (b) c"])} ${pick(["(daily)", "(every morning)", "(every evening)", "(every hour)", "(every 45 minutes)", "(weekly on wednesday)", "(sometime)", "", "(every 90 min)"])}`);
        if (next() < 0.4) lines.push(pick(["  note", "    more 🟢", " short", ""]));
      }
    }
    for (let a = lines.length - 1; a > 0; a--) if (type !== "checklist" && next() < 0.3) [lines[a], lines[0]] = [lines[0]!, lines[a]!];
    sections.push(s(pick(["Job", "Job!", "Nightly run", "Über check", "x y", String(k)]), ...lines));
  }
  file(doc(...sections), next() < 0.3);
}
rec.write();
