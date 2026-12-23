# src/config/

Single-file, Zod-validated configuration loaded from environment variables via dotenv.

## Configuration (`config.ts`)

Defines all application configuration types, Zod schemas, validation, secret patterns, and loading logic.

### Environment Loading

- Calls `dotenv.config()` at module load time
- `loadFromEnv()` maps `process.env` keys (e.g., `ANTHROPIC_API_KEY`) to camelCase `EnvVars` fields
- `loadConfig()` caches the result in a module-level `cachedConfig`; returns the cached value on subsequent calls
- `loadConfigSafe()` wraps `loadConfig()` in a try/catch and returns `Result<Config, string>`
- `resetConfigCache()` clears the singleton (used in tests)

### Zod Schemas

- `configSchema` is the top-level `z.object()` that validates and transforms raw env strings
- Custom transform schemas:
  - `portSchema` - parses string to int, enforces range 1024..65535
  - `boolFromString(default)` - accepts `true/1/yes/on` and `false/0/no/off` (case-insensitive); empty keeps the default; any other value fails validation
  - `commaSeparatedList` - splits on `,`, trims, filters empty
  - `commaSeparatedNumberList` - same as above but parses to `number[]`
- `validateConfig(raw)` calls `configSchema.safeParse()` then restructures the flat Zod output into the nested `Config` interface

### Config Interface

The `Config` type groups settings into nested sub-configs:

