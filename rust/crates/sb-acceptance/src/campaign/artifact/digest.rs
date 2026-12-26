//! `campaign/evidence-ledger.ts`: what a player artifact IS, as this machine reads it — its
//! files, sizes and bytes in a fixed order, remembered while nothing about them has moved.

use std::cell::RefCell;
use std::fs::{self, File};
use std::future::{Future, poll_fn};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::pin::Pin;
use std::task::Poll;

use sb_js::{DepthGuard, JsString, path};
use sb_rt::AbortSignal;
use sha2::{Digest, Sha256};

use super::layout::{
    WALK_DEPTH, artifact_manifest, is_companion_obb, is_directory, player_layout_root, read_names,
};

/// The digest scheme, mixed into every artifact digest. Strada.MCP uses the same string.
pub const ARTIFACT_DIGEST_VERSION: &str = "strada-artifact-v3-layout";

const DIGEST_CHUNK_BYTES: usize = 1024 * 1024;
const DIGEST_CACHE_MAX: usize = 32;
// Wider than FAT's two-second tick.
const DIGEST_SETTLED_NS: i128 = 5_000_000_000;

/// One file an artifact digest covers, in the order it is hashed.
struct DigestFile {
    at: String,
    rel: String,
    size: u64,
    /// What would change if the bytes did: size, mtime, ctime and inode.
    stamp: String,
    /// The later of mtime and ctime.
    changed_ns: i128,
}

struct Remembered {
    path: String,
    signature: String,
    digest: String,
}

