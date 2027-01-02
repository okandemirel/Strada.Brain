//! Temporary: what Windows says below a link to itself.

#[cfg(windows)]
#[test]
fn probe() {
    let dir = std::env::temp_dir().join(format!("sbprobe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::os::windows::fs::symlink_file("loop", dir.join("loop")).unwrap();
    for below in ["loop", "loop\\c", "loop\\c\\d"] {
        let at = dir.join(below);
        println!("PROBE-RUST {below} mkdir {:?}", std::fs::create_dir(&at).err().and_then(|e| e.raw_os_error()));
        println!("PROBE-RUST {below} stat {:?}", std::fs::metadata(&at).err().and_then(|e| e.raw_os_error()));
        println!(
            "PROBE-RUST {below} promised {:?}",
            sb_log::node_fs::make_dirs_promised(at.to_str().unwrap(), 0o777).err()
        );
    }
}
