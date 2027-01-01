// Records `h targets` again where the recorder of record-windows.mjs runs it: record.ts takes its
// output file and its scenarios from the command line.
process.argv[2] = process.env["SB_REPLAY_OUT"]!;
process.argv[3] = "rust/fixtures/sb-web/W10-WEB1/held-out-targets.ts";
await import("./record.js");
