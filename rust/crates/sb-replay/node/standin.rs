//! The Windows form of a `#!/bin/sh` stand-in: `<name>.exe` is a copy of this program, which runs
//! `<name>.sh` beside it with Git's `sh`. A program that is looked up by name must be an `.exe` or
//! `.com` there. Compiled by `sb_replay::stand_in` and `rust/ci/record-windows.mjs`, with
//! `SB_SH` naming that `sh.exe`. Test code only.

#[cfg(windows)]
fn main() {
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::process::Command;

    // What the caller kills is this process: the job takes the `sh` and its children with it.
    #[repr(C)]
    #[derive(Default)]
    struct Limits {
        basic: [u64; 2],
        flags: u32,
        rest: [usize; 2],
        processes: u32,
        affinity: usize,
        classes: [u32; 2],
        io: [u64; 6],
        memory: [usize; 4],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security: *const u8, name: *const u16) -> isize;
        fn SetInformationJobObject(job: isize, class: i32, info: *const Limits, size: u32) -> i32;
        fn AssignProcessToJobObject(job: isize, process: isize) -> i32;
    }

    let exe = std::env::current_exe().expect("this program's path");
    let sh = Path::new(env!("SB_SH"));
    let mut path = sh.parent().expect("a folder").as_os_str().to_owned();
    if let Some(rest) = std::env::var_os("PATH") {
        path.push(";");
        path.push(rest);
    }
    let slashed = |path: &Path| path.to_string_lossy().replace('\\', "/");
    let beside = exe.with_extension("sh");
    // A copy that was taken alone runs the script appended to it, under its own name.
    let script: Vec<String> = if beside.exists() {
        vec![slashed(&beside)]
    } else {
        // Written so that the mark itself is in no copy of this program but at its end.
        let mark = ["\n#!SB-", "CARRIED\n"].concat();
        let bytes = std::fs::read(&exe).expect("this program");
        let at = bytes
            .windows(mark.len())
            .rposition(|w| w == mark.as_bytes())
            .expect("a script beside or within");
        let carried = String::from_utf8_lossy(&bytes[at + mark.len()..]).into_owned();
        vec!["-c".to_owned(), carried, slashed(&exe)]
    };
    // SAFETY: the arguments are null or point at a live value of the size given.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    let limits = Limits {
        // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        flags: 0x2000,
        ..Limits::default()
    };
    // SAFETY: as above; 9 is JobObjectExtendedLimitInformation.
    unsafe { SetInformationJobObject(job, 9, &limits, std::mem::size_of::<Limits>() as u32) };
    let mut child = Command::new(sh)
        .args(script)
        .args(std::env::args_os().skip(1))
        .env("PATH", path)
        // A GNU `tar` reads `C:` as the name of another machine.
        .env("TAR_OPTIONS", "--force-local")
        .spawn()
        .expect("sh");
    // SAFETY: both handles are open.
    unsafe { AssignProcessToJobObject(job, child.as_raw_handle() as isize) };
    let status = child.wait().expect("sh's end");
    std::process::exit(status.code().unwrap_or(1));
}

#[cfg(not(windows))]
fn main() {}
