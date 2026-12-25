//! `BrowserAutomationTool.navigate` and `.click` of `browser-automation.test.ts`: credentials
//! bound to their origin, and the recovery of a refused redirect, on a session put into the tool.

mod support;

use std::cell::Cell;
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::Value;
use support::browser::*;
use support::*;

struct Session {
    rig: Rig,
    page: Rc<Tab>,
    session: Rc<InjectedSession>,
    context: ToolContext,
}

impl Session {
    /// A session for `working` whose page is at `url`, put into the tool.
    fn new(working: &str, url: &str) -> Self {
        let page = Tab::at(url);
        let rig = rig(page.clone());
        let browser = FakeBrowser::around(page.clone());
        let session = Rc::new(rig.tool.inject_session(
            working,
            browser.clone(),
            browser.context.clone(),
            page.clone(),
        ));
        Self {
            rig,
            page,
            session,
            context: context("/tmp/test", working),
        }
    }

    fn navigating() -> Self {
        Self::new("/tmp/test-nav", "about:blank")
    }

    fn clicking() -> Self {
        Self::new("/tmp/test-click", "https://trusted.example/start")
    }

    /// `goto` runs `goto` first.
    fn on_goto(&self, goto: impl Fn(&InjectedSession, &str) -> Result<(), AppError> + 'static) {
        let session = self.session.clone();
        *self.page.on_goto.borrow_mut() = Some(Rc::new(move |url| goto(&session, url)));
    }

    fn on_click(&self, click: impl Fn(&InjectedSession) + 'static) {
        let session = self.session.clone();
        *self.page.on_click.borrow_mut() = Some(Rc::new(move |_| {
            click(&session);
            Ok(())
        }));
    }

    async fn run(
        &self,
        input: &str,
    ) -> sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult {
        execute(&self.rig.tool, input, &self.context).await
    }

    async fn dispose(&self) {
        self.rig.tool.dispose().await.expect("disposed");
    }
}

fn blocked_by_client() -> Result<(), AppError> {
    Err(AppError::new("page.goto: net::ERR_BLOCKED_BY_CLIENT"))
}

// ── navigate, Codex round 8 #21/#22 ──

const WITH_HEADERS: &str = r#"{"action":"navigate","url":"https://trusted.example/app","headers":{"Authorization":"Bearer t"}}"#;
const START: &str = r#"{"action":"navigate","url":"https://trusted.example/start"}"#;

