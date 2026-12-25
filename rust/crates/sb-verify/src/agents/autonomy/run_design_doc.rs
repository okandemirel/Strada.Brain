//! `agents/autonomy/run-design-doc.ts`: the design document a run is held to, when the run
//! serves a campaign.

use std::future::Future;

use sb_rt::{ambient_of, with_ambient};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunDesignDoc {
    pub text: Option<String>,
    /// The project-relative file that holds `text`; absent when no file in the project does (a
    /// text-only campaign), so an ask never sends a run to look.
    pub path: Option<String>,
}

/// What a chain holds: `None` is `run(null, …)`, which hides the outer document.
struct Current(Option<RunDesignDoc>);

/// `withRunDesignDoc(doc, fn)` of an async `fn`: it, and what it starts, has the document.
pub fn with_run_design_doc<F: Future>(
    doc: Option<RunDesignDoc>,
    future: F,
) -> impl Future<Output = F::Output> {
    with_ambient(Current(doc), future)
}

/// The design document of the run in progress; `None` when it serves no campaign.
pub fn current_run_design_doc() -> Option<RunDesignDoc> {
    ambient_of::<Current>().and_then(|current| current.0.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_and_what_it_starts_have_its_document_and_none_hides_the_outer_one() {
        let doc = RunDesignDoc {
            text: Some("A harbour at dusk.".to_owned()),
            path: None,
        };
        let held = doc.clone();
        let seen = sb_rt::run(async move {
            let inner = with_run_design_doc(Some(held), async {
                sb_rt::set_immediate().await;
                let started = sb_rt::start(async { current_run_design_doc() }).await;
                let hidden = with_run_design_doc(None, async { current_run_design_doc() }).await;
                [started, hidden, current_run_design_doc()]
            })
            .await;
            (inner, current_run_design_doc())
        })
        .unwrap_or_default();
        assert_eq!(seen, ([Some(doc.clone()), None, Some(doc)], None));
    }
}
