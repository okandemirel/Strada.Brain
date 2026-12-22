// Records what `scripts/source-launcher.mjs` tells the app about the source checkout, through
// its two exports. `main` composes them: an app started from source gets
// `sourceCheckoutFlagForChild`, any other keeps the variable as it was. Importing the launcher
// runs nothing.
// @ts-expect-error the launcher is plain JavaScript
import { shouldRunFromSource, sourceCheckoutFlagForChild } from "../../../scripts/source-launcher.mjs";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-app/launcher");
const rand = random(Number(process.env.SB_SEED ?? 20261223));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;

const WORDS = ["preset", "list", "show", "set", "models", "budget", "--json", "start", "cli", "setup", "doctor",
  "update", "version-info", "kill", "stop", "restart", "status", "--help", "-h", "--version", "-V", "--web",
  "--terminal", "--daemon", "--cli", "--telegram", "help", "Start", "--web=1", "-v", "preset set", ""];
const VALUES = [null, "", " ", "true", "TRUE", " yes ", "1", "false", "False", " FALSE\t", "0", "no", "NO", "off",
  "00", "nope", "\u00a0no\u00a0", "\uFEFFfalse"];

let next = 0;
const see = (args: string[], value: string | null): void => {
  next += 1;
  record.case(`${next} ${JSON.stringify([args, value])}`, "launcher", [args, value], () =>
    shouldRunFromSource(args)
      ? sourceCheckoutFlagForChild(value === null ? {} : { STRADA_SOURCE_CHECKOUT: value })
      : value,
  );
};
for (const word of WORDS) {
  see(["preset", word], null);
  see(["preset", word], "no");
}
for (const value of VALUES) {
  see(["preset", "show", "--help"], value);
  see(["preset", "list"], value);
}
for (let i = 0; i < 400; i += 1) {
  see(["preset", ...Array.from({ length: Math.floor(rand() * 4) }, () => pick(WORDS))], pick(VALUES));
}
// No argument at all runs from source too.
for (const value of [null, "no", "true"]) see([], value);
record.write();
