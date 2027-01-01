//! The portal's files, the single-page fallback, the redirect of the setup link and the build
//! status.

use super::super::super::node_bytes::byte_len;
use std::fs::File;
use std::io::Read;

use sb_config::common::web_static_dir::resolve_web_static_dir;
use sb_js::path::{SEP, extname, join, named, resolve};
use sb_js::uri::SearchParams;
use sb_js::whatwg_url::parse_url;
use sb_rt::{set_immediate, start};
use sb_values::common::setup_contract::SETUP_QUERY_PARAM;

use super::super::super::r#static::index::INDEX_HTML;
use super::super::super::transport::http::{Request, Response};
use super::super::{WebChannel, log_warn, object, stringify};
use super::{Handled, NO_CACHE_HEADERS, SECURITY_HEADERS, headers, respond};

const SETUP_CACHE_BUST_PARAM: &str = "t";
const CHUNK: usize = 65_536;

const MIME_TYPES: [(&str, &str); 7] = [
    (".html", "text/html; charset=utf-8"),
    (".css", "text/css; charset=utf-8"),
    (".js", "application/javascript; charset=utf-8"),
    (".json", "application/json; charset=utf-8"),
    (".png", "image/png"),
    (".svg", "image/svg+xml"),
    (".ico", "image/x-icon"),
];

pub(in super::super) fn mime_type(extension: &str) -> Option<&'static str> {
    MIME_TYPES
        .iter()
        .find(|(known, _)| *known == extension)
        .map(|(_, mime)| *mime)
}

/// The first candidate that holds a built portal, else the first.
pub(in super::super) fn resolve_static_dir(candidates: &[String]) -> String {
    resolve_web_static_dir(candidates)
}

/// Where a `?strada-setup=1` link is sent: the same path without the setup parameters.
pub fn get_canonical_web_redirect_target(url: &str) -> Option<String> {
    // Anchored under a fixed origin, so that a leading `//` is never read as a host.
    const ORIGIN: &str = "http://127.0.0.1";
    let slash = if url.starts_with('/') { "" } else { "/" };
    let parsed = parse_url(&format!("{ORIGIN}{slash}{url}"), None)?;
    let after = parsed.href.get(byte_len(ORIGIN)..)?;
    let after = after.get(byte_len(&parsed.pathname)..)?;
    let (query, hash) = match after.find('#') {
        Some(at) => after.split_at(at),
        None => (after, ""),
    };
    let mut params = SearchParams::parse(query);
    if params.get(SETUP_QUERY_PARAM) != Some("1") {
        return None;
    }
    params.delete(SETUP_QUERY_PARAM);
    params.delete(SETUP_CACHE_BUST_PARAM);
    let search = params.to_string();
    let path = format!("/{}", parsed.pathname.trim_start_matches('/'));
    let question = if search.is_empty() { "" } else { "?" };
    let hash = if hash == "#" { "" } else { hash };
    Some(format!("{path}{question}{search}{hash}"))
}

/// True when `path` is a regular file.
async fn is_servable_file(path: &str) -> bool {
    // `fs.stat` answers in a later turn of the loop.
    set_immediate().await;
    std::fs::metadata(named(path)).is_ok_and(|meta| meta.is_file())
}

/// `pipeline(createReadStream(...), res)`: a file that fails to read tears the response down.
pub(super) async fn stream_file(res: Response, file: std::io::Result<File>) {
    let Ok(mut file) = file else {
        set_immediate().await;
        res.destroy();
        return;
    };
    let mut buffer = vec![0; CHUNK];
    loop {
        set_immediate().await;
        if res.is_destroyed() {
            return;
        }
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => res.write(&buffer[..read]).await,
            Err(_) => return res.destroy(),
        }
    }
    res.end(b"");
}

