//! What the ported tests reach that the original's tests reach through `tool as unknown`: a
//! session put into `sessions`, and `fallbackDownload`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::path;
use sb_rt::{date_now, start};

use super::actions::fallback_download;
use super::credentials::OriginCredentials;
use super::host::{Browser, BrowserContext, Page};
use super::session::{Redirects, SessionState};
use super::tool::{BrowserAutomationTool, failed};

/// A session that was put into the tool.
pub struct InjectedSession(Rc<SessionState>);

impl InjectedSession {
    pub fn set_cross_origin_redirect(&self, url: &str, final_url: &str) {
        let mut map = self.0.cross_origin_redirects.borrow_mut();
        map.insert(url.to_owned(), final_url.to_owned());
    }

    pub fn set_same_origin_redirect(&self, url: &str, final_url: &str) {
        let mut map = self.0.same_origin_redirects.borrow_mut();
        map.insert(url.to_owned(), final_url.to_owned());
    }

    pub fn credentials(&self) -> Option<OriginCredentials> {
        self.0.credentials.borrow().clone()
    }
}

impl BrowserAutomationTool {
    /// `sessions.set(key, ...)`: a session whose policy is taken as installed.
    pub fn inject_session(
        &self,
        key: &str,
        browser: Rc<dyn Browser>,
        context: Rc<dyn BrowserContext>,
        page: Rc<dyn Page>,
    ) -> InjectedSession {
        let session = Rc::new(SessionState {
            browser,
            context,
            page,
            last_used: Cell::new(date_now()),
            cross_origin_redirects: Redirects::default(),
            same_origin_redirects: Redirects::default(),
            credentials: Rc::new(RefCell::new(None)),
            vetted_document: Rc::default(),
        });
        let mut sessions = self.inner.sessions.borrow_mut();
        sessions.insert(key.to_owned(), session.clone());
        InjectedSession(session)
    }

    /// `fallbackDownload(url, targetPath, root = dirname(targetPath))`.
    pub async fn fallback_download(
        &self,
        url: &str,
        target_path: &str,
        root: Option<&str>,
    ) -> ToolExecutionResult {
        let root = root.map_or_else(|| path::dirname(target_path), str::to_owned);
        start(fallback_download(
            self.inner.clone(),
            url.to_owned(),
            target_path.to_owned(),
            root,
        ))
        .await
        .unwrap_or_else(|error| failed(error.to_string()))
    }
}