#[test]
fn r8_21_never_installs_credentials_page_wide_and_remembers_their_origin() {
    on_rt(async {
        let at = Session::navigating();

        let first = at.run(WITH_HEADERS).await;
        assert!(!is_error(&first), "{}", text(&first));
        assert_eq!(
            at.session.credentials(),
            Some(credentials(
                "https://trusted.example",
                "Authorization",
                "Bearer t"
            ))
        );

        let second = at
            .run(r#"{"action":"navigate","url":"https://other.example/landing"}"#)
            .await;
        assert!(!is_error(&second), "{}", text(&second));

        for applied in at.page.header_calls.borrow().iter() {
            assert!(applied.is_empty(), "{applied:?}");
        }
        assert_eq!(
            credential_headers_for_request(
                at.session.credentials().as_ref(),
                "https://other.example/landing",
                Some("none")
            ),
            None
        );
        at.dispose().await;
    });
}

#[test]
fn r8_21_the_origins_credentials_still_reach_a_same_origin_navigation() {
    on_rt(async {
        let at = Session::navigating();
        at.run(WITH_HEADERS).await;
        at.run(r#"{"action":"navigate","url":"https://trusted.example/other"}"#)
            .await;
        let headers = credential_headers_for_request(
            at.session.credentials().as_ref(),
            "https://trusted.example/other",
            Some("none"),
        );
        assert_eq!(
            headers,
            Some(credentials("", "Authorization", "Bearer t").headers)
        );
        at.dispose().await;
    });
}

#[test]
fn r8_22_restarts_the_navigation_at_the_final_url_of_a_same_origin_redirect() {
    on_rt(async {
        let at = Session::navigating();
        at.on_goto(|session, url| {
            if url == "https://trusted.example/start" {
                session.set_same_origin_redirect(url, "https://trusted.example/app/index.html");
                return blocked_by_client();
            }
            Ok(())
        });

        let result = at.run(START).await;

        assert!(!is_error(&result), "{}", text(&result));
        assert_eq!(
            *at.page.goto_calls.borrow(),
            [
                "https://trusted.example/start",
                "https://trusted.example/app/index.html"
            ]
        );
        assert!(text(&result).contains("https://trusted.example/app/index.html"));
        at.dispose().await;
    });
}

#[test]
fn r8_22_a_same_origin_restart_still_runs_the_url_policy() {
    on_rt(async {
        let at = Session::navigating();
        at.on_goto(|session, url| {
            if url == "https://trusted.example/start" {
                session.set_same_origin_redirect(url, "https://trusted.example/admin/dump");
                return blocked_by_client();
            }
            Ok(())
        });

        let result = at.run(START).await;

        assert!(is_error(&result));
        assert!(
            text(&result).contains("blocked pattern"),
            "{}",
            text(&result)
        );
        assert_eq!(at.page.goto_calls.borrow().len(), 1);
        at.dispose().await;
    });
}

#[test]
fn r8_22_a_redirect_that_keeps_redirecting_is_bounded() {
    on_rt(async {
        let at = Session::navigating();
        let hops = Cell::new(0);
        at.on_goto(move |session, url| {
            hops.set(hops.get() + 1);
            session.set_same_origin_redirect(
                url,
                &format!("https://trusted.example/hop{}", hops.get()),
            );
            blocked_by_client()
        });

        let result = at.run(START).await;

        assert!(is_error(&result));
        assert!(at.page.goto_calls.borrow().len() <= 5);
        at.dispose().await;
    });
}

#[test]
fn r8_22_a_cross_origin_redirect_is_reported_and_not_followed() {
    on_rt(async {
        let at = Session::navigating();
        at.on_goto(|session, url| {
            if url == "https://trusted.example/start" {
                session.set_cross_origin_redirect(url, "https://other.example/landing");
                return blocked_by_client();
            }
            Ok(())
        });

        let result = at.run(START).await;

        assert!(is_error(&result));
        assert!(
            text(&result).contains("Navigate to https://other.example/landing explicitly"),
            "{}",
            text(&result)
        );
        assert_eq!(at.page.goto_calls.borrow().len(), 1);
        at.dispose().await;
    });
}

// ── click, Codex round 9 #14 ──

const CLICK_LINK: &str = r#"{"action":"click","selector":"a#go"}"#;

#[test]
fn r9_14_a_clicked_link_whose_same_origin_redirect_was_refused_commits_the_final_document() {
    on_rt(async {
        let at = Session::clicking();
        at.on_click(|session| {
            session.set_same_origin_redirect(
                "https://trusted.example/start",
                "https://trusted.example/app/index.html",
            );
        });

        let result = at.run(CLICK_LINK).await;

        assert!(!is_error(&result), "{}", text(&result));
        assert_eq!(
            *at.page.goto_calls.borrow(),
            ["https://trusted.example/app/index.html"]
        );
        assert!(text(&result).contains("https://trusted.example/app/index.html"));
        let metadata = result.metadata.as_ref().expect("metadata");
        assert_eq!(
            metadata.extra.get("url"),
            Some(&Value::String(
                "https://trusted.example/app/index.html".into()
            ))
        );
        at.dispose().await;
    });
}

#[test]
fn r9_14_a_submitted_forms_same_origin_redirect_is_recovered_the_same_way() {
    on_rt(async {
        let at = Session::clicking();
        at.on_click(|session| {
            session.set_same_origin_redirect(
                "https://trusted.example/submit",
                "https://trusted.example/receipt/once",
            );
        });

        let result = at
            .run(r#"{"action":"click","selector":"button[type=submit]"}"#)
            .await;

        assert!(!is_error(&result), "{}", text(&result));
        let gone = at.page.goto_calls.borrow().clone();
        assert!(gone.contains(&"https://trusted.example/receipt/once".to_owned()));
        at.dispose().await;
    });
}

#[test]
fn r9_14_a_clicked_link_that_left_the_origin_is_reported_not_followed() {
    on_rt(async {
        let at = Session::clicking();
        at.on_click(|session| {
            session.set_cross_origin_redirect(
                "https://trusted.example/start",
                "https://other.example/landing",
            );
        });

        let result = at.run(CLICK_LINK).await;

        assert!(is_error(&result));
        assert!(
            text(&result).contains("Navigate to https://other.example/landing explicitly"),
            "{}",
            text(&result)
        );
        assert!(at.page.goto_calls.borrow().is_empty());
        at.dispose().await;
    });
}

#[test]
fn r9_14_the_recovery_target_still_runs_the_url_policy() {
    on_rt(async {
        let at = Session::clicking();
        at.on_click(|session| {
            session.set_same_origin_redirect(
                "https://trusted.example/start",
                "https://trusted.example/admin/dump",
            );
        });

        let result = at.run(CLICK_LINK).await;

        assert!(is_error(&result));
        assert!(
            text(&result).contains("blocked pattern"),
            "{}",
            text(&result)
        );
        assert!(at.page.goto_calls.borrow().is_empty());
        at.dispose().await;
    });
}

#[test]
fn r9_14_a_click_with_no_refused_redirect_behaves_as_before() {
    on_rt(async {
        let at = Session::clicking();
        let result = at.run(CLICK_LINK).await;
        assert!(!is_error(&result));
        assert_eq!(text(&result), "Clicked element: a#go");
        assert!(at.page.goto_calls.borrow().is_empty());
        at.dispose().await;
    });
}
