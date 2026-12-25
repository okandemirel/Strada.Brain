//! `navigate`, the restarts at the final URL of a redirect, and the recovery of a navigation the
//! page started itself.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::Value;
use sb_rt::start;
use sb_security::security::browser_security::validate_url_with_config;

use super::credentials::{OriginCredentials, origin_of, spread};
use super::error::{BrowserError, CrossOriginRedirectError, SameOriginRedirectError, thrown};
use super::fetch_body::normalize_url;
use super::js_value::{or_else, truthy};
use super::session::{SessionState, check_resolved_target, get_or_create_session, url_text,
    with_session_lock};
use super::tool::{Inner, done, failed, meta, redirected};

/// How many times a navigation restarts at the final URL of a same-origin redirect.
const MAX_SAME_ORIGIN_RESTARTS: u32 = 3;

pub(super) async fn handle_navigate(
    inner: Rc<Inner>,
    input: Rc<sb_js::json::Object>,
    session_id: String,
) -> Result<ToolExecutionResult, BrowserError> {
    let url = super::tool::field(&input, "url");
    if !truthy(&url) {
        return Ok(failed("URL is required for navigate action"));
    }

    let first_check = start(check_navigation_target(inner.clone(), url.clone())).await?;
    if let Some(refusal) = first_check {
        return Ok(refusal);
    }

    let acquired = inner
        .session_manager
        .borrow_mut()
        .acquire_session(&session_id)
        .map_err(|e| thrown(e.to_string()))?;
    if !acquired {
        return Ok(failed(format!(
            "Maximum concurrent browser sessions ({}) reached.",
            sb_js::number::number_to_string(inner.config.max_concurrent_sessions)
        )));
    }

    let viewport = super::tool::field(&input, "viewport");
    let create = get_or_create_session(inner.clone(), session_id.clone(), viewport);
    let session = start(with_session_lock(inner.clone(), session_id.clone(), create)).await?;
    let timeout = or_else(
        &super::tool::field(&input, "timeout"),
        Value::Number(inner.config.max_navigation_time_ms),
    );
    session.cross_origin_redirects.borrow_mut().clear();
    session.same_origin_redirects.borrow_mut().clear();
    // A response kept for an earlier navigation is not an answer to this one.
    *session.vetted_document.borrow_mut() = None;

    // The headers are credentials for THIS target's origin; the network policy adds them to the
    // requests that belong to it.
    let headers = super::tool::field(&input, "headers");
    if truthy(&headers) {
        let headers = spread(&headers);
        if !headers.is_empty() {
            *session.credentials.borrow_mut() = Some(OriginCredentials {
                origin: origin_of(&url_text(&url)?),
                headers,
            });
        }
    }

    start(goto_under_policy(
        inner,
        session,
        session_id,
        url,
        timeout,
        false,
        true,
    ))
    .await
}

