//! `npm_check_cwd` without a loaded configuration, in a process of its own: the working
//! directory is the process's.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod common;

use common::in_child;
use sb_channels::channels::npm_check_command::npm_check_cwd;

#[test]
fn without_a_configuration_it_is_the_working_directory_and_throws_where_that_is_gone() {
    let name = "without_a_configuration_it_is_the_working_directory_and_throws_where_that_is_gone";
    in_child(name, &[], &[], || {
        let dir = sb_replay::TempDir::new().unwrap();
        let gone = std::fs::canonicalize(dir.join("")).unwrap().join("gone");
        std::fs::create_dir(&gone).unwrap();
        std::env::set_current_dir(&gone).unwrap();
        assert_eq!(npm_check_cwd().unwrap(), gone.to_string_lossy());
        std::fs::remove_dir(&gone).unwrap();
        assert_eq!(
            npm_check_cwd().unwrap_err().message,
            "ENOENT: process.cwd failed with error no such file or directory, the current \
             working directory was likely removed without changing the working directory, uv_cwd"
        );
    });
}
