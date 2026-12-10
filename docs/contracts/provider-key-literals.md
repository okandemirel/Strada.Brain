---
id: provider-key-literals
status: active
scope: "Every file git would publish from this checkout (tracked, and new files not ignored): no line holds plain text that one of the sanitizer's provider-key patterns matches. Tests build their fake keys at run time with fakeKey()."
read_trigger: "Before you write a fake API key, token or webhook URL into a test, fixture, doc or example; before you add or rename an entry in DEFAULT_SECRET_PATTERNS (src/security/secret-patterns.ts); when src/tests/provider-key-literals.test.ts names a file and line; when GitHub secret scanning reports a key in this repository."
keywords: ["secret scanning", "fake key", "fakeKey", "test key", "API key", "token", "provider key", "DEFAULT_SECRET_PATTERNS", "public leak", "false alarm", "sk-", "sahte anahtar", "gizli tarayıcı"]
related: ["test-integrity"]
single_producer: {"file": "src/tests/helpers/fake-key.ts", "exports": ["fakeKey"]}
rules:
  [{"id": "no-provider-key-literal", "severity": "error", "text": "No publishable file holds a line that a provider-key entry of DEFAULT_SECRET_PATTERNS matches; a test builds its fake key with fakeKey(prefix, body), and every DEFAULT_SECRET_PATTERNS entry is classified as a provider key or not in the detector.", "detector": {"kind": "vitest", "file": "src/tests/provider-key-literals.test.ts"}}]
---
# Provider-key literals: a fake key is built, never written

This repository is public, and secret scanners read it. A fake key spelled
out whole in a test looks exactly like a leak. On 2026-11-11 GitHub's secret
scanning reported the fake OpenAI-shaped key in
`src/agents/providers/credential-bench-event.test.ts` as a public leak
(alert #1, closed as "used in tests"). On main 74038261, 25 test files held
108 more lines of the same kind. Every false alarm teaches whoever reads the
alerts to close the next one unread, and the next one may be a real key.

## Single producer

- **The fake key:** `fakeKey(prefix, body)` in
  `src/tests/helpers/fake-key.ts`. It returns `prefix + body` and nothing
  else, so the code under test sees the same bytes a written-out constant
  held. `fake-key.test.ts` pins the sha256 of every constant the conversion
  replaced against what `fakeKey` now builds. It pins the digest, not the
  constant.
- **The patterns:** `DEFAULT_SECRET_PATTERNS` in
  `src/security/secret-patterns.ts`, the sanitizer's own list. The detector
  imports it and does not keep a second list of prefixes. When the sanitizer
  learns a provider, this guard enforces that provider too.
- **Which entries are provider keys:** `PROVIDER_KEY_PATTERNS` in the
  detector. They are `openai_project_key`, `openai_api_key`,
  `opencode_api_key`,
  `anthropic_api_key`, `github_token`, `github_pat`, `slack_token`,
  `slack_webhook`, `aws_access_key`, `groq_api_key`, `gcp_api_key`,
  `azure_key`, `discord_token`, `telegram_token` and `whatsapp_token`. A
  provider issues each of these, and a secret scanner reports one in plain
  text. `slack_webhook` is in the list because the URL itself is the
  credential.
- **Which entries are not:** `NOT_PROVIDER_KEY_PATTERNS` in the detector.
  They are `firebase_private_key_id`, `firebase_client_email`, `jwt_token`,
  `bearer_token`, `basic_auth`, `database_url`, `aws_secret_key`,
  `private_key`, `connection_password`, `api_key`, `env_value` and
  `secret_value`.
  - These are generic shapes: an assignment, a header, a URL with a
    password, a PEM block, an ID or an e-mail address.
  - The sanitizer tests need them as plain examples, and no vendor issues
    them.
  - `aws_secret_key` only matches an `aws_secret=…` assignment. An access
    key on its own is `aws_access_key`, which does gate.
- **The files:** `publishableFiles()` in
  `src/tests/helpers/publishable-files.ts`. It lists what git would publish,
  tracked files and new files that are not ignored, the same list the
  universality guard reads. A file nobody has added yet is still scanned. An
  ignored file such as `.env` never is.

## Caller rules

- In a test, write `fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz0123")`.
  Put the split right after the vendor prefix. Inside a longer string, use
  `"text " + fakeKey(…)` or `` `text ${fakeKey(…)}` ``. Neither part on its
  own may match a provider pattern.
- When you add an entry to `DEFAULT_SECRET_PATTERNS`, put its name in one of
  the two lists in the detector, which fails until you do. A provider's key
  goes in `PROVIDER_KEY_PATTERNS`.
- A finding reads `file:line pattern_name`. The detector never prints the
  matched text, because a finding may be a real key. If it is real, rotate
  the key first. Deleting the line does not take the key out of git history.

## Don't

- Write a provider-shaped key whole in any publishable file: a test, fixture, doc, example or comment. {#no-provider-key-literal}
- Hand-write a list of prefixes in a guard or a test. Import `DEFAULT_SECRET_PATTERNS`.
- Add an allowlist or baseline for "known fake" keys. The count is 0 and stays locked at 0.
- Print a matched value in a test failure, log or comment.
