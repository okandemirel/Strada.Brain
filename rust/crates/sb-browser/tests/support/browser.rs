//! `chromium`, its browser, context and page, as far as the tool tests drive them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::JsString;
use sb_js::json::Value;

use super::{Dns, FakeContext, FakePage, Net, ready};

/// The hook of `page.goto` and `page.click`, given the URL or the selector.
type Hook = Rc<dyn Fn(&str) -> Result<(), AppError>>;

/// What was called on the fake browser.
#[derive(Default)]
pub struct Seen {
    pub launches: RefCell<Vec<bool>>,
    pub contexts: RefCell<Vec<ContextOptions>>,
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy(),
        other => format!("{other:?}"),
    }
}

fn no_function<T: Clone + 'static>(name: &str) -> Reply<T> {
    ready(Err(AppError::new(format!("{name} is not a function"))))
}

/// A page whose URL follows `goto`; titled `T`.
pub struct Tab {
    url: RefCell<String>,
    pub goto_calls: RefCell<Vec<String>>,
    pub click_calls: RefCell<Vec<String>>,
    /// The headers of every `setExtraHTTPHeaders`.
    pub header_calls: RefCell<Vec<Headers>>,
    pub on_goto: RefCell<Option<Hook>>,
    pub on_click: RefCell<Option<Hook>>,
    frames: FakePage,
}

impl Tab {
    pub fn at(url: &str) -> Rc<Self> {
        Rc::new(Self {
            url: RefCell::new(url.to_owned()),
            goto_calls: RefCell::default(),
            click_calls: RefCell::default(),
            header_calls: RefCell::default(),
            on_goto: RefCell::default(),
            on_click: RefCell::default(),
            frames: FakePage::default(),
        })
    }
}

impl PolicyPage for Tab {
    fn on_frame_navigated(&self, listener: FrameListener) {
        self.frames.on_frame_navigated(listener);
    }
}

impl Page for Tab {
    fn set_extra_http_headers(&self, headers: Headers) -> Reply<()> {
        self.header_calls.borrow_mut().push(headers);
        ready(Ok(()))
    }

    fn goto(&self, url: &Value, _wait_until: &str, _timeout: &Value) -> Reply<()> {
        let url = plain(url);
        self.goto_calls.borrow_mut().push(url.clone());
        let hook = self.on_goto.borrow().clone();
        let outcome = hook.map_or(Ok(()), |hook| hook(&url));
        if outcome.is_ok() {
            *self.url.borrow_mut() = url;
        }
        ready(outcome)
    }

    fn url(&self) -> String {
        self.url.borrow().clone()
    }

    fn title(&self) -> Reply<JsString> {
        ready(Ok("T".into()))
    }

    fn wait_for_load_state(&self, _state: &str, _timeout: &Value) -> Reply<()> {
        ready(Ok(()))
    }

    fn click(&self, selector: &Value) -> Reply<()> {
        let selector = plain(selector);
        self.click_calls.borrow_mut().push(selector.clone());
        let hook = self.on_click.borrow().clone();
        ready(hook.map_or(Ok(()), |hook| hook(&selector)))
    }

    fn type_text(&self, _selector: &Value, _text: &Value) -> Reply<()> {
        no_function("page.type")
    }

    fn fill(&self, _selector: &Value, _value: &Value) -> Reply<()> {
        no_function("page.fill")
    }

    fn select_option(&self, _selector: &Value, _option: &Value) -> Reply<()> {
        no_function("page.selectOption")
    }

    fn evaluate(&self, _script: Script, _arg: Value) -> Reply<JsValue> {
        no_function("page.evaluate")
    }

    fn screenshot(&self, _full_page: &Value) -> Reply<Rc<[u8]>> {
        no_function("page.screenshot")
    }

    fn content(&self) -> Reply<JsString> {
        no_function("page.content")
    }

    fn wait_for_selector(&self, _selector: &Value, _timeout: &Value) -> Reply<()> {
        no_function("page.waitForSelector")
    }

    fn wait_for_timeout(&self, _timeout: &Value) -> Reply<()> {
        no_function("page.waitForTimeout")
    }

    fn wait_for_download(&self) -> Reply<Rc<dyn Download>> {
        no_function("page.waitForEvent")
    }

    fn close(&self) -> Reply<()> {
        ready(Ok(()))
    }
}

