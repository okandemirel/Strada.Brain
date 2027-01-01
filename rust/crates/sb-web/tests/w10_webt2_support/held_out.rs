//! The held-out replay's fixture, its raw HTTP client and what it compares.

#![allow(clippy::string_slice)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sha2::{Digest, Sha256};

/// `Date.now()` of the recording.
const NOW: &str = "1772600767000";

pub fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-web/W10-WEBT2/held-out.json"
    );
    // Windows' own recording, where there is one: paths are the system's.
    let windows = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-web/W10-WEBT2/held-out.windows.json"
    ));
    let path = if cfg!(windows) && sb_replay::exists(windows) {
        windows
    } else {
        std::path::Path::new(path)
    };
    json::parse(&sb_replay::read_to_string(path).unwrap()).unwrap()
}

pub fn member<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.get(name).filter(|v| **v != Value::Null)
}

pub fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    member(value, name).and_then(Value::as_array).unwrap()
}

pub fn text(value: &Value, name: &str) -> Option<String> {
    Some(member(value, name)?.as_str()?.to_string_lossy())
}

/// The step, for a failure to name.
pub fn asked(step: &Value) -> String {
    let line = |name| text(step, name).unwrap_or_default();
    let body = member(step, "body").and_then(|b| json::stringify(b).ok());
    let body: String = body.unwrap_or_default().chars().take(90).collect();
    format!("{} {} {body}", line("method"), line("url"))
}

// ─── identities ──────────────────────────────────────────────────────────────

struct Identities {
    ids: Vec<String>,
    broken: bool,
}

impl Identities {
    fn checked<T>(&self, value: T) -> Result<T, AppError> {
        if self.broken {
            let mut error = AppError::new("identity database is locked");
            error.name = "Error".to_owned();
            return Err(error);
        }
        Ok(value)
    }
}

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, id: &str, token: &str) -> Result<bool, AppError> {
        self.checked(self.ids.iter().any(|i| i == id) && token == format!("t-{id}"))
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        self.checked(self.ids.first().cloned())
    }
    fn has(&self, id: &str) -> Result<bool, AppError> {
        self.checked(self.ids.iter().any(|i| i == id))
    }
    fn count(&self) -> Result<f64, AppError> {
        self.checked(self.ids.len() as f64)
    }
}

pub fn identify(ids: &[String]) {
    set_instance_identity_store(Some(Rc::new(Identities {
        ids: ids.to_vec(),
        broken: false,
    })));
}

/// A step's `identities`: a list, or `"broken"`.
pub fn identify_as(ids: &Value) {
    match ids {
        Value::Array(ids) => {
            let ids: Vec<String> = ids
                .iter()
                .map(|id| id.as_str().unwrap().to_string_lossy())
                .collect();
            identify(&ids);
        }
        _ => set_instance_identity_store(Some(Rc::new(Identities {
            ids: Vec::new(),
            broken: true,
        }))),
    }
}

// ─── files ───────────────────────────────────────────────────────────────────

pub fn write_files(project: &str, root: &str, files: &Value) {
    for (path, content) in files.as_object().unwrap().iter() {
        let file = std::path::PathBuf::from(format!("{project}/{}", path.to_string_lossy()));
        let Some(content) = content.as_str() else {
            let _ = std::fs::remove_file(&file);
            continue;
        };
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // Into JSON, where a Windows path's `\` is an escape.
        let root = root.replace('\\', "\\\\");
        std::fs::write(file, content.to_string_lossy().replace("<root>", &root)).unwrap();
    }
}

// ─── requests ────────────────────────────────────────────────────────────────

/// The bytes of a body: a text, `{hex}`, or a list of `[text, times]`.
fn bytes(body: &Value) -> Vec<u8> {
    match body {
        Value::String(text) => text.to_string_lossy().into_bytes(),
        Value::Array(parts) => parts
            .iter()
            .flat_map(|part| {
                let part = part.as_array().unwrap();
                let text = part[0].as_str().unwrap().to_string_lossy();
                text.repeat(part[1].as_number().unwrap() as usize)
                    .into_bytes()
            })
            .collect(),
        other => {
            let hex = text(other, "hex").unwrap();
            (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
                .collect()
        }
    }
}

/// One character, one byte: how the recorder writes a head.
fn latin1(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap())
        .collect()
}

/// All that comes back on a socket of its own until the server closes it. For a step that is
/// never answered, what came until a later request of the same server was answered.
pub async fn ask(port: u16, step: &Value) -> Vec<u8> {
    let silent = member(step, "silent").is_some();
    let body = member(step, "body").map(bytes);
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\n",
        text(step, "method").unwrap(),
        text(step, "url").unwrap()
    );
    for pair in member(step, "headers")
        .and_then(Value::as_array)
        .unwrap_or_default()
    {
        let of = |at: usize| pair.as_array().unwrap()[at].as_str().unwrap();
        head.push_str(&format!(
            "{}: {}\r\n",
            of(0).to_string_lossy(),
            of(1).to_string_lossy()
        ));
    }
    if let Some(body) = &body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    let mut wire = latin1(&head);
    wire.extend(body.unwrap_or_default());
    let enough = Arc::new(AtomicBool::new(false));
    let sent = Arc::new(AtomicBool::new(false));
    let client = {
        let (enough, sent) = (enough.clone(), sent.clone());
        std::thread::spawn(move || exchange(port, &wire, silent, &sent, &enough))
    };
    if silent {
        while !sent.load(Ordering::SeqCst) {
            sb_rt::sleep(1.0).await;
        }
        for _ in 0..5 {
            crate::common::web::http(port, "GET", "/other", &[], b"").await;
        }
        enough.store(true, Ordering::SeqCst);
    }
    while !client.is_finished() {
        sb_rt::sleep(1.0).await;
    }
    client.join().unwrap()
}

