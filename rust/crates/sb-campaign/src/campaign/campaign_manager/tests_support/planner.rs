//! The one fake planner: the `planner` object of `campaign-manager.test.ts`'s `beforeEach`, and
//! the variations its cases and the other original files make of it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_acceptance::campaign::types::{MilestoneLadder, MilestonePlan, PlannedLadder};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::LocalFuture;
use sb_js::JsString;

use super::js;
use crate::Error;
use crate::campaign::campaign_manager::planning::CampaignPlanning;
use crate::campaign::campaign_planner::{
    CoverageGaps, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
};

/// `LADDER`.
pub(crate) const LADDER: [(&str, &str); 3] = [
    (
        "Sprint A — Foundations",
        "build the foundations, verify compile",
    ),
    ("Sprint B — Orchards", "build the orchards, PlayMode green"),
    (
        "Sprint C — Delivery",
        "integrate, full suite, DELIVERY REPORT",
    ),
];

pub(crate) fn plan(title: &str, prompt: &str) -> MilestonePlan {
    MilestonePlan {
        title: js(title),
        prompt: js(prompt),
        covered_sections: Vec::new(),
        deliverables: Vec::new(),
    }
}

/// What `mockResolvedValue` gives for a ladder of titles and prompts. The original's mock names
/// no size, so the manager takes the number of milestones for both bounds; the port's ladder
/// always carries them.
pub(crate) fn planned(milestones: &[(&str, &str)]) -> PlannedLadder {
    PlannedLadder {
        ladder: MilestoneLadder {
            milestones: milestones
                .iter()
                .map(|(title, prompt)| plan(title, prompt))
                .collect(),
            excluded: Vec::new(),
        },
        uncovered_sections: Vec::new(),
        total_sections: 0.0,
        min_milestones: milestones.len() as f64,
        max_milestones: milestones.len() as f64,
    }
}

pub(crate) fn gaps(closed: &[String], open: &[String], unasked: &[String]) -> CoverageGaps {
    let all = |list: &[String]| list.iter().map(|t| js(t)).collect();
    CoverageGaps {
        closed: all(closed),
        open: all(open),
        unasked: all(unasked),
    }
}

type Answer<T> = LocalFuture<'static, Result<T, Error>>;

/// `vi.fn().mockResolvedValue(value)`.
pub(crate) fn ready<T: 'static>(value: T) -> Answer<T> {
    Box::pin(async move { Ok(value) })
}

type Plan = Rc<dyn Fn(&str) -> Answer<PlannedLadder>>;
type Audit = Rc<dyn Fn(&str, &[CoverageMilestone]) -> Answer<Vec<String>>>;
type Resolve = Rc<dyn Fn(&str, &[String]) -> Answer<CoverageGaps>>;

/// `planMilestones`, `auditCoverage`, `resolveCoverageGaps` and `complete`. A method a case's
/// planner object does not have is `None` and fails as calling `undefined` does.
pub(crate) struct FakePlanner {
    /// `mockResolvedValue(...)` of `planMilestones`.
    pub(crate) ladder: RefCell<PlannedLadder>,
    /// `planMilestones` of a case's own, instead of `ladder`.
    pub(crate) plan: RefCell<Option<Plan>>,
    /// `mockResolvedValueOnce` / `mockRejectedValueOnce`, taken first.
    pub(crate) plan_once: RefCell<VecDeque<Result<PlannedLadder, Error>>>,
    pub(crate) audit: RefCell<Option<Audit>>,
    pub(crate) audit_once: RefCell<VecDeque<Result<Vec<JsString>, Error>>>,
    pub(crate) resolve: RefCell<Option<Resolve>>,
    /// `complete`'s answer; `None`: the planner has no `complete`.
    completion: Option<JsString>,
    /// The GDD text of each `planMilestones` call.
    pub(crate) plan_calls: RefCell<Vec<String>>,
    /// The scope gate's mode of each `planMilestones` call.
    pub(crate) plan_gates: RefCell<Vec<Option<ScopeGateMode>>>,
    /// The milestones of each `auditCoverage` call.
    pub(crate) audit_calls: RefCell<Vec<Vec<CoverageMilestone>>>,
    /// The requirements of each `resolveCoverageGaps` call.
    pub(crate) resolve_calls: RefCell<Vec<Vec<String>>>,
}

impl Default for FakePlanner {
    /// The stub tests' planner ([`FakePlanner::probe`]).
    fn default() -> Self {
        let mut ladder = planned(&[]);
        ladder.min_milestones = 1.0;
        ladder.max_milestones = 20.0;
        let planner = Self {
            ladder: RefCell::new(ladder),
            plan: RefCell::default(),
            plan_once: RefCell::default(),
            audit: RefCell::default(),
            audit_once: RefCell::default(),
            resolve: RefCell::default(),
            completion: Some(JsString::new()),
            plan_calls: RefCell::default(),
            plan_gates: RefCell::default(),
            audit_calls: RefCell::default(),
            resolve_calls: RefCell::default(),
        };
        planner.audits(&[]);
        planner
    }
}

