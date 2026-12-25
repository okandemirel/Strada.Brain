//! Unity Link, the one interactive step of the Asset Store story.
//!
//! The headless library flow needs a refresh token, and getting the first one takes the
//! user's sign-in consent, which only the Editor shows. This runner writes a C# consent
//! script into a scratch project, launches the editor through the Unity CLI, exchanges the
//! code the script leaves behind, and stores the link.

use std::cmp::Ordering;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_js::zod::{self, Schema};
use sb_js::{JsString, path};
use sb_log::{Meta, get_logger_safe};
use sb_net::net::{Client, Fetch, RequestInit, Thrown};
use sb_proc::host::{ErrorCode, ExecError, ExecFileOptions, ProcError, SystemHost, exec_file};
use sb_rt::{Task, date_now, sleep, start};
use sb_security::security::browser_security::FetchBody;

use super::asset_store_cloud::{property, unity_link_file_path};
use super::tool_input::{fs_thrown, js, thrown};
use super::unity_cli_path::{resolve_unity_cli_path, unity_cli_missing_help};
use crate::assets_local::machine;
use crate::fsx;

/// The consent script (self-contained C#). It gets the code only: the exchange happens here.
pub const CONSENT_SCRIPT: &str = include_str!("texts/consent_script.cs.txt");

/// The Unity Hub's install root: one directory per installed editor version.
const HUB_EDITORS_DIR: &str = "/Applications/Unity/Hub/Editor";

fn link_schema() -> Schema {
    zod::object([
        ("refreshToken", zod::string().min(10)),
        ("identityHost", zod::string().url().starts_with("https://")),
        ("packagesHost", zod::string().url().starts_with("https://")),
        ("clientSecret", zod::string().min(1)),
        ("linkedAt", zod::number()),
    ])
}

fn code_schema() -> Schema {
    zod::object([("code", zod::string().min(10))])
}

/// What the Hub's own services configuration holds for this.
#[derive(Clone, Debug, PartialEq)]
pub struct HubCloudConfig {
    pub identity_host: JsString,
    pub packages_host: JsString,
    pub client_secret: JsString,
}

/// The Hub's configuration file, the source a Hub-launched editor's own configuration is fed
/// from. Read locally, for the user's own account.
fn read_hub_cloud_config() -> Option<HubCloudConfig> {
    let file = path::join(&[
        &machine::homedir(),
        "Library",
        "Application Support",
        "UnityHub",
        "cloudConfig.json",
    ]);
    let raw = json::parse(&fsx::read_text(&file).ok()?).ok()?;
    let Value::Object(raw) = &raw else {
        return None;
    };
    let identity = match raw.get("identity") {
        None | Some(Value::Null | Value::Undefined) => raw.get("genesis_api_url"),
        found => found,
    };
    let https: Vec<u16> = "https://".encode_utf16().collect();
    let host = |value: Option<&Value>| match value {
        Some(Value::String(s)) if s.units().starts_with(&https) => Some(s.clone()),
        _ => None,
    };
    let key = match raw.get("packman_key") {
        Some(Value::String(s)) if !s.units().is_empty() => Some(s.clone()),
        _ => None,
    };
    Some(HubCloudConfig {
        identity_host: host(identity)?,
        packages_host: host(raw.get("asset_store_api"))?,
        client_secret: key?,
    })
}

/// The message of a fetch that threw.
fn failure(thrown: Thrown) -> JsString {
    js(&AppError::from(thrown).message)
}

