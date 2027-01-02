//! The process's own terminal: `console`, `process.stdout` and a `readline.Interface` over
//! standard input. When the output is a terminal the interface edits the line itself, as
//! `readline` does (`line_editor`, `tty`); otherwise it takes the lines as they come.

use std::cell::{Cell, RefCell};
#[cfg(unix)]
use std::io::IsTerminal;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use sb_log::patient::Patient;
#[cfg(unix)]
use sb_rt::Task;
use sb_rt::{date_now, set_immediate, start};
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;

#[cfg(unix)]
use super::line_editor::{Action, Editor};
use super::repl::{Readline, ReadlineEvents, Terminal};
#[cfg(unix)]
use super::tty;

fn print(out: &mut impl Write, text: &str) {
    // A closed pipe takes nothing; `console` ignores that too.
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// The terminal of this process. Its interface is that of `node:readline`.
pub struct StdTerminal;

/// Which module's `createInterface` made an interface.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Module {
    Readline,
    /// `node:readline/promises`.
    Promises,
}

struct Interface {
    prompt: RefCell<String>,
    closed: Cell<bool>,
    events: ReadlineEvents,
    /// `terminal: true`, which is what output to a terminal makes the interface.
    #[cfg(unix)]
    editor: Option<RefCell<Editor>>,
    #[cfg(unix)]
    module: Module,
    /// The input is paused until this settles.
    #[cfg(unix)]
    paused: RefCell<Option<Task<()>>>,
    /// Where the next chunk of standard input is asked for; the reading stops when it goes, so
    /// that what is typed later is left to whoever reads next.
    #[cfg(unix)]
    asks: RefCell<Option<UnixStream>>,
}

impl Interface {
    fn shut(&self) {
        if !self.closed.replace(true) {
            #[cfg(unix)]
            {
                self.asks.take();
                if self.editor.is_some() {
                    tty::cooked();
                }
            }
            (self.events.close)();
        }
    }

    /// Lets the next chunk be read.
    fn ask(&self) {
        #[cfg(unix)]
        if let Some(asks) = &mut *self.asks.borrow_mut() {
            // It fails once the reading is over, which the chunks tell.
            let _ = asks.write_all(b".");
        }
    }

    #[cfg(unix)]
    async fn resumed(&self) {
        let paused = self.paused.borrow().clone();
        if let Some(paused) = paused {
            paused.await;
        }
    }

    /// `rl.resume()`.
    #[cfg(unix)]
    fn resume(&self) {
        if let Some(paused) = self.paused.take() {
            paused.settle(());
        }
    }

    /// Ctrl+Z. Once the process is continued the input stays paused, until a prompt resumes it.
    #[cfg(unix)]
    fn suspend(self: &Rc<Self>) {
        let continued = signal(SignalKind::from_raw(libc::SIGCONT));
        tty::cooked();
        tty::stop();
        let (this, Ok(mut continued)) = (self.clone(), continued) else {
            return;
        };
        let _ = start(async move {
            if continued.recv().await.is_none() {
                return;
            }
            if !this.closed.get() {
                this.paused.borrow_mut().get_or_insert_with(Task::pending);
            }
            tty::raw();
            let asking = this.edit(|editor| {
                editor.refresh();
                editor.asking()
            });
            // Nothing else keeps a process that waits for the answer of a promise.
            if this.module == Module::Promises && asking == Some(true) {
                std::process::exit(0);
            }
        });
    }

    /// `'resize'` of the output.
    #[cfg(unix)]
    fn watch_size(self: &Rc<Self>) {
        let Ok(mut changes) = signal(SignalKind::window_change()) else {
            return;
        };
        let (this, mut size) = (self.clone(), tty::size());
        let _ = start(async move {
            while changes.recv().await.is_some() && !this.closed.get() {
                let now = tty::size();
                if now != size {
                    size = now;
                    this.edit(|editor| {
                        editor.columns = now.0;
                        editor.refresh();
                    });
                }
            }
        });
    }

