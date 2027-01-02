//! One daemon at a time, whichever engine holds the install.

use std::time::Duration;

use sb_js::Regex;

use super::common::Engine;
use super::daemons::{Place, Process, ran};
use super::world::free_port;

const ENGINES: [Engine; 2] = [Engine::Node, Engine::Rust];

fn masked(text: &str) -> String {
    let mut out = text.to_owned();
    for (pattern, with) in [
        (r"PID \d+", "PID <pid>"),
        (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "<time>"),
    ] {
        let mut regex = Regex::new(pattern, "g").unwrap();
        out = regex.replace_with(&out, |_| with.to_owned()).unwrap();
    }
    out
}

fn start(place: &Place, engine: Engine, web: u16) -> Process {
    let mut command = place.command(engine, "project", web, &["start", "--channel", "web"]);
    // A start asks whether its ports are free before it asks for the lock: two starts at one moment
    // that shared a dashboard port would each see the other's question.
    command.env("DASHBOARD_PORT", free_port().to_string());
    Process::spawn(command)
}

/// The start of `engine` that is refused: what it said on standard error.
fn refused(place: &Place, engine: Engine) -> String {
    let (code, _, err) = ran(place.command(
        engine,
        "project",
        free_port(),
        &["start", "--channel", "web"],
    ));
    assert_eq!(code, Some(1), "{engine:?} was not refused: {err}");
    err
}

/// A start while the other engine holds the runtime is refused with the original's words.
pub fn a_second_start_is_refused() {
    let mut words = Vec::new();
    for holder in ENGINES {
        let place = Place::new();
        let web = free_port();
        let mut first = start(&place, holder, web);
        first.up(web);
        for second in ENGINES {
            let said = masked(&refused(&place, second));
            assert!(
                said.contains("Strada is already running for this install (PID <pid>, channel web, started <time>).")
                    && said.contains("Use `strada restart` to replace it or `strada kill` to stop it first."),
                "{second:?} against {holder:?}: {said}"
            );
            words.push((holder, second, said));
        }
        assert!(
            first.ended().is_none(),
            "the holder ended: {}",
            first.stderr()
        );
    }
    let original = words[0].2.clone();
    for (holder, second, said) in &words {
        assert_eq!(said, &original, "{second:?} against {holder:?}");
    }
    println!("lock: a second start is refused in the original's words, all four pairs");
}

/// A lock whose writer was killed is taken over by either engine.
pub fn a_lock_left_by_a_kill_is_taken_over() {
    for holder in ENGINES {
        for next in ENGINES {
            let place = Place::new();
            let web = free_port();
            let mut first = start(&place, holder, web);
            first.up(web);
            first.signal("-KILL");
            first.end();
            assert!(!place.locks().is_empty(), "the kill left no lock");
            let web = free_port();
            let mut second = start(&place, next, web);
            second.up(web);
            second.signal("-TERM");
            assert_eq!(
                second.end(),
                Some(0),
                "{next:?} after {holder:?}: {}",
                second.stderr()
            );
        }
    }
    println!("lock: a lock left by a kill is taken over, all four pairs");
}

/// A lock of another host is taken over once it has gone a minute without a refresh, and holds
/// before that, in the same words from either engine.
pub fn a_lock_of_another_host() {
    for writer in ENGINES {
        let place = Place::new();
        let web = free_port();
        let mut first = start(&place, writer, web);
        first.up(web);
        first.signal("-KILL");
        first.end();
        let locks = place.locks();
        let foreign: Vec<(String, String)> = locks
            .iter()
            .map(|file| {
                let text = std::fs::read_to_string(file).unwrap();
                let mut host = Regex::new(r#""host":"[^"]*""#, "").unwrap();
                let text = host
                    .replace_with(&text, |_| r#""host":"elsewhere""#.to_owned())
                    .unwrap();
                (file.clone(), text)
            })
            .collect();
        for (file, text) in &foreign {
            std::fs::write(file, text).unwrap();
        }
        let mut said = Vec::new();
        for next in ENGINES {
            said.push(masked(&refused(&place, next)));
        }
        assert!(
            said[0].contains("on elsewhere, in another container or host"),
            "{}",
            said[0]
        );
        assert_eq!(said[0], said[1], "written by {writer:?}");
        // Then it has not been refreshed for a while.
        for (file, _) in &foreign {
            let old = std::time::SystemTime::now() - Duration::from_secs(3600);
            let file = std::fs::File::options().write(true).open(file).unwrap();
            file.set_modified(old).unwrap();
        }
        for next in ENGINES {
            for (file, text) in &foreign {
                std::fs::write(file, text).unwrap();
                let old = std::time::SystemTime::now() - Duration::from_secs(3600);
                let handle = std::fs::File::options().write(true).open(file).unwrap();
                handle.set_modified(old).unwrap();
            }
            let web = free_port();
            let mut second = start(&place, next, web);
            second.up(web);
            second.signal("-TERM");
            assert_eq!(second.end(), Some(0), "{}", second.stderr());
        }
    }
    println!("lock: a lock of another host holds while fresh and is taken over when old");
}

/// Two starts at one moment: one serves, the other is refused in one of the original's words.
pub fn two_starts_at_once(rounds: usize) {
    for round in 0..rounds {
        for (a, b) in [
            (Engine::Node, Engine::Rust),
            (Engine::Rust, Engine::Node),
            (Engine::Rust, Engine::Rust),
        ] {
            let place = Place::new();
            let (web_a, web_b) = (free_port(), free_port());
            let mut one = start(&place, a, web_a);
            let mut two = start(&place, b, web_b);
            let began = std::time::Instant::now();
            let (code_one, code_two) = loop {
                let (x, y) = (one.ended(), two.ended());
                if x.is_some() || y.is_some() {
                    break (x, y);
                }
                if began.elapsed() >= sb_replay::shadow::PATIENCE {
                    panic!(
                        "neither start was refused: {} / {}",
                        one.stderr(),
                        two.stderr()
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            assert!(
                code_one.is_none() || code_two.is_none(),
                "both ended: {} / {}",
                one.stderr(),
                two.stderr()
            );
            let (loser, winner, web) = if code_one.is_some() {
                (&mut one, &mut two, web_b)
            } else {
                (&mut two, &mut one, web_a)
            };
            assert_eq!(loser.end(), Some(1), "{}", loser.stderr());
            let said = loser.stderr();
            assert!(
                said.contains("Strada is already running for this install")
                    || said.contains("is taking over this install's stale runtime lock"),
                "round {round}, {a:?}/{b:?}: {said}"
            );
            winner.up(web);
            winner.signal("-TERM");
            assert_eq!(winner.end(), Some(0), "{}", winner.stderr());
        }
    }
    println!("lock: of two starts at one moment one serves and one is refused ({rounds} rounds)");
}

pub fn all() {
    a_second_start_is_refused();
    a_lock_left_by_a_kill_is_taken_over();
    a_lock_of_another_host();
    two_starts_at_once(2);
}
