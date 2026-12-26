// Records what croner 10.0.1, as the daemon calls it, answers for `match` and `nextRun`.
import { Cron } from "croner";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { isOccurrenceDue } from "../../../../src/daemon/triggers/trigger-utils.js";

const rec = recorder("W9-DMN1");
const seed = Number(process.env.SB_SEED ?? 1);
const next = random(seed);
const pick = <T>(list: T[]): T => list[Math.floor(next() * list.length)]!;
const int = (low: number, high: number) => low + Math.floor(next() * (high - low + 1));

const zones = ["UTC", "Europe/Istanbul", "Europe/London", "America/New_York", "Australia/Lord_Howe", "America/Santiago", "Asia/Kolkata", "America/Sao_Paulo", "Africa/Casablanca"];

/** `new Cron` with what a look at `from` answers: the first five runs, and whether `from` matches. */
function look(expression: string, timezone: string | undefined, from: number) {
  const cron = new Cron(expression, { timezone, paused: true });
  const runs: number[] = [];
  let at = from;
  for (let i = 0; i < 5; i++) {
    const run = cron.nextRun(new Date(at));
    if (run === null) break;
    runs.push(run.getTime());
    at = run.getTime();
  }
  return { match: cron.match(new Date(from)), runs, matchFirst: runs.length > 0 ? cron.match(new Date(runs[0]!)) : null };
}
let n = 0;
const add = (expression: string, timezone: string | undefined, from: number) =>
  rec.case(`cron ${n++}`, "cron", { expression, timezone: timezone ?? null, from }, () => look(expression, timezone, from));

