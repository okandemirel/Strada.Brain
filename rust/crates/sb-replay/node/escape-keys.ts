// Rewrites a recorded JSON file so that no line of it LOOKS like a provider's key to a secret scanner
// (docs/contracts/provider-key-literals.md): one letter of each match becomes its \u escape, so
// every reader of the JSON still gets the same text. record.mjs runs it on what it recorded.
//
//   node --import tsx rust/crates/sb-replay/node/escape-keys.ts <fixture.json>...
import { readFixtureText, settle, writeFixture } from "./pack.mjs";
import { DEFAULT_SECRET_PATTERNS } from "../../../../src/security/secret-patterns.js";

/** The generic shapes, no vendor's key (NOT_PROVIDER_KEY_PATTERNS of the contract's detector). */
const GENERIC = new Set([
  "firebase_private_key_id", "firebase_client_email", "jwt_token", "bearer_token", "basic_auth", "database_url",
  "aws_secret_key", "private_key", "connection_password", "api_key", "env_value", "secret_value",
]);
const patterns = DEFAULT_SECRET_PATTERNS.filter((entry) => !GENERIC.has(entry.name));

/** The first letter or digit after `from` that is not part of an escape already. */
function plainAt(line: string, from: number): number {
  for (let at = 0; at < line.length; at += 1) {
    if (line[at] === "\\") {
      at += line[at + 1] === "u" ? 5 : 1;
    } else if (at > from && /[A-Za-z0-9]/.test(line[at] as string)) {
      return at;
    }
  }
  throw new Error("no letter to escape");
}

export function escapeKeys(line: string): string {
  for (const { pattern } of patterns) {
    for (;;) {
      pattern.lastIndex = 0;
      const match = pattern.exec(line);
      pattern.lastIndex = 0;
      if (match === null) break;
      const at = plainAt(line, match.index);
      line = `${line.slice(0, at)}\\u${line.charCodeAt(at).toString(16).padStart(4, "0")}${line.slice(at + 1)}`;
    }
  }
  return line;
}

for (const name of process.argv.slice(2)) {
  const file = name.replace(/\.zst$/, "");
  // A recording made again lies beside the packed one it replaces.
  settle(file);
  const text = readFixtureText(file);
  const escaped = text.split("\n").map(escapeKeys).join("\n");
  if (JSON.stringify(JSON.parse(escaped)) !== JSON.stringify(JSON.parse(text))) throw new Error(`${file}: the content changed`);
  if (escaped !== text) writeFixture(file, escaped);
}