/// A context of the fake browser: the policy goes on `policy`, its pages are `page`.
pub struct Context {
    pub policy: Rc<FakeContext>,
    pub page: Rc<Tab>,
}

impl Context {
    pub fn around(page: Rc<Tab>) -> Rc<Self> {
        Rc::new(Self {
            policy: FakeContext::new(),
            page,
        })
    }
}

impl PolicyContext for Context {
    fn route(&self, pattern: &str, handler: RouteHandler) -> Reply<()> {
        self.policy.route(pattern, handler)
    }

    fn cookies(&self, url: &str) -> Reply<Vec<PolicyJarCookie>> {
        self.policy.cookies(url)
    }

    fn add_cookies(&self, cookies: Vec<PolicyCookie>) -> Reply<()> {
        self.policy.add_cookies(cookies)
    }

    fn route_web_socket(&self, pattern: &str, handler: WebSocketHandler) -> Reply<()> {
        self.policy.route_web_socket(pattern, handler)
    }

    fn on_response(&self, listener: ResponseListener) {
        self.policy.on_response(listener);
    }

    fn on_page(&self, listener: PageListener) {
        self.policy.on_page(listener);
    }
}

impl BrowserContext for Context {
    fn new_page(&self) -> Reply<Rc<dyn Page>> {
        let page: Rc<dyn Page> = self.page.clone();
        ready(Ok(page))
    }

    fn close(&self) -> Reply<()> {
        ready(Ok(()))
    }
}

/// A browser that always hands out the one context.
pub struct FakeBrowser {
    pub context: Rc<Context>,
    pub seen: Rc<Seen>,
    pub closed: Cell<u32>,
}

impl FakeBrowser {
    pub fn around(page: Rc<Tab>) -> Rc<Self> {
        Rc::new(Self {
            context: Context::around(page),
            seen: Rc::default(),
            closed: Cell::new(0),
        })
    }
}

impl Browser for FakeBrowser {
    fn new_context(&self, options: ContextOptions) -> Reply<Rc<dyn BrowserContext>> {
        self.seen.contexts.borrow_mut().push(options);
        let context: Rc<dyn BrowserContext> = self.context.clone();
        ready(Ok(context))
    }

    fn close(&self) -> Reply<()> {
        self.closed.set(self.closed.get() + 1);
        ready(Ok(()))
    }
}

/// `chromium`.
pub struct Chromium(pub Rc<FakeBrowser>);

impl BrowserType for Chromium {
    fn launch(&self, headless: bool) -> Reply<Rc<dyn Browser>> {
        self.0.seen.launches.borrow_mut().push(headless);
        let browser: Rc<dyn Browser> = self.0.clone();
        ready(Ok(browser))
    }
}

/// The tool on fakes: what `new BrowserAutomationTool()` is under the original's module mocks.
pub struct Rig {
    pub tool: BrowserAutomationTool,
    pub net: Rc<Net>,
    pub dns: Rc<Dns>,
    pub browser: Rc<FakeBrowser>,
}

pub fn rig(page: Rc<Tab>) -> Rig {
    let net = Net::new();
    let dns = Dns::open();
    let browser = FakeBrowser::around(page);
    let tool = BrowserAutomationTool::new(BrowserToolDeps {
        chromium: Rc::new(Chromium(browser.clone())),
        transport: net.transport(),
        resolver: Some(dns.resolver()),
    })
    .expect("the tool");
    Rig {
        tool,
        net,
        dns,
        browser,
    }
}

/// `tool.execute(input, context)`, the input written as JSON.
pub async fn execute(
    tool: &BrowserAutomationTool,
    input: &str,
    context: &ToolContext,
) -> ToolExecutionResult {
    let parsed = sb_js::json::parse(input).expect("JSON");
    let Value::Object(ref input) = parsed else {
        panic!("an input that is no object: {input}");
    };
    tool.run(input.clone(), context.clone()).await
}

pub fn text(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

pub fn is_error(result: &ToolExecutionResult) -> bool {
    result.is_error == Some(true)
}

/// A context whose project and working directory are as given.
pub fn context(project: &str, working: &str) -> ToolContext {
    ToolContext {
        project_path: project.to_owned(),
        working_directory: working.to_owned(),
        read_only: false,
        ..ToolContext::default()
    }
}
