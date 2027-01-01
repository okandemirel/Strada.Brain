#!/usr/bin/env node
// The `strada` command of the npm package. It is `dist/index.js`, except that with
// STRADA_ENGINE=rust the native program of this version runs in its place. It sits in a folder
// `dist` under the name `index.js` because a running Strada is found by `dist/index.js start` in
// its command line (core/auto-updater.ts).
//
// `uninstall` stays with Node, which hands it to the source launcher.
let handed = false;
if (process.env.STRADA_ENGINE === "rust" && process.argv[2] !== "uninstall") {
  const { handOff } = await import("../../scripts/native-binary.mjs");
  handed = await handOff(process.argv.slice(2), { STRADA_NATIVE_ENTRY: "dist" });
}
if (!handed) await import("../../dist/index.js");
