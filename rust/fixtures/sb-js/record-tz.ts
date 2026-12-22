// The zone Node is in when started with each `TZ`, and what it calls it. The C library's part of
// that is the machine's: recorded on macOS. SB_REVIEW_SEED does not apply, there is no chance here.
import { spawnSync } from "node:child_process";
import { readlinkSync } from "node:fs";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";

const out = recorder("sb-js-tz");
const host = readlinkSync("/etc/localtime").split("/zoneinfo/")[1]!;
const PROBE = `const at = (s) => [-new Date(s).getTimezoneOffset(), Date.parse(s)];
process.stdout.write(JSON.stringify({
  id: Intl.DateTimeFormat().resolvedOptions().timeZone ?? null,
  january: at("2026-01-15T12:00:00"), july: at("2026-07-15T12:00:00"), then: at("1970-01-15T12:00:00"),
}));`;
const child = (tz: string | null): unknown => {
  const env = { PATH: process.env.PATH, ...(tz === null ? {} : { TZ: tz }) };
  const run = spawnSync(process.execPath, ["-e", PROBE], { env, encoding: "utf8" });
  if (run.status !== 0) throw new Error(`probe failed for ${JSON.stringify(tz)}: ${run.stderr}`);
  return JSON.parse(run.stdout);
};
const VALUES = [null, "", "UTC", "GMT", "ACT", "PST", "IST", "SST", "EST", "MST", "HST", "CST", "CET", "EET", "PDT", "JST",
  "XYZ", "ABCD", "europe/istanbul", "europe/london", "America/new_york", "/usr/share/zoneinfo/Europe/London",
  "/usr/share/zoneinfo/Europe/Istanbul", "/etc/localtime", ":/etc/localtime", ":Europe/London", "posix/Europe/London",
  "right/Europe/London", ":", ":UTC", ":XXX5", ":/nonexistent", ":Europe/london", "JST-9", "GMT+3", "GMT+03", "gmt+3",
  "GMT+0", "gmt+0", "GMT+00", "GMT+9", "GMT-23", "GMT+24", "GMT+99", "GMT-0", "Etc/GMT+3", "Etc/GMT+12", "UTC+3", "UTC-14",
  "EST5EDT", "PST8PDT", "MST7MDT", "CST-7CDT", "US/Pacific", "Asia/Kolkata", "Asia/Calcutta", "Europe/Kyiv", "Europe/Kiev",
  "Etc/UTC", "Etc/GMT", "Zulu", "Mars/Olympus", "Factory", "Etc/Unknown", "+03:00", "-05", "05", "+5", "1", "A1", "-1",
  "+-1", "AB", "AB1", "A-1", "a/b5", "<abc>1", "<ab", "<+05>-5", "ABC-2:30", "XXX25", "XXX167", "XXX168", "ABC1DEF", "ABC1,",
  "ABC1:60", "UTC0", "EST5", "EST+", "GMT+", "Europe/London/", "Europe/Istanbul ", "America/Indiana", "  ", "local",
  "ab.c", "posixrules", "PosixRules", "America/Argentina/ComodRivadavia", "GMT0", "Europe/Dublin", "Australia/Lord_Howe",
  "Africa/Monrovia"];
for (const tz of VALUES) {
  out.case(`TZ ${JSON.stringify(tz)}`, "detect_zone", [tz, host], () => child(tz));
}
out.write();