    /// Runs `edit` on the line editor and writes what it drew.
    #[cfg(unix)]
    fn edit<T>(&self, edit: impl FnOnce(&mut Editor) -> T) -> Option<T> {
        let mut editor = self.editor.as_ref()?.borrow_mut();
        let answer = edit(&mut editor);
        let drawn = std::mem::take(&mut editor.out);
        drop(editor);
        print(&mut Patient(std::io::stdout()), &drawn);
        Some(answer)
    }

    #[cfg(unix)]
    fn key(self: &Rc<Self>, c: char, more: bool, now: f64) {
        // The rest of a chunk that closed the interface is nobody's.
        if self.closed.get() {
            return;
        }
        let key = |editor: &mut Editor| {
            editor.more = more;
            editor.feed(c, now)
        };
        match self.edit(key).flatten() {
            Some(Action::Line(line)) => (self.events.line)(line),
            Some(Action::Close) => self.shut(),
            Some(Action::Suspend) => self.suspend(),
            None => {}
        }
    }
}

struct Handle(Rc<Interface>);

impl Readline for Handle {
    fn close(&self) {
        self.0.shut();
    }

    fn prompt(&self) {
        if !self.0.closed.get() {
            #[cfg(unix)]
            {
                self.0.resume();
                if self.0.edit(Editor::show_prompt).is_some() {
                    return;
                }
            }
            print(&mut Patient(std::io::stdout()), &self.0.prompt.borrow());
        }
    }

    fn set_prompt(&self, prompt: &str) {
        prompt.clone_into(&mut self.0.prompt.borrow_mut());
        #[cfg(unix)]
        self.0.edit(|editor| editor.set_prompt(prompt));
    }

    fn question(&self, query: &str) -> bool {
        #[cfg(unix)]
        {
            self.0.resume();
            self.0.edit(|editor| editor.question(query)).is_some()
        }
        #[cfg(not(unix))]
        {
            let _ = query;
            false
        }
    }
}

/// `crlfDelay`: how long after a `\r` a `\n` still belongs to it, in milliseconds.
const CRLF_DELAY: f64 = 100.0;

/// What ends a line, besides `\r\n`.
const ENDS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];

/// The lines of a stream of bytes, ended where `readline` ends them.
#[derive(Default)]
struct Lines {
    /// A character that was cut at the end of a chunk.
    cut: Vec<u8>,
    /// The line that has not ended yet.
    line: String,
    /// When a chunk last ended with a `\r`.
    returned_at: Option<f64>,
}

impl Lines {
    /// The characters of `chunk` and of what was cut before it.
    fn decode(&mut self, chunk: &[u8]) -> String {
        self.cut.extend_from_slice(chunk);
        let mut text = String::new();
        let mut rest = Vec::new();
        let mut parts = self.cut.utf8_chunks().peekable();
        while let Some(part) = parts.next() {
            text.push_str(part.valid());
            let bad = part.invalid();
            let unfinished = std::str::from_utf8(bad).is_err_and(|e| e.error_len().is_none());
            if unfinished && parts.peek().is_none() {
                rest = bad.to_vec();
            } else if !bad.is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
            }
        }
        self.cut = rest;
        text
    }

    /// The lines that `chunk`, read at `now`, ends.
    fn take(&mut self, chunk: &[u8], now: f64) -> Vec<String> {
        let text = self.decode(chunk);
        let mut text = text.as_str();
        if self.returned_at.is_some_and(|at| now - at <= CRLF_DELAY) {
            text = text.strip_prefix('\n').unwrap_or(text);
            self.returned_at = None;
        }
        if text.ends_with('\r') {
            self.returned_at = Some(now);
        }
        let mut lines = Vec::new();
        let mut after_return = false;
        for part in text.split_inclusive(ENDS) {
            // The `\n` of a `\r\n`.
            if !(after_return && part == "\n") {
                self.line.push_str(part.trim_end_matches(ENDS));
                if part.ends_with(ENDS) {
                    lines.push(std::mem::take(&mut self.line));
                }
            }
            after_return = part.ends_with('\r');
        }
        lines
    }
}

