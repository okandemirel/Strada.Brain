//! The process's own terminal: `console`, `process.stdout` and a `readline.Interface` over
//! standard input that only splits lines. The terminal keeps its line discipline, so editing is
//! what it offers.

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use sb_log::patient::Patient;
use sb_rt::{date_now, set_immediate, start};
use tokio::sync::mpsc;

use super::repl::{Readline, ReadlineEvents, Terminal};

fn print(out: &mut impl Write, text: &str) {
    // A closed pipe takes nothing; `console` ignores that too.
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// The terminal of this process.
pub struct StdTerminal;

struct Interface {
    prompt: RefCell<String>,
    closed: Cell<bool>,
    events: ReadlineEvents,
    /// Dropped to end the thread that reads standard input.
    reading: RefCell<Option<std::io::PipeWriter>>,
}

impl Interface {
    fn shut(&self) {
        if !self.closed.replace(true) {
            // `input.pause()`: nothing more is taken from standard input.
            self.reading.borrow_mut().take();
            (self.events.close)();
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
            print(&mut Patient(std::io::stdout()), &self.0.prompt.borrow());
        }
    }

    fn set_prompt(&self, prompt: &str) {
        prompt.clone_into(&mut self.0.prompt.borrow_mut());
    }
}

/// `crlfDelay`: how long after a `\r` a `\n` still belongs to it, in milliseconds.
const CRLF_DELAY: f64 = 100.0;

/// What ends a line, besides `\r\n`.
const ENDS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];

/// Decodes a stream of bytes as UTF-8, as `StringDecoder` does.
#[derive(Default)]
pub struct Utf8Chunks {
    /// A character that was cut at the end of a chunk.
    cut: Vec<u8>,
}

impl Utf8Chunks {
    pub fn take(&mut self, chunk: &[u8]) -> String {
        self.cut.extend_from_slice(chunk);
        let mut text = String::new();
        let mut rest = Vec::new();
        for part in self.cut.utf8_chunks() {
            text.push_str(part.valid());
            let bad = part.invalid();
            if std::str::from_utf8(bad).is_err_and(|e| e.error_len().is_none()) {
                rest = bad.to_vec();
            } else if !bad.is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
            }
        }
        self.cut = rest;
        text
    }
}

/// The lines of a stream of bytes, ended where `readline` ends them.
#[derive(Default)]
struct Lines {
    decoder: Utf8Chunks,
    /// The line that has not ended yet.
    line: String,
    /// When a chunk last ended with a `\r`.
    returned_at: Option<f64>,
}

impl Lines {
    /// The lines that `chunk`, read at `now`, ends.
    fn take(&mut self, chunk: &[u8], now: f64) -> Vec<String> {
        let text = self.decoder.take(chunk);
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

static INPUT: Mutex<()> = Mutex::new(());

/// Standard input is not read while this is held: Node's loop, which reads it, stands still
/// while `spawnSync` runs, and what is typed then is the started program's.
pub fn hold_input() -> MutexGuard<'static, ()> {
    INPUT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether standard input has something to read, waiting `timeout` milliseconds (-1 for ever).
/// False also when `stop`'s other end is gone.
#[cfg(unix)]
fn input_ready(stop: &std::io::PipeReader, timeout: libc::c_int) -> bool {
    use std::os::fd::AsRawFd;
    let watch = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut fds = [watch(libc::STDIN_FILENO), watch(stop.as_raw_fd())];
    loop {
        // SAFETY: `fds` holds the two entries whose count is passed.
        #[allow(unsafe_code)]
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            // Left to `read`.
            return true;
        }
        let [input, stop] = &fds;
        return input.revents != 0 && stop.revents == 0;
    }
}

/// Waits for input and takes the gate; none when the reading is to end.
#[cfg(unix)]
fn wait_for_input(stop: &std::io::PipeReader) -> Option<MutexGuard<'static, ()>> {
    loop {
        if !input_ready(stop, -1) {
            return None;
        }
        let held = hold_input();
        // A program that ran meanwhile may have taken what was there.
        if input_ready(stop, 0) {
            return Some(held);
        }
    }
}

/// Reads standard input on a thread of its own until the other end of `stop` is dropped; an
/// empty chunk says the input ended. Windows has no wait for either, so its thread reads on.
pub fn read_stdin(stop: std::io::PipeReader) -> mpsc::UnboundedReceiver<Vec<u8>> {
    let (send, receive) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 65536];
        loop {
            #[cfg(unix)]
            let Some(_held) = wait_for_input(&stop) else {
                break;
            };
            let read = match std::io::stdin().read(&mut chunk) {
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => 0,
            };
            let bytes = chunk.get(..read).unwrap_or_default().to_vec();
            if send.send(bytes).is_err() || read == 0 {
                break;
            }
        }
        drop(stop);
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
            let chunk = input.recv().await.unwrap_or_default();
            if reading.closed.get() {
                return;
            }
            if chunk.is_empty() {
                if !lines.line.is_empty() {
                    (reading.events.line)(std::mem::take(&mut lines.line));
                }
                reading.shut();
                return;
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
        let (stop, reading) = match std::io::pipe() {
            Ok((stop, reading)) => (Some(stop), Some(reading)),
            Err(_) => (None, None),
        };
        let interface = Rc::new(Interface {
            prompt: RefCell::new("> ".to_owned()),
            closed: Cell::new(false),
            events,
            reading: RefCell::new(reading),
        });
        // Without a pipe to stop it there is no reading: the input is at its end.
        deliver(interface.clone(), move || {
            stop.map_or_else(|| mpsc::unbounded_channel().1, read_stdin)
        });
        Rc::new(Handle(interface))
    }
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
                events: ReadlineEvents {
                    line: Box::new(move |line| lines.borrow_mut().push(line)),
                    close: Box::new(move || closes.borrow_mut().push("close".to_owned())),
                },
                reading: RefCell::default(),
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
}
