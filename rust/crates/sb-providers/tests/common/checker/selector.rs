//! The model selector, its chooser and its provider manager scripted.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    RoutingDecision, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_registry::*;
use sb_providers::agents::providers::selection::conversation_hold::*;
use sb_providers::agents::providers::selection::model_chooser::*;
use sb_providers::agents::providers::selection::model_selector::*;
use sb_rt::learning::run_provenance::{RunProvenance, with_run_provenance};
use sb_rt::{date_now, sleep};

use super::values::*;

fn pick_of(v: &Value) -> ModelPick {
    ModelPick {
        seat: text(v, "seat"),
        model: text(v, "model"),
        newcomer: flag(v, "newcomer").unwrap(),
        account_listed_model: flag(v, "accountListedModel").unwrap(),
        why: text(v, "why"),
        ..ModelPick::default()
    }
}

fn pick_json(p: &ModelPick) -> Value {
    obj([
        ("seat", s(&p.seat)),
        ("model", s(&p.model)),
        ("newcomer", p.newcomer.into()),
        ("accountListedModel", p.account_listed_model.into()),
        ("why", s(&p.why)),
    ])
}

fn seat_json(m: &SeatModel) -> Value {
    obj([("seat", s(&m.seat)), ("model", s(&m.model))])
}

fn substitution_json(sub: &Substitution, provider: Option<String>) -> Value {
    obj([
        ("pick", pick_json(&sub.pick)),
        ("baseline", seat_json(&sub.baseline)),
        (
            "assigned",
            if sub.assigned {
                true.into()
            } else {
                Value::Undefined
            },
        ),
        ("provider", provider.map_or(Value::Undefined, s)),
    ])
}

/// The chooser of one selector case: it answers what the running step says.
#[derive(Default)]
struct Chooser {
    given: RefCell<Value>,
    seen: RefCell<Vec<Value>>,
    recorded: RefCell<Vec<Value>>,
}

impl Chooser {
    fn saw<const N: usize>(&self, what: [Value; N]) {
        self.seen.borrow_mut().push(Value::Array(what.into()));
    }

    fn given(&self, key: &str) -> Value {
        self.given.borrow().get(key).cloned().unwrap_or(Value::Null)
    }
}

fn answered(given: &Value) -> Option<ModelPick> {
    given.as_object().map(|_| pick_of(given))
}

fn role_name(role: ChoiceRole) -> &'static str {
    match role {
        ChoiceRole::Worker => "worker",
        ChoiceRole::Unmeasured => "unmeasured",
    }
}

impl ModelChooser for Chooser {
    fn choose(&self, r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        let failed = r.failed.as_ref().map(|failed: &HashSet<String>| {
            let mut failed: Vec<&String> = failed.iter().collect();
            failed.sort();
            Value::Array(failed.into_iter().map(s).collect())
        });
        let tier = r
            .tier
            .map(|t| s(if t == Tier::Cheap { "cheap" } else { "premium" }));
        self.saw([
            s("choose"),
            obj([
                ("kind", s(r.kind.as_str())),
                ("role", s(role_name(r.role))),
                ("baseline", seat_json(&r.baseline)),
                ("failed", failed.unwrap_or(Value::Undefined)),
                ("tier", tier.unwrap_or(Value::Undefined)),
                ("vision", r.vision.map_or(Value::Undefined, Value::from)),
            ]),
        ]);
        let given = self.given("choose");
        if string(&given).is_some() {
            return Err(AppError {
                name: "TypeError".to_owned(),
                ..AppError::new("no choice")
            });
        }
        Ok(answered(&given))
    }

    fn trial(&self, r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        self.saw([s("trial"), s(r.kind.as_str())]);
        Ok(answered(&self.given("trial")))
    }

