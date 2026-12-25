//! `src/agents/tools/shell-env-policy.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_proc::agents::tools::shell_env_policy::*;

/// Build variables mixed with every secret the agent process holds.
fn parent() -> Vec<(String, Option<String>)> {
    [
        ("PATH", "/usr/bin:/bin"),
        ("HOME", "/home/agent"),
        ("LANG", "en_US.UTF-8"),
        ("LC_TIME", "en_GB.UTF-8"),
        ("DOTNET_ROOT", "/usr/share/dotnet"),
        ("HTTPS_PROXY", "http://proxy.internal:8080"),
        ("ANTHROPIC_API_KEY", "sk-ant-secret"),
        ("ANTHROPIC_AUTH_TOKEN", "oat-secret"),
        ("OPENAI_API_KEY", "sk-openai-secret"),
        ("GEMINI_API_KEY", "gem-secret"),
        ("DEEPSEEK_API_KEY", "ds-secret"),
        ("DISCORD_BOT_TOKEN", "discord-secret"),
        ("TELEGRAM_BOT_TOKEN", "tg-secret"),
        ("SLACK_BOT_TOKEN", "xoxb-secret"),
        ("WHATSAPP_SESSION", "wa-secret"),
        ("AWS_SECRET_ACCESS_KEY", "aws-secret"),
        ("DATABASE_URL", "postgres://user:pw@host/db"),
        ("NODE_OPTIONS", "--require /tmp/evil.js"),
        ("GIT_ASKPASS", "/tmp/evil.sh"),
        ("GIT_SSH_COMMAND", "ssh -o ProxyCommand=/tmp/evil.sh"),
        ("LD_PRELOAD", "/tmp/evil.so"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), Some(v.to_owned())))
    .collect()
}

fn with(
    mut base: Vec<(String, Option<String>)>,
    key: &str,
    value: &str,
) -> Vec<(String, Option<String>)> {
    base.push((key.to_owned(), Some(value.to_owned())));
    base
}

fn get<'a>(result: &'a BuildShellEnvResult, key: &str) -> Option<&'a str> {
    result
        .env
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn withholds(name: &str) {
    assert_eq!(get(&build_shell_env(&parent(), &[]), name), None);
}

macro_rules! withholds {
    ($($test:ident: $name:expr),* $(,)?) => {
        $(#[test]
        fn $test() {
            withholds($name);
        })*
    };
}

withholds! {
    withholds_anthropic_api_key: "ANTHROPIC_API_KEY",
    withholds_anthropic_auth_token: "ANTHROPIC_AUTH_TOKEN",
    withholds_openai_api_key: "OPENAI_API_KEY",
    withholds_gemini_api_key: "GEMINI_API_KEY",
    withholds_deepseek_api_key: "DEEPSEEK_API_KEY",
    withholds_discord_bot_token: "DISCORD_BOT_TOKEN",
    withholds_telegram_bot_token: "TELEGRAM_BOT_TOKEN",
    withholds_slack_bot_token: "SLACK_BOT_TOKEN",
    withholds_whatsapp_session: "WHATSAPP_SESSION",
    withholds_aws_secret_access_key: "AWS_SECRET_ACCESS_KEY",
    withholds_database_url: "DATABASE_URL",
    withholds_node_options: "NODE_OPTIONS",
    withholds_git_askpass: "GIT_ASKPASS",
    withholds_git_ssh_command: "GIT_SSH_COMMAND",
    withholds_ld_preload: "LD_PRELOAD",
}

#[test]
fn leaks_no_secret_value_under_any_key() {
    let serialized = format!("{:?}", build_shell_env(&parent(), &[]).env);
    for secret in [
        "sk-ant-secret",
        "oat-secret",
        "sk-openai-secret",
        "gem-secret",
        "ds-secret",
        "discord-secret",
        "tg-secret",
        "xoxb-secret",
        "wa-secret",
        "aws-secret",
        "pw@host",
    ] {
        assert!(!serialized.contains(secret), "{secret}");
    }
}

#[test]
fn reports_withheld_names_so_the_drop_is_auditable() {
    let out = build_shell_env(&parent(), &[]);
    assert!(out.withheld.iter().any(|n| n == "ANTHROPIC_API_KEY"));
    assert!(out.withheld.iter().any(|n| n == "DISCORD_BOT_TOKEN"));
}

#[test]
fn forwards_path_home_and_locale() {
    let out = build_shell_env(&parent(), &[]);
    assert_eq!(get(&out, "PATH"), Some("/usr/bin:/bin"));
    assert_eq!(get(&out, "HOME"), Some("/home/agent"));
    assert_eq!(get(&out, "LANG"), Some("en_US.UTF-8"));
}

