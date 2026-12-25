//! What the ported cases share.

#![allow(dead_code, unused_imports, clippy::unwrap_used)]

use std::path::Path;

pub use sb_replay::TempDir;

pub fn put(root: &str, rel: &str, body: &str) -> String {
    let file = format!("{root}/{rel}");
    std::fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
    std::fs::write(&file, body).unwrap();
    file
}

pub fn read(root: &str, rel: &str) -> String {
    std::fs::read_to_string(format!("{root}/{rel}")).unwrap()
}

pub fn exists(root: &str, rel: &str) -> bool {
    Path::new(&format!("{root}/{rel}")).exists()
}

pub fn mkdir(root: &str, rel: &str) {
    std::fs::create_dir_all(format!("{root}/{rel}")).unwrap();
}

pub fn link(to: &str, at: &str) {
    std::os::unix::fs::symlink(to, at).unwrap();
}

pub fn run<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(main).unwrap()
}