impl FakePlanner {
    /// The planner of the other original files: an empty ladder of 1 to 20 sprints that a case
    /// fills, a clean audit, no resolver, and a `complete` that says nothing.
    pub(crate) fn probe() -> Rc<Self> {
        Rc::default()
    }

    /// `{ planMilestones }` only.
    pub(crate) fn bare(planned: PlannedLadder) -> Rc<Self> {
        Rc::new(Self {
            ladder: RefCell::new(planned),
            audit: RefCell::default(),
            completion: None,
            ..Self::default()
        })
    }

    /// `{ planMilestones: LADDER, auditCoverage: gaps }`.
    pub(crate) fn auditing(found: &[&str]) -> Rc<Self> {
        let planner = Self::bare(planned(&LADDER));
        planner.audits(found);
        planner
    }

    /// The `beforeEach` planner: LADDER, a clean audit, every requirement left open.
    pub(crate) fn standard() -> Rc<Self> {
        Self::auditing(&[]).all_open()
    }

    /// `auditCoverage.mockResolvedValue(found)`.
    pub(crate) fn audits(&self, found: &[&str]) {
        let found: Vec<String> = found.iter().map(|g| (*g).to_owned()).collect();
        *self.audit.borrow_mut() = Some(Rc::new(move |_, _| ready(found.clone())));
    }

    pub(crate) fn with_audit(self: Rc<Self>, found: &[&str]) -> Rc<Self> {
        self.audits(found);
        self
    }

    pub(crate) fn with_audit_once(self: Rc<Self>, found: &[&str]) -> Rc<Self> {
        let found = found.iter().map(|g| js(g)).collect();
        self.audit_once.borrow_mut().push_back(Ok(found));
        self
    }

    pub(crate) fn with_audit_failure(self: Rc<Self>, message: &str) -> Rc<Self> {
        let message = message.to_owned();
        *self.audit.borrow_mut() = Some(Rc::new(move |_, _| {
            let error = Error::new(message.clone());
            Box::pin(async move { Err(error) })
        }));
        self
    }

    /// `resolveCoverageGaps = vi.fn(async (_gdd, reqs) => answer(reqs))`.
    pub(crate) fn set_resolve(&self, answer: impl Fn(&[String]) -> CoverageGaps + 'static) {
        *self.resolve.borrow_mut() = Some(Rc::new(move |_, reqs| ready(answer(reqs))));
    }

    pub(crate) fn with_resolve(
        self: Rc<Self>,
        answer: impl Fn(&[String]) -> CoverageGaps + 'static,
    ) -> Rc<Self> {
        self.set_resolve(answer);
        self
    }

    /// `(_gdd, reqs) => ({ closed: [], open: [...reqs] })`.
    pub(crate) fn all_open(self: Rc<Self>) -> Rc<Self> {
        self.with_resolve(|reqs| gaps(&[], reqs, &[]))
    }
}

#[async_trait::async_trait(?Send)]
impl CampaignPlanning for FakePlanner {
    async fn plan_milestones(
        &self,
        gdd_text: &JsString,
        _gdd_path: Option<&JsString>,
        _style_note: Option<&JsString>,
        scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        let gdd = gdd_text.to_string_lossy();
        self.plan_calls.borrow_mut().push(gdd.clone());
        self.plan_gates.borrow_mut().push(scope_gate);
        if let Some(said) = self.plan_once.borrow_mut().pop_front() {
            return said;
        }
        let plan = self.plan.borrow().clone();
        match plan {
            Some(plan) => plan(&gdd).await,
            None => Ok(self.ladder.borrow().clone()),
        }
    }

    fn has_complete(&self) -> bool {
        self.completion.is_some()
    }

    async fn complete(&self, _system: &str, _user: &JsString) -> Result<JsString, Error> {
        self.completion
            .clone()
            .ok_or_else(|| Error::new("this.planner.complete is not a function"))
    }

    async fn resolve_coverage_gaps(
        &self,
        gdd_text: &JsString,
        requirements: &[JsString],
        _milestones: &[CoverageMilestone],
        _options: Option<&CoverageResolutionOptions>,
    ) -> Result<CoverageGaps, Error> {
        let reqs: Vec<String> = requirements.iter().map(JsString::to_string_lossy).collect();
        self.resolve_calls.borrow_mut().push(reqs.clone());
        let resolve = self.resolve.borrow().clone();
        let Some(resolve) = resolve else {
            return Err(Error::new(
                "this.planner.resolveCoverageGaps is not a function",
            ));
        };
        resolve(&gdd_text.to_string_lossy(), &reqs).await
    }

    async fn audit_coverage(
        &self,
        gdd_text: &JsString,
        milestones: &[CoverageMilestone],
        _options: &CoverageIdentityOptions,
    ) -> Result<Vec<JsString>, Error> {
        self.audit_calls.borrow_mut().push(milestones.to_vec());
        if let Some(said) = self.audit_once.borrow_mut().pop_front() {
            return said;
        }
        let audit = self.audit.borrow().clone();
        let Some(audit) = audit else {
            return Err(Error::new("this.planner.auditCoverage is not a function"));
        };
        let found = audit(&gdd_text.to_string_lossy(), milestones).await?;
        Ok(found.iter().map(|s| js(s)).collect())
    }
}