thread_local! {
    static DIGEST_CACHE: RefCell<Vec<Remembered>> = const { RefCell::new(Vec::new()) };
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn wall_clock_ns() -> i128 {
    #[cfg(test)]
    if let Some(ms) = hooks::NOW_MS.get() {
        return ms * 1_000_000;
    }
    // `Date.now()` is a whole number of milliseconds.
    #[allow(clippy::cast_possible_truncation)]
    let ms = sb_rt::date_now() as i128;
    ms * 1_000_000
}

fn digest_signature(files: &[DigestFile]) -> String {
    let mut hash = Sha256::new();
    for file in files {
        hash.update(format!("{}\0{}\n", file.rel, file.stamp));
    }
    hex(&hash.finalize())
}

fn cached(artifact: &str, signature: &str) -> Option<String> {
    DIGEST_CACHE.with_borrow(|cache| {
        cache
            .iter()
            .find(|e| e.path == artifact && e.signature == signature)
            .map(|e| e.digest.clone())
    })
}

fn remember_digest(
    artifact: &str,
    files: &[DigestFile],
    signature: String,
    digest: String,
    started_ns: i128,
) -> String {
    DIGEST_CACHE.with_borrow_mut(|cache| {
        cache.retain(|e| e.path != artifact);
        if files
            .iter()
            .any(|file| file.changed_ns > started_ns - DIGEST_SETTLED_NS)
        {
            return;
        }
        cache.push(Remembered {
            path: artifact.to_owned(),
            signature,
            digest: digest.clone(),
        });
        if cache.len() > DIGEST_CACHE_MAX {
            cache.remove(0);
        }
    });
    digest
}

fn digest_header(artifact: &str) -> Sha256 {
    let mut hash = Sha256::new();
    hash.update(format!("{ARTIFACT_DIGEST_VERSION}\n"));
    // Which artifact in that layout, so two executables side by side are not one artifact.
    hash.update(format!("{}\n", path::basename(artifact)));
    hash
}

/// `statSync(at, { bigint: true })`, as the record the digest keeps.
fn digest_file(at: String, rel: String) -> io::Result<(bool, DigestFile)> {
    let st = fs::metadata(&at)?;
    let ns = |seconds: i64, nanos: i64| i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
    #[cfg_attr(not(test), allow(unused_mut))]
    let mut mtime = ns(st.mtime(), st.mtime_nsec());
    #[cfg_attr(not(test), allow(unused_mut))]
    let mut ctime = ns(st.ctime(), st.ctime_nsec());
    #[cfg(test)]
    {
        if let Some((m, c)) = hooks::STAMPS.get() {
            (mtime, ctime) = (m, c);
        }
    }
    let file = DigestFile {
        at,
        rel,
        size: st.len(),
        stamp: format!("{}:{mtime}:{ctime}:{}", st.len(), st.ino()),
        changed_ns: mtime.max(ctime),
    };
    Ok((st.is_dir(), file))
}

fn open(at: &str) -> io::Result<File> {
    #[cfg(test)]
    hooks::READS.set(hooks::READS.get() + 1);
    File::open(at)
}

fn manifest_entries(artifact: &str, files: &[JsString]) -> Vec<(String, String)> {
    let base = path::dirname(artifact);
    let mut sorted: Vec<&JsString> = files.iter().collect();
    sorted.sort_by(|a, b| a.units().cmp(b.units()));
    sorted
        .into_iter()
        .map(|rel| {
            let rel = rel.to_string_lossy();
            (path::join(&[&base, &rel]), rel)
        })
        .collect()
}

/// A single-file player (an .apk) with an expansion file beside it.
fn has_no_layout(artifact: &str, root: &str) -> io::Result<bool> {
    Ok(root == artifact && !is_directory(artifact)?)
}

/// The files the digest covers, in order. An error when any of them cannot be read.
fn artifact_files(artifact: &str) -> io::Result<Vec<DigestFile>> {
    let mut out = Vec::new();
    // The files the build said it shipped, when it said.
    if let Some(manifest) = artifact_manifest(artifact) {
        for (at, rel) in manifest_entries(artifact, &manifest.files) {
            out.push(digest_file(at, rel)?.1);
        }
        return Ok(out);
    }
    fn walk(
        at: String,
        rel: String,
        out: &mut Vec<DigestFile>,
        depth: &mut DepthGuard,
    ) -> io::Result<()> {
        let (dir, file) = digest_file(at, rel)?;
        if dir {
            for entry in read_names(&file.at)? {
                let at = path::join(&[&file.at, &entry]);
                let rel = format!("{}/{entry}", file.rel);
                depth
                    .enter(|depth| walk(at, rel, out, depth))
                    .map_err(io::Error::other)??;
            }
            return Ok(());
        }
        out.push(file);
        Ok(())
    }
    let mut depth = DepthGuard::new(WALK_DEPTH);
    walk(
        player_layout_root(artifact),
        String::new(),
        &mut out,
        &mut depth,
    )?;
    if has_no_layout(artifact, &player_layout_root(artifact))? {
        let dir = path::dirname(artifact);
        for entry in read_names(&dir)? {
            if is_companion_obb(&entry, path::basename(artifact)) {
                let at = path::join(&[&dir, &entry]);
                walk(at, format!("/{entry}"), &mut out, &mut depth)?;
            }
        }
    }
    Ok(out)
}

/// The content digest of a player artifact, or nothing for one that is not there.
pub fn artifact_digest(artifact: Option<&str>) -> Option<String> {
    let artifact = artifact.filter(|p| !p.is_empty())?;
    digest_of(artifact).ok()
}

fn digest_of(artifact: &str) -> io::Result<String> {
    let started_ns = wall_clock_ns();
    let files = artifact_files(artifact)?;
    let signature = digest_signature(&files);
    if let Some(digest) = cached(artifact, &signature) {
        return Ok(digest);
    }
    let mut hash = digest_header(artifact);
    // In chunks: a player data file may be larger than one read can be.
    let mut chunk = vec![0_u8; DIGEST_CHUNK_BYTES];
    for file in &files {
        hash.update(format!("{}:{}\n", file.rel, file.size));
        let mut handle = open(&file.at)?;
        loop {
            let n = read_some(&mut handle, &mut chunk)?;
            if n == 0 {
                break;
            }
            hash.update(chunk.get(..n).unwrap_or_default());
        }
    }
    let digest = hex(&hash.finalize());
    Ok(remember_digest(
        artifact, &files, signature, digest, started_ns,
    ))
}

fn read_some(file: &mut File, chunk: &mut [u8]) -> io::Result<usize> {
    loop {
        match file.read(chunk) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            done => return done,
        }
    }
}

/// An `fs/promises` call: the work happens at the call, and the answer comes a turn later.
async fn io_turn<T>(done: T) -> T {
    sb_rt::set_immediate().await;
    done
}

/// `signal?.throwIfAborted()`.
fn check(signal: Option<&AbortSignal>) -> io::Result<()> {
    if signal.is_some_and(AbortSignal::aborted) {
        return Err(io::Error::other("aborted"));
    }
    Ok(())
}