// Month ends, leap days and both clock changes of each zone, in a fixed list of expressions.
const fixed = [
  "0 9 * * *", "30 2 * * *", "0 2 * * *", "30 1 * * *", "*/15 * * * *", "0 * * * *", "0 0 31 * *", "0 0 29 2 *", "0 12 L * *",
  "0 12 LW * *", "0 12 15W * *", "0 12 1W * *", "0 12 31W * *", "0 0 * * 5#3", "0 0 * * 5L", "0 0 * * MON#1", "0 0 13 * FRI",
  "0 0 13 * +FRI", "0 0 * JAN-MAR MON-FRI", "@daily", "@Hourly", "@yearly", "@weekly", "@monthly", "@annually", "@midnight",
  "15 10 * * * 2028", "*/10 0 9 * * *", "0 0 0 1 1 * 2030/1", "0 0 * * 7", "0 0 * * 5-7", "0 0 * * sat-sun", "0 0 1,15,L * *",
  "0 0 30 2 *", "0 0 31 4 *", "0 0 * 2 1#5", "0 0 * * 0,1#2", "? ? ? * *", "0-30/10 */3 * * *", "0 0 L 2 *", "0 0 29,30,31 * *",
];
const transitions = [
  Date.UTC(2026, 2, 7, 12), Date.UTC(2026, 2, 28, 12), Date.UTC(2026, 9, 24, 12), Date.UTC(2026, 9, 31, 12), Date.UTC(2026, 3, 4, 12),
  Date.UTC(2026, 9, 3, 12), Date.UTC(2027, 1, 27, 23, 59, 59, 500), Date.UTC(2028, 1, 28, 23, 0), Date.UTC(2026, 11, 31, 23, 59, 59, 999),
  Date.UTC(2026, 8, 5, 12),
];
for (const expression of fixed) {
  for (const from of transitions) add(expression, pick(zones), from);
}
for (const zone of zones) {
  for (const expression of ["30 2 * * *", "30 1 * * *", "0 * * * *", "*/30 0-3 * * *"]) {
    for (const from of transitions) add(expression, zone, from + int(0, 3_600_000));
  }
}
// A zone the process takes by itself, one given as an offset, one nobody knows.
add("0 9 * * *", undefined, transitions[0]!);
add("0 9 * * *", "", transitions[0]!);
add("0 9 * * *", "+03:00", transitions[1]!);
add("0 9 * * *", "europe/istanbul", transitions[1]!);
add("0 9 * * *", "Mars/Olympus", transitions[1]!);
// A date and time in place of an expression.
for (const text of ["2026-03-08T02:30:00", "2027-01-01T00:00:00Z", "2027-01-01T00:00:00+05:00", "2026-11-01T01:30:00", "2027-06-15 12:00", "not:a date", "0 9 * * * :", ":", "12:00"]) {
  for (const zone of ["UTC", "America/New_York", undefined]) {
    add(text, zone, Date.UTC(2026, 11, 1));
    add(text, zone, Date.UTC(2028, 0, 1));
  }
}
// Random expressions, many of them refused.
const piece = (low: number, high: number): string => {
  const kind = int(0, 9);
  if (kind <= 2) return "*";
  if (kind === 3) return String(int(low, high));
  if (kind === 4) return `${int(low, high)}-${int(low, high)}`;
  if (kind === 5) return `*/${int(0, high + 3)}`;
  if (kind === 6) return `${int(low, high)},${int(low, high)}`;
  if (kind === 7) { const a = int(low, high); return `${a}-${int(a, high)}/${int(1, 7)}`; }
  if (kind === 8) return String(int(low, high));
  return pick([String(int(low - 1, high + 2)), "?", "x", "", `${int(low, high)}/2`, `/${int(1, 5)}`, "1-2-3", "-1", "1,,2", "5W", "L", "1#2"]);
};
const dayPiece = () => (int(0, 3) === 0 ? pick(["L", "LW", "15W", "W15", "1W", "31W", "L,1", "5L", "L-2", "1-5W", "*/2W", "3#1", "w", "lw", "0W", "32W"]) : piece(1, 31));
const weekPiece = () => (int(0, 2) === 0 ? pick(["5L", "1#1", "1#5", "1#6", "1#0", "1#", "+1", "+", "+*", "MON", "sun-sat", "fri-sun", "7", "8", "L", "2#L", "1-3#2", "*/2", "1#05", "0#1#2", "SUNL", "#2", "5#l", "1#LL"]) : piece(0, 7));
const monthPiece = () => (int(0, 4) === 0 ? pick(["JAN", "feb-apr", "DEC,JUN", "janx", "13", "0", "1L", "#1"]) : piece(1, 12));
for (let i = 0; i < 2500; i++) {
  const parts = [piece(0, 59), piece(0, 23), dayPiece(), monthPiece(), weekPiece()];
  if (int(0, 6) === 0) parts.unshift(piece(0, 59));
  if (int(0, 8) === 0) { if (parts.length === 5) parts.unshift("0"); parts.push(pick(["*", "2027", "2027-2030", "2030,2040", "*/2", "0", "10000", "9999", "2026/3"])); }
  if (int(0, 40) === 0) parts.pop();
  const from = Date.UTC(2026, int(0, 23), int(1, 28), int(0, 23), int(0, 59), int(0, 59), int(0, 999));
  add(parts.join(pick([" ", " ", " ", "  ", "\t"])), pick(zones), from);
}
for (const text of ["", "* * * *", "* * * * * * * *", "@reboot", "@nope", "@DAILY ", " @daily", "0 0 @daily", "0 9 * * *\u00a0", "9999999999999999999999 * * * *", "0-99999999999999999999/1 * * * *", "0 0 0 30 2 * 2027-9999"]) {
  add(text, "UTC", Date.UTC(2026, 11, 1));
}

// The catch-up window.
for (let i = 0; i < 400; i++) {
  const expression = pick(["0 9 * * *", "*/5 * * * *", "30 2 * * *", "0 */6 * * *", "@daily"]);
  const zone = pick(zones);
  const now = Date.UTC(2026, 2, int(1, 30), int(0, 23), int(0, 59), int(0, 59), int(0, 999));
  const last = now - int(0, 30) * pick([1000, 60_000, 3_600_000]);
  rec.case(`due ${i}`, "due", { expression, timezone: zone, last, now }, () => isOccurrenceDue(new Cron(expression, { timezone: zone, paused: true }), new Date(last), new Date(now)));
}
rec.write();
