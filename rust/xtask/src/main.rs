use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let code = xtask::support::run(&args);
    // Windows' exit codes are not cut to a byte.
    if cfg!(windows) {
        std::process::exit(code);
    }
    ExitCode::from(u8::try_from(code & 0xff).unwrap_or(1))
}
