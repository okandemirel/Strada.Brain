//! The rule tables of `config-catalog.ts`: a key or prefix, its category, tier and description.

use sb_values::common::capability_contract::ConfigTier;

pub(super) type Rule = (&'static str, &'static str, ConfigTier, &'static str);

pub(super) const EXACT_RULES: &[Rule] = &[
    (
        "unityProjectPath",
        "Core",
        ConfigTier::Core,
        "Protected Unity project root used by the golden-path coding workflow.",
    ),
    (
        "providerChain",
        "Core",
        ConfigTier::Core,
        "Primary response-worker pool for the default Strada loop.",
    ),
    (
        "openaiAuthMode",
        "Core",
        ConfigTier::Core,
        "OpenAI authentication mode for the shared control plane.",
    ),
    (
        "anthropicAuthMode",
        "Core",
        ConfigTier::Core,
        "Claude authentication mode for the shared control plane.",
    ),
    (
        "language",
        "Core",
        ConfigTier::Core,
        "Primary language for setup and user-facing responses.",
    ),
    (
        "streamingEnabled",
        "Core",
        ConfigTier::Core,
        "Call providers with streaming for the agent's model turns; replies reach the chat once complete either way.",
    ),
    (
        "shellEnabled",
        "Core",
        ConfigTier::Core,
        "Shell execution availability for the coding loop.",
    ),
    (
        "web.port",
        "Core",
        ConfigTier::Core,
        "Port for the protected web chat surface.",
    ),
    (
        "dashboard.enabled",
        "Core",
        ConfigTier::Core,
        "Enable the local dashboard used by the default web surface.",
    ),
    (
        "security.readOnlyMode",
        "Security",
        ConfigTier::Core,
        "Hard safety switch for read-only exploration mode.",
    ),
    (
        "security.requireEditConfirmation",
        "Security",
        ConfigTier::Core,
        "Interactive write confirmation policy for the golden path.",
    ),
    (
        "tasks.interactiveMaxIterations",
        "Execution",
        ConfigTier::Advanced,
        "Interactive PAOR loop budget before Strada asks for a follow-up message.",
    ),
    (
        "tasks.interactiveTokenBudget",
        "Execution",
        ConfigTier::Advanced,
        "Maximum total input tokens per interactive task. Aborts the loop when exceeded to prevent runaway token consumption.",
    ),
    (
        "tasks.backgroundEpochMaxIterations",
        "Execution",
        ConfigTier::Advanced,
        "Iteration budget for a single background/autonomous execution epoch.",
    ),
    (
        "tasks.backgroundAutoContinue",
        "Execution",
        ConfigTier::Advanced,
        "Whether background/autonomous work rolls into a new epoch when the current one hits budget.",
    ),
    (
        "tasks.backgroundMaxEpochs",
        "Execution",
        ConfigTier::Advanced,
        "Maximum number of autonomous background epochs before Strada stops on budget (0 = unlimited).",
    ),
    (
        "logLevel",
        "Operations",
        ConfigTier::Advanced,
        "Runtime log verbosity.",
    ),
    (
        "logFile",
        "Operations",
        ConfigTier::Advanced,
        "Primary Strada log output file.",
    ),
];

pub(super) const PREFIX_RULES: &[Rule] = &[
    (
        "telegram.",
        "Channels",
        ConfigTier::Experimental,
        "Optional Telegram channel configuration outside the protected default surface.",
    ),
    (
        "discord.",
        "Channels",
        ConfigTier::Experimental,
        "Optional Discord channel configuration outside the protected default surface.",
    ),
    (
        "slack.",
        "Channels",
        ConfigTier::Experimental,
        "Optional Slack channel configuration outside the protected default surface.",
    ),
    (
        "teams.",
        "Channels",
        ConfigTier::Experimental,
        "Optional Teams channel configuration outside the protected default surface.",
    ),
    (
        "dashboard.",
        "Operations",
        ConfigTier::Advanced,
        "Dashboard configuration beyond the minimal web golden path.",
    ),
    (
        "websocketDashboard.",
        "Operations",
        ConfigTier::Advanced,
        "Live dashboard socket configuration.",
    ),
    (
        "prometheus.",
        "Operations",
        ConfigTier::Advanced,
        "Optional Prometheus exposure.",
    ),
    (
        "memory.",
        "Knowledge",
        ConfigTier::Advanced,
        "Memory backend, storage, and consolidation settings.",
    ),
    (
        "rag.",
        "Knowledge",
        ConfigTier::Advanced,
        "Semantic retrieval and embedding configuration.",
    ),
    (
        "bayesian.",
        "Learning",
        ConfigTier::Advanced,
        "Confidence and learning heuristics.",
    ),
    (
        "crossSession.",
        "Learning",
        ConfigTier::Advanced,
        "Cross-session memory and reuse behavior.",
    ),
    (
        "reRetrieval.",
        "Learning",
        ConfigTier::Advanced,
        "Adaptive memory re-retrieval tuning.",
    ),
    (
        "toolChain.",
        "Learning",
        ConfigTier::Advanced,
        "Composite tool-chain synthesis settings.",
    ),
    (
        "goal.",
        "Execution",
        ConfigTier::Advanced,
        "Interactive goal execution behavior.",
    ),
    (
        "tasks.",
        "Execution",
        ConfigTier::Advanced,
        "Task concurrency, message burst controls, and interactive/background iteration budgets.",
    ),
    (
        "interaction.",
        "Execution",
        ConfigTier::Advanced,
        "Silent-first execution visibility, heartbeat timing, and escalation policy.",
    ),
    (
        "daemon.",
        "Operations",
        ConfigTier::Advanced,
        "Opt-in daemon automation controls.",
    ),
    (
        "notification.",
        "Operations",
        ConfigTier::Advanced,
        "Daemon notification routing and urgency controls.",
    ),
    (
        "quietHours.",
        "Operations",
        ConfigTier::Advanced,
        "Quiet-hours buffering rules for daemon notifications.",
    ),
    (
        "digest.",
        "Operations",
        ConfigTier::Advanced,
        "Digest scheduling and delivery settings.",
    ),
    (
        "agent.",
        "Multi-Agent",
        ConfigTier::Experimental,
        "Advanced multi-agent controls kept opt-in during recovery.",
    ),
    (
        "delegation.",
        "Multi-Agent",
        ConfigTier::Experimental,
        "Sub-agent delegation controls kept opt-in during recovery.",
    ),
    (
        "deployment.",
        "Deployment",
        ConfigTier::Experimental,
        "Deployment automation stays experimental until it is fully wired and verified.",
    ),
    (
        "routing.",
        "Providers",
        ConfigTier::Advanced,
        "Routing preset and phase-switching policy.",
    ),
    (
        "consensus.",
        "Providers",
        ConfigTier::Advanced,
        "Consensus review policy across providers.",
    ),
    (
        "strada.",
        "Project",
        ConfigTier::Advanced,
        "Strada-specific dependency and source knowledge settings.",
    ),
    (
        "autoUpdate.",
        "Operations",
        ConfigTier::Advanced,
        "Self-update behavior and idle-apply policy.",
    ),
];
