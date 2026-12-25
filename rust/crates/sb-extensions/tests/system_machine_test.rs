//! `SystemMachine` against `node:os` on the machine the test runs on. The results are the system's
//! own, so they are read from Node at the time of the test and are not recorded.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::process::Command;

use sb_extensions::skills::bundled::system_info::{Machine, SystemMachine};
use sb_js::json::{self, Value};
use sb_replay::to_number;

const SCRIPT: &str = r#"const os = require("node:os");
process.stdout.write(JSON.stringify({
  uptime: os.uptime(), loadavg: os.loadavg(), cpus: os.cpus().map((c) => c.model),
  total: os.totalmem(), free: os.freemem(),
  interfaces: Object.entries(os.networkInterfaces()).map(([name, list]) =>
    [name, list.map((a) => [a.family, a.address, a.internal])]),
}));"#;

#[test]
fn reads_the_system_as_node_does() {
    let output = Command::new("node").args(["-e", SCRIPT]).output().unwrap();
    assert!(output.status.success());
    let node = json::parse(std::str::from_utf8(&output.stdout).unwrap()).unwrap();
    let number = |key: &str| to_number(node.get(key).unwrap());
    let machine = SystemMachine;

    assert!((machine.uptime().unwrap() - number("uptime")).abs() < 30.0);
    assert_eq!(machine.totalmem().unwrap(), number("total"));
    let cpus: Vec<Value> = machine
        .cpus()
        .unwrap()
        .iter()
        .map(|model| model.as_str().into())
        .collect();
    assert_eq!(Value::Array(cpus), *node.get("cpus").unwrap());
    // Free memory and load move between the two reads: only their scale is compared.
    let free = machine.freemem().unwrap();
    assert!(free > 0.0 && free <= number("total"));
    assert!(number("free") > 0.0);
    assert!(machine.loadavg().unwrap().iter().all(|load| *load >= 0.0));

    let interfaces: Vec<Value> = machine
        .network_interfaces()
        .unwrap()
        .into_iter()
        .map(|(name, addresses)| {
            let addresses = addresses
                .into_iter()
                .map(|a| {
                    Value::Array(vec![
                        a.family.as_str().into(),
                        a.address.as_str().into(),
                        Value::Bool(a.internal),
                    ])
                })
                .collect();
            Value::Array(vec![name.as_str().into(), Value::Array(addresses)])
        })
        .collect();
    assert_eq!(Value::Array(interfaces), *node.get("interfaces").unwrap());
}