/// Reads standard input on a thread of its own, a chunk each time `asked` says so; an empty
/// chunk says it ended.
fn read_stdin(#[cfg(unix)] mut asked: UnixStream) -> mpsc::UnboundedReceiver<Vec<u8>> {
    let (send, receive) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 65536];
        loop {
            #[cfg(unix)]
            if asked.read_exact(&mut [0]).is_err() || !tty::readable(&asked) {
                break;
            }
            let read = loop {
                match std::io::stdin().read(&mut chunk) {
                    Ok(read) => break read,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break 0,
                }
            };
            let bytes = chunk.get(..read).unwrap_or_default().to_vec();
            if send.send(bytes).is_err() || read == 0 {
                break;
            }
        }
    });
    receive
}

/// Hands what `source` reads to the listeners of `reading`, on later turns of the loop only:
/// Node emits nothing while the code that opened the interface still runs, so an input that is
/// already there, or already over, waits for the question to be asked.
fn deliver(
    reading: Rc<Interface>,
    source: impl FnOnce() -> mpsc::UnboundedReceiver<Vec<u8>> + 'static,
) {
    let _ = start(async move {
        let mut input = source();
        set_immediate().await;
        let mut lines = Lines::default();
        loop {
            reading.ask();
            let chunk = input.recv().await.unwrap_or_default();
            #[cfg(unix)]
            reading.resumed().await;
            if reading.closed.get() {
                return;
            }
            if chunk.is_empty() {
                #[cfg(unix)]
                if let Some(line) = reading.edit(|editor| editor.end()).flatten() {
                    (reading.events.line)(line);
                }
                if !lines.line.is_empty() {
                    (reading.events.line)(std::mem::take(&mut lines.line));
                }
                reading.shut();
                return;
            }
            #[cfg(unix)]
            if reading.editor.is_some() {
                let now = date_now();
                let text = lines.decode(&chunk);
                let mut typed = text.chars().peekable();
                while let Some(c) = typed.next() {
                    reading.key(c, typed.peek().is_some(), now);
                }
                set_immediate().await;
                continue;
            }
            // A line that closes the interface does not hold back the rest of its chunk.
            for line in lines.take(&chunk, date_now()) {
                (reading.events.line)(line);
            }
            // The next chunk, or the end, is another turn of the loop.
            set_immediate().await;
        }
    });
}

impl Terminal for StdTerminal {
    fn log(&self, text: &str) {
        print(&mut Patient(std::io::stdout()), &format!("{text}\n"));
    }

    fn error(&self, text: &str) {
        print(&mut Patient(std::io::stderr()), &format!("{text}\n"));
    }

    fn write(&self, text: &str) {
        print(&mut Patient(std::io::stdout()), text);
    }

    fn create_interface(&self, events: ReadlineEvents) -> Rc<dyn Readline> {
        open(events, Module::Readline)
    }
}

/// `createInterface` of `node:readline/promises` over the process's streams.
pub fn create_promises_interface(events: ReadlineEvents) -> Rc<dyn Readline> {
    open(events, Module::Promises)
}

#[cfg(unix)]
fn open(events: ReadlineEvents, module: Module) -> Rc<dyn Readline> {
    let editor = std::io::stdout().is_terminal().then(|| {
        tty::raw();
        let mut editor = Editor::new("> ");
        editor.columns = tty::size().0;
        editor.dumb = sb_log::runtime_paths::env_var_os("TERM").is_some_and(|term| term == "dumb");
        editor.plain = editor.dumb && module == Module::Readline;
        RefCell::new(editor)
    });
    let (asks, asked) = UnixStream::pair().ok().unzip();
    let interface = Rc::new(Interface {
        prompt: RefCell::new("> ".to_owned()),
        closed: Cell::new(false),
        events,
        editor,
        module,
        paused: RefCell::default(),
        asks: RefCell::new(asks),
    });
    if interface.editor.is_some() {
        interface.watch_size();
    }
    deliver(interface.clone(), move || match asked {
        Some(asked) => read_stdin(asked),
        None => mpsc::unbounded_channel().1,
    });
    Rc::new(Handle(interface))
}

