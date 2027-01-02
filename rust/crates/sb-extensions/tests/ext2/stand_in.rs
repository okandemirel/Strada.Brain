//! The fake `gh` and `df` of `world.ts` as a Windows program, where a spawn finds an `.exe` and
//! never a script: by either name it writes the run into `$SB_FAKE/calls` and answers from the
//! files there. `df` prints no standard error, as the script of that name does not.

use std::io::Write;
use std::path::PathBuf;

fn main() {
    let fake = PathBuf::from(std::env::var_os("SB_FAKE").expect("SB_FAKE"));
    // `pwd -P`: the folder behind a link, without the `\\?\` of the real path.
    let here = std::env::current_dir().and_then(std::fs::canonicalize);
    let here = here.expect("cwd").to_string_lossy().into_owned();
    let here = here.strip_prefix(r"\\?\").unwrap_or(&here);
    let mut words = vec![std::ffi::OsString::from(here)];
    words.extend(std::env::args_os().skip(1));
    let mut run = String::new();
    for word in words {
        run.push_str(&word.to_string_lossy());
        run.push('\0');
    }
    run.push_str("\n--\n");
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(fake.join("calls"))
        .and_then(|mut calls| calls.write_all(run.as_bytes()))
        .expect("calls");
    let read = |name| std::fs::read(fake.join(name)).unwrap_or_default();
    std::io::stdout().write_all(&read("stdout")).expect("stdout");
    let own = std::env::current_exe().expect("own path");
    if !own.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("df")) {
        std::io::stderr().write_all(&read("stderr")).expect("stderr");
    }
    let code = String::from_utf8_lossy(&read("exit")).trim().parse();
    std::process::exit(code.unwrap_or(2));
}
