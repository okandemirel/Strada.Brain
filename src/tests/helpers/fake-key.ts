/**
 * The one way a test spells a provider-shaped fake key (an `sk-…`, `ghp_…`,
 * `AKIA…`, Slack or Discord token): from two parts, joined at run time.
 *
 * Written whole, a fake key is plain text in a public repository, and secret
 * scanners cannot tell it from a leak: GitHub flagged one in
 * credential-bench-event.test.ts as a public leak on 2026-11-11. Every false
 * alarm teaches the reader to close the next one unread. Joined at run time,
 * the sanitizer still sees exactly the bytes it always saw, and the source
 * holds no text that matches a provider key pattern.
 *
 * Contract: docs/contracts/provider-key-literals.md.
 */
export function fakeKey(prefix: string, body: string): string {
  return prefix + body;
}
