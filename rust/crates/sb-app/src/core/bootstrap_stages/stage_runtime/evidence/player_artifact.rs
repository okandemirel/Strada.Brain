//! Does a path hold a player build? Names, sizes and magic bytes (`stage-runtime.ts`).

use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, SeekFrom};

use sb_js::JsString;
use sb_js::Regex;
use sb_js::path::{dirname, join};

const PLAYER_EXT_RE: &str = r"\.(?:app|apk|aab|ipa|exe|x86_64|dmg|zip)$";
/// Smallest a packaged player can plausibly be.
const MIN_PLAYER_FILE_BYTES: u64 = 64 * 1024;

/// Mach-O 32/64 in both byte orders, and the universal (fat) header.
const MACH_O_MAGICS: [u32; 5] = [
    0xfeed_face,
    0xfeed_facf,
    0xcefa_edfe,
    0xcffa_edfe,
    0xcafe_babe,
];

/// Smallest file inside a bundle that counts as payload rather than metadata.
const MIN_BUNDLE_PAYLOAD_BYTES: u64 = 4 * 1024;

/// How much of a file has to be something other than zero padding.
const MIN_SUBSTANCE_RATIO: f64 = 0.02;

/// `process.platform` of this build.
pub fn host_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(windows) {
        "win32"
    } else {
        "linux"
    }
}

/// `/pattern/i.test(text)`.
fn matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern, "i").is_ok_and(|mut re| re.test(text).unwrap_or(false))
}

fn mode_of(meta: &Metadata) -> u32 {
    #[cfg(unix)]
    {
        std::os::unix::fs::PermissionsExt::mode(&meta.permissions())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0o666
    }
}

/// `readSync(fd, buf, 0, buf.length, at)`: one read; what it does not fill stays as it was.
fn read_at(file: &mut File, buf: &mut [u8], at: u64) -> std::io::Result<usize> {
    file.seek(SeekFrom::Start(at))?;
    file.read(buf)
}

/// The first `N` bytes (zeros past the end) and how many were read.
fn head<const N: usize>(path: &str, at: u64) -> Option<([u8; N], usize)> {
    let mut file = File::open(path).ok()?;
    let mut buf = [0_u8; N];
    let read = read_at(&mut file, &mut buf, at).ok()?;
    Some((buf, read))
}

fn is_elf(bytes: &[u8; 4]) -> bool {
    bytes == b"\x7fELF"
}

/// Is this binary executable? On POSIX its execute bit; on Windows its own header.
fn is_executable_binary(path: &str, mode: u32, platform: &str) -> bool {
    if platform != "win32" {
        return mode & 0o111 != 0;
    }
    let Some((bytes, read)) = head::<4>(path, 0) else {
        return false;
    };
    read >= 4 && (is_elf(&bytes) || MACH_O_MAGICS.contains(&u32::from_be_bytes(bytes)))
}

/// `readdirSync(dir)`.
fn entries_of(dir: &str) -> Option<Vec<String>> {
    fs::read_dir(dir)
        .ok()?
        .map(|entry| {
            entry
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .ok()
        })
        .collect()
}

pub fn looks_like_player(artifact_path: &str, platform: &str) -> bool {
    let Ok(st) = fs::metadata(artifact_path) else {
        return false;
    };
    if st.is_dir() {
        return is_player_directory(artifact_path, platform);
    }
    // A FILE with a player extension: its first bytes say whether it is one.
    if matches(PLAYER_EXT_RE, artifact_path) {
        return st.len() >= MIN_PLAYER_FILE_BYTES && has_package_magic(artifact_path, platform);
    }
    // A bare Linux/macOS executable has no extension.
    st.len() > 1024 * 1024
        && is_executable_binary(artifact_path, mode_of(&st), platform)
        && !matches(r"\.[a-z0-9]{1,6}$", artifact_path)
}

