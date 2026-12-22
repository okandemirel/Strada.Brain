// How the sb-log fixtures hold text: a string is cut into pieces of four (and a long run of one
// character is [character, count]), so that no invented key stands whole in a committed file and
// long inputs stay small. An object is {"$o": [[key, value]]}, which also keeps its key order.
// `tests/common/mod.rs` reads it back.

const RUN = 32;

export function packText(text) {
  if (text.length <= 8) return text;
  const pieces = [];
  let at = 0;
  let piece = "";
  const flush = () => {
    if (piece) pieces.push(piece);
    piece = "";
  };
  while (at < text.length) {
    let end = at + 1;
    while (end < text.length && text[end] === text[at]) end += 1;
    if (end - at >= RUN) {
      flush();
      pieces.push([text[at], end - at]);
      at = end;
      continue;
    }
    piece += text[at];
    at += 1;
    if (piece.length === 4) flush();
  }
  flush();
  return { $p: pieces };
}

export function pack(value) {
  if (typeof value === "string") return packText(value);
  if (value === null || typeof value !== "object") return value;
  if (Array.isArray(value)) return Array.from(value, pack);
  return { $o: Object.keys(value).map((k) => [packText(k), pack(value[k])]) };
}