impl WebChannel {
    async fn send_static(&self, res: &Response, path: String, content_type: &str) -> Handled {
        let head = headers(&[&SECURITY_HEADERS, &[("Content-Type", content_type)]]);
        res.write_head(200, &head)?;
        // Opening the file takes a turn, and each read another.
        set_immediate().await;
        start(stream_file(res.clone(), File::open(named(&path)))).await;
        Ok(())
    }

    pub(super) async fn serve_static(&self, res: &Response, url: &str) -> Handled {
        const HTML: &str = "text/html; charset=utf-8";
        let segment = url.split('?').next().unwrap_or_default();
        let static_dir = self.0.static_dir.borrow().clone();
        let static_dir = static_dir.as_str();
        let cwd = || {
            std::env::current_dir()
                .map(|dir| dir.to_string_lossy().into_owned())
                .unwrap_or_default()
        };

        if segment != "/" {
            let candidate = resolve(&[&join(&[static_dir, segment])], cwd);
            let root = resolve(&[static_dir], cwd);
            if !candidate.starts_with(&format!("{root}{SEP}")) && candidate != root {
                return respond(res, 403, &headers(&[&SECURITY_HEADERS]), b"Forbidden");
            }
            if start(is_servable_file_owned(candidate.clone())).await {
                let content_type =
                    mime_type(extname(&candidate)).unwrap_or("application/octet-stream");
                return self.send_static(res, candidate, content_type).await;
            }
        }

        // Every other path is a route of the single page.
        let index = join(&[static_dir, "index.html"]);
        if start(is_servable_file_owned(index.clone())).await {
            return self.send_static(res, index, HTML).await;
        }
        // The packaged directory's placeholder is part of the program.
        if self.0.packaged_static_dir.as_deref() == Some(static_dir) {
            let head = headers(&[&SECURITY_HEADERS, &[("Content-Type", HTML)]]);
            res.write_head(200, &head)?;
            set_immediate().await;
            res.write(INDEX_HTML).await;
            res.end(b"");
            return Ok(());
        }
        log_warn(
            "Web channel: portal index.html missing — cannot serve SPA route",
            &[("url", segment.into()), ("staticDir", static_dir.into())],
        );
        respond(res, 404, &headers(&[&SECURITY_HEADERS]), b"Not Found")
    }

    /// `GET /api/campaign`: the measured build status.
    pub(super) async fn serve_build_status(
        &self,
        req: &Request,
        res: &Response,
        url: &str,
    ) -> Handled {
        let head = headers(&[
            &SECURITY_HEADERS,
            &NO_CACHE_HEADERS,
            &[("Content-Type", "application/json")],
        ]);
        let refuse = |status: u16, error: &str| {
            let body = stringify(&super::error_body(error));
            respond(res, status, &head, body.as_bytes())
        };
        if req.method != "GET" {
            return refuse(405, "Method not allowed");
        }
        // Answered before the proxy, so the proxy's rule for reads is applied here.
        if !self.is_allowed_get_proxy_request(req) {
            return refuse(403, "Forbidden");
        }
        let provider = self.0.build_status_provider.borrow().clone();
        let Some(provider) = provider else {
            return refuse(
                503,
                "Build status is not available: no campaign layer is registered on this channel.",
            );
        };
        let query = url.split('?').nth(1).unwrap_or_default();
        let measure = query
            .split('&')
            .any(|part| part == "measure=1" || part == "measure=true");
        // A measurement walks the project tree: one at a time.
        let status = if measure {
            let run = self
                .0
                .measured_build_status
                .run(|| Ok(start(provider(true))));
            match run {
                Ok(task) => task.await,
                Err(error) => Err(error),
            }
        } else {
            start(provider(false)).await
        };
        match status {
            Ok(status) => respond(res, 200, &head, stringify(&status).as_bytes()),
            Err(error) => {
                let message = format!("Build status failed: {}", error.message);
                let body = stringify(&object([("error", message.into())]));
                respond(res, 500, &head, body.as_bytes())
            }
        }
    }
}

async fn is_servable_file_owned(path: String) -> bool {
    is_servable_file(&path).await
}
