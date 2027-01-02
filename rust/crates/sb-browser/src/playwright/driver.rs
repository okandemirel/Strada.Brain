//! The driver process and `chromium.launch`.

use std::cell::RefCell;
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

use playwright_rs::Error;
use playwright_rs::server::driver::get_driver_executable;
use sb_contracts::AppError;
use sb_js::json::{Object, Value, parse};
use sb_rt::{Task, set_immediate, start};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;
use tokio::sync::mpsc::unbounded_channel;

use super::connection::{Connection, prefixed};
use super::objects::BrowserHandle;
use super::protocol::{object, text_at};
use crate::agents::tools::browser_automation::{Browser, BrowserType, Reply};

const LAUNCH_API: &str = "browserType.launch";
/// `DEFAULT_PLAYWRIGHT_LAUNCH_TIMEOUT`.
const LAUNCH_TIMEOUT_MS: f64 = 180_000.0;

/// A driver, and the guid of its `chromium`.
#[derive(Clone)]
struct Driver {
    connection: Rc<Connection>,
    chromium: String,
}

type Starting = Task<Result<Driver, AppError>>;

/// `chromium`. The driver is started by the first launch and shared by the later ones; one that
/// has gone is replaced by the next.
#[derive(Default)]
pub struct PlaywrightChromium {
    driver: Rc<RefCell<Option<Starting>>>,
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
            driver: Rc::default(),
            executable,
            launch_args,
        }
    }

    fn driver(&self) -> Starting {
        let held = self.driver.borrow().clone();
        let usable = held.filter(|starting| match starting.peek() {
            None => true,
            Some(Ok(driver)) => !driver.connection.is_closed(),
            Some(Err(_)) => false,
        });
        usable.unwrap_or_else(|| {
            let starting = start(start_driver());
            self.driver.replace(Some(starting.clone()));
            starting
        })
    }
}

/// One message: its length in four bytes, then its text. `None` at the end.
async fn read_message(from: &mut (impl AsyncRead + Unpin)) -> Option<Value> {
    let mut length = [0; 4];
    from.read_exact(&mut length).await.ok()?;
    let mut text = vec![0; u32::from_le_bytes(length) as usize];
    from.read_exact(&mut text).await.ok()?;
    parse(&String::from_utf8_lossy(&text)).ok()
}

/// Runs the driver's two pipes until it ends or the connection is dropped, which closes its
/// input; a driver whose input is closed closes its browsers and exits.
fn connect(mut process: Child) -> Option<Rc<Connection>> {
    let mut stdin = process.stdin.take()?;
    let mut stdout = process.stdout.take()?;
    let (outgoing, mut messages) = unbounded_channel::<String>();
    let connection = Connection::new(outgoing);
    start(async move {
        while let Some(text) = messages.recv().await {
            let text = text.into_bytes();
            let mut framed = (text.len() as u32).to_le_bytes().to_vec();
            framed.extend_from_slice(&text);
            if stdin.write_all(&framed).await.is_err() || stdin.flush().await.is_err() {
                return;
            }
        }
    });
    let held = Rc::downgrade(&connection);
    start(async move {
        while let Some(message) = read_message(&mut stdout).await {
            // The client is given each message in a turn of its own.
            set_immediate().await;
            let Some(connection) = held.upgrade() else {
                break;
            };
            connection.receive(&message);
        }
        if let Some(connection) = held.upgrade() {
            connection.close();
        }
        let _ = process.wait().await;
    });
    Some(connection)
}

/// `PlaywrightServer::launch`, with the environment the original's Playwright has in its own
/// process: the driver finds the browser by it and hands it to the browser.
async fn spawn_driver() -> Result<Child, String> {
    let (node, cli) = get_driver_executable().map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new(node);
    sb_log::runtime_paths::apply_env(&mut command);
    sb_log::runtime_paths::apply_startup_node_env(&mut command);
    command
        .arg(cli)
        .arg("run-driver")
        .env("PW_LANG_NAME", "rust")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A Ctrl-C goes to the terminal's process group. The driver ends when its input closes.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let launch_failed = |message: String| Error::LaunchFailed(message).to_string();
    let mut child = tokio::process::Command::from(command)
        .spawn()
        .map_err(|e| launch_failed(format!("Failed to spawn process: {e}")))?;
    if let Some(mut stderr) = child.stderr.take() {
        start(async move {
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        });
    }
    // A driver that cannot run ends at once.
    tokio::time::sleep(Duration::from_millis(100)).await;
    match child.try_wait() {
        Ok(None) => Ok(child),
        Ok(Some(status)) => Err(launch_failed(format!(
            "Server process exited immediately with status: {status}"
        ))),
        Err(e) => Err(launch_failed(format!(
            "Failed to check process status: {e}"
        ))),
    }
}

async fn start_driver() -> Result<Driver, AppError> {
    let failed = |message: &str| AppError::new(prefixed(LAUNCH_API, message));
    let process = spawn_driver().await.map_err(|e| failed(&e))?;
    let connection = connect(process).ok_or_else(|| failed("no pipes to the driver"))?;
    let params = object([
        ("sdkLanguage", "javascript".into()),
        ("supportsLoneSurrogates", true.into()),
    ]);
    let answer = connection
        .send("", LAUNCH_API, "initialize", params, Value::Undefined)
        .await?;
    let chromium = connection
        .channel(&answer, "playwright")
        .and_then(|playwright| text_at(playwright.initializer.get("chromium")?, "guid"))
        .ok_or_else(|| failed("the driver has no chromium"))?;
    Ok(Driver {
        connection,
        chromium,
    })
}

impl BrowserType for PlaywrightChromium {
    fn launch(&self, headless: bool) -> Reply<Rc<dyn Browser>> {
        let starting = self.driver();
        let mut params: Object = object([
            ("headless", headless.into()),
            ("ignoreAllDefaultArgs", false.into()),
        ]);
        if let Some(executable) = &self.executable {
            params.insert("executablePath", executable.as_str());
        }
        if !self.launch_args.is_empty() {
            let args = self.launch_args.iter().map(String::as_str);
            params.insert("args", args.collect::<Vec<_>>());
        }
        start(async move {
            let Driver {
                connection,
                chromium,
            } = starting.await?;
            let limit = LAUNCH_TIMEOUT_MS.into();
            let answer = connection
                .send(&chromium, LAUNCH_API, "launch", params, limit)
                .await?;
            let browser: Rc<dyn Browser> = Rc::new(BrowserHandle::launched(&connection, &answer)?);
            Ok(browser)
        })
    }
}
