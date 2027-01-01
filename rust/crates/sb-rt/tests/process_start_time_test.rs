//! `src/core/process-start-time.test.ts`.

#![allow(clippy::unwrap_used)]

use std::fs;
#[cfg(unix)]
use std::process::Command;

use sb_replay::TempDir;
use sb_rt::core::process_start_time::read_process_boot_start_on;
#[cfg(unix)]
use sb_rt::core::process_start_time::read_process_start_time;

#[cfg(unix)]
const LOCALIZED: [&str; 3] = ["tr_TR.UTF-8", "de_DE.UTF-8", "ja_JP.UTF-8"];
#[cfg(unix)]
const CHILD: &str = "SB_START_TIME_OF";

/// The environment is the process's: each language is a child of this test's own binary.
#[cfg(unix)]
#[test]
fn reads_a_start_time_whatever_language_the_shell_speaks() {
    if let Ok(pid) = std::env::var(CHILD) {
        let started = read_process_start_time(pid.parse().unwrap()).unwrap();
        println!("started {started}");
        return;
    }
    let pid = std::process::id().to_string();
    let lstart = Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid])
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    let in_c = sb_js::date::parse(String::from_utf8_lossy(&lstart.stdout).trim());
    assert!(in_c.is_finite());
    for locale in LOCALIZED {
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "reads_a_start_time_whatever_language_the_shell_speaks",
                "--nocapture",
            ])
            .env(CHILD, &pid)
            .envs([("LANG", locale), ("LC_ALL", locale), ("LC_TIME", locale)])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        let started: f64 = out
            .split("started ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .unwrap()
            .parse()
            .unwrap();
        // ps prints whole seconds; /proc (Linux) counts ticks.
        assert!(
            (started - in_c).abs() < 1_000.0,
            "{locale}: {started} {in_c}"
        );
    }
}

fn fake_proc(pid: u32, comm: &str, start_ticks: u32) -> TempDir {
    let root = TempDir::new().unwrap();
    fs::create_dir_all(root.join("sys/kernel/random")).unwrap();
    fs::write(
        root.join("sys/kernel/random/boot_id"),
        "6f1c2d3e-0000-4000-8000-000000000001\n",
    )
    .unwrap();
    fs::create_dir(root.join(&pid.to_string())).unwrap();
    // Fields 4..21 are irrelevant here; starttime is field 22.
    let middle: Vec<String> = (4..22).map(|i| i.to_string()).collect();
    fs::write(
        root.join(&format!("{pid}/stat")),
        format!(
            "{pid} ({comm}) S {} {start_ticks} 1000 200\n",
            middle.join(" ")
        ),
    )
    .unwrap();
    root
}

#[test]
fn is_the_boot_id_and_the_clock_ticks_since_boot_at_which_the_pid_started_linux() {
    let root = fake_proc(4242, "node (x) y", 987_654);
    assert_eq!(
        read_process_boot_start_on(true, 4242.0, &root.path()).as_deref(),
        Some("6f1c2d3e-0000-4000-8000-000000000001:987654")
    );
    assert_eq!(read_process_boot_start_on(true, 4243.0, &root.path()), None);
}

#[test]
fn is_null_where_there_is_no_proc_to_count_from() {
    let root = fake_proc(4242, "node", 1);
    assert_eq!(
        read_process_boot_start_on(false, 4242.0, &root.path()),
        None
    );
}