| Sub-config                 | Interface                  | Key env vars                                                                                                                                                                                                                                                                                                             |
| -------------------------- | -------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| runtime home               | launcher/runtime           | `STRADA_HOME` overrides the packaged-install app home (`~/.strada` on macOS/Linux, `%LOCALAPPDATA%\Strada` on Windows). Source checkouts still keep `.env` and related runtime files in the repository root.                                                                                                             |
| AI providers               | top-level fields           | `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_MODE`, `ANTHROPIC_AUTH_TOKEN`, `OPENAI_API_KEY`, `DEEPSEEK_API_KEY`, `GEMINI_API_KEY`, etc. At least one usable hosted credential is required unless `PROVIDER_CHAIN` only uses local providers such as `ollama`; Claude can also authenticate via `ANTHROPIC_AUTH_MODE=claude-subscription` plus a bearer token generated from the local Claude CLI login, and OpenAI can authenticate via `OPENAI_AUTH_MODE=chatgpt-subscription` plus the local Codex auth session file. |
| `telegram`                 | `TelegramConfig`           | `TELEGRAM_BOT_TOKEN`, `ALLOWED_TELEGRAM_USER_IDS`, `TELEGRAM_OWNER_USER_IDS`                                                                                                                                                                                                                                                                        |
| `discord`                  | `DiscordConfig`            | `DISCORD_BOT_TOKEN`, `DISCORD_GUILD_ID`, `ALLOWED_DISCORD_USER_IDS`, `ALLOWED_DISCORD_ROLE_IDS`, `DISCORD_OWNER_USER_IDS`                                                                                                                                                                                                                          |
| `slack`                    | `SlackConfig`              | `SLACK_BOT_TOKEN`, `SLACK_SIGNING_SECRET`, `SLACK_APP_TOKEN`, `SLACK_SOCKET_MODE`                                                                                                                                                                                                                                        |
| `whatsapp`                 | `WhatsAppConfig`           | `WHATSAPP_SESSION_PATH`, `WHATSAPP_ALLOWED_NUMBERS`                                                                                                                                                                                                                                                                      |
| `matrix`                   | `MatrixConfig`             | `MATRIX_HOMESERVER`, `MATRIX_ACCESS_TOKEN`, `MATRIX_USER_ID`, `MATRIX_ALLOWED_USER_IDS`, `MATRIX_ALLOWED_ROOM_IDS`, `MATRIX_ALLOW_OPEN_ACCESS`                                                                                                                                                                           |
| `irc`                      | `IRCConfig`                | `IRC_SERVER`, `IRC_NICK`, `IRC_CHANNELS`, `IRC_ALLOWED_USERS`, `IRC_ALLOW_OPEN_ACCESS`                                                                                                                                                                                                                                   |
| `teams`                    | `TeamsConfig`              | `TEAMS_APP_ID`, `TEAMS_APP_PASSWORD`, `TEAMS_ALLOWED_USER_IDS`, `TEAMS_ALLOW_OPEN_ACCESS`, `TEAMS_OWNER_USER_IDS`                                                                                                                                                                                                                                |
| `security`                 | `SecurityConfig`           | `REQUIRE_EDIT_CONFIRMATION` (default true), `READ_ONLY_MODE` (default false), `JWT_SECRET` (optional unless internal system auth is used), `REQUIRE_MFA` (default false)                                                                                                                                                 |
| `strada`                   | `StradaDependencyConfig`   | `STRADA_CORE_REPO_URL` and `STRADA_MODULES_REPO_URL` (official defaults), optional `STRADA_MCP_PATH` override for a local Strada.MCP checkout; optional `STRADA_CORE_PATH` / `STRADA_MODULES_PATH` upstream checkouts (default: siblings of the install)                                                                                                                                                                         |
| `dashboard`                | `DashboardConfig`          | `DASHBOARD_ENABLED`, `DASHBOARD_PORT` (default 3100)                                                                                                                                                                                                                                                                     |
| `websocketDashboard`       | `WebSocketDashboardConfig` | `ENABLE_WEBSOCKET_DASHBOARD`, `WEBSOCKET_DASHBOARD_PORT` (default 3101; must differ from `DASHBOARD_PORT` when both dashboards are enabled), `WEBSOCKET_DASHBOARD_AUTH_TOKEN`, `WEBSOCKET_DASHBOARD_ALLOWED_ORIGINS` (`WEBSOCKET_DASHBOARD_AUTH_TOKEN` also protects dashboard APIs when present)                                                                                            |
| `prometheus`               | `PrometheusConfig`         | `ENABLE_PROMETHEUS`, `PROMETHEUS_PORT` (default 9090)                                                                                                                                                                                                                                                                    |
| `modelIntelligence`        | `ModelIntelligenceConfig`  | `MODEL_INTELLIGENCE_ENABLED`, `MODEL_INTELLIGENCE_REFRESH_HOURS`, `MODEL_INTELLIGENCE_DB_PATH`, `MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH`                                                                                                                                                                               |
| `modelSelection`           | `ModelSelectionConfig`     | `MODEL_SELECTION` (default auto; `off` makes no probe call), `MODEL_PINS`, `MODEL_EXCLUDE`, `MODEL_PRICE_CEILING` (default: the dearest configured model), `MODEL_PROBES_PER_DAY` (default 3; range 0..100)                                                                                                           |
| `memory`                   | `MemoryConfig`             | `MEMORY_ENABLED` (default true), `MEMORY_DB_PATH` (default `.strada-memory`)                                                                                                                                                                                                                                             |
| `rag`                      | `RAGConfig`                | `RAG_ENABLED` (default true), `EMBEDDING_PROVIDER` (default `auto`), `RAG_CONTEXT_MAX_TOKENS` (default 4000, range 500..16000; the per-turn cap on retrieved context, also held under 5% of the model's context window) |
| `rateLimit`                | `RateLimitConfig`          | `RATE_LIMIT_ENABLED`, `RATE_LIMIT_MESSAGES_PER_MINUTE`, `RATE_LIMIT_DAILY_BUDGET_USD`, etc.                                                                                                                                                                                                                              |
| `tasks`                    | `TaskConfig`               | `TASK_MAX_CONCURRENT`, `TASK_MESSAGE_BURST_WINDOW_MS`, `TASK_MESSAGE_BURST_MAX_MESSAGES`, `TASK_INTERACTIVE_MAX_ITERATIONS`, `TASK_BACKGROUND_EPOCH_MAX_ITERATIONS`, `TASK_BACKGROUND_AUTO_CONTINUE`, `TASK_BACKGROUND_MAX_EPOCHS`                                                                                       |
| `interaction`              | `InteractionConfig`        | `INTERACTION_MODE`, `INTERACTION_HEARTBEAT_AFTER_MS`, `INTERACTION_HEARTBEAT_INTERVAL_MS`, `INTERACTION_ESCALATION_POLICY`                                                                                                                                                                                               |
| `web`                      | Web config                 | `WEB_CHANNEL_PORT` (default 3000)
| `bindHost`                 | string                     | `BIND_HOST` (default 127.0.0.1; the address every HTTP listener binds to — set 0.0.0.0 in a container so a published port is reachable)                                                                                                                                                                                                                                                                                        |
| top-level streaming safety | numeric fields             | `LLM_STREAM_INITIAL_TIMEOUT_MS` (default 600000), `LLM_STREAM_STALL_TIMEOUT_MS` (default 120000)                                                                                                                                                                                                                         |
| provider concurrency       | numeric field              | `PROVIDER_MAX_CONCURRENT_REQUESTS` (default 3, range 1..20)                                                                                                                                                                                                                                                             |
| `agent`                    | `AgentConfig`              | `MULTI_AGENT_ENABLED` (default false; the setup wizard writes `true`), `AGENT_DEFAULT_BUDGET_USD`, `AGENT_MAX_CONCURRENT`, `AGENT_IDLE_TIMEOUT_MS`, `AGENT_MAX_MEMORY_ENTRIES`                                                                                                                                                                            |
| `delegation`               | `DelegationConfig`         | `TASK_DELEGATION_ENABLED` (default false; the setup wizard writes `true`), `AGENT_MAX_DELEGATION_DEPTH`, `AGENT_MAX_CONCURRENT_DELEGATIONS`, `DELEGATION_TIER_LOCAL`, `DELEGATION_TIER_CHEAP`, `DELEGATION_TIER_STANDARD`, `DELEGATION_TIER_PREMIUM`, `DELEGATION_VERBOSITY`, `DELEGATION_TYPES`                    |
| `autoUpdate`               | auto-update config         | `AUTO_UPDATE_ENABLED`, `AUTO_UPDATE_INTERVAL_HOURS`, `AUTO_UPDATE_IDLE_TIMEOUT_MIN`, `AUTO_UPDATE_BUILD_TIMEOUT_MIN`, `AUTO_UPDATE_CHANNEL`, `AUTO_UPDATE_NOTIFY`, `AUTO_UPDATE_AUTO_RESTART`                                                                                                                                                             |
| `campaign`                 | `CampaignConfig`           | `CAMPAIGN_SCOPE_GATE` (default off; `off` changes nothing, `shadow` measures and records each milestone's scope verdict without acting on it, `on` lets the verdict decide green; any other value reads as `off` and the boot prints a warning naming it) |
| `campaign`                 | `CampaignConfig`           | `CAMPAIGN_ACCEPTANCE_WRITER` (default auto; `provider[:model]` names who writes the acceptance checks, auto picks a healthy model that did not work on the milestone; a malformed value fails validation) |
| `campaign`                 | `CampaignConfig`           | `CAMPAIGN_MAX_REQUIREMENT_ROWS` (default 400, range 50..2000; rows a campaign's GDD ledger holds, the rest are counted and disclosed as not checked) |
| `campaign`                 | `CampaignConfig`           | `CAMPAIGN_DEVICE_ID` (default unset; the `adb devices` serial or `xcrun devicectl` identifier of the physical device a handheld design's build is installed on; unset means an emulator or a simulator only) |
| `campaign`                 | `CampaignConfig`           | `CAMPAIGN_ALLOW_PROVISIONING_UPDATES` (default false; lets xcodebuild create or update provisioning profiles on the Apple developer account when installing on a physical iOS device) |

- `PROVIDER_CHAIN` - comma-separated provider names for Strada's default orchestration pool and fallback ordering
- Setup now writes both `MULTI_AGENT_ENABLED=true` and `TASK_DELEGATION_ENABLED=true` by default. The schema itself prefaults both to `false`, so a hand-rolled `.env` (or one copied from `.env.example`, where both keys are commented out) boots with multi-agent and delegation off. Delegation remains gated by multi-agent initialization, so `TASK_DELEGATION_ENABLED=true` has no runtime effect when `MULTI_AGENT_ENABLED=false`.
- `ANTHROPIC_AUTH_MODE` - `api-key` (default) or `claude-subscription`; when set to subscription mode Strada uses `ANTHROPIC_AUTH_TOKEN` bearer auth for Claude conversation turns instead of the Anthropic platform API key
- `ANTHROPIC_AUTH_TOKEN` - Claude subscription bearer token generated after `claude auth login --claudeai` and `claude setup-token`
- `OPENAI_AUTH_MODE` - `api-key` (default) or `chatgpt-subscription`; when set to subscription mode Strada reuses the local Codex/ChatGPT login instead of the OpenAI platform API key
- `OPENAI_CHATGPT_AUTH_FILE` - optional auth session file path for OpenAI subscription mode; defaults to `~/.codex/auth.json`
- `OPENAI_SUBSCRIPTION_ACCESS_TOKEN` / `OPENAI_SUBSCRIPTION_ACCOUNT_ID` - optional manual overrides for the Codex/ChatGPT subscription session
- Claude subscription auth is bearer-token based. It does not reuse the Claude CLI session directly; setup and manual config require `ANTHROPIC_AUTH_TOKEN`.
- Anthropic documents claude.ai subscription auth as limited to Claude Code and Claude.ai. Strada still exposes `claude-subscription` as an advanced, user-assumed-risk option.
- Setup and `strada doctor` surface guidance to run `claude auth login --claudeai` and `claude setup-token` when Claude subscription mode is selected without a token, and they still require the configured Claude response worker to pass real preflight before treating it as usable.
- OpenAI subscription auth is conversation-only. It does not imply OpenAI API quota for embeddings; `EMBEDDING_PROVIDER=openai` still requires `OPENAI_API_KEY`.
- Setup and `strada doctor` now validate the local ChatGPT/Codex subscription session before treating `chatgpt-subscription` as usable. Expired sessions are reported explicitly instead of failing later as generic OpenAI 401s.
- `EMBEDDING_PROVIDER` - system-wide embedding selection for RAG/memory. This is independent from `PROVIDER_CHAIN`; for example, conversation can run on `openai` while embeddings use `gemini`, or vice versa.
- `PLUGIN_DIRS` - comma-separated directory paths for plugin loading
- `STRADA_CORE_REPO_URL` / `STRADA_MODULES_REPO_URL` - official git remotes used when the agent offers to install missing Strada packages
- `STRADA_MCP_PATH` - optional absolute/local path that pins Strada.MCP discovery to a specific checkout before sibling/global detection
- `STRADA_MCP_ALLOW_PROJECT_LOCAL` - default `false`; a Strada.MCP copy inside the Unity project is imported into the Brain process only when this is `true`
- `STRADA_CORE_PATH` / `STRADA_MODULES_PATH` - optional upstream checkouts of Strada.Core / Strada.Modules outside the project, read before the sibling `../Strada.Core` / `../Strada.Modules` next to this install; reported as "available, not installed in the project" until the project loads the package (a folder under `Packages/Submodules` counts only with a `Packages/manifest.json` reference)
- `LLM_STREAM_INITIAL_TIMEOUT_MS` / `LLM_STREAM_STALL_TIMEOUT_MS` - progress-aware stream watchdog thresholds used by interactive and background streaming paths
- `PROVIDER_MAX_CONCURRENT_REQUESTS` - caps simultaneous in-flight HTTP calls **per provider key** (keyed by provider name in `fetchWithRetry`). Strada fans out many parallel LLM calls per task (supervisor nodes, goal/agent delegations, per-node verification, goal decomposition); with no per-key limit these stack into a burst that trips a single key's concurrency/RPM ceiling (HTTP 429). The default 3 bounds the burst while preserving cross-provider parallelism — different providers never block each other, and calls at or under the cap acquire instantly (zero added latency); only the excess queues
- `MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH` - path to the JSON registry of official provider docs/changelog URLs used to mine dynamic feature signals
- `TASK_INTERACTIVE_MAX_ITERATIONS` - PAOR turn budget for interactive requests before Strada asks for a follow-up message
- `TASK_BACKGROUND_EPOCH_MAX_ITERATIONS` - PAOR turn budget for one autonomous/background epoch before Strada rolls into the next epoch
- `TASK_BACKGROUND_AUTO_CONTINUE` - whether background/autonomous work automatically starts a fresh epoch when the current one reaches budget
- `TASK_BACKGROUND_MAX_EPOCHS` - cap on autonomous background epochs (`0` = unlimited; stop message notes that only checkpoint summaries persist, not full task resume state)
- `LOG_LEVEL` - one of `error`, `warn`, `info`, `debug` (default `info`)
- `LOG_FILE` - default `strada-brain.log`
- `WEBSOCKET_DASHBOARD_AUTH_TOKEN` - optional; when unset, the embedded same-origin dashboard bootstraps a process-scoped token automatically

### Validation Helpers

The credential gate that is actually enforced at boot lives in the schema (`configSchema.superRefine` in `config-schema.ts`, run by `validateConfig`): at least one provider key or subscription, or `ollama` in the effective provider chain (`SYSTEM_PRESET` is resolved before validation, so the `free` preset's chain satisfies it). The helpers below are exported library functions and are **not called by `loadConfig`** — importing them is the only way they run.

- `validateProjectPath(path)` resolves symlinks via `realpathSync`, checks `isDirectory()`, returns `Result<string, string>` (this one `loadConfig` does call)
- `hasRequiredApiKeys(config)` checks that at least one usable provider is configured, or that every provider named in `PROVIDER_CHAIN` has its required key/subscription auth — not invoked by `loadConfig`
- `checkChannelConfig(config, channelType)` validates channel-specific requirements — not invoked by `loadConfig`:
  - Telegram: requires bot token and non-empty allowed user IDs
  - Discord: requires bot token and either user or role allowlists
  - Slack: requires bot token; requires signing secret when not in socket mode
  - WhatsApp: requires a session path (defaults to `.whatsapp-session`)
  - Matrix: requires homeserver, access token, and user ID
  - IRC: requires server
  - Teams: requires app ID and app password
  - CLI: no requirements
  - Web: no requirements

### Secret Patterns

Exports a `secretPatterns: SecretPattern[]` array with 15 regex patterns for sanitizing secrets in output:

| Pattern name                       | Matches                                            |
| ---------------------------------- | -------------------------------------------------- |
| `openai_api_key`                   | `sk-` followed by 48+ alphanumeric chars           |
| `openai_project_key`               | `sk-proj-` prefix                                  |
| `github_token`                     | `gh[pousr]_` prefix                                |
| `github_pat`                       | `github_pat_` prefix                               |
| `slack_token`                      | `xox[bpas]-` prefix                                |
| `slack_webhook`                    | `hooks.slack.com/services/` URLs                   |
| `bearer_token`                     | `Bearer` header values                             |
| `basic_auth`                       | `Basic` header values                              |
| `private_key`                      | PEM-encoded private keys                           |
| `connection_password`              | `password=` or `pwd=` in connection strings        |
| `database_url`                     | postgres/mysql/mongodb/redis URIs with credentials |
| `jwt_token`                        | `eyJ` base64 JWT structure                         |
| `env_value`                        | `KEY=value` lines                                  |
| `discord_token` / `telegram_token` | Platform-specific token formats                    |
| `aws_access_key`                   | `AKIA` prefix                                      |
| `secret_value`                     | Generic `secret/token/password/key` assignments    |

## Key Files

| File        | Purpose                                                                           |
| ----------- | --------------------------------------------------------------------------------- |
| `config.ts` | Zod-validated env-based configuration with types, secret patterns, and validation |
