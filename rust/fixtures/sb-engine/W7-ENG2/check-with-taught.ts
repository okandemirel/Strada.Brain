// Records check-with-taught.json: check.ts's worlds with personas on disk and stored instincts.
process.env["SB_ENG2_CHECK"] = "taught";
process.env["SB_COUNT"] = "120";
await import("./run.js");
