// Records check.json: whole runs with what run.ts leaves out (a profile store, vaults, a pin, a
// lease, epochs, dollar limits, long histories). The recorder is run.ts itself.
process.env["SB_ENG2_CHECK"] = "1";
await import("./run.js");
