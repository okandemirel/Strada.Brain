// `fake-dotnet.sh` for Windows, which starts only an `.exe` by a bare name: the same log line,
// the same plan, the same exit code. Compiled by the test world and by `world.ts`.

use std::io::Write;
use std::path::Path;

fn copy(from: &Path, to: &Path) {
    let _ = std::fs::create_dir_all(to);
    for entry in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            let _ = std::fs::copy(entry.path(), target);
        }
    }
}

fn main() {
    let me = std::env::current_exe().expect("own path");
    let d = me.parent().expect("own folder");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let var = |name: &str| std::env::var(name).unwrap_or_default();

    let mut line = me.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    for a in &args {
        line.push_str(&format!(" [{a}]"));
    }
    let secret = std::env::var("STRADA_TEST_PROVIDER_API_KEY").unwrap_or_else(|_| "none".into());
    line.push_str(&format!(
        " cwd={} lang={} nologo={} telemetry={} secret={}\n",
        std::env::current_dir().unwrap_or_default().display(),
        var("DOTNET_CLI_UI_LANGUAGE"),
        var("DOTNET_NOLOGO"),
        var("DOTNET_CLI_TELEMETRY_OPTOUT"),
        if secret.is_empty() { "none" } else { &secret },
    ));
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(d.join("calls.log"));
    if let Ok(mut log) = log {
        let _ = log.write_all(line.as_bytes());
    }

    let mut key = args.first().cloned().unwrap_or_default();
    if args.iter().any(|a| a == "--no-build") {
        key = "nobuild".into();
    }
    let plan = |ext: &str| d.join("plan").join(format!("{key}.{ext}"));
    let mut previous = "";
    for a in &args {
        if previous == "--results-directory" && plan("trx").is_dir() {
            copy(&plan("trx"), Path::new(a));
        }
        previous = a;
    }
    if plan("sleep").is_file() {
        std::thread::sleep(std::time::Duration::from_secs(20));
        return;
    }
    if let Ok(out) = std::fs::read(plan("out")) {
        let _ = std::io::stdout().write_all(&out);
        let _ = std::io::stdout().flush();
    }
    if let Ok(err) = std::fs::read(plan("err")) {
        let _ = std::io::stderr().write_all(&err);
    }
    if let Ok(code) = std::fs::read_to_string(plan("code")) {
        std::process::exit(code.trim().parse().unwrap_or(1));
    }
}
