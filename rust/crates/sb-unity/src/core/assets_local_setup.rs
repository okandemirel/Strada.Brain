//! `strada assets-local-setup`: the menu of free, open-weights generation models, gated by what
//! this device can run.

use std::io::{BufRead as _, Write as _};
use std::rc::Rc;

use sb_js::JsString;
use sb_rt::{Task, start};

use crate::assets_local::local_model_runner::{LocalModelRunner, Outcome, Progress};
use crate::assets_local::model_catalog::{
    DeviceCapability, LocalModelSpec, catalog_for_device, get_model_spec, probe_device,
    supported_models,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssetsLocalSetupOptions {
    pub model: Option<String>,
    pub all_supported: Option<bool>,
    /// Skips the interactive prompt.
    pub non_interactive: Option<bool>,
}

/// The runner surface the command touches.
pub trait SetupRunner {
    fn is_model_installed(&self, model_id: &str) -> bool;
    fn install(&self, spec: LocalModelSpec, on_progress: Progress) -> Task<Outcome>;
}

impl SetupRunner for LocalModelRunner {
    fn is_model_installed(&self, model_id: &str) -> bool {
        LocalModelRunner::is_model_installed(self, model_id)
    }

    fn install(&self, spec: LocalModelSpec, on_progress: Progress) -> Task<Outcome> {
        LocalModelRunner::install(self, spec, on_progress)
    }
}

type Said = Rc<dyn Fn(&str)>;
type Asked = Rc<dyn Fn(&str) -> Task<String>>;

/// `console.log`, `console.error` and `readline.question`.
#[derive(Clone)]
pub struct SetupConsole {
    pub log: Said,
    pub error: Said,
    pub question: Asked,
}

impl Default for SetupConsole {
    fn default() -> Self {
        SetupConsole {
            // A closed pipe is not the command's failure.
            log: Rc::new(|line| {
                let _ = writeln!(std::io::stdout(), "{line}");
            }),
            error: Rc::new(|line| {
                let _ = writeln!(std::io::stderr(), "{line}");
            }),
            question: Rc::new(ask_stdin),
        }
    }
}

/// One line of standard input. A closed input leaves the question unanswered.
fn ask_stdin(prompt: &str) -> Task<String> {
    let mut out = std::io::stdout();
    let _ = write!(out, "{prompt}").and_then(|()| out.flush());
    let answer = Task::pending();
    let mut line = String::new();
    if std::io::stdin()
        .lock()
        .read_line(&mut line)
        .is_ok_and(|n| n > 0)
    {
        answer.settle(line);
    }
    answer
}

/// What the command runs against.
#[derive(Clone)]
pub struct SetupWorld {
    pub device: DeviceCapability,
    pub runner: Rc<dyn SetupRunner>,
    pub console: SetupConsole,
}

impl Default for SetupWorld {
    fn default() -> Self {
        SetupWorld {
            device: probe_device(),
            runner: Rc::new(LocalModelRunner::default()),
            console: SetupConsole::default(),
        }
    }
}

/// Returns the exit code.
pub async fn run_assets_local_setup(options: AssetsLocalSetupOptions, world: SetupWorld) -> i32 {
    let SetupWorld {
        device,
        runner,
        console,
    } = world;
    let (log, error) = (&console.log, &console.error);
    let catalog = catalog_for_device(device);

    log(&format!(
        "Device: {} GB RAM, {}",
        sb_js::number::number_to_string(device.total_ram_gb),
        if device.apple_silicon {
            "Apple Silicon (MPS)"
        } else {
            "not Apple Silicon"
        }
    ));
    if !device.apple_silicon {
        log(
            "Local generation on this catalog targets Apple Silicon (MPS). The procedural \
             generators and owned packages still work everywhere.",
        );
        return 1;
    }
    log("");
    log("Model catalog (free, open-weights):");
    for (spec, fits) in &catalog {
        let mark = if *fits { "✓" } else { "✗" };
        let installed = if runner.is_model_installed(&spec.id) {
            " [installed]"
        } else {
            ""
        };
        let why = if *fits {
            String::new()
        } else {
            format!(
                "  (needs ≥{} GB RAM)",
                sb_js::number::number_to_string(spec.min_ram_gb)
            )
        };
        log(&format!(
            "  {mark} {:<13} {:<13} {:<14} {}{why}{installed}",
            spec.id,
            spec.kind.as_str(),
            spec.license,
            spec.blurb
        ));
    }
    log("");

    let supported = supported_models(device);
    if supported.is_empty() {
        log("No model fits this device. The procedural generators remain your floor.");
        return 1;
    }

    let mut to_install: Vec<String> = if options.all_supported == Some(true) {
        supported.iter().map(|m| m.id.clone()).collect()
    } else {
        Vec::new()
    };
    if let Some(model) = options.model.as_deref().filter(|m| !m.is_empty()) {
        let Some(spec) = get_model_spec(model) else {
            let ids: Vec<&str> = catalog.iter().map(|(m, _)| m.id.as_str()).collect();
            error(&format!(
                "Unknown model '{model}'. Choose from: {}",
                ids.join(", ")
            ));
            return 1;
        };
        if !supported.iter().any(|m| m.id == spec.id) {
            error(&format!(
                "'{}' is not supported on this device (needs ≥{} GB RAM on Apple Silicon).",
                spec.id,
                sb_js::number::number_to_string(spec.min_ram_gb)
            ));
            return 1;
        }
        to_install = vec![spec.id.clone()];
    }

    if to_install.is_empty() {
        if options.non_interactive == Some(true) {
            log("Nothing to do. Pass --model <id> or --all-supported.");
            return 0;
        }
        log("Which model should be installed? (smallest first is usually right)");
        for (at, spec) in supported.iter().enumerate() {
            log(&format!("  {}) {} — {}", at + 1, spec.id, spec.blurb));
        }
        let prompt = format!(
            "Pick 1-{} (or a model id, empty to skip): ",
            supported.len()
        );
        let answer = (console.question)(&prompt).await;
        let answer = sb_js::trim(&answer);
        if answer.is_empty() {
            log("Skipped. The procedural generators remain your floor.");
            return 0;
        }
        let picked = if answer.bytes().all(|b| b.is_ascii_digit()) {
            // `supported[Number(answer) - 1]`.
            answer
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|at| supported.get(at))
        } else {
            supported.iter().find(|m| m.id == answer)
        };
        let Some(picked) = picked else {
            error(&format!("'{answer}' is not on the supported list."));
            return 1;
        };
        to_install = vec![picked.id.clone()];
    }

    let mut failures = 0;
    for id in to_install {
        let Some(spec) = get_model_spec(&id) else {
            continue;
        };
        log(&format!(
            "\nInstalling {} (~{} GB)…",
            spec.label,
            sb_js::number::number_to_string(spec.disk_gb)
        ));
        let heard = Rc::clone(log);
        let progress: Progress = Some(Rc::new(move |line: &str| heard(&format!("  {line}"))));
        let (runner, spec) = (Rc::clone(&runner), spec.clone());
        let result = start(async move { runner.install(spec, progress).await }).await;
        if result.ok {
            log(&format!("  ✓ {}", shown(&result.detail)));
        } else {
            error(&format!("  ✗ {}", shown(&result.detail)));
            failures += 1;
        }
    }
    i32::from(failures > 0)
}

/// What the console prints of a string: a lone surrogate as U+FFFD.
fn shown(text: &JsString) -> String {
    text.to_string_lossy()
}
