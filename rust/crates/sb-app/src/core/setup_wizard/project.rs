//! What the wizard does to a project folder: check it, list it and install the Strada packages.

use sb_config::config::strada_deps::{
    FrameworkKind, McpInstallTarget, McpRecommendation, StradaDependencyOverrides,
    build_mcp_recommendation, check_strada_deps, install_strada_dep, install_strada_mcp_submodule,
};
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, locale_compare, path};

use super::SetupWizard;
use super::server::{Answer, InternalError, RequestBody};
use super::static_pages::request_url;

pub(super) const TRAVERSAL: &str = "Invalid path: directory traversal not allowed";

/// A path is absolute and holds no `..` anywhere.
pub(super) fn validate_path_safety(value: &str) -> Option<&'static str> {
    if value.contains("..") {
        return Some(TRAVERSAL);
    }
    (!path::is_absolute(value)).then_some("Only absolute paths are accepted")
}

/// `realpath`: an empty path names nothing.
fn real_path(value: &str) -> Option<String> {
    if value.is_empty() || value.contains('\0') {
        return None;
    }
    std::fs::canonicalize(value)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// The resolved folder, or why the path cannot be a project.
pub(super) fn validate_project_path(raw: &str) -> Result<String, &'static str> {
    if let Some(error) = validate_path_safety(raw) {
        return Err(error);
    }
    let resolved = real_path(raw).ok_or("Path does not exist")?;
    match std::fs::metadata(&resolved) {
        Ok(stats) if stats.is_dir() => Ok(resolved),
        Ok(_) => Err("Path is not a directory"),
        Err(_) => Err("Path does not exist"),
    }
}

/// The names in a folder, in byte order as `readdir` lists them, and whether each is itself a
/// folder.
fn entries(folder: &str) -> std::io::Result<Vec<(String, bool)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        found.push((entry.file_name(), is_dir));
    }
    found.sort();
    Ok(found
        .into_iter()
        .map(|(name, is_dir)| (name.to_string_lossy().into_owned(), is_dir))
        .collect())
}

fn is_unity(entries: &[(String, bool)]) -> bool {
    ["Assets", "ProjectSettings"]
        .iter()
        .all(|wanted| entries.iter().any(|(name, _)| name == wanted))
}

fn detect_unity_project(folder: &str) -> bool {
    entries(folder).is_ok_and(|found| is_unity(&found))
}

fn recommendation_value(recommendation: &McpRecommendation) -> Value {
    let mut out = Object::new();
    out.insert("recommended", Value::Bool(recommendation.recommended));
    out.insert("reason", Value::from(recommendation.reason.clone()));
    out.insert(
        "featureList",
        Value::Array(
            recommendation
                .feature_list
                .iter()
                .map(|f| f.as_str().into())
                .collect(),
        ),
    );
    if let Some(hint) = &recommendation.discovery_hint {
        out.insert("discoveryHint", hint.as_str());
    }
    if let Some(hint) = recommendation.install_hint {
        out.insert("installHint", hint);
    }
    Value::Object(out)
}

/// `payload.package` and its like: the body of an install request.
struct InstallRequest {
    body: Value,
    project_path: String,
}

impl InstallRequest {
    fn member(&self, name: &str) -> Option<String> {
        let found = self.body.as_object()?.get(name)?;
        found.as_str().map(|s| s.to_string_lossy())
    }
}

/// The body of an install request; `Err` is the answer it gets.
fn install_request(body: &str) -> Result<Result<InstallRequest, Answer>, InternalError> {
    let Ok(body) = json::parse(body) else {
        return Ok(Err(Answer::refusal(400, "Invalid JSON")));
    };
    // Reading a member of `null` throws.
    if matches!(body, Value::Null) {
        return Err(InternalError::Thrown);
    }
    let mut request = InstallRequest {
        body,
        project_path: String::new(),
    };
    request.project_path = request.member("projectPath").unwrap_or_default();
    Ok(Ok(request))
}

