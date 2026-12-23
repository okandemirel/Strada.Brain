//! The state the libraries have to reach: `Rc`, so neither `Send` nor `Sync`.

use std::future::Future;

use sb_rt::{Owned, Task, detach, sleep, start};

pub type State = Owned<Vec<String>>;

pub fn state() -> State {
    Owned::new(Vec::new())
}

pub fn note(state: &State, line: impl Into<String>) {
    state.with(|lines| lines.push(line.into()));
}

pub fn lines(state: &State) -> Vec<String> {
    state.with(|lines| lines.clone())
}

/// Runs a test on the kernel and fails it if it hangs or a detached task fails.
pub fn spine(test: impl Future<Output = ()> + 'static) {
    let failures = Owned::new(Vec::<String>::new());
    let seen = failures.clone();
    let hooks = sb_rt::Hooks {
        rejection: Box::new(move |name, thrown| {
            seen.with(|all| all.push(format!("{name}: {}", thrown.0)));
        }),
        ..sb_rt::Hooks::default()
    };
    let finished = sb_rt::run_with(hooks, async move {
        let done: Task<bool> = Task::pending();
        let body = done.clone();
        start(async move {
            test.await;
            body.settle(true);
        });
        let late = done.clone();
        detach("deadline", async move {
            sleep(20_000.0).await;
            late.settle(false);
            Ok(())
        });
        done.await
    });
    assert!(matches!(finished, Ok(true)), "timed out");
    failures.with(|all| assert!(all.is_empty(), "{all:?}"));
}