/// A WebGL build or a .app bundle.
fn is_player_directory(artifact_path: &str, platform: &str) -> bool {
    let Some(entries) = entries_of(artifact_path) else {
        return false;
    };
    let pages: Vec<&String> = entries.iter().filter(|e| matches(r"\.html?$", e)).collect();
    let named = !pages.is_empty()
        || entries.iter().any(|e| {
            matches(
                r"^(?:Build|Data|.*_Data|Contents|UnityPlayer\.(?:dll|so|dylib))$",
                e,
            )
        });
    if !named {
        return false;
    }
    // A MAC BUNDLE IS ITS BINARY.
    if matches(r"\.app$", artifact_path) && entries.iter().any(|e| matches(r"^Contents$", e)) {
        return holds_executable(&join(&[artifact_path, "Contents", "MacOS"]), platform);
    }
    let build_dirs: Vec<&String> = entries
        .iter()
        .filter(|e| matches(r"^(?:Build|Data|.*_Data|Contents)$", e))
        .collect();
    if !build_dirs.is_empty() {
        // A WEB build needs its PAGE as well as its data, and the page has to load it.
        let webish = pages
            .iter()
            .any(|p| loads_something(&join(&[artifact_path, p]), &build_dirs));
        let build_only = build_dirs.iter().all(|d| matches(r"^Build$", d));
        if build_only && !webish {
            return false;
        }
        return build_dirs
            .iter()
            .any(|dir| holds_game_data(&join(&[artifact_path, dir]), 3));
    }
    // A player library at the top level is a build of its own shape.
    entries
        .iter()
        .any(|e| matches(r"^UnityPlayer\.(?:dll|so|dylib)$", e))
        && holds_payload(artifact_path, 3)
}

/// A real executable inside a macOS bundle's MacOS directory.
fn holds_executable(dir: &str, platform: &str) -> bool {
    let Some(entries) = entries_of(dir) else {
        return false;
    };
    entries.iter().any(|entry| {
        let path = join(&[dir, entry]);
        fs::metadata(&path).is_ok_and(|st| {
            st.is_file()
                && st.len() >= MIN_BUNDLE_PAYLOAD_BYTES
                && is_executable_binary(&path, mode_of(&st), platform)
        })
    })
}

/// A real file that is not a LOG.
fn holds_game_data(dir: &str, depth: u32) -> bool {
    holds_file(dir, depth, |name| !matches(r"\.(?:log|txt|md|json)$", name))
}

/// Does this directory hold a real file somewhere in its first few levels?
fn holds_payload(dir: &str, depth: u32) -> bool {
    holds_file(dir, depth, |_| true)
}

/// A file of payload size under `dir`; a name `counts` refuses is skipped, directory or not.
fn holds_file(dir: &str, depth: u32, counts: fn(&str) -> bool) -> bool {
    if depth == 0 {
        return false;
    }
    let Some(entries) = entries_of(dir) else {
        return false;
    };
    entries.iter().filter(|entry| counts(entry)).any(|entry| {
        let child = join(&[dir, entry]);
        fs::metadata(&child).is_ok_and(|st| {
            if st.is_dir() {
                holds_file(&child, depth - 1, counts)
            } else {
                st.len() >= MIN_BUNDLE_PAYLOAD_BYTES
            }
        })
    })
}

