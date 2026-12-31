//! A stream that a child made stop blocking loses nothing of what is written to it.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::io::{self, LineWriter, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::time::Duration;

use sb_log::patient::Patient;

/// Buffers up to the last line end, as `std::io::Stdout` does.
struct Lines(LineWriter<io::PipeWriter>);

impl Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl AsFd for Lines {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.get_ref().as_fd()
    }
}

fn stops_blocking(stream: &impl AsFd) {
    let fd = stream.as_fd().as_raw_fd();
    // SAFETY: sets a status flag of a descriptor that `stream` keeps open.
    #[allow(unsafe_code)]
    let done = unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) };
    assert_eq!(done, 0);
}

/// 4 MB in lines, which no pipe holds, to a reader that begins late.
fn every_line_arrives(wrap: impl FnOnce(io::PipeWriter) -> Box<dyn Write>) {
    let (mut reader, writer) = io::pipe().unwrap();
    stops_blocking(&writer);
    let slow = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        let mut all = Vec::new();
        reader.read_to_end(&mut all).unwrap();
        all
    });
    let mut stream = wrap(writer);
    let mut sent = Vec::new();
    for n in 0..4_000 {
        let line = format!("{n} {}\n", "x".repeat(1_000));
        stream.write_all(line.as_bytes()).unwrap();
        stream.flush().unwrap();
        sent.extend_from_slice(line.as_bytes());
    }
    drop(stream);
    assert!(slow.join().unwrap() == sent, "bytes were lost or repeated");
}

#[test]
fn a_pipe_that_does_not_block_gets_every_byte_once() {
    every_line_arrives(|pipe| Box::new(Patient(pipe)));
}

#[test]
fn so_does_one_behind_the_line_buffer_of_stdout() {
    every_line_arrives(|pipe| Box::new(Patient(Lines(LineWriter::new(pipe)))));
}
