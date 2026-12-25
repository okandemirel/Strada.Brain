// Records the three functions the port takes from the runtime paths instead of porting a second
// copy, as `scripts/source-launcher.mjs` answers through its exports: every spelling of the
// source-checkout flag against every launch folder.
import path from "node:path";
import { pathToFileURL } from "node:url";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-launcher");
const repository = process.cwd();
const original = await import(pathToFileURL(path.join(repository, "scripts", "source-launcher.mjs")).href);

const spellings = ["true", "false", "1", "0", "yes", "no", "off", "on", "maybe", "yeſ", "İ", "no\u0000"];
const padded = spellings.flatMap((s) => [s, s.toUpperCase(), ` ${s}\t`, `\u00a0${s}\ufeff`, `\u2028${s}\u3000`, `\u0085${s}`, `\u200b${s}`]);
const flags = [null, "", " ", "\ufeff", ...new Set(padded)];
const launches = [null, "", " \t", "\ufeff", "/given", "  /given/x\t", "rel/dir", "\u00a0/n b\u3000", "\u0085/x", "/a//b/../c/"];

let i = 0;
for (const flag of flags) {
  for (const launch of launches) {
    const env: Record<string, string> = { STRADA_HOME: "state" };
    if (flag !== null) env["STRADA_SOURCE_CHECKOUT"] = flag;
    if (launch !== null) env["STRADA_LAUNCH_CWD"] = launch;
    const given = { platform: "linux", env, homeDir: "/h", rootDir: "/no-such-install" };
    record.case(`fold-${i++}`, "roots", [given], () => {
      const roots = original.resolveRuntimeRoots(given);
      const here = (s: string) => s.split(repository).join("$CWD");
      return [roots.installRoot, roots.sourceCheckout, here(roots.configRoot), original.sourceCheckoutFlagForChild(env)];
    });
  }
}

record.write();
