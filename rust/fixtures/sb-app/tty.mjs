// Preloaded into a recorded command: its streams say they are terminals this wide, which is all
// commander asks them (`SB_COLUMNS`, `SB_ERR_COLUMNS`).
for (const [stream, name] of [[process.stdout, "SB_COLUMNS"], [process.stderr, "SB_ERR_COLUMNS"]]) {
  const columns = process.env[name];
  if (columns === undefined) continue;
  Object.defineProperty(stream, "isTTY", { value: true });
  Object.defineProperty(stream, "columns", { value: Number(columns) });
}
