# W3-PRV1 port record: credentials and wire leaves

- Start: Fri Dec 25 04:27:21 UTC 2026

## Files and line counts

| Original | lines | Port (rust/crates/sb-providers/src) | lines |
| --- | ---: | --- | ---: |
| common/claude-cli-login.ts | 165 | common/claude_cli_login.rs | 235 |
| common/claude-subscription-auth.ts | 117 | common/claude_subscription_auth.rs | 167 |
| common/openai-codex-login.ts | 278 | common/openai_codex_login.rs | 377 |
| common/openai-subscription-auth.ts | 361 | common/openai_subscription_auth.rs | 597 |
| providers/subscription-credential.ts | 55 | agents/providers/subscription_credential.rs | 83 |
| providers/chatgpt-subscription-models.ts | 27 | agents/providers/chatgpt_subscription_models.rs | 53 |
| providers/claude-model-catalog.ts | 113 | agents/providers/claude_model_catalog.rs | 82 |
| providers/chat-scope.ts | 56 | agents/providers/chat_scope.rs | 104 |
| providers/provider-error-status.ts | 43 | agents/providers/provider_error_status.rs | 57 |
| providers/codex-model-rejection.ts | 83 | agents/providers/codex_model_rejection.rs | 64 |
| providers/reasoning-effort-rejection.ts | 70 | agents/providers/reasoning_effort_rejection.rs | 61 |
| providers/tool-pairing.ts | 79 | agents/providers/tool_pairing.rs | 121 |
| providers/selection/served-list.ts | 84 | agents/providers/selection/served_list.rs | 161 |
| providers/selection/model-shape.ts | 191 | agents/providers/selection/model_shape.rs | 368 |
| providers/selection/model-facts.ts | 201 | agents/providers/selection/model_facts.rs | 345 |

Also in the crate: common/cli_process.rs (the spawnSync and spawn the original takes from Node,
behind traits), common/host_path.rs, re.rs, the module files, and types only:
agents/providers/model_intelligence.rs (ModelInfo) and provider_model_catalog.rs
(LoadedProviders). Without blank and comment lines: original 1325, port 2760. The port is longer:
the child processes, base64, URL and environment handling Node gives the original are spelled out,
and object literals read from JSON are typed.

Errors are sb_contracts::AppError (name and message); the unit throws no error type of its own,
so the crate has no enum.

## Left out, with the proof

- __resetClaudeLoginState, __resetCodexLoginState, __resetCodexCliVersionCache. A search of src,
  scripts and web-portal finds only their declarations and the two login test files. In the port
  the state is the thread's.

Folded:

- claude-subscription-auth.ts: the `?? { ... }` after readClaudeAuthStatus is unreachable, since
  that function returns an object on every path.
- tool-pairing.ts: the branch that stringifies a result's content when it is not text. In the port
  MessageContent::ToolResult.content is a JsString, so no other value can be there.

## Async functions and their awaits

| Original | awaits | Port | awaits |
| --- | --- | --- | --- |
| startClaudeLogin (returns a promise) | none | start_claude_login (returns a Task) | none |
| startCodexLogin (returns a promise) | none | start_codex_login (returns a Task) | none |
| refreshOpenAiSubscriptionToken (returns the shared promise; .finally) | none | refresh_open_ai_subscription_token | none; the .finally is two yield_now after the entry is removed |
| performRefresh | fetchImpl, response.json() | perform_refresh | the same two |
| ensureOpenAiSubscriptionAuth | refresh | ensure_open_ai_subscription_auth | the same one |
| loadServedLists | Promise.all | load_served_lists | all |
| the map callback in loadServedLists | listServedModels; none for a seat that cannot list | load_seat | the same |

## Where the port's surface differs in form

- fetch is a trait with no default. The HTTP client is a later layer; request URL, method,
  headers and body are compared at that boundary. Headers a client adds by itself are not.
- Timers' and children's unref do nothing in the system spawner.
- httpStatusOf and its callers take the error's numeric status as an argument (AppError has none).
- A provider's capabilities with what the original keeps in a WeakMap and a WeakSet, and the
  property Object.defineProperty replaces, are CapabilityCell.
- A model_facts column that holds no number where one is expected reads as NaN.
- On Windows the quoting of a shell command line is not reproduced beyond the fixed arguments,
  which have no spaces.

## Changed outside the crate

ProviderResponse.usage in sb-contracts is now an Option (a reply without it can be met), with the
following changes: sb-budget/billed_call.rs passes it as absent; sb-budget tests (common/ledger.rs,
replay.rs, billed_call_test.rs) and sb-contracts tests follow; the partial counterpart
a_reply_with_no_usage_field_is_logged_as_not_measured_and_bills_nothing now goes through
billed_chat, and fixtures/sb-budget/ported-tests.txt no longer marks it partial. LostUsage::add
still takes a usage, as its original's type does; what an absent one does there belongs to the
fallback chain's unit. rust/Cargo.lock. src/ and scripts/ are unchanged.

## Proof

Recorder under Node 26.15.0; fixtures/sb-providers/W3-PRV1/record.ts.

- cases.json: 1478 cases, all equal. spawnSync, spawn, fetch and timers are the script's; the
  auth files are invented ones in a temporary folder; no network.
- heldout.json: another seed (SB_SEED=918273), recorded after the port matched; 1478 cases, all
  equal at the first replay.
- Token refresh timelines (openai cases): calls, replies held back and released in turn, and the
  files after each step, on a pinned clock, against a scripted fetch that keeps each request.
- ported-tests.txt: every test of the unit's test files, by name or with why it is left.
- tests/system_spawn_test.rs: the system spawners against sh and sleep (unix).

Found by the replay and repaired: the name of a failed JSON.parse (SyntaxError); a served list
already at hand was not awaited.

## Waits

A live sign-in and a live token refresh (a real account; some credential stores are macOS's).
The crate is not wired into the binary.