/// The Unity project of an install request; `Err` is the answer it gets.
fn unity_project(raw: &str) -> Result<String, Answer> {
    let resolved = validate_project_path(raw).map_err(|e| Answer::refusal(400, e))?;
    if !detect_unity_project(&resolved) {
        return Err(Answer::refusal(400, "Selected path is not a Unity project"));
    }
    Ok(resolved)
}

impl SetupWizard {
    /// What the portal is told about a folder and, for a Unity project, its Strada packages.
    fn path_dependency_payload(
        &self,
        resolved: &str,
        is_unity_project: bool,
    ) -> Result<Object, JsError> {
        let mut out = Object::new();
        out.insert("isUnityProject", Value::Bool(is_unity_project));
        if !is_unity_project {
            return Ok(out);
        }
        let env = &self.0.deps.env;
        let overrides = StradaDependencyOverrides {
            mcp_path: env.get("STRADA_MCP_PATH").cloned(),
            mcp_repo_url: env.get("STRADA_MCP_REPO_URL").cloned(),
            ..StradaDependencyOverrides::default()
        };
        let deps = check_strada_deps(&self.0.deps.deps_host, resolved, Some(&overrides), None);
        let warnings = deps.warnings.iter().cloned().map(Value::from).collect();
        out.insert("stradaDeps", deps.to_value());
        out.insert("dependencyWarnings", Value::Array(warnings));
        out.insert(
            "mcpRecommendation",
            recommendation_value(&build_mcp_recommendation(&deps, Some(&overrides))?),
        );
        Ok(out)
    }

    /// `{ ...first, ...payload }`.
    fn with_payload(
        &self,
        mut first: Object,
        resolved: &str,
        is_unity_project: bool,
    ) -> Result<Value, JsError> {
        for (key, value) in self
            .path_dependency_payload(resolved, is_unity_project)?
            .iter()
        {
            first.insert(key.clone(), value.clone());
        }
        Ok(Value::Object(first))
    }

    pub(super) fn handle_validate_path(&self, url: &str) -> Result<Answer, InternalError> {
        let (_, params) = request_url(url)?;
        let mut first = Object::new();
        Ok(
            match validate_project_path(params.get("path").unwrap_or_default()) {
                Ok(resolved) => {
                    first.insert("valid", Value::Bool(true));
                    let unity = detect_unity_project(&resolved);
                    Answer::json(200, &self.with_payload(first, &resolved, unity)?)
                }
                Err(error) => {
                    first.insert("valid", Value::Bool(false));
                    first.insert("error", error);
                    Answer::json(200, &Value::Object(first))
                }
            },
        )
    }

    pub(super) fn handle_browse(&self, url: &str) -> Result<Answer, InternalError> {
        let (_, params) = request_url(url)?;
        let raw = params
            .get("path")
            .filter(|p| !p.is_empty())
            .unwrap_or(&self.0.deps.home_dir)
            .to_owned();
        let show_hidden = params.get("hidden") == Some("1");

        if let Some(error) = validate_path_safety(&raw) {
            let mut out = Object::new();
            out.insert("error", error);
            return Ok(Answer::json(400, &Value::Object(out)));
        }
        let unreadable = |error: &str| {
            let mut out = Object::new();
            out.insert("path", raw.as_str());
            out.insert("entries", Value::Array(Vec::new()));
            out.insert("isUnityProject", Value::Bool(false));
            out.insert("error", error);
            Answer::json(200, &Value::Object(out))
        };
        let Some(resolved) = real_path(&raw) else {
            return Ok(unreadable("Path does not exist"));
        };
        let listed = (|| {
            if !std::fs::metadata(&resolved).ok()?.is_dir() {
                let mut out = Object::new();
                out.insert("error", "Path is not a directory");
                return Some(Answer::json(400, &Value::Object(out)));
            }
            let found = entries(&resolved).ok()?;
            let mut names: Vec<&str> = found
                .iter()
                .filter(|(name, is_dir)| *is_dir && (show_hidden || !name.starts_with('.')))
                .map(|(name, _)| name.as_str())
                .collect();
            sb_js::sort_by(&mut names, |a, b| match locale_compare(a, b) {
                std::cmp::Ordering::Less => -1.0,
                std::cmp::Ordering::Equal => 0.0,
                std::cmp::Ordering::Greater => 1.0,
            });
            let listed = names
                .into_iter()
                .map(|name| {
                    let mut out = Object::new();
                    out.insert("name", name);
                    Value::Object(out)
                })
                .collect();
            let mut first = Object::new();
            first.insert("path", resolved.as_str());
            first.insert("entries", Value::Array(listed));
            let body = self.with_payload(first, &resolved, is_unity(&found)).ok()?;
            Some(Answer::json(200, &body))
        })();
        Ok(listed.unwrap_or_else(|| unreadable("Cannot read directory")))
    }

