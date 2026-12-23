// The shape and content of a SQLite file as better-sqlite3 reads it; `sb_replay::schema::dump`
// runs the same statements. A value is shown by type, SQL literal and bytes, so that a number
// stored as text, or a byte that differs, is seen.

const quoted = (name) => `"${String(name).replaceAll('"', '""')}"`;

export function dump(db) {
  const query = (sql) => db.prepare(sql).all();
  const master = query("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name");
  // No prototype: a table may be named `__proto__`.
  const tables = Object.create(null);
  for (const { type, name } of master) {
    if (type !== "table") continue;
    const info = query(`PRAGMA table_info(${quoted(name)})`);
    const columns = info.flatMap(({ name: column }, i) => [
      `typeof(${quoted(column)}) AS t${i}`,
      // `quote` and `hex` write a negative zero as `0.0`.
      `CASE WHEN typeof(${quoted(column)}) = 'real' AND ${quoted(column)} = 0 AND atan2(${quoted(column)}, -1) < 0 THEN '-0.0' ELSE quote(${quoted(column)}) END AS q${i}`,
      `hex(${quoted(column)}) AS h${i}`,
    ]);
    // `quote` stops at a NUL: rows alike up to there are told apart by their bytes.
    const order = [...info.map((_, i) => `q${i}`), ...info.map((_, i) => `h${i}`)].join(", ");
    const rows = query(`SELECT ${columns.join(", ")} FROM ${quoted(name)} ORDER BY ${order}`);
    tables[name] = { info, rows };
  }
  return {
    master,
    tables,
    journalMode: query("PRAGMA journal_mode"),
    userVersion: query("PRAGMA user_version"),
    applicationId: query("PRAGMA application_id"),
    pageSize: query("PRAGMA page_size"),
    autoVacuum: query("PRAGMA auto_vacuum"),
    encoding: query("PRAGMA encoding"),
  };
}
