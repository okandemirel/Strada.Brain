//! The config dump: a `Config` as the JavaScript object it stands for, members in the order the
//! original's object literals write them. An absent member is `undefined`, or not there at all
//! where the original spreads it in only when set.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::Config;
use super::types::integrations::McpServerConfigEntry;

fn obj<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn record(entries: &[(String, String)]) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(key.as_str(), value.as_str());
    }
    Value::Object(out)
}

fn s(value: &str) -> Value {
    Value::from(value)
}

fn opt(value: &Option<String>) -> Value {
    value.as_deref().map_or(Value::Undefined, s)
}

fn n(value: f64) -> Value {
    Value::Number(value)
}

fn opt_n(value: Option<f64>) -> Value {
    value.map_or(Value::Undefined, n)
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

fn opt_b(value: Option<bool>) -> Value {
    value.map_or(Value::Undefined, b)
}

fn list(values: &[String]) -> Value {
    Value::Array(values.iter().map(|v| s(v)).collect())
}

fn opt_list(values: &Option<Vec<String>>) -> Value {
    values.as_deref().map_or(Value::Undefined, list)
}

fn numbers(values: &[f64]) -> Value {
    Value::Array(values.iter().copied().map(n).collect())
}

/// `...(value ? { key: value } : {})`.
fn spread(into: &mut Value, key: &str, value: Option<Value>) {
    if let (Value::Object(into), Some(value)) = (into, value) {
        into.insert(key, value);
    }
}

fn js(value: &JsString) -> Value {
    Value::String(value.clone())
}

fn mcp_server(server: &McpServerConfigEntry) -> Value {
    let mut env = Object::new();
    for (key, value) in &server.env {
        env.insert(key.clone(), js(value));
    }
    obj([
        ("name", js(&server.name)),
        ("command", js(&server.command)),
        ("args", Value::Array(server.args.iter().map(js).collect())),
        ("env", Value::Object(env)),
        ("startupTimeoutMs", n(server.startup_timeout_ms)),
        ("enabled", b(server.enabled)),
    ])
}

impl Config {
    fn providers(&self, out: &mut Object) {
        let c = self;
        for (key, value) in [
            ("anthropicApiKey", opt(&c.anthropic_api_key)),
            (
                "anthropicAuthMode",
                c.anthropic_auth_mode
                    .map_or(Value::Undefined, |m| s(m.as_str())),
            ),
            ("anthropicAuthToken", opt(&c.anthropic_auth_token)),
            ("openaiApiKey", opt(&c.openai_api_key)),
            ("openaiAuthMode", s(c.openai_auth_mode.as_str())),
            ("openaiChatgptAuthFile", opt(&c.openai_chatgpt_auth_file)),
            (
                "openaiSubscriptionAccessToken",
                opt(&c.openai_subscription_access_token),
            ),
            (
                "openaiSubscriptionAccountId",
                opt(&c.openai_subscription_account_id),
            ),
            ("deepseekApiKey", opt(&c.deepseek_api_key)),
            ("qwenApiKey", opt(&c.qwen_api_key)),
            ("kimiApiKey", opt(&c.kimi_api_key)),
            ("minimaxApiKey", opt(&c.minimax_api_key)),
            ("groqApiKey", opt(&c.groq_api_key)),
            ("mistralApiKey", opt(&c.mistral_api_key)),
            ("togetherApiKey", opt(&c.together_api_key)),
            ("fireworksApiKey", opt(&c.fireworks_api_key)),
            ("geminiApiKey", opt(&c.gemini_api_key)),
            ("opencodeApiKey", opt(&c.opencode_api_key)),
            ("opencode2ApiKey", opt(&c.opencode2_api_key)),
            ("opencode3ApiKey", opt(&c.opencode3_api_key)),
            ("opencodeBaseUrl", opt(&c.opencode_base_url)),
            ("opencodeDefaultModel", opt(&c.opencode_default_model)),
            ("opencode2BaseUrl", opt(&c.opencode2_base_url)),
            ("opencode2DefaultModel", opt(&c.opencode2_default_model)),
            ("opencode3BaseUrl", opt(&c.opencode3_base_url)),
            ("opencode3DefaultModel", opt(&c.opencode3_default_model)),
            ("openrouterApiKey", opt(&c.openrouter_api_key)),
            ("ollamaBaseUrl", opt(&c.ollama_base_url)),
            ("providerChain", opt(&c.provider_chain)),
        ] {
            out.insert(key, value);
        }
    }

    fn channels(&self, out: &mut Object) {
        let c = self;
        let mut telegram = obj([
            ("botToken", opt(&c.telegram.bot_token)),
            ("allowedUserIds", numbers(&c.telegram.allowed_user_ids)),
        ]);
        spread(
            &mut telegram,
            "ownerUserIds",
            c.telegram.owner_user_ids.as_deref().map(numbers),
        );
        let mut discord = obj([
            ("botToken", opt(&c.discord.bot_token)),
            ("guildId", opt(&c.discord.guild_id)),
            ("allowedUserIds", list(&c.discord.allowed_user_ids)),
            ("allowedRoleIds", list(&c.discord.allowed_role_ids)),
        ]);
        spread(
            &mut discord,
            "ownerUserIds",
            c.discord.owner_user_ids.as_deref().map(list),
        );
        let mut slack = obj([
            ("botToken", opt(&c.slack.bot_token)),
            ("signingSecret", opt(&c.slack.signing_secret)),
            ("appToken", opt(&c.slack.app_token)),
            ("socketMode", b(c.slack.socket_mode)),
            ("allowedWorkspaces", opt_list(&c.slack.allowed_workspaces)),
            ("allowedUserIds", opt_list(&c.slack.allowed_user_ids)),
        ]);
        spread(
            &mut slack,
            "ownerUserIds",
            c.slack.owner_user_ids.as_deref().map(list),
        );
        let mut teams = obj([
            ("appId", opt(&c.teams.app_id)),
            ("appPassword", opt(&c.teams.app_password)),
        ]);
        spread(
            &mut teams,
            "appType",
            c.teams.app_type.map(|t| s(t.as_str())),
        );
        spread(
            &mut teams,
            "appTenantId",
            c.teams.app_tenant_id.as_deref().map(s),
        );
        spread(
            &mut teams,
            "allowedUserIds",
            Some(list(&c.teams.allowed_user_ids)),
        );
        spread(
            &mut teams,
            "allowOpenAccess",
            Some(b(c.teams.allow_open_access)),
        );
        spread(
            &mut teams,
            "ownerUserIds",
            c.teams.owner_user_ids.as_deref().map(list),
        );
        out.insert("telegram", telegram);
        out.insert("discord", discord);
        out.insert("slack", slack);
        out.insert("teams", teams);
    }

    fn base(&self, out: &mut Object) {
        let c = self;
        out.insert(
            "security",
            obj([
                (
                    "systemAuth",
                    obj([
                        ("jwtSecret", opt(&c.security.system_auth.jwt_secret)),
                        ("requireMfa", b(c.security.system_auth.require_mfa)),
                    ]),
                ),
                (
                    "requireEditConfirmation",
                    b(c.security.require_edit_confirmation),
                ),
                ("readOnlyMode", b(c.security.read_only_mode)),
            ]),
        );
        let t = &c.tasks;
        out.insert(
            "tasks",
            obj([
                ("concurrencyLimit", n(t.concurrency_limit)),
                ("messageBurstWindowMs", n(t.message_burst_window_ms)),
                ("messageBurstMaxMessages", n(t.message_burst_max_messages)),
                ("interactiveMaxIterations", n(t.interactive_max_iterations)),
                ("interactiveTokenBudget", n(t.interactive_token_budget)),
                (
                    "backgroundEpochMaxIterations",
                    n(t.background_epoch_max_iterations),
                ),
                ("backgroundAutoContinue", b(t.background_auto_continue)),
                ("interactiveAutoContinue", b(t.interactive_auto_continue)),
                ("backgroundMaxEpochs", n(t.background_max_epochs)),
            ]),
        );
        let i = &c.interaction;
        out.insert(
            "interaction",
            obj([
                ("mode", s(i.mode.as_str())),
                ("heartbeatAfterMs", n(i.heartbeat_after_ms)),
                ("heartbeatIntervalMs", n(i.heartbeat_interval_ms)),
                ("escalationPolicy", s(i.escalation_policy.as_str())),
            ]),
        );
        out.insert("unityProjectPath", s(&c.unity_project_path));
        let d = &c.strada;
        let mut strada = obj([
            ("coreRepoUrl", s(&d.core_repo_url)),
            ("modulesRepoUrl", s(&d.modules_repo_url)),
            ("mcpRepoUrl", s(&d.mcp_repo_url)),
            ("mcpPath", opt(&d.mcp_path)),
            ("mcpAllowProjectLocal", opt_b(d.mcp_allow_project_local)),
            ("corePath", opt(&d.core_path)),
            ("modulesPath", opt(&d.modules_path)),
            ("unityBridgePort", n(d.unity_bridge_port)),
            ("unityBridgeAutoConnect", b(d.unity_bridge_auto_connect)),
            ("unityBridgeTimeout", n(d.unity_bridge_timeout)),
            ("unityEditorPath", opt(&d.unity_editor_path)),
            ("scriptExecuteEnabled", b(d.script_execute_enabled)),
            ("reflectionInvokeEnabled", b(d.reflection_invoke_enabled)),
        ]);
        spread(
            &mut strada,
            "frameworkSync",
            d.framework_sync.as_ref().map(|f| {
                let mut out = Object::new();
                for (key, value) in [
                    ("bootSync", opt_b(f.boot_sync)),
                    ("watchEnabled", opt_b(f.watch_enabled)),
                    ("watchDebounceMs", opt_n(f.watch_debounce_ms)),
                    ("gitFallbackEnabled", opt_b(f.git_fallback_enabled)),
                    ("gitCacheDir", opt(&f.git_cache_dir)),
                    ("gitCacheMaxAgeMs", opt_n(f.git_cache_max_age_ms)),
                    ("maxDriftScore", opt_n(f.max_drift_score)),
                ] {
                    if value != Value::Undefined {
                        out.insert(key, value);
                    }
                }
                Value::Object(out)
            }),
        );
        out.insert("strada", strada);
        out.insert(
            "dashboard",
            obj([
                ("enabled", b(c.dashboard.enabled)),
                ("port", n(c.dashboard.port)),
            ]),
        );
        let w = &c.websocket_dashboard;
        out.insert(
            "websocketDashboard",
            obj([
                ("enabled", b(w.enabled)),
                ("port", n(w.port)),
                ("authToken", opt(&w.auth_token)),
                ("allowedOrigins", opt_list(&w.allowed_origins)),
            ]),
        );
        out.insert(
            "prometheus",
            obj([
                ("enabled", b(c.prometheus.enabled)),
                ("port", n(c.prometheus.port)),
            ]),
        );
        let m = &c.model_selection;
        let pins = m
            .pins
            .iter()
            .map(|p| obj([("seat", s(&p.seat)), ("model", s(&p.model))]))
            .collect();
        out.insert(
            "modelSelection",
            obj([
                ("mode", s(m.mode.as_str())),
                ("pins", Value::Array(pins)),
                ("exclude", list(&m.exclude)),
                ("priceCeiling", opt_n(m.price_ceiling)),
                ("probesPerDay", n(m.probes_per_day)),
            ]),
        );
        let m = &c.model_intelligence;
        out.insert(
            "modelIntelligence",
            obj([
                ("enabled", b(m.enabled)),
                ("refreshHours", n(m.refresh_hours)),
                ("dbPath", s(&m.db_path)),
                ("providerSourcesPath", s(&m.provider_sources_path)),
            ]),
        );
    }

    fn memory_and_features(&self, out: &mut Object) {
        let c = self;
        let m = &c.memory;
        let u = &m.unified;
        let d = &m.decay;
        let k = &m.consolidation;
        out.insert(
            "memory",
            obj([
                ("enabled", b(m.enabled)),
                ("dbPath", s(&m.db_path)),
                ("backend", s(m.backend.as_str())),
                (
                    "unified",
                    obj([
                        ("dimensions", n(u.dimensions)),
                        ("autoTiering", b(u.auto_tiering)),
                        ("autoTieringIntervalMs", n(u.auto_tiering_interval_ms)),
                        ("promotionThreshold", n(u.promotion_threshold)),
                        ("demotionTimeoutDays", n(u.demotion_timeout_days)),
                        (
                            "tierLimits",
                            obj([
                                ("working", n(u.tier_limits.working)),
                                ("ephemeral", n(u.tier_limits.ephemeral)),
                                ("persistent", n(u.tier_limits.persistent)),
                            ]),
                        ),
                        ("ephemeralTtlHours", n(u.ephemeral_ttl_hours)),
                    ]),
                ),
                (
                    "decay",
                    obj([
                        ("enabled", b(d.enabled)),
                        (
                            "lambdas",
                            obj([
                                ("working", n(d.lambdas.working)),
                                ("ephemeral", n(d.lambdas.ephemeral)),
                                ("persistent", n(d.lambdas.persistent)),
                            ]),
                        ),
                        ("exemptDomains", list(&d.exempt_domains)),
                        ("timeoutMs", n(d.timeout_ms)),
                    ]),
                ),
                (
                    "consolidation",
                    obj([
                        ("enabled", b(k.enabled)),
                        ("idleMinutes", n(k.idle_minutes)),
                        ("threshold", n(k.threshold)),
                        ("batchSize", n(k.batch_size)),
                        ("minClusterSize", n(k.min_cluster_size)),
                        ("maxDepth", n(k.max_depth)),
                        ("modelTier", s(&k.model_tier)),
                    ]),
                ),
            ]),
        );
        let r = &c.rag;
        out.insert(
            "rag",
            obj([
                ("enabled", b(r.enabled)),
                ("provider", s(r.provider.as_str())),
                ("model", opt(&r.model)),
                ("baseUrl", opt(&r.base_url)),
                ("dimensions", opt_n(r.dimensions)),
                ("contextMaxTokens", n(r.context_max_tokens)),
            ]),
        );
        out.insert("streamingEnabled", b(c.streaming_enabled));
        out.insert("shellEnabled", b(c.shell_enabled));
        out.insert(
            "llmStreamInitialTimeoutMs",
            n(c.llm_stream_initial_timeout_ms),
        );
        out.insert("llmStreamStallTimeoutMs", n(c.llm_stream_stall_timeout_ms));
        out.insert(
            "llmProviderFirstResponseTimeoutMs",
            n(c.llm_provider_first_response_timeout_ms),
        );
        let l = &c.rate_limit;
        out.insert(
            "rateLimit",
            obj([
                ("enabled", b(l.enabled)),
                ("messagesPerMinute", opt_n(l.messages_per_minute)),
                ("messagesPerHour", opt_n(l.messages_per_hour)),
                ("tokensPerDay", opt_n(l.tokens_per_day)),
                ("dailyBudgetUsd", opt_n(l.daily_budget_usd)),
                ("monthlyBudgetUsd", opt_n(l.monthly_budget_usd)),
            ]),
        );
        out.insert("web", obj([("port", n(c.web.port))]));
        out.insert("bindHost", s(&c.bind_host));
        out.insert("logLevel", s(c.log_level.as_str()));
        out.insert("logFile", s(&c.log_file));
        out.insert("pluginDirs", list(&c.plugin_dirs));
    }

    fn learning(&self, out: &mut Object) {
        let c = self;
        let y = &c.bayesian;
        out.insert(
            "bayesian",
            obj([
                ("enabled", b(y.enabled)),
                ("deprecatedThreshold", n(y.deprecated_threshold)),
                ("activeThreshold", n(y.active_threshold)),
                ("evolutionThreshold", n(y.evolution_threshold)),
                ("autoEvolveThreshold", n(y.auto_evolve_threshold)),
                ("maxInitial", n(y.max_initial)),
                ("coolingPeriodDays", n(y.cooling_period_days)),
                ("coolingMinObservations", n(y.cooling_min_observations)),
                ("coolingMaxFailures", n(y.cooling_max_failures)),
                ("promotionMinObservations", n(y.promotion_min_observations)),
                ("verdictCleanSuccess", n(y.verdict_clean_success)),
                ("verdictRetrySuccess", n(y.verdict_retry_success)),
                ("verdictFailure", n(y.verdict_failure)),
            ]),
        );
        let p = &c.learning_pipeline_v2;
        out.insert(
            "learningPipelineV2",
            obj([
                ("confidenceWeights", numbers(&p.confidence_weights)),
                ("maxInstincts", n(p.max_instincts)),
                ("detectionWindowSize", n(p.detection_window_size)),
                (
                    "periodicExtractionInterval",
                    n(p.periodic_extraction_interval),
                ),
            ]),
        );
        out.insert("goalMaxDepth", n(c.goal_max_depth));
        out.insert(
            "providerMaxConcurrentRequests",
            n(c.provider_max_concurrent_requests),
        );
        let t = &c.tool_chain;
        let r = &t.resilience;
        out.insert(
            "toolChain",
            obj([
                ("enabled", b(t.enabled)),
                ("minOccurrences", n(t.min_occurrences)),
                ("successRateThreshold", n(t.success_rate_threshold)),
                ("maxActive", n(t.max_active)),
                ("maxAgeDays", n(t.max_age_days)),
                ("llmBudgetPerCycle", n(t.llm_budget_per_cycle)),
                ("minChainLength", n(t.min_chain_length)),
                ("maxChainLength", n(t.max_chain_length)),
                ("detectionIntervalMs", n(t.detection_interval_ms)),
                (
                    "resilience",
                    obj([
                        ("rollbackEnabled", b(r.rollback_enabled)),
                        ("parallelEnabled", b(r.parallel_enabled)),
                        ("maxParallelBranches", n(r.max_parallel_branches)),
                        ("compensationTimeoutMs", n(r.compensation_timeout_ms)),
                    ]),
                ),
            ]),
        );
        let x = &c.cross_session;
        out.insert(
            "crossSession",
            obj([
                ("enabled", b(x.enabled)),
                ("maxAgeDays", n(x.max_age_days)),
                ("scopeFilter", s(x.scope_filter.as_str())),
                ("recencyBoost", n(x.recency_boost)),
                ("scopeBoost", n(x.scope_boost)),
                ("promotionThreshold", n(x.promotion_threshold)),
            ]),
        );
        out.insert("agentName", s(&c.agent_name));
        out.insert("language", s(c.language.as_str()));
    }

    fn daemon_and_notices(&self, out: &mut Object) {
        let c = self;
        let d = &c.daemon;
        let tr = &d.triggers;
        out.insert(
            "daemon",
            obj([
                (
                    "heartbeat",
                    obj([
                        ("intervalMs", n(d.heartbeat.interval_ms)),
                        ("heartbeatFile", s(&d.heartbeat.heartbeat_file)),
                        ("idlePause", b(d.heartbeat.idle_pause)),
                    ]),
                ),
                (
                    "security",
                    obj([
                        ("approvalTimeoutMin", n(d.security.approval_timeout_min)),
                        ("autoApproveTools", list(&d.security.auto_approve_tools)),
                    ]),
                ),
                (
                    "budget",
                    obj([
                        ("dailyBudgetUsd", opt_n(d.budget.daily_budget_usd)),
                        (
                            "limitScope",
                            d.budget
                                .limit_scope
                                .map_or(Value::Undefined, |v| s(v.as_str())),
                        ),
                        ("warnPct", n(d.budget.warn_pct)),
                    ]),
                ),
                (
                    "backoff",
                    obj([
                        ("baseCooldownMs", n(d.backoff.base_cooldown_ms)),
                        ("maxCooldownMs", n(d.backoff.max_cooldown_ms)),
                        ("failureThreshold", n(d.backoff.failure_threshold)),
                    ]),
                ),
                ("timezone", s(&d.timezone)),
                (
                    "triggers",
                    obj([
                        ("webhookSecret", opt(&tr.webhook_secret)),
                        ("webhookRateLimit", s(&tr.webhook_rate_limit)),
                        ("dedupWindowMs", n(tr.dedup_window_ms)),
                        ("defaultDebounceMs", n(tr.default_debounce_ms)),
                        ("checklistMorningHour", n(tr.checklist_morning_hour)),
                        ("checklistAfternoonHour", n(tr.checklist_afternoon_hour)),
                        ("checklistEveningHour", n(tr.checklist_evening_hour)),
                    ]),
                ),
                ("triggerFireRetentionDays", n(d.trigger_fire_retention_days)),
            ]),
        );
        let r = &c.re_retrieval;
        out.insert(
            "reRetrieval",
            obj([
                ("enabled", b(r.enabled)),
                ("interval", n(r.interval)),
                ("topicShiftEnabled", b(r.topic_shift_enabled)),
                ("topicShiftThreshold", n(r.topic_shift_threshold)),
                ("maxReRetrievals", n(r.max_re_retrievals)),
                ("timeoutMs", n(r.timeout_ms)),
                ("memoryLimit", n(r.memory_limit)),
                ("ragTopK", n(r.rag_top_k)),
            ]),
        );
        let mut routing = Object::new();
        for (level, channels) in &c.notification.routing {
            routing.insert(level.as_str(), list(channels));
        }
        out.insert(
            "notification",
            obj([
                ("minLevel", s(c.notification.min_level.as_str())),
                ("routing", Value::Object(routing)),
                ("groupingWindowMs", n(c.notification.grouping_window_ms)),
            ]),
        );
        // A zone `Intl` cannot name is `undefined`; no real zone name is empty.
        let zone = |z: &str| if z.is_empty() { Value::Undefined } else { s(z) };
        let q = &c.quiet_hours;
        out.insert(
            "quietHours",
            obj([
                ("enabled", b(q.enabled)),
                ("startHour", n(q.start_hour)),
                ("endHour", n(q.end_hour)),
                ("timezone", zone(&q.timezone)),
                ("bufferMax", n(q.buffer_max)),
            ]),
        );
        let g = &c.digest;
        out.insert(
            "digest",
            obj([
                ("enabled", b(g.enabled)),
                ("schedule", s(&g.schedule)),
                ("timezone", zone(&g.timezone)),
                ("dashboardHistoryDepth", n(g.dashboard_history_depth)),
            ]),
        );
    }

    fn agents_and_rest(&self, out: &mut Object) {
        let c = self;
        let a = &c.agent;
        out.insert(
            "agent",
            obj([
                ("enabled", b(a.enabled)),
                ("defaultBudgetUsd", n(a.default_budget_usd)),
                ("maxConcurrent", n(a.max_concurrent)),
                ("idleTimeoutMs", n(a.idle_timeout_ms)),
                ("maxMemoryEntries", n(a.max_memory_entries)),
            ]),
        );
        let g = &c.delegation;
        let mut tiers = Object::new();
        for (tier, model) in &g.tiers {
            tiers.insert(tier.as_str(), model.as_str());
        }
        let types = g
            .types
            .iter()
            .map(|t| {
                let mut out = obj([
                    ("name", s(&t.name)),
                    ("tier", s(t.tier.as_str())),
                    ("timeoutMs", n(t.timeout_ms)),
                    ("maxIterations", n(t.max_iterations)),
                ]);
                spread(
                    &mut out,
                    "systemPrompt",
                    t.system_prompt.clone().map(Value::String),
                );
                out
            })
            .collect();
        out.insert(
            "delegation",
            obj([
                ("enabled", b(g.enabled)),
                ("maxDepth", n(g.max_depth)),
                ("maxConcurrentPerParent", n(g.max_concurrent_per_parent)),
                ("tiers", Value::Object(tiers)),
                ("types", Value::Array(types)),
                ("verbosity", s(g.verbosity.as_str())),
            ]),
        );
        let p = &c.deployment;
        out.insert(
            "deployment",
            obj([
                ("enabled", b(p.enabled)),
                ("scriptPath", opt(&p.script_path)),
                ("testCommand", s(&p.test_command)),
                ("targetBranch", s(&p.target_branch)),
                ("requireCleanGit", b(p.require_clean_git)),
                ("testTimeoutMs", n(p.test_timeout_ms)),
                ("executionTimeoutMs", n(p.execution_timeout_ms)),
                ("cooldownMinutes", n(p.cooldown_minutes)),
                ("notificationUrgency", s(p.notification_urgency.as_str())),
                ("postScriptPath", opt(&p.post_script_path)),
                ("rollbackScriptPath", opt(&p.rollback_script_path)),
            ]),
        );
        out.insert("autonomousDefaultEnabled", b(c.autonomous_default_enabled));
        out.insert("autonomousDefaultHours", n(c.autonomous_default_hours));
        out.insert("providerChainStrict", b(c.provider_chain_strict));
        out.insert("conformanceEnabled", b(c.conformance_enabled));
        out.insert(
            "conformanceFrameworkPathsOnly",
            b(c.conformance_framework_paths_only),
        );
        out.insert("loopFingerprintThreshold", n(c.loop_fingerprint_threshold));
        out.insert("loopFingerprintWindow", n(c.loop_fingerprint_window));
        out.insert("loopDensityThreshold", n(c.loop_density_threshold));
        out.insert("loopDensityWindow", n(c.loop_density_window));
        out.insert("loopMaxRecoveryEpisodes", n(c.loop_max_recovery_episodes));
        out.insert(
            "loopStaleAnalysisThreshold",
            n(c.loop_stale_analysis_threshold),
        );
        out.insert("loopHardCapReplan", n(c.loop_hard_cap_replan));
        out.insert("loopHardCapBlock", n(c.loop_hard_cap_block));
        out.insert(
            "progressAssessmentEnabled",
            b(c.progress_assessment_enabled),
        );
        out.insert("daemonFullAutonomy", b(c.daemon_full_autonomy));
        out.insert(
            "routing",
            obj([
                ("preset", s(c.routing.preset.as_str())),
                ("phaseSwitching", b(c.routing.phase_switching)),
            ]),
        );
        out.insert(
            "consensus",
            obj([
                ("mode", s(c.consensus.mode.as_str())),
                ("threshold", n(c.consensus.threshold)),
                ("maxProviders", n(c.consensus.max_providers)),
            ]),
        );
        let u = &c.auto_update;
        out.insert(
            "autoUpdate",
            obj([
                ("enabled", b(u.enabled)),
                ("intervalHours", n(u.interval_hours)),
                ("idleTimeoutMin", n(u.idle_timeout_min)),
                ("buildTimeoutMin", opt_n(u.build_timeout_min)),
                ("channel", s(u.channel.as_str())),
                ("notify", b(u.notify)),
                ("autoRestart", b(u.auto_restart)),
            ]),
        );
        let v = &c.supervisor;
        out.insert(
            "supervisor",
            obj([
                ("enabled", b(v.enabled)),
                ("complexityThreshold", s(v.complexity_threshold.as_str())),
                ("maxParallelNodes", n(v.max_parallel_nodes)),
                ("nodeTimeoutMs", n(v.node_timeout_ms)),
                ("verificationMode", s(v.verification_mode.as_str())),
                ("verificationBudgetPct", n(v.verification_budget_pct)),
                ("triageProvider", s(&v.triage_provider)),
                ("maxFailureBudget", n(v.max_failure_budget)),
                ("diversityCap", n(v.diversity_cap)),
            ]),
        );
        out.insert(
            "budget",
            obj([
                ("dailyLimitUsd", n(c.budget.daily_limit_usd)),
                ("monthlyLimitUsd", n(c.budget.monthly_limit_usd)),
                ("warnPct", n(c.budget.warn_pct)),
            ]),
        );
        out.insert(
            "vault",
            obj([
                ("enabled", b(c.vault.enabled)),
                ("writeHookBudgetMs", n(c.vault.write_hook_budget_ms)),
                ("debounceMs", n(c.vault.debounce_ms)),
                ("self", obj([("enabled", b(c.vault.self_vault.enabled))])),
            ]),
        );
        out.insert(
            "mcpServers",
            Value::Array(c.mcp_servers.iter().map(mcp_server).collect()),
        );
        let o = &c.obsidian;
        let mut obsidian = obj([
            ("enabled", b(o.enabled)),
            ("apiUrl", s(&o.api_url)),
            ("apiKey", s(&o.api_key)),
            ("vaultPath", s(&o.vault_path)),
        ]);
        spread(&mut obsidian, "certPath", o.cert_path.as_ref().map(opt));
        out.insert("obsidian", obsidian);
        let k = &c.campaign;
        let mut campaign = obj([("scopeGate", s(k.scope_gate.as_str()))]);
        spread(
            &mut campaign,
            "acceptanceWriter",
            k.acceptance_writer.as_ref().map(|w| {
                let mut out = obj([("provider", s(&w.provider))]);
                spread(&mut out, "model", w.model.as_deref().map(s));
                out
            }),
        );
        spread(
            &mut campaign,
            "maxRequirementRows",
            Some(n(k.max_requirement_rows)),
        );
        spread(&mut campaign, "deviceId", k.device_id.as_deref().map(s));
        spread(
            &mut campaign,
            "allowProvisioningUpdates",
            k.allow_provisioning_updates.map(b),
        );
        out.insert("campaign", campaign);
        if let Some(retired) = &c.retired_settings {
            out.insert("retiredSettings", list(retired));
        }
        if let Some(models) = &c.provider_models {
            out.insert("providerModels", record(models));
        }
        if let Some(urls) = &c.provider_base_urls {
            out.insert("providerBaseUrls", record(urls));
        }
    }

    /// The configuration as the object `loadConfig` returns.
    pub fn to_value(&self) -> Value {
        let mut out = Object::new();
        self.providers(&mut out);
        self.channels(&mut out);
        self.base(&mut out);
        self.memory_and_features(&mut out);
        self.learning(&mut out);
        self.daemon_and_notices(&mut out);
        self.agents_and_rest(&mut out);
        Value::Object(out)
    }
}