/// Exchanges the authorization code for tokens (plain HTTPS, no editor); the answer is the
/// link record, or the message of what it threw.
async fn exchange_code(
    fetch: Rc<dyn Fetch>,
    code: JsString,
    config: HubCloudConfig,
) -> Result<Object, JsString> {
    let component = |value: &JsString| {
        sb_js::uri::encode_uri_component(value).map_err(|error| js(&error.to_string()))
    };
    let body = format!(
        "grant_type=authorization_code&code={}&client_id=packman&client_secret={}",
        component(&code)?,
        component(&config.client_secret)?
    );
    let url = format!("{}/v1/oauth2/token", config.identity_host.to_string_lossy());
    let init = RequestInit {
        method: Some("POST".to_owned()),
        headers: vec![(
            "Content-Type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        )],
        body: Some(FetchBody::Text(body)),
        ..RequestInit::default()
    };
    let response = fetch.fetch(&url, init).await.map_err(failure)?;
    if !response.ok() {
        let text = response.text().await.map_err(failure)?;
        let mut detail: Vec<u16> = format!(
            "token exchange failed (HTTP {}): ",
            sb_js::number::number_to_string(response.status)
        )
        .encode_utf16()
        .collect();
        detail.extend(text.encode_utf16().take(200));
        return Err(JsString::from_units(detail));
    }
    let data = response.text().await.map_err(failure)?;
    let data = json::parse(&data)
        .map_err(thrown)
        .map_err(|error| js(&error.message))?;
    let refresh_token =
        match property(Some(&data), "refresh_token").map_err(|error| js(&error.message))? {
            Some(Value::String(token)) if token.units().len() >= 10 => token.clone(),
            _ => return Err(js("token exchange returned no refresh_token")),
        };
    let mut link = Object::new();
    for (key, value) in [
        ("refreshToken", refresh_token),
        ("identityHost", config.identity_host),
        ("packagesHost", config.packages_host),
        ("clientSecret", config.client_secret),
    ] {
        link.insert(key, Value::String(value));
    }
    link.insert("linkedAt", Value::Number(date_now()));
    Ok(link)
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnityLinkResult {
    pub ok: bool,
    pub detail: JsString,
    pub link_file: Option<String>,
}

fn refused(detail: impl AsRef<str>) -> UnityLinkResult {
    UnityLinkResult {
        ok: false,
        detail: js(detail.as_ref()),
        link_file: None,
    }
}

/// `execFile`'s callback, given the error alone.
pub type ExecDone = Box<dyn FnOnce(Option<ExecError>)>;
/// `spawnImpl`.
pub type SpawnImpl =
    Rc<dyn Fn(&str, &[String], ExecFileOptions, ExecDone) -> Result<(), ProcError>>;
/// `waitForOutputImpl`.
pub type WaitForOutput = Rc<dyn Fn(&str, f64) -> Task<Result<bool, AppError>>>;
/// `hubCloudConfigImpl`.
pub type HubConfigImpl = Rc<dyn Fn() -> Option<HubCloudConfig>>;

#[derive(Clone, Default)]
pub struct UnityLinkRunnerOptions {
    pub unity_bin: Option<String>,
    pub unity_cli: Option<String>,
    pub timeout_ms: Option<f64>,
    /// Where the throwaway consent project lives; `<app home>/unity-link-project` by default.
    pub scratch_dir: Option<String>,
    /// Stands in for the launch of Unity.
    pub spawn: Option<SpawnImpl>,
    /// Stands in for the polling.
    pub wait_for_output: Option<WaitForOutput>,
    /// Where to write the link.
    pub link_store_path: Option<String>,
    /// Stands in for the read of the Hub's configuration.
    pub hub_cloud_config: Option<HubConfigImpl>,
    /// Where the installed editors live, one directory per version.
    pub editors_dir: Option<String>,
    /// Stands in for the program's `fetch`.
    pub fetch: Option<Rc<dyn Fetch>>,
}

/// Newest first, by number: as text 6000.1.7f1 sorts above 6000.1.12f1.
fn by_version_descending(a: &str, b: &str) -> Ordering {
    let parts = |v: &str| -> Vec<f64> {
        v.split(['.', 'f'])
            .map(|x| {
                let n = sb_js::number::to_number(x);
                if n.is_nan() { 0.0 } else { n }
            })
            .collect()
    };
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let d = pb.get(i).copied().unwrap_or(0.0) - pa.get(i).copied().unwrap_or(0.0);
        if d != 0.0 {
            // A comparator's `NaN` counts as equal.
            return d.partial_cmp(&0.0).unwrap_or(Ordering::Equal);
        }
    }
    Ordering::Equal
}

/// Editor versions installed under `editors_dir` (the Hub's folder by default), newest first.
#[must_use]
pub fn installed_editor_versions(editors_dir: Option<&str>) -> Vec<String> {
    // No Hub folder at all is not an error here: the caller reports it.
    let Ok(entries) = fsx::read_dir(editors_dir.unwrap_or(HUB_EDITORS_DIR)) else {
        return Vec::new();
    };
    let mut versions: Vec<String> = entries
        .into_iter()
        .filter(|e| e.kind == sb_js::dir::Kind::Directory)
        .map(|e| e.name)
        .collect();
    versions.sort_by(|a, b| by_version_descending(a, b));
    versions
}

fn env_var(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// Which editor version the scratch project is pinned to: the configured project's own, else
/// the newest installed, else none.
#[must_use]
pub fn editor_version(editors_dir: Option<&str>) -> Option<String> {
    let env = machine::env();
    let project = env_var(&env, "UNITY_PROJECT_PATH")
        .or_else(|| env_var(&env, "STRADA_UNITY_PROJECT"))
        .filter(|root| !root.is_empty());
    if let Some(root) = project {
        let file = path::join(&[&root, "ProjectSettings", "ProjectVersion.txt"]);
        // Anything that fails falls through to what is installed.
        if let Ok(text) = fsx::read_text(&file) {
            let units: Vec<u16> = text.encode_utf16().collect();
            let found = RegExp::from_str(r"m_EditorVersion:\s*(\S+)", "")
                .ok()
                .and_then(|mut re| re.try_exec(&units).ok().flatten());
            if let Some(version) = found.as_ref().and_then(|f| f.group(&units, 1)) {
                return Some(String::from_utf16_lossy(version));
            }
        }
    }
    installed_editor_versions(editors_dir).into_iter().next()
}

/// The editor binary: `STRADA_UNITY_BIN`, else the newest installed, else nothing.
fn resolve_unity_bin(editors_dir: &str) -> Option<String> {
    if let Some(over) = env_var(&machine::env(), "STRADA_UNITY_BIN").filter(|v| !v.is_empty()) {
        return Some(over);
    }
    let newest = installed_editor_versions(Some(editors_dir))
        .into_iter()
        .next()?;
    Some(path::join(&[
        editors_dir,
        &newest,
        "Unity.app",
        "Contents",
        "MacOS",
        "Unity",
    ]))
}

/// Waits for the consent's output file. `unity open` is fire-and-forget, so the file is the
/// signal; the FAIL markers of the log end the wait early.
async fn default_wait_for_output(
    output_path: String,
    log_path: String,
    timeout_ms: f64,
) -> Result<bool, AppError> {
    let deadline = date_now() + timeout_ms;
    while date_now() < deadline {
        if fsx::exists(&output_path) {
            return Ok(true);
        }
        if fsx::exists(&log_path) {
            let log = fsx::read_text(&log_path).map_err(fs_thrown)?;
            if log.contains("UNITY-LINK-FAIL") || log.contains("User is not logged in") {
                return Ok(false);
            }
        }
        sleep(2000.0).await;
    }
    Ok(false)
}

/// The paths of one run.
struct Run {
    default_cli: String,
    editors_dir: String,
    unity_cli: Option<String>,
    scratch: String,
    output_path: String,
    log_path: String,
    timeout_ms: f64,
    under_test: bool,
}

/// `new Promise((resolve) => spawn(…, (err) => resolve(err)))`.
fn launch(options: &UnityLinkRunnerOptions, cli: &str, args: &[String]) -> Task<Option<ExecError>> {
    let launched: Task<Option<ExecError>> = Task::pending();
    let resolve = launched.clone();
    let done: ExecDone = Box::new(move |error| resolve.settle(error));
    let exec_options = ExecFileOptions {
        timeout: 60_000.0,
        ..ExecFileOptions::default()
    };
    let spawned = match &options.spawn {
        Some(spawn) => spawn(cli, args, exec_options, done),
        None => exec_file(
            &SystemHost::default(),
            cli,
            args,
            exec_options,
            move |error, _, _| done(error),
        ),
    };
    // What the call itself throws resolves the promise too.
    if let Err(error) = spawned {
        launched.settle(Some(ExecError {
            message: error.to_string(),
            code: ErrorCode::Null,
            killed: false,
        }));
    }
    launched
}

/// The part under `try`.
async fn link(options: &UnityLinkRunnerOptions, run: &Run) -> Result<UnityLinkResult, AppError> {
    let scratch = &run.scratch;
    let in_scratch = |parts: &[&str]| {
        let mut all = vec![scratch.as_str()];
        all.extend_from_slice(parts);
        path::join(&all)
    };
    fsx::mkdirs(&in_scratch(&["Assets", "Editor"])).map_err(fs_thrown)?;
    fsx::mkdirs(&in_scratch(&["ProjectSettings"])).map_err(fs_thrown)?;
    fsx::write(
        &in_scratch(&["Assets", "Editor", "StradaLinkConsent.cs"]),
        CONSENT_SCRIPT.as_bytes(),
    )
    .map_err(fs_thrown)?;
    // No version to pin is not a failure: a ProjectVersion.txt naming an editor this machine
    // does not have would stop the Hub from opening the project at all.
    let pinned = editor_version(Some(&run.editors_dir));
    let version_file = in_scratch(&["ProjectSettings", "ProjectVersion.txt"]);
    if let Some(pinned) = pinned
        && !fsx::exists(&version_file)
    {
        fsx::write(
            &version_file,
            format!("m_EditorVersion: {pinned}\n").as_bytes(),
        )
        .map_err(fs_thrown)?;
    }
    // A previous attempt's result must not pass for a fresh one.
    if fsx::exists(&run.output_path) {
        fsx::rm_force(&run.output_path).map_err(fs_thrown)?;
    }

    // The sign-in dialog needs the user's Hub session, which the Hub passes at launch: the
    // CLI's `open` is the only way, a bare editor launch cannot work.
    let Some(cli) = &run.unity_cli else {
        return Ok(refused(format!(
            "Unity CLI not found at {} — the Hub session is required for the sign-in dialog. {}",
            run.default_cli,
            unity_cli_missing_help()
        )));
    };
    let args = [
        "open".to_owned(),
        scratch.clone(),
        "--args".to_owned(),
        format!(
            "-batchmode -executeMethod StradaLinkConsent.Run -logFile \"{}\" -linkOutput \"{}\"",
            run.log_path, run.output_path
        ),
    ];
    let launch_error = launch(options, cli, &args).await;
    // A clean exit, or a nonzero one, means the Hub took over: keep waiting.
    if let Some(error) = launch_error
        && error.code == ErrorCode::Name("ENOENT".to_owned())
    {
        return Ok(refused(format!(
            "Unity CLI could not be launched: {}",
            error.message
        )));
    }

    let got_output = match &options.wait_for_output {
        Some(wait) => wait(&run.output_path, run.timeout_ms).await?,
        None => {
            let (output, log, ms) = (
                run.output_path.clone(),
                run.log_path.clone(),
                run.timeout_ms,
            );
            start(default_wait_for_output(output, log, ms)).await?
        }
    };
    if !got_output {
        let tail = if fsx::exists(&run.log_path) {
            let log = fsx::read_text(&run.log_path).map_err(fs_thrown)?;
            let marked: Vec<&str> = log
                .split('\n')
                .filter(|l| l.contains("UNITY-LINK") || l.contains("not logged in"))
                .collect();
            marked
                .get(marked.len().saturating_sub(3)..)
                .unwrap_or_default()
                .join(" | ")
        } else {
            "no editor log (sign-in may have been abandoned)".to_owned()
        };
        return Ok(refused(format!("Unity link did not complete: {tail}")));
    }

    // The script's write is not atomic and the wait returns on bare existence, so the file is
    // read again until the JSON is whole.
    let mut attempt = 0;
    let code_raw = loop {
        let parsed = fsx::read_text(&run.output_path)
            .map_err(fs_thrown)
            .and_then(|text| json::parse(&text).map_err(thrown));
        match parsed {
            Ok(value) => break value,
            Err(error) if attempt >= 5 => {
                return Ok(refused(format!(
                    "Unity link output never became valid JSON: {}",
                    error.message
                )));
            }
            Err(_) => sleep(400.0).await,
        }
        attempt += 1;
    };
    let Ok(Value::Object(ref code)) = code_schema().safe_parse(code_raw) else {
        return Ok(refused("Unity link wrote no usable authorization code"));
    };
    let Some(Value::String(code)) = code.get("code") else {
        return Ok(refused("Unity link wrote no usable authorization code"));
    };
    let config = match &options.hub_cloud_config {
        Some(read) => read(),
        None => read_hub_cloud_config(),
    };
    let Some(config) = config else {
        return Ok(refused(
            "Unity Hub cloud config not found (identity/asset_store_api/packman_key) — is the Hub installed and signed in?",
        ));
    };

    let fetch = options
        .fetch
        .clone()
        .unwrap_or_else(|| Rc::new(Client::global()));
    let record = match start(exchange_code(fetch, code.clone(), config)).await {
        Ok(record) => record,
        Err(detail) => {
            return Ok(UnityLinkResult {
                ok: false,
                detail,
                link_file: None,
            });
        }
    };
    let parsed = match link_schema().safe_parse(Value::Object(record)) {
        Ok(parsed) => parsed,
        Err(issues) => {
            let said = issues.prettify();
            let cut = said.units().len().min(200);
            let mut detail = js("token exchange produced an invalid link: ")
                .units()
                .to_vec();
            detail.extend_from_slice(said.units().get(..cut).unwrap_or_default());
            return Ok(UnityLinkResult {
                ok: false,
                detail: JsString::from_units(detail),
                link_file: None,
            });
        }
    };

    let store = options
        .link_store_path
        .clone()
        .unwrap_or_else(unity_link_file_path);
    if options.link_store_path.is_none() && run.under_test {
        return Ok(refused(
            "refused under test: pass linkStorePath — writing the real ~/.strada store from a test destroys the user's Unity link",
        ));
    }
    fsx::mkdirs(&path::dirname(&store)).map_err(fs_thrown)?;
    let text = json::stringify_pretty(&parsed, "  ").map_err(thrown)?;
    fsx::write_mode(&store, text.as_bytes(), 0o600).map_err(fs_thrown)?;
    fsx::chmod(&store, 0o600).map_err(fs_thrown)?;
    let mut meta = Meta::new();
    meta.insert("linkFile", Value::String(js(&store)));
    get_logger_safe()
        .info("Unity account linked for Asset Store access", Some(meta))
        .map_err(thrown)?;
    Ok(UnityLinkResult {
        ok: true,
        detail: js(&format!("Unity account linked. Token store: {store}")),
        link_file: Some(store),
    })
}

pub async fn run_unity_link(options: UnityLinkRunnerOptions) -> Result<UnityLinkResult, AppError> {
    let default_cli = resolve_unity_cli_path();
    let editors_dir = options
        .editors_dir
        .clone()
        .unwrap_or_else(|| HUB_EDITORS_DIR.to_owned());
    let unity_cli = options
        .unity_cli
        .clone()
        .or_else(|| fsx::exists(&default_cli).then(|| default_cli.clone()));
    let unity_bin = options
        .unity_bin
        .clone()
        .or_else(|| resolve_unity_bin(&editors_dir));
    if let Some(cli) = &unity_cli
        && !fsx::exists(cli)
    {
        return Ok(refused(format!("Unity CLI not found at {cli}")));
    }
    if unity_cli.is_none() {
        match &unity_bin {
            None => {
                return Ok(refused(format!(
                    "no Unity editor installed under {editors_dir} — install one from the Unity Hub, \
                     or point STRADA_UNITY_BIN at the editor binary"
                )));
            }
            Some(bin) if !fsx::exists(bin) => {
                return Ok(refused(format!("Unity editor not found at {bin}")));
            }
            Some(_) => {}
        }
    }

    // Persistent, not temporary: the editor's first import takes minutes, and a stable path
    // pays that once.
    let scratch = options
        .scratch_dir
        .clone()
        .unwrap_or_else(|| machine::strada_home_entry("unity-link-project"));
    let output_path = path::join(&[&scratch, "link-result.json"]);
    let log_path = path::join(&[&scratch, "editor.log"]);
    let timeout_ms = options.timeout_ms.unwrap_or(10.0 * 60_000.0);
    // The test guard runs before the first write.
    let env = machine::env();
    let under_test =
        env_var(&env, "VITEST").is_some() || env_var(&env, "NODE_ENV").as_deref() == Some("test");
    if under_test && (options.link_store_path.is_none() || options.scratch_dir.is_none()) {
        return Ok(refused(
            "refused under test: pass linkStorePath and scratchDir — writing the real ~/.strada store from a test destroys the user's Unity link",
        ));
    }

    let run = Run {
        default_cli,
        editors_dir,
        unity_cli,
        scratch,
        output_path,
        log_path,
        timeout_ms,
        under_test,
    };
    let result = link(&options, &run)
        .await
        .unwrap_or_else(|error| refused(format!("Unity link failed: {}", error.message)));
    // The one-time code must not linger on disk. The project itself stays.
    let _ = fsx::rm_force(&run.output_path);
    Ok(result)
}