/// `goto` under the network policy, restarting at the vetted final URL when the policy refused a
/// same-origin redirect and delivering the response that redirect already fetched.
async fn goto_under_policy(
    inner: Rc<Inner>,
    session: Rc<SessionState>,
    session_id: String,
    initial: Value,
    timeout: Value,
    validate_first: bool,
    release_on_failure: bool,
) -> Result<ToolExecutionResult, BrowserError> {
    let release = || {
        if release_on_failure {
            inner
                .session_manager
                .borrow_mut()
                .release_session(&session_id);
        }
    };
    let mut target = initial.clone();
    for restart in 0..=MAX_SAME_ORIGIN_RESTARTS {
        // A restart target is a URL of its own: it is checked like the one the agent asked for.
        if restart > 0 || validate_first {
            let check = start(check_navigation_target(inner.clone(), target.clone())).await?;
            if let Some(refusal) = check {
                release();
                return Ok(refusal);
            }
        }
        // The page-wide set is never used to carry credentials, and is cleared on every
        // navigation: it is persistent, and applies to every request the page makes.
        session.page.set_extra_http_headers(Vec::new()).await?;

        let attempt = async {
            session.page.goto(&target, "networkidle", &timeout).await?;
            let url = session.page.url();
            let title = session.page.title().await?;
            Ok::<_, BrowserError>((url, title))
        }
        .await;
        let error = match attempt {
            Ok((url, title)) => {
                let mut units: Vec<u16> =
                    format!("Successfully navigated to: {url}\nPage title: ")
                        .encode_utf16()
                        .collect();
                units.extend_from_slice(title.units());
                let metadata = [
                    ("url", Value::String(url.into())),
                    ("title", Value::String(title)),
                ];
                return Ok(done(
                    sb_js::JsString::from_units(units),
                    Some(meta_values(metadata)),
                ));
            }
            Err(error) => error,
        };
        let text = url_text(&target)?;
        let key = normalize_url(&text);
        // The chain left the origin: name the vetted final URL so the agent can go there.
        let cross = session.cross_origin_redirects.borrow().get(&key).cloned();
        if let Some(final_url) = cross.filter(|url| !url.is_empty()) {
            release();
            session.cross_origin_redirects.borrow_mut().clear();
            let message = CrossOriginRedirectError {
                requested_url: text.clone(),
                final_url: final_url.clone(),
            }
            .to_string();
            return Ok(redirected(message, &target, &final_url));
        }
        // The chain stayed on the origin but ended elsewhere: navigate to the final URL.
        let same = session
            .same_origin_redirects
            .borrow()
            .get(&key)
            .cloned()
            .filter(|url| !url.is_empty());
        if let Some(final_url) = &same
            && normalize_url(final_url) != key
            && restart < MAX_SAME_ORIGIN_RESTARTS
        {
            session.same_origin_redirects.borrow_mut().remove(&key);
            let _ = inner.logger.info(
                "Restarting navigation at the final URL of a same-origin redirect",
                Some(meta([
                    ("sessionId", session_id.as_str().into()),
                    ("from", target.clone().into()),
                    ("to", final_url.as_str().into()),
                ])),
            );
            target = Value::String(final_url.as_str().into());
            continue;
        }
        release();
        if let Some(final_url) = same {
            session.same_origin_redirects.borrow_mut().clear();
            let message = SameOriginRedirectError {
                requested_url: text,
                final_url: final_url.clone(),
                document: None,
            }
            .to_string();
            return Ok(redirected(message, &target, &final_url));
        }
        return Err(error);
    }
    // Unreachable: the loop's last iteration either returns or throws.
    release();
    Ok(failed(format!(
        "Navigation to {} did not settle on a final URL.",
        url_text(&initial)?
    )))
}

fn meta_values<const N: usize>(entries: [(&str, Value); N]) -> sb_js::json::Object {
    let mut object = sb_js::json::Object::new();
    for (name, value) in entries {
        object.insert(name, value);
    }
    object
}

/// Recovers a navigation the PAGE started and the policy refused. The refusal lands after
/// `page.click()` resolves, so the page is first given until it is idle to settle. `None` when no
/// refused navigation was recorded.
pub(super) async fn recover_refused_navigation(
    inner: Rc<Inner>,
    session: Rc<SessionState>,
    session_id: String,
    timeout: Value,
) -> Result<Option<ToolExecutionResult>, BrowserError> {
    let _ = session
        .page
        .wait_for_load_state("networkidle", &timeout)
        .await;

    let first = |map: &super::session::Redirects| {
        map.borrow()
            .iter()
            .next()
            .map(|(from, to)| (from.clone(), to.clone()))
    };
    if let Some((from, to)) = first(&session.cross_origin_redirects) {
        session.cross_origin_redirects.borrow_mut().clear();
        let message = CrossOriginRedirectError {
            requested_url: from.clone(),
            final_url: to.clone(),
        }
        .to_string();
        let from = Value::String(from.into());
        return Ok(Some(redirected(message, &from, &to)));
    }
    let Some((from, to)) = first(&session.same_origin_redirects) else {
        return Ok(None);
    };
    session.same_origin_redirects.borrow_mut().remove(&from);
    let _ = inner.logger.info(
        "Committing a page-initiated navigation at the final URL of a same-origin redirect",
        Some(meta([
            ("sessionId", session_id.as_str().into()),
            ("from", from.as_str().into()),
            ("to", to.as_str().into()),
        ])),
    );
    // The final URL is validated like any other target, and the load delivers the response the
    // refused chain already fetched.
    let target = Value::String(to.into());
    start(goto_under_policy(
        inner, session, session_id, target, timeout, true, false,
    ))
    .await
    .map(Some)
}

/// `validateUrlWithConfig` + the resolved-target policy for one navigation target.
async fn check_navigation_target(
    inner: Rc<Inner>,
    url: Value,
) -> Result<Option<ToolExecutionResult>, BrowserError> {
    let validation = validate_url_with_config(&url_text(&url)?, &inner.config)
        .map_err(|e| thrown(e.to_string()))?;
    if !validation.valid {
        return Ok(Some(failed(format!(
            "URL validation failed: {}",
            validation.reason.unwrap_or_default()
        ))));
    }
    start(check_resolved_target(inner, url)).await
}