#[cfg(not(unix))]
fn open(events: ReadlineEvents, _: Module) -> Rc<dyn Readline> {
    let interface = Rc::new(Interface {
        prompt: RefCell::new("> ".to_owned()),
        closed: Cell::new(false),
        events,
    });
    deliver(interface.clone(), read_stdin);
    Rc::new(Handle(interface))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of chunks read at the times given, then what is left without an end.
    fn read(chunks: &[(f64, &[u8])]) -> (Vec<String>, String) {
        let mut lines = Lines::default();
        let ended = chunks
            .iter()
            .flat_map(|(now, chunk)| lines.take(chunk, *now))
            .collect();
        (ended, lines.line)
    }

    #[test]
    fn input_that_is_there_already_waits_for_the_code_that_opened_the_interface() {
        sb_rt::run(async {
            let seen: Rc<RefCell<Vec<String>>> = Rc::default();
            let (lines, closes) = (seen.clone(), seen.clone());
            let interface = Rc::new(Interface {
                prompt: RefCell::new(String::new()),
                closed: Cell::new(false),
                #[cfg(unix)]
                editor: None,
                #[cfg(unix)]
                module: Module::Readline,
                #[cfg(unix)]
                paused: RefCell::default(),
                #[cfg(unix)]
                asks: RefCell::default(),
                events: ReadlineEvents {
                    line: Box::new(move |line| lines.borrow_mut().push(line)),
                    close: Box::new(move || closes.borrow_mut().push("close".to_owned())),
                },
            });
            let (send, receive) = mpsc::unbounded_channel();
            send.send(b"5\n".to_vec()).unwrap();
            send.send(Vec::new()).unwrap();
            deliver(interface, move || receive);
            assert!(seen.borrow().is_empty());
            while seen.borrow().len() < 2 {
                set_immediate().await;
            }
            assert_eq!(*seen.borrow(), ["5", "close"]);
            Ok::<(), String>(())
        })
        .unwrap()
        .unwrap();
    }

    // What Node's `readline` emits for the same chunks over a pipe.
    #[test]
    fn a_return_ends_a_line_at_once_and_takes_a_newline_that_follows_soon() {
        let mut lines = Lines::default();
        assert_eq!(lines.take(b"a\r", 0.0), ["a"]);
        assert_eq!(lines.take(b"\nb\r\nc\r", 100.0), ["b", "c"]);
        assert_eq!(lines.take(b"\nd\n", 201.0), ["", "d"]);
        assert_eq!(lines.take(b"e\r", 300.0), ["e"]);
        assert_eq!(lines.take(b"\r\nk\n", 350.0), ["", "k"]);
    }

    #[test]
    fn every_line_end_of_readline_ends_a_line() {
        let (ended, left) = read(&[(0.0, "e\rf\u{2028}g\u{2029}\n\r\rz".as_bytes())]);
        assert_eq!(ended, ["e", "f", "g", "", "", ""]);
        assert_eq!(left, "z");
    }

    #[test]
    fn a_character_cut_between_chunks_is_whole_and_one_cut_by_the_end_is_dropped() {
        let (ended, left) = read(&[(0.0, b"q\xff\xe2\x82"), (200.0, b"\xacw\nz\xe2\x82")]);
        assert_eq!(ended, ["q\u{fffd}\u{20ac}w"]);
        assert_eq!(left, "z");
    }

    /// What `StringDecoder` makes of the same chunks.
    #[test]
    fn a_character_broken_off_inside_a_chunk_is_replaced() {
        let mut lines = Lines::default();
        assert_eq!(
            lines.decode(b"\xff\xe2(x\xf0\x9f\x98"),
            "\u{fffd}\u{fffd}(x"
        );
        assert_eq!(lines.decode(b"a\xc3"), "\u{fffd}a");
        assert_eq!(
            lines.decode(b"\xa9\xe2\x82\xe2\x82\xac"),
            "\u{e9}\u{fffd}\u{20ac}"
        );
    }
}
