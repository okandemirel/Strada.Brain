//! The actions on an open page, and the downloads.

use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{Object, Value};
use sb_js::number::{parse_int, to_fixed};
use sb_js::{JsString, Regex, path};
use sb_log::node_fs::make_dirs;
use sb_rt::common::rename::FsError;
use sb_rt::{AbortController, AbortReason, Task, date_now, race, set_timeout, start};
use sb_security::agents::tools::file_write::open_file_inside_root;
use sb_security::security::browser_security::{
    FetchError, FetchWithPolicyOptions, discard_body, fetch_with_policy, validate_url_with_config,
};
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};

use super::error::{BrowserError, thrown};
use super::fetch_body::{MB_IN_BYTES, net_response};
use super::host::{Download, Reply, Script, caught};
use super::js_value::{JsValue, js_number, js_str, js_text, nullish, or_else, truthy};
use super::navigation::recover_refused_navigation;
use super::session::{SessionState, check_resolved_target, require_session};
use super::tool::{Inner, done, failed, field};

/// How long a click-initiated navigation is given to be refused by the policy.
const REDIRECT_SETTLE_TIMEOUT_MS: f64 = 5000.0;
const SCRIPT_EVAL_TIMEOUT_MS: f64 = 5000.0;
const MAX_CONTENT_LENGTH: usize = 10000;

type Outcome = Result<ToolExecutionResult, BrowserError>;

