//! `agents/autonomy/run-design-doc.ts`: the design document a run is held to, when the run
//! serves a campaign.

use std::future::Future;

use sb_rt::{ambient_of, ambient_scope, with_ambient};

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

/// `withRunDesignDoc(doc, fn)` of a synchronous `fn`.
pub fn run_design_doc_scope<R>(doc: Option<RunDesignDoc>, run: impl FnOnce() -> R) -> R {
    ambient_scope(Current(doc), run)
}

/// The design document of the run in progress; `None` when it serves no campaign.
pub fn current_run_design_doc() -> Option<RunDesignDoc> {
    ambient_of::<Current>().and_then(|current| current.0.clone())
}