    fn standing(
        &self,
        kind: WorkloadType,
        role: ChoiceRole,
        m: &SeatModel,
    ) -> Result<Standing, AppError> {
        self.saw([
            s("standing"),
            s(kind.as_str()),
            s(role_name(role)),
            s(&m.seat),
            s(&m.model),
        ]);
        let given = self.given("standing");
        Ok(Standing {
            label: text(&given, "label"),
            n: num(&given, "n").unwrap(),
            price: match given.get("price") {
                Some(Value::Number(price)) => Some(*price),
                _ => None,
            },
        })
    }

    fn stands(&self, pick: Option<&ModelPick>, baseline: &SeatModel) -> Result<bool, AppError> {
        self.saw([
            s("stands"),
            or_null(pick.map(pick_json)),
            s(&baseline.seat),
            s(&baseline.model),
        ]);
        Ok(self.given("stands") == Value::Bool(true))
    }
}

struct Built(String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Built {
    fn name(&self) -> String {
        self.0.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("never asked"))
    }
}

struct Manager(Value);

impl PickedProviders for Manager {
    fn chooses_models(&self) -> Option<bool> {
        flag(&self.0, "choosesModels")
    }

    fn get_active_info(&self, _identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        match self.0.get("active") {
            Some(Value::String(_)) => Err(AppError::new("no info")),
            Some(active) => Ok(Some(ActiveInfo {
                provider_name: opt(active, "providerName"),
                model: opt(active, "model"),
                selection_mode: opt(active, "selectionMode"),
            })),
            None => Ok(None),
        }
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        let one = |a: &Value| AvailableProvider {
            name: text(a, "name"),
            default_model: opt(a, "defaultModel"),
        };
        Ok(list(&self.0, "available").iter().map(one).collect())
    }

    fn can_build_picked(&self) -> bool {
        flag(&self.0, "builds") == Some(true)
    }

    fn build_picked_provider(
        &self,
        _pick: &ModelPick,
        _baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        let order = order.map_or_else(|| "in order".to_owned(), |o| o.join(","));
        let built = || Rc::new(Built(format!("built {order}"))) as Rc<dyn IAIProvider>;
        Ok((flag(&self.0, "provider") == Some(true)).then(built))
    }
}

fn request_of(r: &Value) -> SubstitutionRequest {
    SubstitutionRequest {
        role: opt(r, "role").map(|role| match role.as_str() {
            "worker" => ChoiceRole::Worker,
            _ => ChoiceRole::Unmeasured,
        }),
        model: opt(r, "model"),
        identity_key: opt(r, "identityKey"),
        held: flag(r, "held"),
        task: r.get("task").map(|_| TaskClassification {
            r#type: TaskType::Analysis,
            complexity: TaskComplexity::Trivial,
            criticality: TaskCriticality::Low,
        }),
        tier: opt(r, "tier").map(|t| {
            if t == "cheap" {
                Tier::Cheap
            } else {
                Tier::Premium
            }
        }),
        vision: flag(r, "vision"),
        trial: flag(r, "trial"),
        own_run: flag(r, "ownRun"),
        ..SubstitutionRequest::new(
            WorkloadType::parse(&text(r, "kind")).unwrap(),
            text(r, "seat"),
        )
    }
}

