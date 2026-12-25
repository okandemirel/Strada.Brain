//! The process's own terminal: `console`, `process.stdout` and a `readline.Interface` over
//! standard input. The terminal keeps its line discipline, so editing is what it offers.

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::rc::Rc;

use sb_rt::start;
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
}

impl Interface {
    fn shut(&self) {
        if !self.closed.replace(true) {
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
            print(&mut std::io::stdout(), &self.0.prompt.borrow());
        }
    }

    fn set_prompt(&self, prompt: &str) {
        prompt.clone_into(&mut self.0.prompt.borrow_mut());
    }
}

/// Splits off the whole lines of `buffer`, ending them where `readline` does. A `\r` that ends
/// a chunk waits for the `\n` that may follow it.
pub fn take_lines(buffer: &mut String, at_end: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut from = 0;
    let mut chars = buffer.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let end = match c {
            '\n' | '\u{2028}' | '\u{2029}' => at + c.len_utf8(),
            '\r' => match chars.peek() {
                Some(&(next, '\n')) => {
                    chars.next();
                    next + 1
                }
                Some(_) => at + 1,
                None if at_end => at + 1,
                None => break,
            },
            _ => continue,
        };
        lines.push(buffer.get(from..at).unwrap_or_default().to_owned());
        from = end;
    }
    buffer.drain(..from);
    if at_end && !buffer.is_empty() {
        lines.push(std::mem::take(buffer));
    }
    lines
}

/// Reads standard input on a thread of its own; an empty chunk says it ended.
fn read_stdin() -> mpsc::UnboundedReceiver<Vec<u8>> {
    let (send, receive) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 65536];
        loop {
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
    });
    receive
}

impl Terminal for StdTerminal {
    fn log(&self, text: &str) {
        print(&mut std::io::stdout(), &format!("{text}\n"));
    }

    fn error(&self, text: &str) {
        print(&mut std::io::stderr(), &format!("{text}\n"));
    }

    fn write(&self, text: &str) {
        print(&mut std::io::stdout(), text);
    }

    fn create_interface(&self, events: ReadlineEvents) -> Rc<dyn Readline> {
        let interface = Rc::new(Interface {
            prompt: RefCell::new("> ".to_owned()),
            closed: Cell::new(false),
            events,
        });
        let reading = interface.clone();
        let _ = start(async move {
            let mut input = read_stdin();
            let mut bytes = Vec::new();
            let mut text = String::new();
            loop {
                let chunk = input.recv().await.unwrap_or_default();
                if reading.closed.get() {
                    return;
                }
                let at_end = chunk.is_empty();
                bytes.extend(chunk);
                // A character cut at the end of a chunk waits for its rest.
                let whole = match std::str::from_utf8(&bytes) {
                    Err(error) if error.error_len().is_none() && !at_end => error.valid_up_to(),
                    _ => bytes.len(),
                };
                text.push_str(&String::from_utf8_lossy(
                    bytes.get(..whole).unwrap_or_default(),
                ));
                bytes.drain(..whole);
                for line in take_lines(&mut text, at_end) {
                    if reading.closed.get() {
                        return;
                    }
                    (reading.events.line)(line);
                }
                if at_end {
                    reading.shut();
                    return;
                }
            }
        });
        Rc::new(Handle(interface))
    }
}
