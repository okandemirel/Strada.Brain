//! W12-APP1: Node names a socket of a family the machine lacks `EAFNOSUPPORT`, as it was seen
//! connecting to an IPv4-mapped address on a Linux without IPv6.
#![cfg(unix)]

use std::io;

#[test]
fn an_address_family_the_system_lacks_has_nodes_name() {
    let error = io::Error::from_raw_os_error(libc::EAFNOSUPPORT);
    assert_eq!(sb_log::node_fs::code(&error), "EAFNOSUPPORT");
}
