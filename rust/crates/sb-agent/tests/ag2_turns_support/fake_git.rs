// The stand-in for `git` of `ported_ag2_turns_messages.rs` on Windows, which starts only an
// `.exe` by a bare name: what the `sh` script there does. Compiled by that test.

use std::io::Write;

fn main() {
    let me = std::env::current_exe().expect("own path");
    let at = me.parent().expect("own folder");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(at.join("asked"));
    if let Ok(mut log) = log {
        let _ = writeln!(log, "{}", args.join(" "));
    }
    match args.first().map(String::as_str) {
        Some("rev-parse") => {
            println!("{}", std::env::current_dir().unwrap_or_default().display())
        }
        Some("submodule") => {
            while at.join("hold").exists() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let named = args.get(3).cloned().unwrap_or_default();
            for p in [named.as_str(), "Packages/Submodules/Strada.Modules"] {
                if !p.is_empty() && std::fs::create_dir_all(p).is_ok() {
                    let _ = std::fs::write(format!("{p}/package.json"), "{}\n");
                }
            }
        }
        _ => {}
    }
}