/// Joins text pieces that may hold lone surrogates.
fn concat(pieces: &[&[u16]]) -> JsString {
    JsString::from_units(pieces.concat())
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub(super) async fn handle_click(inner: Rc<Inner>, input: Rc<Object>, id: String) -> Outcome {
    let selector = field(&input, "selector");
    if !truthy(&selector) {
        return Ok(failed("Selector is required for click action"));
    }
    let session = require_session(&inner, &id)?;

    // Whatever navigation the click starts goes through the same policy as `navigate`.
    session.cross_origin_redirects.borrow_mut().clear();
    session.same_origin_redirects.borrow_mut().clear();
    *session.vetted_document.borrow_mut() = None;

    session.page.click(&selector).await?;

    let timeout = or_else(
        &field(&input, "timeout"),
        Value::Number(REDIRECT_SETTLE_TIMEOUT_MS),
    );
    let recovery = start(recover_refused_navigation(inner, session, id, timeout)).await?;
    let clicked = concat(&[&units("Clicked element: "), js_text(&selector)?.units()]);
    let Some(recovery) = recovery else {
        return Ok(done(clicked, None));
    };
    if recovery.is_error == Some(true) {
        return Ok(recovery);
    }
    Ok(ToolExecutionResult {
        content: concat(&[clicked.units(), &units("\n"), recovery.content.units()]),
        is_error: None,
        metadata: recovery.metadata,
    })
}

pub(super) async fn handle_type(inner: Rc<Inner>, input: Rc<Object>, id: String) -> Outcome {
    let selector = field(&input, "selector");
    if !truthy(&selector) {
        return Ok(failed("Selector is required for type action"));
    }
    let text = field(&input, "text");
    if matches!(text, Value::Undefined) {
        return Ok(failed("Text is required for type action"));
    }
    let session = require_session(&inner, &id)?;

    session.page.type_text(&selector, &text).await?;
    Ok(done(
        concat(&[
            &units("Typed \""),
            js_text(&text)?.units(),
            &units("\" into: "),
            js_text(&selector)?.units(),
        ]),
        None,
    ))
}

pub(super) async fn handle_fill(inner: Rc<Inner>, input: Rc<Object>, id: String) -> Outcome {
    let selector = field(&input, "selector");
    if !truthy(&selector) {
        return Ok(failed("Selector is required for fill action"));
    }
    let value = field(&input, "value");
    if matches!(value, Value::Undefined) {
        return Ok(failed("Value is required for fill action"));
    }
    let session = require_session(&inner, &id)?;

    session.page.fill(&selector, &value).await?;
    Ok(done(
        concat(&[
            &units("Filled \""),
            js_text(&value)?.units(),
            &units("\" into: "),
            js_text(&selector)?.units(),
        ]),
        None,
    ))
}

pub(super) async fn handle_select(inner: Rc<Inner>, input: Rc<Object>, id: String) -> Outcome {
    let session = require_session(&inner, &id)?;
    let selector = field(&input, "selector");
    if !truthy(&selector) {
        return Ok(failed("Selector is required for select action"));
    }
    let option = field(&input, "option");
    if !truthy(&option) {
        return Ok(failed("Option is required for select action"));
    }

    session.page.select_option(&selector, &option).await?;
    Ok(done(
        concat(&[
            &units("Selected \""),
            js_text(&option)?.units(),
            &units("\" in: "),
            js_text(&selector)?.units(),
        ]),
        None,
    ))
}

pub(super) async fn handle_scroll(inner: Rc<Inner>, input: Rc<Object>, id: String) -> Outcome {
    let session = require_session(&inner, &id)?;
    let direction = or_else(&field(&input, "direction"), Value::String("down".into()));
    let amount = or_else(&field(&input, "amount"), Value::Number(500.0));

    let is = |name: &str| matches!(&direction, Value::String(s) if s == name);
    // `-amount` is a number; `amount` itself is passed on as it came.
    let delta = |back: &str, forth: &str| -> Result<Value, BrowserError> {
        Ok(if is(back) {
            Value::Number(-js_number(&amount)?)
        } else if is(forth) {
            amount.clone()
        } else {
            Value::Number(0.0)
        })
    };
    let mut arg = Object::new();
    arg.insert("x", delta("left", "right")?);
    arg.insert("y", delta("up", "down")?);

    session
        .page
        .evaluate(Script::ScrollBy, Value::Object(arg))
        .await?;
    Ok(done(
        concat(&[
            &units("Scrolled "),
            js_text(&direction)?.units(),
            &units(" by "),
            js_text(&amount)?.units(),
            &units("px"),
        ]),
        None,
    ))
}

fn fs_error(error: &std::io::Error, at: &str) -> BrowserError {
    thrown(FsError::new(error, at).message)
}

/// `mkdir(directory, { recursive: true })`.
fn make_directory(directory: &str) -> Task<Result<(), BrowserError>> {
    let task = Task::pending();
    task.settle(
        make_dirs(std::path::Path::new(directory))
            .map_err(|e| fs_error(&e, &format!("mkdir '{directory}'"))),
    );
    task
}

pub(super) async fn handle_screenshot(
    inner: Rc<Inner>,
    input: Rc<Object>,
    id: String,
    context: Rc<ToolContext>,
) -> Outcome {
    let session = require_session(&inner, &id)?;
    let full_page = or_else(&field(&input, "fullPage"), Value::Bool(false));

    let buffer = session.page.screenshot(&full_page).await?;
    let size_mb = buffer.len() as f64 / MB_IN_BYTES;

    if size_mb > inner.config.max_screenshot_size_mb {
        let size = to_fixed(size_mb, 2).map_err(|e| thrown(e.to_string()))?;
        return Ok(failed(format!("Screenshot size ({size}MB) exceeds limit")));
    }

    let name = format!(".screenshot-{}.png", date_now());
    let screenshot_path = path::join(&[&context.working_directory, &name]);
    make_directory(&path::dirname(&screenshot_path)).await?;
    std::future::ready(std::fs::write(&screenshot_path, &buffer))
        .await
        .map_err(|e| fs_error(&e, &format!("open '{screenshot_path}'")))?;

    let mut metadata = Object::new();
    metadata.insert("path", Value::String(screenshot_path.as_str().into()));
    metadata.insert("size", Value::Number(buffer.len() as f64));
    Ok(done(
        format!(
            "Screenshot saved to: {screenshot_path} ({} bytes)",
            buffer.len()
        )
        .into(),
        Some(metadata),
    ))
}

/// Defense-in-depth script validation; NOT a security boundary.
pub(super) fn validate_script(script: &str) -> Result<Option<String>, BrowserError> {
    let regex =
        |source: &str, flags: &str| Regex::new(source, flags).map_err(|e| thrown(e.to_string()));
    let strip = |text: String, source: &str, flags: &str, with: &str| {
        regex(source, flags)?
            .replace(&text, with)
            .map_err(|e| thrown(e.to_string()))
    };
    let stripped = strip(script.to_owned(), r"\/\/.*$", "gm", "")?;
    let stripped = strip(stripped, r"\/\*[\s\S]*?\*\/", "g", "")?;
    let stripped = strip(stripped, r#"(["'`])(?:(?!\1|\\).|\\.)*\1"#, "g", "\"\"")?;

    let dangerous: [(&str, &str); 23] = [
        (r"\beval\s*\(", "eval()"),
        (r"\bnew\s+Function\s*\(", "new Function()"),
        (r"\bimport\s*\(", "dynamic import()"),
        (r"\bfetch\s*\(", "fetch()"),
        (r"\bXMLHttpRequest\b", "XMLHttpRequest"),
        (r"\bWebSocket\b", "WebSocket"),
        (r"\bdocument\.cookie\b", "document.cookie"),
        (r"\bdocument\.write\b", "document.write"),
        (r"\.innerHTML\s*=", "innerHTML assignment"),
        (r"\.outerHTML\s*=", "outerHTML assignment"),
        (r"\bwindow\.open\s*\(", "window.open()"),
        (r"\blocation\s*[.=]", "location manipulation"),
        (r"\bnavigator\.sendBeacon\s*\(", "navigator.sendBeacon()"),
        (r"\bpostMessage\s*\(", "postMessage()"),
        (r"__proto__", "__proto__ access"),
        (r"\bconstructor\s*\[", "constructor bracket access"),
        // Bracket-notation property access with string literals.
        (
            r#"\[['"`].*['"`]\]"#,
            "computed property access with string literal",
        ),
        // Alternative global references that bypass `window.` checks.
        (r"\bglobalThis\b", "globalThis access"),
        (r"\bself\b", "self access"),
        (r"\btop\b", "top frame access"),
        (r"\bparent\b", "parent frame access"),
        (r"\bframes\b", "frames access"),
        (
            r"\{[^}]*\}\s*=\s*(document|window)",
            "destructuring from document/window",
        ),
    ];

    for (pattern, label) in dangerous {
        if regex(pattern, "i")?
            .test(&stripped)
            .map_err(|e| thrown(e.to_string()))?
        {
            return Ok(Some(format!("Script contains blocked pattern: {label}")));
        }
    }
    Ok(None)
}

/// A script with no statement keywords or punctuation is evaluated as an expression.
pub(super) fn looks_like_expression(script: &str) -> Result<bool, BrowserError> {
    let trimmed = sb_js::trim(script);
    if trimmed.is_empty() {
        return Ok(false);
    }
    let test = |source: &str| {
        Regex::new(source, "")
            .and_then(|mut re| re.test(trimmed))
            .map_err(|e| thrown(e.to_string()))
    };
    Ok(!test("[;{}]")?
        && !test(r"\b(return|const|let|var|if|for|while|switch|try|throw|function|class)\b")?)
}

pub(super) async fn handle_evaluate(inner: Rc<Inner>, input: Rc<Object>, id: String) -> Outcome {
    let session = require_session(&inner, &id)?;
    let script = field(&input, "script");
    if !truthy(&script) {
        return Ok(failed("Script is required for evaluate action"));
    }
    let Value::String(code) = &script else {
        return Err(thrown("script.replace is not a function"));
    };
    // No pattern tells a lone surrogate from U+FFFD.
    let text = code.to_string_lossy();
    if let Some(refusal) = validate_script(&text)? {
        return Ok(failed(refusal));
    }

    let timeout = js_number(&or_else(
        &field(&input, "timeout"),
        Value::Number(SCRIPT_EVAL_TIMEOUT_MS),
    ))?;

    // The evaluation is not cancelled when the timer fires.
    let timed_out: Task<Result<JsValue, sb_contracts::AppError>> = Task::pending();
    let timer = {
        let timed_out = timed_out.clone();
        set_timeout(timeout, move || {
            timed_out.settle(Err(sb_contracts::AppError::new(
                "Script evaluation timed out",
            )));
        })
    };
    let mut arg = Object::new();
    arg.insert("source", script.clone());
    arg.insert("asExpression", Value::Bool(looks_like_expression(&text)?));
    let evaluation = session
        .page
        .evaluate(Script::UserScript, Value::Object(arg));
    let won = race(vec![evaluation, timed_out]).await.value;
    timer.clear();
    let result = match won {
        Ok(result) => result,
        Err(error) if error.message.contains("timed out") => {
            return Ok(failed("Script evaluation timed out"));
        }
        Err(error) => return Err(error.into()),
    };
    let text = result.result_text()?;

    let mut metadata = Object::new();
    metadata.insert("result", result.to_json().unwrap_or(Value::Undefined));
    Ok(done(
        concat(&[
            &units("Script executed successfully.\nResult:\n"),
            text.units(),
        ]),
        Some(metadata),
    ))
}

pub(super) async fn handle_wait(inner: Rc<Inner>, input: Rc<Object>, id: String) -> Outcome {
    let session = require_session(&inner, &id)?;
    let timeout = or_else(&field(&input, "timeout"), Value::Number(1000.0));

    let wait_for = field(&input, "waitFor");
    if truthy(&wait_for) {
        session.page.wait_for_selector(&wait_for, &timeout).await?;
        let waited = js_text(&wait_for)?;
        return Ok(done(
            concat(&[&units("Waited for selector: "), waited.units()]),
            None,
        ));
    }

    let amount = field(&input, "amount");
    let amount = if nullish(&amount) { timeout } else { amount };
    session.page.wait_for_timeout(&amount).await?;
    Ok(done(
        concat(&[
            &units("Waited for "),
            js_text(&amount)?.units(),
            &units("ms"),
        ]),
        None,
    ))
}

pub(super) async fn handle_get_content(inner: Rc<Inner>, id: String) -> Outcome {
    let session = require_session(&inner, &id)?;
    let content = session.page.content().await?;
    let text = session
        .page
        .evaluate(Script::InnerText, Value::Undefined)
        .await?;
    let JsValue::String(text) = text else {
        return Err(thrown("page.evaluate: document.body.innerText is not text"));
    };
    let length = text.len();
    let truncated = length > MAX_CONTENT_LENGTH;
    let shown = if truncated {
        concat(&[
            text.units().get(..MAX_CONTENT_LENGTH).unwrap_or_default(),
            &units("..."),
        ])
    } else {
        text
    };

    let mut metadata = Object::new();
    metadata.insert("textLength", Value::Number(length as f64));
    metadata.insert("htmlLength", Value::Number(content.len() as f64));
    metadata.insert("truncated", Value::Bool(truncated));
    Ok(done(
        concat(&[&units("Page content:\n"), shown.units()]),
        Some(metadata),
    ))
}

pub(super) async fn handle_download(
    inner: Rc<Inner>,
    input: Rc<Object>,
    id: String,
    context: Rc<ToolContext>,
) -> Outcome {
    let url = field(&input, "url");
    if !truthy(&url) {
        return Ok(failed("URL is required for download action"));
    }
    let download_path = field(&input, "downloadPath");
    if !truthy(&download_path) {
        return Ok(failed("Download path is required"));
    }

    let validation = validate_url_with_config(&js_str(&url)?, &inner.config)
        .map_err(|e| thrown(e.to_string()))?;
    if !validation.valid {
        return Ok(failed(format!(
            "URL validation failed: {}",
            validation.reason.unwrap_or_default()
        )));
    }

    let target_check = start(check_resolved_target(inner.clone(), url.clone())).await?;
    if let Some(refusal) = target_check {
        return Ok(refusal);
    }

    // The containment follows links: the deepest existing ancestor is realpath'd, sensitive
    // files are refused, and the write checks the parent again.
    let root = context.working_directory.clone();
    let requested = match &download_path {
        Value::String(requested) => requested,
        Value::Array(items) if items.contains(&Value::String("\0".into())) => {
            return Ok(failed(
                "Download path refused: Path contains invalid characters",
            ));
        }
        Value::Array(_) => {
            return Err(thrown(
                "The \"path\" argument must be of type string. Received an instance of Array",
            ));
        }
        _ => return Err(thrown("relativePath.includes is not a function")),
    };
    let requested = requested.to_string_lossy();
    let options = ValidatePathOptions {
        allow_missing_parents: true,
        ..ValidatePathOptions::default()
    };
    let check = {
        let (root, requested) = (root.clone(), requested.clone());
        start(async move {
            validate_path(&root, &requested, options)
                .await
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(thrown)?
    };
    if !check.valid {
        return Ok(failed(format!(
            "Download path refused: {}",
            check.error.as_deref().unwrap_or("invalid path")
        )));
    }
    let session = require_session(&inner, &id)?;
    let full_path = check.full_path;
    let into_directory = requested.ends_with('/') || requested.ends_with('\\');

    let url = js_str(&url)?;
    let through_browser = start(download_via_browser(
        inner.clone(),
        session,
        url.clone(),
        full_path.clone(),
        root.clone(),
        into_directory,
    ))
    .await;
    match through_browser {
        Ok(result) => Ok(result),
        Err(_) => {
            make_directory(&path::dirname(&full_path)).await?;
            start(fallback_download(inner, url, full_path, root)).await
        }
    }
}

async fn is_directory(file: String) -> bool {
    std::future::ready(std::fs::metadata(file).is_ok_and(|m| m.is_dir())).await
}

/// Writes every chunk `next` gives to the handle: `pipeline(body, handle.createWriteStream())`.
async fn pipeline(
    handle: Rc<std::fs::File>,
    mut next: impl AsyncFnMut() -> Result<Option<Vec<u8>>, BrowserError>,
) -> Result<(), BrowserError> {
    while let Some(chunk) = next().await? {
        (&*handle)
            .write_all(&chunk)
            .map_err(|e| fs_error(&e, "write"))?;
    }
    Ok(())
}

fn size_of(file: &str) -> Result<u64, BrowserError> {
    std::fs::metadata(file)
        .map(|m| m.len())
        .map_err(|e| fs_error(&e, &format!("stat '{file}'")))
}

fn downloaded(file: &str, size: u64, filename: Option<&str>) -> ToolExecutionResult {
    let mut metadata = Object::new();
    metadata.insert("path", Value::String(file.into()));
    metadata.insert("size", Value::Number(size as f64));
    if let Some(filename) = filename {
        metadata.insert("filename", Value::String(filename.into()));
    }
    done(
        format!("Downloaded to: {file} ({size} bytes)").into(),
        Some(metadata),
    )
}

/// `Promise.all([waiting, clicking])`, of which only the download is looked at.
async fn started(
    waiting: Reply<Rc<dyn Download>>,
    clicking: Reply<JsValue>,
) -> Result<Rc<dyn Download>, sb_contracts::AppError> {
    let both: Reply<Rc<dyn Download>> = Task::pending();
    let left = Rc::new(Cell::new(2));
    let download = waiting.clone();
    // One of the two has settled.
    let settled = {
        let both = both.clone();
        move |outcome: Result<(), sb_contracts::AppError>| {
            left.set(left.get() - 1);
            let outcome = match outcome {
                Ok(()) if left.get() == 0 => download.peek(),
                Ok(()) => None,
                Err(error) => Some(Err(error)),
            };
            if let Some(outcome) = outcome.filter(|_| !both.is_settled()) {
                both.settle(outcome);
            }
        }
    };
    let clicked = settled.clone();
    start(async move { settled(waiting.await.map(|_| ())) });
    start(async move { clicked(clicking.await.map(|_| ())) });
    both.await
}

async fn download_via_browser(
    inner: Rc<Inner>,
    session: Rc<SessionState>,
    url: String,
    target_path: String,
    root: String,
    into_directory: bool,
) -> Outcome {
    let page = session.context.new_page().await?;
    let outcome = async {
        let waiting = page.wait_for_download();
        let clicking = page.evaluate(
            Script::ClickDownloadAnchor,
            Value::String(url.as_str().into()),
        );
        let download = started(waiting, clicking).await?;

        // The site names the file: only its last component, never a path.
        let suggested = download.suggested_filename();
        let named = suggested.rsplit(['/', '\\']).next().unwrap_or_default();
        let filename = if !named.is_empty() && named != "." && named != ".." {
            named.to_owned()
        } else {
            "download".to_owned()
        };
        let mut final_path = target_path.clone();
        if into_directory || start(is_directory(target_path.clone())).await {
            let options = ValidatePathOptions {
                allow_missing_parents: true,
                ..ValidatePathOptions::default()
            };
            let (root, joined) = (root.clone(), path::join(&[&target_path, &filename]));
            let check = start(async move {
                validate_path(&root, &joined, options)
                    .await
                    .map_err(|e| e.to_string())
            })
            .await
            .map_err(thrown)?;
            if !check.valid {
                return Ok(failed(format!(
                    "Download path refused: {}",
                    check.error.as_deref().unwrap_or("invalid path")
                )));
            }
            final_path = check.full_path;
        }

        let body = download.create_read_stream().await?;
        make_directory(&path::dirname(&final_path)).await?;
        let handle = start(open_file_inside_root(
            root.clone(),
            final_path.clone(),
            false,
        ))
        .await
        .map_err(|e| thrown(e.to_string()))?;
        start(pipeline(handle, async move || Ok(body.read().await?))).await?;

        let size = std::future::ready(size_of(&final_path)).await?;
        let size_mb = size as f64 / MB_IN_BYTES;

        if size_mb > inner.config.max_download_size_mb {
            std::future::ready(std::fs::remove_file(&final_path))
                .await
                .map_err(|e| fs_error(&e, &format!("unlink '{final_path}'")))?;
            let size = to_fixed(size_mb, 2).map_err(|e| thrown(e.to_string()))?;
            return Ok(failed(format!("Download size ({size}MB) exceeds limit")));
        }

        Ok(downloaded(&final_path, size, Some(&filename)))
    }
    .await;
    caught(page.close()).await;
    outcome
}

/// The download over the same pinned, hop-by-hop transport as `web_fetch_url`: every hop is
/// checked against the block patterns and the resolved-target policy.
pub(super) async fn fallback_download(
    inner: Rc<Inner>,
    url: String,
    target_path: String,
    root: String,
) -> Outcome {
    let controller = AbortController::new();
    let abort = controller.clone();
    let timer = set_timeout(inner.config.max_navigation_time_ms, move || {
        abort.abort(AbortReason::Aborted);
    });
    timer.unref();
    let mut dispose = None;
    let outcome: Outcome = async {
        let mut headers = Object::new();
        headers.insert(
            "User-Agent",
            Value::String("Mozilla/5.0 (compatible; StradaBot/1.0)".into()),
        );
        let config = inner.clone();
        let fetched = start(fetch_with_policy(
            inner.deps.transport.clone(),
            url,
            FetchWithPolicyOptions {
                signal: Some(controller.signal().clone()),
                headers: Some(headers),
                resolver: inner.deps.resolver.clone(),
                on_hop: Some(Rc::new(move |hop_url| {
                    let validation = validate_url_with_config(hop_url, &config.config)
                        .map_err(|e| sb_contracts::AppError::new(e.to_string()))?;
                    if validation.valid {
                        Ok(())
                    } else {
                        Err(sb_contracts::AppError::new(format!(
                            "URL validation failed: {}",
                            validation.reason.unwrap_or_default()
                        )))
                    }
                })),
                ..FetchWithPolicyOptions::default()
            },
        ))
        .await
        .map_err(|error| match error {
            FetchError::Forbidden(error) => BrowserError::Forbidden(error),
            FetchError::Thrown(error) => BrowserError::Thrown(error),
        })?;
        dispose = Some(fetched.dispose.clone());
        let response = fetched.response;

        if (300.0..400.0).contains(&response.status) {
            start(discard_body(response.body.clone())).await;
            return Ok(failed("Download failed: redirect without a Location"));
        }
        if !(200.0..300.0).contains(&response.status) {
            start(discard_body(response.body.clone())).await;
            return Ok(failed(format!(
                "Download failed: HTTP {}",
                sb_js::number::number_to_string(response.status)
            )));
        }

        let content_length = response.headers.get("content-length");
        if let Some(content_length) = content_length.filter(|l| !l.is_empty()) {
            let size_mb = parse_int(&content_length, 10) / MB_IN_BYTES;
            if size_mb > inner.config.max_download_size_mb {
                start(discard_body(response.body.clone())).await;
                let size = to_fixed(size_mb, 2).map_err(|e| thrown(e.to_string()))?;
                return Ok(failed(format!("Download size ({size}MB) exceeds limit")));
            }
        }

        let Some(body) = net_response(&response).and_then(|r| r.body.clone()) else {
            return Ok(failed("Download failed: No response body"));
        };

        let handle = start(open_file_inside_root(root, target_path.clone(), false))
            .await
            .map_err(|e| thrown(e.to_string()))?;
        start(pipeline(handle, async move || {
            body.read()
                .await
                .map_err(|e| BrowserError::Thrown(e.into()))
        }))
        .await?;
        let size = std::future::ready(size_of(&target_path)).await?;

        Ok(downloaded(&target_path, size, None))
    }
    .await;
    let outcome = match outcome {
        Ok(result) => Ok(result),
        Err(BrowserError::Forbidden(error)) => Ok(failed(format!("Download blocked: {error}"))),
        Err(error) => {
            let message = error.to_string();
            Ok(failed(if message.contains("Too many redirects") {
                "Download failed: too many redirects".to_owned()
            } else if message.starts_with("URL validation failed") {
                format!("Download blocked ({message})")
            } else {
                format!("Download failed: {message}")
            }))
        }
    };
    timer.clear();
    if let Some(dispose) = dispose {
        start(dispose.dispose()).await;
    }
    outcome
}
