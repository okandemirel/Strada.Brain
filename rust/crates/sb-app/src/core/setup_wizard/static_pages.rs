//! The web portal, and the hand-off page that replaces it once a configuration is saved.

use hyper::Method;
use sb_config::common::web_static_dir::resolve_web_static_dir;
use sb_js::path;
use sb_js::uri::SearchParams;
use sb_js::whatwg_url::{WhatwgUrl, parse_url};

use super::SetupWizard;
use super::handoff::render_setup_status_html;
use super::server::{Answer, InternalError};

const MIME_TYPES: [(&str, &str); 7] = [
    (".html", "text/html; charset=utf-8"),
    (".css", "text/css; charset=utf-8"),
    (".js", "application/javascript; charset=utf-8"),
    (".json", "application/json; charset=utf-8"),
    (".png", "image/png"),
    (".svg", "image/svg+xml"),
    (".ico", "image/x-icon"),
];

pub fn inject_setup_mode_marker(html: &str) -> String {
    if html.contains("data-strada-setup=\"1\"") {
        return html.to_owned();
    }
    let marked = html.replacen(
        "<div id=\"root\"></div>",
        "<div id=\"root\" data-strada-setup=\"1\"></div>",
        1,
    );
    if marked != html {
        return marked;
    }
    html.replacen(
        "</head>",
        "    <meta name=\"strada-setup\" content=\"1\" data-strada-setup=\"1\" />\n  </head>",
        1,
    )
}

/// `new URL(url, "http://127.0.0.1")`, with its `searchParams`.
pub(super) fn request_url(url: &str) -> Result<(WhatwgUrl, SearchParams), InternalError> {
    let parsed = parse_url(url, Some("http://127.0.0.1")).ok_or(InternalError::Thrown)?;
    let without_hash = parsed.href.split('#').next().unwrap_or_default();
    let query = without_hash.split_once('?').map_or("", |(_, q)| q);
    let params = SearchParams::parse(query);
    Ok((parsed, params))
}

impl SetupWizard {
    /// The packaged portal, then the build mirrors of a source checkout.
    fn static_dir(&self) -> String {
        let module = &self.0.deps.module_dir;
        resolve_web_static_dir(&[
            path::join(&[module, "../channels/web/static/"]),
            path::join(&[module, "../../dist/channels/web/static/"]),
            path::join(&[module, "../../web-portal/dist/"]),
        ])
    }

    pub(super) fn serve_static(&self, url: &str) -> Result<Answer, InternalError> {
        let static_dir = self.static_dir();
        let (parsed, params) = request_url(url)?;
        let segment = parsed.pathname;
        let ext = path::extname(&segment);

        if self.0.status.borrow().state == "failed" && params.get("retry") == Some("1") {
            self.reset_to_collecting();
        }

        if self.handoff_in_progress() && ext.is_empty() {
            return Ok(Answer::content(
                "text/html; charset=utf-8",
                render_setup_status_html(&self.0.status.borrow()).into_bytes(),
            ));
        }

        let cwd = || self.0.deps.deps_host.cwd.clone();
        if let Some((_, content_type)) = MIME_TYPES.iter().find(|(e, _)| *e == ext) {
            let candidate = path::resolve(&[&path::join(&[&static_dir, &segment])], cwd);
            let root = path::resolve(&[&static_dir], cwd);
            let separator = std::path::MAIN_SEPARATOR;
            if !candidate.starts_with(&format!("{root}{separator}")) && candidate != root {
                return Ok(Answer::plain(403, "Forbidden"));
            }
            // What cannot be read falls through to the portal's page.
            if let Ok(data) = std::fs::read(&candidate) {
                return Ok(Answer::content(content_type, data));
            }
        }

        // Every other route is the portal's own.
        let index = path::join(&[&static_dir, "index.html"]);
        Ok(match std::fs::read(index) {
            Ok(data) => {
                let html = inject_setup_mode_marker(&String::from_utf8_lossy(&data));
                Answer::content("text/html; charset=utf-8", html.into_bytes())
            }
            Err(_) => Answer::plain(404, "Not Found"),
        })
    }

    /// The last route: the static files for a `GET`, nothing for another method.
    pub(super) fn fall_back(&self, method: &Method, url: &str) -> Result<Answer, InternalError> {
        if method == Method::GET {
            return self.serve_static(url);
        }
        Ok(Answer::plain(405, "Method Not Allowed"))
    }
}