    pub(super) async fn handle_install_mcp(
        &self,
        body: RequestBody,
    ) -> Result<Answer, InternalError> {
        let body = body.read().await?;
        let request = match install_request(&body)? {
            Ok(request) => request,
            Err(answer) => return Ok(answer),
        };
        let target = match request.member("target").as_deref() {
            Some("assets") => McpInstallTarget::Assets,
            Some("packages") => McpInstallTarget::Packages,
            _ => return Ok(Answer::refusal(400, "Invalid MCP install target")),
        };
        let resolved = match unity_project(&request.project_path) {
            Ok(resolved) => resolved,
            Err(answer) => return Ok(answer),
        };
        let env = &self.0.deps.env;
        let overrides = StradaDependencyOverrides {
            mcp_path: env.get("STRADA_MCP_PATH").cloned(),
            mcp_repo_url: env.get("STRADA_MCP_REPO_URL").cloned(),
            ..StradaDependencyOverrides::default()
        };
        let installed = install_strada_mcp_submodule(
            self.0.deps.deps_host.clone(),
            resolved.clone(),
            target,
            Some(overrides),
        )
        .await;
        let plan = match installed {
            Ok(plan) => plan,
            Err(error) => return Ok(Answer::refusal_js(400, error)),
        };
        self.0
            .mcp_installed_in_project
            .borrow_mut()
            .insert(resolved.clone());
        let mut install = Object::new();
        install.insert("target", plan.target.as_str());
        install.insert("submodulePath", plan.submodule_path.as_str());
        install.insert("unityPackagePath", plan.unity_package_path.as_str());
        install.insert("manifestPath", plan.manifest_path.as_str());
        install.insert("manifestDependency", plan.manifest_dependency);
        install.insert("npmInstallRan", Value::Bool(plan.npm_install_ran));
        let mut first = Object::new();
        first.insert("success", Value::Bool(true));
        first.insert("install", Value::Object(install));
        Ok(Answer::json(
            200,
            &self.with_payload(first, &resolved, true)?,
        ))
    }

    pub(super) async fn handle_install_dep(
        &self,
        body: RequestBody,
    ) -> Result<Answer, InternalError> {
        let body = body.read().await?;
        let request = match install_request(&body)? {
            Ok(request) => request,
            Err(answer) => return Ok(answer),
        };
        let package = match request.member("package").as_deref() {
            Some("core") => FrameworkKind::Core,
            Some("modules") => FrameworkKind::Modules,
            _ => {
                return Ok(Answer::refusal(
                    400,
                    "Invalid package: must be 'core' or 'modules'",
                ));
            }
        };
        let resolved = match unity_project(&request.project_path) {
            Ok(resolved) => resolved,
            Err(answer) => return Ok(answer),
        };
        let env = &self.0.deps.env;
        let overrides = StradaDependencyOverrides {
            core_repo_url: env.get("STRADA_CORE_REPO_URL").cloned(),
            modules_repo_url: env.get("STRADA_MODULES_REPO_URL").cloned(),
            ..StradaDependencyOverrides::default()
        };
        let installed = install_strada_dep(
            self.0.deps.deps_host.clone(),
            resolved.clone(),
            package,
            Some(overrides),
        )
        .await;
        let path = match installed {
            Ok(path) => path,
            Err(error) => return Ok(Answer::refusal_js(400, error)),
        };
        let mut first = Object::new();
        first.insert("success", Value::Bool(true));
        first.insert("installedPath", path.as_str());
        Ok(Answer::json(
            200,
            &self.with_payload(first, &resolved, true)?,
        ))
    }
}
