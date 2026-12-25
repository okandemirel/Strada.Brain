//! The driver process and `chromium.launch`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use playwright_rs::LaunchOptions;
use playwright_rs::protocol::Playwright;
use playwright_rs::server::connection::{Connection, ConnectionExt};
use playwright_rs::server::playwright_server::PlaywrightServer;
use playwright_rs::server::transport::PipeTransport;
use sb_contracts::AppError;
use sb_rt::start;

use super::objects::BrowserHandle;
use super::protocol::{api_error, with_call_log};
use crate::agents::tools::browser_automation::{Browser, BrowserType, Reply};

struct Running {
    playwright: Playwright,
    /// The driver process, which ends with it.
    _server: PlaywrightServer,
}

/// `chromium`. The driver is started by the first launch and shared by the later ones.
#[derive(Default)]
pub struct PlaywrightChromium {
    running: Rc<RefCell<Option<Rc<Running>>>>,
    /// Another browser executable than the driver's own.
    executable: Option<String>,
    launch_args: Vec<String>,
}

impl PlaywrightChromium {
    pub fn new() -> Self {
        Self::default()
    }

    /// `launch` with `executablePath` and `args`: the recorded differential runs need both.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_executable(executable: Option<String>, launch_args: Vec<String>) -> Self {
        Self {
            running: Rc::default(),
            executable,
            launch_args,
        }
    }
}

/// `Playwright::launch` with the messages of the driver passed through [`with_call_log`].
async fn start_driver() -> playwright_rs::Result<Running> {
    let mut server = PlaywrightServer::launch().await?;
    let missing = |what: &str| playwright_rs::Error::ServerError(format!("no server {what}"));
    let stdin = server
        .process
        .stdin
        .take()
        .ok_or_else(|| missing("stdin"))?;
    let stdout = server
        .process
        .stdout
        .take()
        .ok_or_else(|| missing("stdout"))?;
    let (transport, mut incoming) = PipeTransport::new(stdin, stdout);
    let (sender, receiver) = transport.into_parts();
    let (relay, relayed) = tokio::sync::mpsc::channel(1024);
    start(async move {
        while let Some(message) = incoming.recv().await {
            if relay.send(with_call_log(message)).await.is_err() {
                break;
            }
        }
    });
    let connection = Arc::new(Connection::new(sender, receiver, relayed));
    let running = connection.clone();
    start(async move {
        running.run().await;
    });
    let root = connection.initialize_playwright().await?;
    let playwright = connection.get_typed::<Playwright>(root.guid()).await?;
    Ok(Running {
        playwright,
        _server: server,
    })
}

impl BrowserType for PlaywrightChromium {
    fn launch(&self, headless: bool) -> Reply<Rc<dyn Browser>> {
        let running = self.running.clone();
        let executable = self.executable.clone();
        let args = self.launch_args.clone();
        start(async move {
            let failed = |e| api_error("browserType.launch", e);
            let held = running.borrow().clone();
            let held = match held {
                Some(held) => held,
                None => {
                    let started = Rc::new(start_driver().await.map_err(failed)?);
                    // A concurrent first launch may have stored one.
                    running.borrow_mut().get_or_insert(started).clone()
                }
            };
            // The client's default, which the driver requires.
            let mut options = LaunchOptions::new().headless(headless).timeout(180_000.0);
            if let Some(executable) = executable {
                options = options.executable_path(executable);
            }
            if !args.is_empty() {
                options = options.args(args);
            }
            let browser = held
                .playwright
                .chromium()
                .launch_with_options(options)
                .await
                .map_err(failed)?;
            let browser: Rc<dyn Browser> = Rc::new(BrowserHandle::new(browser, held));
            Ok::<_, AppError>(browser)
        })
    }
}
