//! `skills/bundled/system-info/system-info.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod ext2;

use std::rc::Rc;

use ext2::{Facts, call, named, on_runtime};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_extensions::skills::bundled::github_utils::ExecFile;
use sb_extensions::skills::bundled::system_info::{Machine, tools};
use sb_js::JsString;
use sb_js::json::{self, Object};
use sb_proc::utils::execFileNoThrow::ExecFileResult;
use sb_rt::Task;

/// The mocked `df`.
fn df(exit_code: i32, stdout: &str, stderr: &str) -> ExecFile {
    let result = ExecFileResult {
        exit_code,
        stdout: JsString::from(stdout),
        stderr: JsString::from(stderr),
        timed_out: None,
    };
    Rc::new(move |_, _, _, _| {
        let task = Task::pending();
        task.settle(Ok(result.clone()));
        task
    })
}

/// Runs a tool over the mocked `node:os`, written as JSON.
async fn run(name: &str, os: &str, exec: ExecFile) -> (String, bool) {
    let machine: Rc<dyn Machine> = Rc::new(Facts(json::parse(os).unwrap()));
    let tool = named(tools(&machine, &exec), name);
    call(&tool, Object::new(), ToolContext::default()).await
}

async fn read(name: &str, os: &str) -> (String, bool) {
    run(name, os, df(0, "", "")).await
}

const GB: u64 = 1024 * 1024 * 1024;

fn memory(cpus: &str, total: u64, free: u64) -> String {
    format!(
        r#"{{"cpus":{cpus},"total":{},"free":{}}}"#,
        total * GB,
        free * GB
    )
}

#[test]
fn returns_formatted_uptime_and_load_averages() {
    on_runtime(async {
        // 2 days, 2 hours, 55 minutes, 42 seconds.
        let os = r#"{"uptime":183342,"loadavg":[1.5,2.0,1.8]}"#;
        let (content, _) = read("system_uptime", os).await;
        assert!(content.contains("2d 2h 55m 42s") && content.contains("1.50 / 2.00 / 1.80"));
    });
}

#[test]
fn formats_short_uptime_without_days_hours() {
    on_runtime(async {
        let os = r#"{"uptime":310,"loadavg":[0.1,0.2,0.3]}"#;
        let (content, _) = read("system_uptime", os).await;
        assert!(content.contains("5m 10s"));
        let line = content.split('\n').next().unwrap();
        assert!(!line.contains("d ") && !line.contains("h "));
    });
}

#[test]
fn formats_zero_uptime_as_just_seconds() {
    on_runtime(async {
        let os = r#"{"uptime":0,"loadavg":[0,0,0]}"#;
        assert!(read("system_uptime", os).await.0.contains("0s"));
    });
}

#[test]
fn returns_cpu_memory_and_disk_info() {
    on_runtime(async {
        let os = memory(
            r#"["Apple M1 Pro","Apple M1 Pro","Apple M1 Pro","Apple M1 Pro"]"#,
            16,
            8,
        );
        let exec = df(
            0,
            "Filesystem     Size   Used  Avail Capacity  Mounted on\n/dev/disk1s1  466Gi  200Gi  250Gi    45%    /\n",
            "",
        );
        let (content, _) = run("system_resources", &os, exec).await;
        for part in [
            "Apple M1 Pro",
            "4 cores",
            "16.00 GB total",
            "8.00 GB free",
            "8.00 GB used",
            "Disk:",
            "/dev/disk1s1",
        ] {
            assert!(content.contains(part), "{content}");
        }
    });
}

#[test]
fn shows_disk_as_unavailable_when_df_fails() {
    on_runtime(async {
        let os = memory(r#"["Intel i7"]"#, 32, 16);
        let (content, _) = run("system_resources", &os, df(1, "", "df: error")).await;
        assert!(content.contains("Intel i7") && content.contains("1 cores"));
        assert!(content.contains("Disk: unavailable"));
    });
}

#[test]
fn handles_unknown_cpu_model_gracefully() {
    on_runtime(async {
        let os = memory("[]", 4, 1);
        let exec = df(0, "Filesystem\n/dev/sda1\n", "");
        let (content, _) = run("system_resources", &os, exec).await;
        assert!(content.contains("Unknown") && content.contains("0 cores"));
    });
}

#[test]
fn returns_external_network_interfaces() {
    on_runtime(async {
        let os = r#"{"interfaces":[
            ["en0",[["IPv4","192.168.1.100",false],["IPv6","fe80::1",false]]],
            ["lo0",[["IPv4","127.0.0.1",true]]]]}"#;
        let (content, _) = read("system_network", os).await;
        assert!(content.contains("en0: IPv4 192.168.1.100"));
        assert!(content.contains("en0: IPv6 fe80::1"));
        assert!(!content.contains("127.0.0.1") && !content.contains("lo0"));
    });
}

#[test]
fn returns_message_when_no_external_interfaces_found() {
    on_runtime(async {
        let os = r#"{"interfaces":[["lo0",[["IPv4","127.0.0.1",true]]]]}"#;
        let (content, _) = read("system_network", os).await;
        assert!(content.contains("No external network interfaces found"));
    });
}

#[test]
fn handles_empty_network_interfaces() {
    on_runtime(async {
        let (content, _) = read("system_network", r#"{"interfaces":[]}"#).await;
        assert!(content.contains("No external network interfaces found"));
    });
}

/// `os.networkInterfaces()` never names an interface with no list here: [`Machine`] cannot say
/// `null`, so the interface without addresses is one with an empty list.
#[test]
fn handles_null_interface_values_gracefully() {
    on_runtime(async {
        let os = r#"{"interfaces":[["en0",[]],["en1",[["IPv4","10.0.0.5",false]]]]}"#;
        let (content, _) = read("system_network", os).await;
        assert!(content.contains("en1: IPv4 10.0.0.5") && !content.contains("en0"));
    });
}

#[test]
fn returns_is_error_when_the_os_call_throws() {
    on_runtime(async {
        for (name, call_that_throws, message) in [
            ("system_uptime", "uptime", "uptime unavailable"),
            ("system_resources", "cpus", "cpus unavailable"),
            (
                "system_network",
                "networkInterfaces",
                "uv_interface_addresses failed",
            ),
        ] {
            let os = format!(r#"{{"throws":["{call_that_throws}","{message}"]}}"#);
            let (content, error) = read(name, &os).await;
            assert!(content.contains("Error") && error, "{name}: {content}");
        }
    });
}

#[test]
fn does_not_flag_a_successful_read() {
    on_runtime(async {
        let os = r#"{"uptime":60,"loadavg":[0,0,0]}"#;
        assert!(!read("system_uptime", os).await.1);
    });
}