#[test]
fn forwards_lc_by_prefix() {
    let out = build_shell_env(&parent(), &[]);
    assert_eq!(get(&out, "LC_TIME"), Some("en_GB.UTF-8"));
}

#[test]
fn forwards_toolchain_and_proxy_vars() {
    let out = build_shell_env(&parent(), &[]);
    assert_eq!(get(&out, "DOTNET_ROOT"), Some("/usr/share/dotnet"));
    assert_eq!(get(&out, "HTTPS_PROXY"), Some("http://proxy.internal:8080"));
}

#[test]
fn always_pins_force_color_0_for_deterministic_output() {
    assert_eq!(
        get(&build_shell_env(&parent(), &[]), "FORCE_COLOR"),
        Some("0")
    );
    let out = build_shell_env(&with(parent(), "FORCE_COLOR", "1"), &[]);
    assert_eq!(get(&out, "FORCE_COLOR"), Some("0"));
}

#[test]
fn forwards_only_the_names_the_operator_listed() {
    let source = with(
        with(parent(), "MY_REGISTRY_TOKEN", "needed-by-build"),
        PASSTHROUGH_VAR,
        "MY_REGISTRY_TOKEN",
    );
    let out = build_shell_env(&source, &[]);
    assert_eq!(get(&out, "MY_REGISTRY_TOKEN"), Some("needed-by-build"));
    assert_eq!(out.via_passthrough, ["MY_REGISTRY_TOKEN"]);
    assert_eq!(get(&out, "ANTHROPIC_API_KEY"), None);
}

#[test]
fn never_forwards_the_passthrough_variable_itself() {
    let out = build_shell_env(&with(parent(), PASSTHROUGH_VAR, "FOO"), &[]);
    assert_eq!(get(&out, PASSTHROUGH_VAR), None);
}

#[test]
fn forwards_nothing_extra_when_unset() {
    assert!(build_shell_env(&parent(), &[]).via_passthrough.is_empty());
}

#[test]
fn parses_the_empty_string() {
    assert!(parse_passthrough_names(Some("")).is_empty());
}

#[test]
fn parses_blanks() {
    assert!(parse_passthrough_names(Some("  ")).is_empty());
}

#[test]
fn parses_two_names() {
    assert_eq!(parse_passthrough_names(Some("A,B")), ["A", "B"]);
}

#[test]
fn parses_padded_names_and_a_trailing_comma() {
    assert_eq!(parse_passthrough_names(Some(" A , B ,")), ["A", "B"]);
}

#[test]
fn treats_an_undefined_list_as_empty() {
    assert!(parse_passthrough_names(None).is_empty());
}

#[test]
fn is_default_deny_an_unknown_name_is_dropped() {
    let source = [("TOTALLY_NEW_VARIABLE".to_owned(), Some("x".to_owned()))];
    assert_eq!(
        get(&build_shell_env(&source, &[]), "TOTALLY_NEW_VARIABLE"),
        None
    );
}

#[test]
fn skips_undefined_values_instead_of_forwarding_them_as_undefined() {
    let source = [("PATH".to_owned(), None)];
    assert_eq!(get(&build_shell_env(&source, &[]), "PATH"), None);
}

#[test]
fn keeps_the_allowed_prefix_list_minimal() {
    assert_eq!(SHELL_ENV_ALLOWED_PREFIXES, ["LC_"]);
}

#[test]
fn does_not_allowlist_any_obviously_secret_shaped_name() {
    let suspicious: Vec<&&str> = SHELL_ENV_ALLOWLIST
        .iter()
        .chain(GIT_ENV_NAMES)
        .filter(|name| {
            let name = name.to_uppercase();
            [
                "_KEY",
                "_TOKEN",
                "_SECRET",
                "_PASSWORD",
                "PASSWD",
                "CREDENTIAL",
            ]
            .iter()
            .any(|end| name.ends_with(end))
        })
        .collect();
    assert!(suspicious.is_empty(), "{suspicious:?}");
}

#[test]
fn forwards_a_tools_own_extra_names_and_nothing_else_when_asked() {
    let source = with(parent(), "SSH_AUTH_SOCK", "/tmp/ssh-agent.sock");
    assert_eq!(get(&build_shell_env(&source, &[]), "SSH_AUTH_SOCK"), None);
    let out = build_shell_env(&source, GIT_ENV_NAMES);
    assert_eq!(get(&out, "SSH_AUTH_SOCK"), Some("/tmp/ssh-agent.sock"));
    assert_eq!(get(&out, "ANTHROPIC_API_KEY"), None);
    assert_eq!(get(&out, "OPENAI_API_KEY"), None);
}