/// The first 256 KiB of a page as latin1: one unit for each byte.
fn page_text(page: &str) -> Option<JsString> {
    let mut bytes = Vec::new();
    File::open(page)
        .ok()?
        .take(256 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(JsString::from_units(
        bytes.into_iter().map(u16::from).collect(),
    ))
}

/// A web entry page that actually LOADS the build beside it: a reference to something that
/// exists, or one into a build directory.
fn loads_something(page: &str, build_dirs: &[&String]) -> bool {
    let Some(text) = page_text(page) else {
        return false;
    };
    let dir = dirname(page);
    let Ok(mut reference) = Regex::new(r#"(?:src|href)\s*=\s*["']([^"']+)["']"#, "gi") else {
        return false;
    };
    while let Ok(Some(found)) = reference.exec_js(&text) {
        let Some(target) = found.groups.get(1).cloned().flatten() else {
            continue;
        };
        if matches(r"^(?:https?:)?//", &target) || target.starts_with("data:") {
            continue;
        }
        let file = target.split('?').next().unwrap_or(target.as_str());
        if fs::metadata(join(&[&dir, file])).is_ok() {
            return true;
        }
    }
    build_dirs.iter().any(|d| {
        let mut escaped = String::new();
        for c in d.chars() {
            if ".*+?^${}()|[]\\".contains(c) {
                escaped.push('\\');
            }
            escaped.push(c);
        }
        Regex::new(&format!("\\b{escaped}/"), "i")
            .is_ok_and(|mut re| re.test_js(&text).unwrap_or(false))
    })
}

/// Is there anything in this file but its header?
fn has_substance(path: &str, size: u64) -> bool {
    const WINDOW: u64 = 8192;
    let offsets = [size / 2, size.saturating_sub(WINDOW)];
    let mut non_zero = 0_u64;
    let mut read = 0_u64;
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    for at in offsets {
        let mut buf = vec![0_u8; WINDOW.min(size.saturating_sub(at)) as usize];
        if buf.is_empty() {
            continue;
        }
        if read_at(&mut file, &mut buf, at).is_err() {
            return false;
        }
        read += buf.len() as u64;
        non_zero += buf.iter().filter(|b| **b != 0).count() as u64;
    }
    read > 0 && non_zero as f64 / read as f64 >= MIN_SUBSTANCE_RATIO
}

/// The end-of-central-directory record every real ZIP container ends with, and the directory
/// it points at.
fn has_zip_directory(path: &str, size: u64) -> bool {
    let window = size.min(66_000);
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = vec![0_u8; window as usize];
    if read_at(&mut file, &mut buf, size - window).is_err() {
        return false;
    }
    let Some(at) = buf.windows(4).rposition(|w| w == b"PK\x05\x06") else {
        return false;
    };
    let Some(record) = buf.get(at..at + 22) else {
        return false;
    };
    let entries = u16::from_le_bytes([record[10], record[11]]);
    let offset = u64::from(u32::from_le_bytes([
        record[16], record[17], record[18], record[19],
    ]));
    if entries == 0 || offset == 0 || offset >= size {
        return false;
    }
    // The offset must point AT the central directory.
    let mut start = [0_u8; 4];
    read_at(&mut file, &mut start, offset).is_ok() && &start == b"PK\x01\x02"
}

/// The PE signature a Windows executable's DOS header points at.
fn has_pe_signature(path: &str, size: u64) -> bool {
    let Some((at, _)) = head::<4>(path, 0x3c) else {
        return false;
    };
    let offset = u64::from(u32::from_le_bytes(at));
    if offset == 0 || offset + 4 > size {
        return false;
    }
    head::<4>(path, offset).is_some_and(|(signature, _)| &signature == b"PE\0\0")
}

/// An ELF header that declares an EXECUTABLE for a machine.
fn has_elf_program(path: &str) -> bool {
    let Some((bytes, _)) = head::<20>(path, 0) else {
        return false;
    };
    let word = |at: usize| {
        let pair = [bytes[at], bytes[at + 1]];
        if bytes[5] == 1 {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    };
    let (kind, machine) = (word(16), word(18));
    (kind == 2 || kind == 3) && machine != 0
}

/// The first bytes of a packaged player and the structure that makes it loadable. A `.dmg`
/// is checked only for size and substance.
fn has_package_magic(path: &str, platform: &str) -> bool {
    let Some((magic, _)) = head::<4>(path, 0) else {
        return false;
    };
    let Ok(size) = fs::metadata(path).map(|m| m.len()) else {
        return false;
    };
    if !has_substance(path, size) {
        return false;
    }
    if matches(r"\.(?:apk|aab|ipa|zip)$", path) {
        return magic.starts_with(b"PK") && has_zip_directory(path, size);
    }
    if matches(r"\.exe$", path) {
        return magic.starts_with(b"MZ") && has_pe_signature(path, size);
    }
    if matches(r"\.x86_64$", path) {
        if !is_elf(&magic) {
            return false;
        }
        let (Ok(st), Some((class, _))) = (fs::metadata(path), head::<1>(path, 4)) else {
            return false;
        };
        // 1 = 32-bit, 2 = 64-bit; and the header has to declare a program for a machine.
        return (class[0] == 1 || class[0] == 2)
            && is_executable_binary(path, mode_of(&st), platform)
            && has_elf_program(path);
    }
    if matches(r"\.app$", path) {
        return MACH_O_MAGICS.contains(&u32::from_be_bytes(magic));
    }
    true
}