fn exchange(
    port: u16,
    wire: &[u8],
    silent: bool,
    sent: &AtomicBool,
    enough: &AtomicBool,
) -> Vec<u8> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let wait = Duration::from_millis(if silent { 10 } else { 60_000 });
    socket.set_read_timeout(Some(wait)).unwrap();
    // A server that refuses a body may close before it is all written.
    let _ = socket.write_all(wire);
    sent.store(true, Ordering::SeqCst);
    let mut answer = Vec::new();
    loop {
        let last = enough.load(Ordering::SeqCst);
        match socket.read_to_end(&mut answer) {
            Ok(_) => return answer,
            Err(_) if !silent || last => return answer,
            Err(_) => {}
        }
    }
}

// ─── comparing ───────────────────────────────────────────────────────────────

/// `text` with the times of this run as the recording's.
pub fn masked(text: &str) -> String {
    let now = sb_rt::date_now();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        let end = rest[start..]
            .find(|c: char| !c.is_ascii_digit())
            .map_or(rest.len(), |n| start + n);
        let digits = &rest[start..end];
        out.push_str(&rest[..start]);
        let time = digits.len() == 13
            && digits
                .parse::<f64>()
                .is_ok_and(|n| n <= now && now - n < 3_600_000.0);
        out.push_str(if time { NOW } else { digits });
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A long text stands as its digest; its length is counted in UTF-16 units.
fn short(text: String) -> String {
    if sb_js::len16(&text) <= 2000 {
        return text;
    }
    let digest = Sha256::digest(text.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256 {hex}")
}

/// The body of a chunked answer.
fn dechunked(mut body: &[u8]) -> Vec<u8> {
    let find = |body: &[u8]| body.windows(2).position(|w| w == b"\r\n");
    let mut out = Vec::new();
    while let Some(end) = find(body) {
        let size = std::str::from_utf8(&body[..end]).unwrap();
        let size = usize::from_str_radix(size, 16).unwrap();
        if size == 0 {
            break;
        }
        out.extend_from_slice(&body[end + 2..end + 2 + size]);
        body = &body[end + 4 + size..];
    }
    out
}

/// `[status line, headers, body]` as the recorder keeps them.
fn answered(raw: &[u8], root: &str) -> Value {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap();
    let headers: Vec<Value> = lines
        .filter(|line| !line.starts_with("Date: "))
        .map(Value::from)
        .collect();
    let mut body = raw[split + 4..].to_vec();
    if head.contains("Transfer-Encoding: chunked") {
        body = dechunked(&body);
    }
    let mut body = String::from_utf8(body).unwrap();
    if !root.is_empty() {
        body = body.replace(&root.replace('\\', "\\\\"), "<root>");
        body = body.replace(root, "<root>");
    }
    Value::Array(vec![
        status.into(),
        Value::Array(headers),
        short(masked(&body)).into(),
    ])
}

/// What differed, against the recorder's list of answers, log lines and rows.
pub struct Report<'a> {
    seen: &'a [Value],
    compared: usize,
    failures: Vec<String>,
}

impl<'a> Report<'a> {
    pub fn new(fixture: &'a Value) -> Self {
        Report {
            seen: list(fixture, "seen"),
            compared: 0,
            failures: Vec::new(),
        }
    }

    fn at(&self, place: &Value) -> &'a Value {
        &self.seen[place.as_number().unwrap() as usize]
    }

    pub fn same(&mut self, name: &str, got: &Value, want: &Value) {
        let (got, want) = (json::stringify(got), json::stringify(want));
        let (got, want) = (got.unwrap(), want.unwrap());
        if got != want {
            self.failures
                .push(format!("{name}\n   got {got}\n  want {want}"));
        }
    }

    pub fn answer(&mut self, name: &str, step: &Value, raw: Vec<u8>, logs: Vec<Value>, root: &str) {
        self.compared += 1;
        let want = self.at(member(step, "answer").unwrap());
        if raw.is_empty() {
            let silent = member(step, "silent").is_some();
            let got = if silent { "silent" } else { "closed" };
            self.same(name, &got.into(), want);
        } else {
            self.same(name, &answered(&raw, root), want);
        }
        if member(step, "unlogged").is_some() {
            return;
        }
        let none = Value::Array(Vec::new());
        let want = member(step, "logs").map_or(&none, |place| self.at(place));
        self.same(&format!("{name}: logs"), &Value::Array(logs), want);
    }

    /// A value kept as JSON text.
    pub fn kept(&mut self, name: &str, place: &Value, got: &Value) {
        let want = self.at(place);
        let got = short(masked(&json::stringify(got).unwrap()));
        self.same(name, &got.into(), want);
    }

    pub fn finish(self) {
        assert!(self.compared > 5000, "only {} compared", self.compared);
        let count = self.failures.len();
        assert!(count == 0, "{count}\n{}", self.failures.join("\n"));
    }
}
