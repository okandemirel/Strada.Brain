/**
 * No publishable file holds plain text that a provider key pattern matches.
 *
 * GitHub's secret scanning flagged a fake key in
 * credential-bench-event.test.ts as a public leak on 2026-11-11, and 25 test
 * files on main 74038261 held 108 more such matches. A false alarm teaches
 * whoever reads the alerts to close the next one unread, and the next one may
 * be real. Tests build their fake keys at run time with fakeKey()
 * (src/tests/helpers/fake-key.ts).
 *
 * The patterns are the sanitizer's own (DEFAULT_SECRET_PATTERNS), so a
 * provider the sanitizer learns is a provider this guard enforces. Only the
 * provider-key entries gate here: the generic ones (a JWT, a Bearer header, a
 * database URL, an env assignment) are shapes the sanitizer tests need as
 * plain examples, and no secret scanner reads them as a vendor's key.
 *
 * Detector for docs/contracts/provider-key-literals.md, rule no-provider-key-literal.
 */
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { zstdCompressSync } from "node:zlib";
import { describe, expect, it } from "vitest";
import { DEFAULT_SECRET_PATTERNS, type SecretPattern } from "../security/secret-patterns.js";
import { fakeKey } from "./helpers/fake-key.js";
import { publishableFiles, readPublishableText } from "./helpers/publishable-files.js";

/** A key a provider issues: plain text matching one of these is what a secret scanner reports. */
const PROVIDER_KEY_PATTERNS = [
  "openai_project_key",
  "openai_api_key",
  "opencode_api_key",
  "anthropic_api_key",
  "github_token",
  "github_pat",
  "slack_token",
  "slack_webhook",
  "aws_access_key",
  "groq_api_key",
  "gcp_api_key",
  "azure_key",
  "discord_token",
  "telegram_token",
  "whatsapp_token",
] as const;

/** Generic shapes, not a vendor's key: the sanitizer tests use them as plain examples. */
const NOT_PROVIDER_KEY_PATTERNS = [
  "firebase_private_key_id",
  "firebase_client_email",
  "jwt_token",
  "bearer_token",
  "basic_auth",
  "database_url",
  "aws_secret_key",
  "private_key",
  "connection_password",
  "api_key",
  "env_value",
  "secret_value",
] as const;

/** `file:line pattern_name` for every line a pattern matches. Never the matched text: it may be a real key. */
function providerKeyFindings(file: string, text: string, patterns: readonly SecretPattern[]): string[] {
  const findings: string[] = [];
  text.split("\n").forEach((line, i) => {
    for (const p of patterns) {
      p.pattern.lastIndex = 0;
      if (p.pattern.test(line)) findings.push(`${file}:${i + 1} ${p.name}`);
    }
  });
  for (const p of patterns) p.pattern.lastIndex = 0;
  return findings;
}

const providerPatterns = (): SecretPattern[] =>
  DEFAULT_SECRET_PATTERNS.filter((p) => (PROVIDER_KEY_PATTERNS as readonly string[]).includes(p.name));

describe("no provider-key literal in a publishable file (docs/contracts/provider-key-literals.md)", () => {
  it("classifies every sanitizer pattern as a provider key or not, once, by a name that exists", () => {
    const names = DEFAULT_SECRET_PATTERNS.map((p) => p.name);
    const classified = [...PROVIDER_KEY_PATTERNS, ...NOT_PROVIDER_KEY_PATTERNS] as string[];
    expect(
      names.filter((n) => !classified.includes(n)),
      "a new DEFAULT_SECRET_PATTERNS entry: add it to PROVIDER_KEY_PATTERNS when a provider issues it, else to NOT_PROVIDER_KEY_PATTERNS",
    ).toEqual([]);
    expect(classified.filter((n) => !names.includes(n)), "a classified name no longer in DEFAULT_SECRET_PATTERNS").toEqual([]);
    expect(classified.filter((n, i) => classified.indexOf(n) !== i), "a name classified twice").toEqual([]);
    expect(providerPatterns().map((p) => p.name).sort()).toEqual([...PROVIDER_KEY_PATTERNS].sort());
  });

  it("finds a key written whole and passes the same key built with fakeKey()", () => {
    const built = fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz0123456789");
    const written = `const a = 1;\nconst key = "${built}";\n`;
    expect(providerKeyFindings("x.ts", written, providerPatterns())).toEqual(["x.ts:2 openai_api_key"]);
    const source = 'const key = fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz0123456789");\n';
    expect(providerKeyFindings("x.ts", source, providerPatterns())).toEqual([]);
  });

  it("finds a key inside a packed file", () => {
    const folder = mkdtempSync(join(tmpdir(), "key-packed-"));
    try {
      const built = fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz0123456789");
      writeFileSync(join(folder, "cases.json.zst"), zstdCompressSync(`{\n"key":"${built}"}\n`));
      const text = readPublishableText("cases.json.zst", folder);
      expect(providerKeyFindings("cases.json.zst", text ?? "", providerPatterns())).toEqual(["cases.json.zst:2 openai_api_key"]);
    } finally {
      rmSync(folder, { recursive: true, force: true });
    }
  });

  it("no publishable file holds a line a provider key pattern matches", () => {
    const files = publishableFiles();
    expect(files, "git ls-files failed: the guard cannot see the repository").toBeDefined();
    const patterns = providerPatterns();
    const findings: string[] = [];
    for (const file of files!) {
      const text = readPublishableText(file);
      if (text !== undefined) findings.push(...providerKeyFindings(file, text, patterns));
    }
    expect(
      findings,
      `provider-shaped keys in plain text; build a fake one with fakeKey() from src/tests/helpers/fake-key.ts:\n${findings.join("\n")}`,
    ).toEqual([]);
    // Walks the repository: its own limit, not vitest's 30 s default (docs/contracts/wall-clock-assertions.md).
  }, 120_000);
});