/// [`artifact_files`], walked without blocking; the same files in the same order.
async fn artifact_files_async(
    artifact: &str,
    signal: Option<&AbortSignal>,
) -> io::Result<Vec<DigestFile>> {
    let mut out = Vec::new();
    if let Some(manifest) = artifact_manifest(artifact) {
        for (at, rel) in manifest_entries(artifact, &manifest.files) {
            out.push(io_turn(digest_file(at, rel)).await?.1);
        }
        return Ok(out);
    }
    let root = player_layout_root(artifact);
    walk_async(root.clone(), String::new(), signal, &mut out).await?;
    if root == artifact && !io_turn(is_directory(artifact)).await? {
        let dir = path::dirname(artifact);
        for entry in io_turn(read_names(&dir)).await? {
            if is_companion_obb(&entry, path::basename(artifact)) {
                walk_async(
                    path::join(&[&dir, &entry]),
                    format!("/{entry}"),
                    signal,
                    &mut out,
                )
                .await?;
            }
        }
    }
    Ok(out)
}

/// One level of an async recursion: each poll of it gets stack to run on, as [`DepthGuard`]
/// gives a level of a synchronous one.
async fn grown(mut level: Pin<Box<dyn Future<Output = io::Result<()>> + '_>>) -> io::Result<()> {
    poll_fn(|cx| {
        DepthGuard::new(1)
            .enter(|_| level.as_mut().poll(cx))
            .unwrap_or_else(|e| Poll::Ready(Err(io::Error::other(e))))
    })
    .await
}

async fn walk_async(
    at: String,
    rel: String,
    signal: Option<&AbortSignal>,
    out: &mut Vec<DigestFile>,
) -> io::Result<()> {
    // A player layout is thousands of files; a stopped digest walks no further.
    check(signal)?;
    let (dir, file) = io_turn(digest_file(at, rel)).await?;
    if dir {
        for entry in io_turn(read_names(&file.at)).await? {
            grown(Box::pin(walk_async(
                path::join(&[&file.at, &entry]),
                format!("{}/{entry}", file.rel),
                signal,
                out,
            )))
            .await?;
        }
        return Ok(());
    }
    out.push(file);
    Ok(())
}

/// The same digest, read without blocking the loop. `signal` stops the read: a stopped digest
/// answers nothing and is not remembered.
pub async fn artifact_digest_async(
    artifact: Option<&str>,
    signal: Option<&AbortSignal>,
) -> Option<String> {
    let artifact = artifact.filter(|p| !p.is_empty())?;
    digest_of_async(artifact, signal).await.ok()
}

async fn digest_of_async(artifact: &str, signal: Option<&AbortSignal>) -> io::Result<String> {
    check(signal)?;
    let started_ns = wall_clock_ns();
    let files = artifact_files_async(artifact, signal).await?;
    check(signal)?;
    let signature = digest_signature(&files);
    if let Some(digest) = cached(artifact, &signature) {
        return Ok(digest);
    }
    let mut hash = digest_header(artifact);
    let mut chunk = vec![0_u8; DIGEST_CHUNK_BYTES];
    for file in &files {
        hash.update(format!("{}:{}\n", file.rel, file.size));
        // The stream of `for await`: a turn per piece, and one for its end.
        let mut handle = open(&file.at);
        loop {
            let piece = match &mut handle {
                Ok(handle) => read_some(handle, &mut chunk),
                Err(e) => Err(io::Error::from(e.kind())),
            };
            let n = io_turn(piece).await?;
            check(signal)?;
            if n == 0 {
                break;
            }
            hash.update(chunk.get(..n).unwrap_or_default());
        }
        #[cfg(test)]
        hooks::stream_ended(&file.at);
    }
    check(signal)?;
    let digest = hex(&hash.finalize());
    Ok(remember_digest(
        artifact, &files, signature, digest, started_ns,
    ))
}

/// A clock the tests hold still, stamps that have not ticked, and a count of files opened.
#[cfg(test)]
mod hooks {
    use std::cell::{Cell, RefCell};

    type StreamEnd = Box<dyn Fn(&str)>;

    thread_local! {
        pub(super) static NOW_MS: Cell<Option<i128>> = const { Cell::new(None) };
        pub(super) static STAMPS: Cell<Option<(i128, i128)>> = const { Cell::new(None) };
        pub(super) static READS: Cell<usize> = const { Cell::new(0) };
        pub(super) static ON_STREAM_END: RefCell<Option<StreamEnd>> = const { RefCell::new(None) };
    }

    pub(super) fn stream_ended(at: &str) {
        ON_STREAM_END.with_borrow(|hook| {
            if let Some(hook) = hook {
                hook(at);
            }
        });
    }
}

#[cfg(test)]
mod coarse_clock_tests;
