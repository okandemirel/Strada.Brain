//! `agents/providers/selection/role-choice.test.ts`, the acceptance writer's cases: the real
//! `AcceptanceAuthor` with a chooser that records what it was asked. Model ids are invented.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::acceptance::author::AcceptanceAuthor;
use sb_acceptance::campaign::acceptance::writer_select::{
    AcceptanceAuthorOptions, ConfiguredWriter, PickedWriter, WriterProviderSource,
};
use sb_acceptance::campaign::scope_types::WriterIndependence;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Standing,
};
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, ModelSelector, PickedProviders, install_model_selector,
};

/// Picking a writer never calls it.
struct Unused;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Unused {
    fn name(&self) -> String {
        "unused".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("the writer was called"))
    }
}

fn unused() -> Rc<dyn IAIProvider> {
    Rc::new(Unused)
}

fn seat_model(seat: &str, model: &str) -> SeatModel {
    SeatModel {
        seat: seat.to_owned(),
        model: model.to_owned(),
    }
}

/// The chooser's answer: the first of `offers` the asking place allows.
#[derive(Default)]
struct Chooser {
    offers: RefCell<Vec<SeatModel>>,
    asked: RefCell<Vec<ChoiceRequest>>,
}

impl ModelChooser for Chooser {
    fn choose(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        self.asked.borrow_mut().push(request.clone());
        Ok(self
            .offers
            .borrow()
            .iter()
            .find(|&offer| request.allows.as_ref().is_none_or(|allows| allows(offer)))
            .map(|offer| ModelPick {
                seat: offer.seat.clone(),
                model: offer.model.clone(),
                newcomer: true,
                account_listed_model: true,
                why: "test".to_owned(),
                ..ModelPick::default()
            }))
    }
    fn trial(&self, _: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Err(AppError::new("a role asked for a trial"))
    }
    fn standing(
        &self,
        _: WorkloadType,
        _: ChoiceRole,
        _: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "unproven".to_owned(),
            n: 0.0,
            price: None,
        })
    }
    fn stands(&self, _: Option<&ModelPick>, _: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

type Built = (SeatModel, Option<Vec<String>>);

/// Two seats: alpha did the work, beta is today's writer.
#[derive(Default)]
struct Manager {
    built: RefCell<Vec<Built>>,
}

fn seats() -> Vec<AvailableProvider> {
    [("alpha", "a-1"), ("beta", "b-1")]
        .map(|(name, model)| AvailableProvider {
            name: name.to_owned(),
            default_model: Some(model.to_owned()),
        })
        .to_vec()
}

impl PickedProviders for Manager {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(seats())
    }
    fn can_build_picked(&self) -> bool {
        true
    }
    fn build_picked_provider(
        &self,
        _: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.built
            .borrow_mut()
            .push((baseline.clone(), order.map(<[String]>::to_vec)));
        Ok(Some(unused()))
    }
}

impl WriterProviderSource for Manager {
    fn list_execution_candidates(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(seats())
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(unused()))
    }
    fn get_primary_provider_by_name(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(unused()))
    }
}

struct World {
    chooser: Rc<Chooser>,
    manager: Rc<Manager>,
}

impl World {
    fn pick(&self, configured: Option<ConfiguredWriter>, workers: &[&str]) -> PickedWriter {
        let workers: Vec<String> = workers.iter().map(|&w| w.to_owned()).collect();
        AcceptanceAuthor::new(AcceptanceAuthorOptions {
            providers: self.manager.clone(),
            configured,
            is_healthy: Rc::new(|_| true),
            streaming: None,
        })
        .pick_writer(&workers)
        .unwrap()
        .unwrap()
    }

    /// `provider:model:independence` of the writer of a milestone `a-1` worked on.
    fn writer(&self, configured: Option<ConfiguredWriter>) -> String {
        described(&self.pick(configured, &["a-1"]))
    }
}

fn described(picked: &PickedWriter) -> String {
    let independence = match picked.writer.independence {
        WriterIndependence::DifferentModel => "different-model",
        WriterIndependence::SameModel => "same-model",
    };
    format!(
        "{}:{}:{independence}",
        picked.writer.provider, picked.writer.model
    )
}

/// The selector is installed per thread, and each test has its own.
fn world(body: impl FnOnce(World)) {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
    let chooser = Rc::new(Chooser::default());
    let uninstall = install_model_selector(Rc::new(ModelSelector::new(
        chooser.clone(),
        Box::new(|_| Ok(())),
        Rc::new(|| 0.0),
    )));
    body(World {
        chooser,
        manager: Rc::default(),
    });
    uninstall();
}

#[test]
fn is_todays_when_nothing_is_measured_better() {
    world(|w| {
        assert_eq!(w.writer(None), "beta:b-1:different-model");
        let asked = w.chooser.asked.borrow();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].role, ChoiceRole::Unmeasured);
        assert_eq!(asked[0].baseline, seat_model("beta", "b-1"));
    });
}

#[test]
fn may_be_a_chosen_model_that_did_not_work_on_the_milestone() {
    world(|w| {
        *w.chooser.offers.borrow_mut() =
            vec![seat_model("gamma", "a-1"), seat_model("gamma", "g-1")];
        assert_eq!(w.writer(None), "gamma:g-1:different-model");
        assert_eq!(
            *w.manager.built.borrow(),
            [(seat_model("beta", "b-1"), Some(Vec::new()))]
        );
    });
}

#[test]
fn may_be_a_chosen_model_when_every_configured_model_worked_on_the_milestone() {
    world(|w| {
        *w.chooser.offers.borrow_mut() = vec![seat_model("gamma", "g-1")];
        let picked = w.pick(None, &["a-1", "b-1"]);
        assert_eq!(described(&picked), "gamma:g-1:different-model");
        assert_eq!(picked.disclosure, None);
    });
}

#[test]
fn stays_as_configured_and_a_configured_seat_with_no_model_keeps_the_seat() {
    world(|w| {
        *w.chooser.offers.borrow_mut() =
            vec![seat_model("gamma", "g-1"), seat_model("beta", "b-9")];
        let configured = |model: Option<&str>| {
            Some(ConfiguredWriter {
                provider: "beta".to_owned(),
                model: model.map(str::to_owned),
            })
        };
        assert_eq!(
            w.writer(configured(Some("b-1"))),
            "beta:b-1:different-model"
        );
        assert!(w.chooser.asked.borrow().is_empty());
        assert_eq!(w.writer(configured(None)), "beta:b-9:different-model");
    });
}
