//! `os.networkInterfaces()` where the system refuses it. Alone in its file: it takes the file
//! descriptors of the whole process.

// Test code may unwrap.
#![allow(clippy::unwrap_used, unsafe_code)]
#![cfg(target_os = "linux")]

use sb_extensions::skills::bundled::system_info::{Machine, SystemMachine};

/// Node 26 with every descriptor open.
#[test]
fn words_a_refusal_as_node_does() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls only read or fill the struct.
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit), 0);
        limit.rlim_cur = 0;
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit), 0);
    }
    let refused = SystemMachine.network_interfaces().unwrap_err();
    assert_eq!(refused.name, "SystemError");
    assert_eq!(refused.code.as_deref(), Some("ERR_SYSTEM_ERROR"));
    assert_eq!(
        refused.message,
        "A system error occurred: uv_interface_addresses returned Unknown system error 24 \
         (Unknown system error 24)"
    );
}
