//! W10-WIN3: which wrapper script `strada` says it was run through, as `src/index.ts` reads it.

use sb_app::index::wrapper;

#[test]
fn each_system_names_its_wrapper() {
    let unix = sb_js::path::join(&["/i", "strada"]);
    assert_eq!(wrapper(false, "/i", Some("C:\\x.cmd")), ("posix", unix));
    for none in [None, Some("")] {
        let own = "C:\\i\\strada.ps1".to_owned();
        assert_eq!(wrapper(true, "C:\\i", none), ("powershell", own));
    }
    // The last is the checkout's `strada`, a shell script, as Git Bash hands its path on.
    for (handed, kind) in [
        ("D:\\a\\strada.CMD", "cmd"),
        ("D:\\a\\s.ps1", "powershell"),
        ("D:/a/strada", "posix"),
    ] {
        assert_eq!(
            wrapper(true, "C:\\i", Some(handed)),
            (kind, handed.to_owned())
        );
    }
}

/// `cmd /c start` is given its arguments as they are: quoted once more, `cmd` would write to
/// another name, or to none.
#[cfg(windows)]
#[test]
fn a_detached_program_gets_verbatim_arguments() {
    use sb_app::core::terminal_wizard::{Commands, SystemCommands};
    use sb_log::runtime_paths::Env;

    let temp = tempfile::TempDir::new().unwrap();
    let file = temp.path().join("said here.txt");
    let env: Env = std::env::vars().collect();
    let write = format!("echo a^&b> \"{}\"", file.to_str().unwrap());
    let args = ["/d".to_owned(), "/c".to_owned(), write];
    SystemCommands
        .spawn_detached("cmd.exe", &args, &env, true)
        .unwrap();
    // The program runs on its own: looked for up to 3000 times.
    let mut said = String::new();
    for _ in 0..3000 {
        said = std::fs::read_to_string(&file).unwrap_or_default();
        if said == "a&b\r\n" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(said, "a&b\r\n");
}
