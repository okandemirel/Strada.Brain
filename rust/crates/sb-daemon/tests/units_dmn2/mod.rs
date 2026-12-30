//! What the ported reporting and guardian tests share: a runtime on a virtual clock, the
//! process's logger read back from its file, and a daemon.db of the test's own.

#![allow(clippy::unwrap_used, dead_code)]

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock, PoisonError};

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_js::JsString;
use sb_js::json::{Value, parse};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;

/// The process has one logger, so the tests of a binary take turns.
static TURN: Mutex<()> = Mutex::new(());

fn log_file() -> &'static str {
    static FILE: OnceLock<(TempDir, String)> = OnceLock::new();
    let (_dir, file) = FILE.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        let file = dir.join("daemon.log");
        sb_log::logger::create_logger_with_console("debug", &file, Box::new(std::io::sink()))
            .unwrap();
        (dir, file)
    });
    file
}

/// The lines this test has logged.
#[derive(Clone)]
pub struct Log {
    from: usize,
}

impl Log {
    pub fn lines(&self) -> Vec<Value> {
        let all = std::fs::read_to_string(log_file()).unwrap_or_default();
        all.split_at(self.from)
            .1
            .lines()
            .map(|line| parse(line).unwrap())
            .collect()
    }

    /// The lines of one level.
    pub fn at(&self, level: &str) -> Vec<Value> {
        let mut lines = self.lines();
        lines.retain(|line| string(line, "level").as_deref() == Some(level));
        lines
    }
}

/// A member of a log line, as text.
pub fn string(line: &Value, key: &str) -> Option<String> {
    line.get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

/// Runs one test on a virtual clock.
pub fn test<F: Future<Output = ()> + 'static>(body: impl FnOnce(Log) -> F + 'static) {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let from = std::fs::metadata(log_file()).map_or(0, |m| m.len());
    let log = Log {
        from: usize::try_from(from).unwrap(),
    };
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        body(log).await;
    })
    .unwrap();
}

/// `new DaemonStorage(join(tmpDir, "daemon.db"))`, initialized; the directory goes with it.
pub fn storage() -> (TempDir, Rc<DaemonStorage>) {
    let dir = TempDir::new().unwrap();
    let storage = Rc::new(DaemonStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        dir.join("daemon.db"),
    ));
    storage.initialize().unwrap();
    (dir, storage)
}

/// `vi.advanceTimersByTimeAsync(ms)`: the timers that fall due have fired.
pub async fn advance(ms: f64) {
    sb_rt::sleep(ms).await;
    sb_rt::set_immediate().await;
}

/// `expect(text).toMatch(/source/flags)`.
pub fn matches(text: &str, source: &str, flags: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    sb_js::jsre::RegExp::from_str(source, flags)
        .unwrap()
        .test(&units)
}

/// What a fake was called with.
pub type Calls<T> = Rc<RefCell<Vec<T>>>;

/// `{ sendText: vi.fn(), sendMarkdown: vi.fn() }`, with the `bindOwner` some cases add.
#[derive(Default)]
pub struct Sender {
    /// `sendMarkdown.mock.calls`: chat id and markdown.
    pub sent: RefCell<Vec<(String, String)>>,
    /// What the next send rejects with (`mockRejectedValueOnce`).
    pub rejects_once: RefCell<Option<&'static str>>,
    /// What every send rejects with (`mockRejectedValue`).
    pub rejects: Option<&'static str>,
    /// What `bindOwner` answers; `None` is a sender without one.
    pub bind: std::cell::Cell<Option<Option<bool>>>,
    /// How many sends came with options: the original's calls have two arguments.
    pub with_options: std::cell::Cell<usize>,
    /// `bindOwner.mock.calls`.
    pub bound: RefCell<Vec<(String, String)>>,
}

impl Sender {
    pub fn sent(&self) -> Vec<(String, String)> {
        self.sent.borrow().clone()
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Sender {
    async fn send_text(&self, _chat_id: &str, _text: &JsString) -> Result<(), AppError> {
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        if options.is_some() {
            self.with_options.set(self.with_options.get() + 1);
        }
        self.sent
            .borrow_mut()
            .push((chat_id.to_owned(), markdown.to_string_lossy()));
        match self.rejects_once.borrow_mut().take().or(self.rejects) {
            Some(why) => Err(AppError::new(why)),
            None => Ok(()),
        }
    }

    fn bind_owner(&self, chat_id: &str, channel_type: &str) -> Option<Option<bool>> {
        let answer = self.bind.get()?;
        self.bound
            .borrow_mut()
            .push((chat_id.to_owned(), channel_type.to_owned()));
        Some(answer)
    }
}
