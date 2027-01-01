//! Which `tar` the restores of these tests find on Windows.

/// `restore.mjs` starts the `tar` of the `PATH`, and so does the port. In the shell the Windows
/// run uses, Git's GNU tar comes first, and it reads `C:\…` as a file on a host `C`. The system's
/// folder is put before it, as `npm test` finds it there; the children of a test inherit it.
#[allow(unsafe_code, clippy::disallowed_methods, clippy::unwrap_used)]
pub fn the_systems_tar_first() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let system = std::env::var("SystemRoot").unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        // SAFETY: the environment's functions on Windows are safe to call from any thread.
        unsafe { std::env::set_var("PATH", format!("{system}\\System32;{path}")) };
    });
}
