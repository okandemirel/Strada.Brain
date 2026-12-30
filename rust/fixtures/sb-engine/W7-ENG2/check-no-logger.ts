// Records check-no-logger.json: check.ts's worlds in a process whose logger was never made, where
// asking for the logger throws.
process.env["SB_ENG2_CHECK"] = "no-logger";
process.env["SB_COUNT"] = "30";
await import("./run.js");