fn decision_json(d: &RoutingDecision) -> Value {
    let or_absent = |v: Option<Value>| v.unwrap_or(Value::Undefined);
    obj([
        ("provider", s(&d.provider)),
        ("model", or_absent(d.model.as_ref().map(s))),
        ("reason", s(&d.reason)),
        (
            "task",
            obj([
                ("type", s(d.task.r#type.as_str())),
                ("complexity", s(d.task.complexity.as_str())),
                ("criticality", s(d.task.criticality.as_str())),
            ]),
        ),
        ("timestamp", d.timestamp.into()),
        ("identityKey", or_absent(d.identity_key.as_ref().map(s))),
        ("shared", or_absent(d.shared.map(Value::from))),
    ])
}

fn new_selector(chooser: &Rc<Chooser>) -> Rc<ModelSelector> {
    let recorder = chooser.clone();
    let record = move |d: RoutingDecision| {
        recorder.recorded.borrow_mut().push(decision_json(&d));
        match recorder.given("recordThrows") {
            Value::Bool(true) => Err(AppError::new("no record")),
            _ => Ok(()),
        }
    };
    Rc::new(ModelSelector::new(
        chooser.clone(),
        Box::new(record),
        Rc::new(date_now),
    ))
}

fn select(step: &Value, chooser: &Rc<Chooser>, remove: &mut Box<dyn Fn()>) -> Value {
    let (seat, model) = (text(step, "seat"), text(step, "model"));
    let baseline = SeatModel {
        seat: seat.clone(),
        model: model.clone(),
    };
    let assign = |run: &str| {
        assign_run(
            run,
            Substitution {
                pick: pick_of(step.get("pick").unwrap()),
                baseline: baseline.clone(),
                assigned: false,
            },
        );
    };
    match text(step, "op").as_str() {
        "ask" => {
            *chooser.given.borrow_mut() = step.get("chooser").unwrap().clone();
            let manager = Manager(step.get("manager").unwrap().clone());
            let request = request_of(step.get("request").unwrap());
            if flag(step, "bare") == Some(true) {
                let chosen = substitute_model(&manager, &request);
                return or_null(chosen.map(|c| substitution_json(&c, None)));
            }
            let order = (request.vision == Some(true)).then(|| vec!["o".to_owned()]);
            let picked = picked_provider(&manager, &request, order.as_deref()).unwrap();
            return or_null(picked.map(|(c, p)| substitution_json(&c, Some(p.name()))));
        }
        "failed" => note_member_failed(&seat, &model),
        "failedHere" => return failed_in_conversation(&seat, &model).into(),
        "assign" => assign(&text(step, "id")),
        "assignment" => {
            return or_null(assignment_of(&text(step, "id")).map(|a| substitution_json(&a, None)));
        }
        "flood" => (0..999).for_each(|f| assign(&format!("f{f}"))),
        "remove" => {
            remove();
            return selector_installed().into();
        }
        "install" => {
            let old = std::mem::replace(remove, install_model_selector(new_selector(chooser)));
            old();
            return selector_installed().into();
        }
        _ => {
            let pick = pick_of(step.get("pick").unwrap());
            let member = |m: ChainMember| {
                let or_absent = |v: Option<bool>| v.map_or(Value::Undefined, Value::from);
                obj([
                    ("seat", s(m.seat)),
                    ("model", m.model.map_or(Value::Undefined, s)),
                    ("newcomer", or_absent(m.newcomer)),
                    ("accountListedModel", or_absent(m.account_listed_model)),
                ])
            };
            let members = picked_members(&pick, &baseline, &strings(step, "seats"));
            return Value::Array(members.into_iter().map(member).collect());
        }
    }
    Value::Null
}

pub async fn selector(input: &Value) -> Value {
    let chooser = Rc::new(Chooser::default());
    let mut remove = install_model_selector(new_selector(&chooser));
    let mut answers = Vec::new();
    for step in list(input, "steps") {
        let advance = num(step, "advance").unwrap();
        if advance > 0.0 {
            sleep(advance).await;
        }
        let provenance = (flag(step, "unattended") == Some(true)).then(|| RunProvenance {
            run_id: Some("r".to_owned()),
            unattended: Some(true),
            ..RunProvenance::default()
        });
        let run = step.get("run").filter(|r| r.as_object().is_some());
        let work = || with_run_provenance(provenance, || select(step, &chooser, &mut remove));
        answers.push(match run {
            Some(r) => with_selection_conversation(
                SelectionRun {
                    chat_id: text(r, "chatId"),
                    conversation_id: opt(r, "conversationId"),
                    task_run_id: opt(r, "taskRunId"),
                    delegated: flag(r, "delegated"),
                },
                work,
            ),
            None => work(),
        });
    }
    remove();
    obj([
        ("answers", Value::Array(answers)),
        ("seen", Value::Array(chooser.seen.borrow().clone())),
        ("recorded", Value::Array(chooser.recorded.borrow().clone())),
        ("logs", log_lines()),
    ])
}
