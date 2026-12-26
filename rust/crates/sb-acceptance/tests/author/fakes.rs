//! The fakes and the invented game of the writer's tests.

#![allow(dead_code)] // each test binary uses its part

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::acceptance_author::*;
use sb_acceptance::campaign::acceptance_files::system_asserts_row;
use sb_acceptance::campaign::scope_types::*;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_js::JsString;
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, PickedProviders,
};

pub const NUNIT: &str = "global::NUnit.Framework";

pub fn row(
    rid: &str,
    text: &str,
    section: (&str, &str),
    line: f64,
    kind: RequirementKind,
) -> RequirementRow {
    RequirementRow {
        rid: rid.to_owned(),
        encoded: text.into(),
        label: None,
        text: text.into(),
        section: section.0.into(),
        section_path: None,
        section_number: Some(section.1.into()),
        line,
        span: RowSpan {
            start: line * 10.0,
            end: line * 10.0 + 9.0,
        },
        kind,
        source: RequirementSource::Extracted,
        bounds: None,
        owner: None,
        ownership: Vec::new(),
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: Vec::new(),
        last: None,
        gdd_sha256: "e".repeat(64),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

pub fn rule_row() -> RequirementRow {
    row(
        "req-001-aaaaaaaaaaaa",
        "The moth loses one life when it touches a thorn.",
        ("Hazards", "2.4"),
        31.0,
        RequirementKind::Rule,
    )
}

pub fn range_row() -> RequirementRow {
    let mut row = row(
        "req-002-bbbbbbbbbbbb",
        "Glide speed stays between 2 and 4 m/s.",
        ("Flight", "2.1"),
        12.0,
        RequirementKind::Range,
    );
    row.bounds = Some(RequirementBounds::Range {
        lo: Some(2.0),
        hi: Some(4.0),
        lo_exclusive: None,
        hi_exclusive: None,
        unit: Some("m/s".into()),
        hi_first: false,
    });
    row
}

pub fn input_row() -> RequirementRow {
    row(
        "req-003-cccccccccccc",
        "The player taps the screen to flap once.",
        ("Controls", "1.2"),
        7.0,
        RequirementKind::Input,
    )
}

pub fn many_rows(count: usize) -> Vec<RequirementRow> {
    (1..=count)
        .map(|i| {
            row(
                &format!("req-{i:03}-{i:012x}"),
                &format!("Lantern {i} lights when the moth lands on it."),
                ("Lanterns", "2.4"),
                99.0 + i as f64,
                RequirementKind::Rule,
            )
        })
        .collect()
}

/// A check that passes the lint for each kind of row: what an honest writer returns.
pub fn good_check(rid: &str, kind: RequirementKind, numeric: bool) -> AcceptanceCheckBody {
    let mut check = AcceptanceCheckBody {
        rid: rid.to_owned(),
        ..AcceptanceCheckBody::default()
    };
    if numeric {
        check.observe = Some("Service<global::Glow.IFlight>().GlideSpeed".into());
    } else if kind == RequirementKind::Input {
        check.body = Some(format!("yield return TapViewport(0.5f, 0.5f);\n{NUNIT}.Assert.That(Service<global::Glow.IFlight>().Flaps, {NUNIT}.Is.EqualTo(1));").as_str().into());
    } else {
        check.body = Some(
            format!(
                "{NUNIT}.Assert.That(Service<global::Glow.ILives>().Count, {NUNIT}.Is.EqualTo(2));"
            )
            .as_str()
            .into(),
        );
    }
    check
}

pub fn honest_check(row: &RequirementRow) -> AcceptanceCheckBody {
    good_check(&row.rid, row.kind, system_asserts_row(row))
}

/// The reply that holds `checks` and `unbound`, as `JSON.stringify` writes it.
pub fn reply(checks: &[AcceptanceCheckBody], unbound: &[(&str, &str)]) -> String {
    let quote = |text: &JsString| {
        sb_js::json::stringify(&sb_js::json::Value::String(text.clone())).unwrap()
    };
    let checks: Vec<String> = checks
        .iter()
        .map(|c| {
            let mut out = format!("{{\"rid\":{}", quote(&c.rid.as_str().into()));
            for (key, part) in [
                ("setup", &c.setup),
                ("act", &c.act),
                ("observe", &c.observe),
                ("body", &c.body),
            ] {
                if let Some(part) = part {
                    out.push_str(&format!(",\"{key}\":{}", quote(part)));
                }
            }
            out + "}"
        })
        .collect();
    let unbound: Vec<String> = unbound
        .iter()
        .map(|(rid, missing)| format!("{{\"rid\":\"{rid}\",\"missingObservable\":\"{missing}\"}}"))
        .collect();
    format!(
        "{{\"checks\":[{}],\"unbound\":[{}]}}",
        checks.join(","),
        unbound.join(",")
    )
}

/// The rids a prompt asks for, in order.
pub fn asked_rids(user: &str) -> Vec<String> {
    user.split('\n')
        .filter_map(|l| l.strip_prefix("ROW "))
        .map(str::to_owned)
        .collect()
}

/// An honest writer: a good check for every row it is asked about.
pub fn honest(rows: &[RequirementRow]) -> Answer {
    let rows = rows.to_vec();
    Rc::new(move |user, _| {
        let checks: Vec<_> = asked_rids(user)
            .iter()
            .map(|rid| honest_check(rows.iter().find(|r| r.rid == *rid).unwrap()))
            .collect();
        reply(&checks, &[])
    })
}

/// What a fake model answers: the prompt and the number of the call, from 1.
pub type Answer = Rc<dyn Fn(&str, usize) -> String>;

#[derive(Clone)]
pub struct Call {
    pub system: String,
    pub user: String,
    pub max_tokens: Option<f64>,
}

#[derive(Clone, Copy)]
pub struct Model {
    pub name: &'static str,
    pub model: &'static str,
    /// Who the reply says served it (a chain that fell over).
    pub served_by: Option<(&'static str, &'static str)>,
}

pub const WRITER: Model = Model {
    name: "writer-co",
    model: "writer-model",
    served_by: None,
};
pub const WORKER: Model = Model {
    name: "worker-co",
    model: "worker-model",
    served_by: None,
};

struct Provider {
    name: String,
    served_by: Option<(&'static str, &'static str)>,
    answer: Answer,
    calls: Rc<RefCell<Vec<Call>>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 8192.0,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let Some(ConversationMessage::User(message)) = messages.last() else {
            panic!("a user message");
        };
        let UserContent::Text(user) = &message.content else {
            panic!("a text message");
        };
        let user = user.to_string_lossy();
        let number = {
            let mut calls = self.calls.borrow_mut();
            calls.push(Call {
                system: system_prompt.to_string_lossy(),
                user: user.clone(),
                max_tokens: options.and_then(|o| o.max_tokens),
            });
            calls.len()
        };
        Ok(ProviderResponse {
            text: (self.answer)(&user, number).as_str().into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                ..TokenUsage::default()
            }),
            served_by: self.served_by.map(|(provider, model)| ProviderServedBy {
                provider: provider.to_owned(),
                model: Some(model.to_owned()),
            }),
            meta: None,
            auxiliary_usage: None,
        })
    }
}

/// A provider manager with the given healthy models.
pub struct Providers {
    models: Vec<Model>,
    answer: Answer,
    disallowed: Option<&'static str>,
    bare: bool,
    pub calls: Rc<RefCell<Vec<Call>>>,
    pub built: RefCell<Vec<String>>,
}

impl Providers {
    pub fn new(models: &[Model], answer: Answer) -> Self {
        Self {
            models: models.to_vec(),
            answer,
            disallowed: None,
            bare: true,
            calls: Rc::default(),
            built: RefCell::default(),
        }
    }

    pub fn allowing_all_but(mut self, name: &'static str) -> Self {
        self.disallowed = Some(name);
        self
    }

    pub fn without_bare(mut self) -> Self {
        self.bare = false;
        self
    }

    fn make(&self, how: &str, name: &str, model: &str) -> Rc<dyn IAIProvider> {
        self.built
            .borrow_mut()
            .push(format!("{how}:{name}:{model}"));
        Rc::new(Provider {
            name: name.to_owned(),
            served_by: self
                .models
                .iter()
                .find(|m| m.name == name)
                .and_then(|m| m.served_by),
            answer: self.answer.clone(),
            calls: self.calls.clone(),
        })
    }
}

impl PickedProviders for Providers {}

impl WriterProviderSource for Providers {
    fn list_execution_candidates(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .models
            .iter()
            .map(|m| AvailableProvider {
                name: m.name.to_owned(),
                default_model: Some(m.model.to_owned()),
            })
            .collect())
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.make("chain", name, model)))
    }

    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(self.bare.then(|| self.make("bare", name, model)))
    }

    fn allows_provider(&self, name: &str) -> Result<bool, AppError> {
        Ok(self.disallowed != Some(name))
    }
}

pub fn author_with(
    source: &Rc<Providers>,
    configured: Option<(&str, &str)>,
    unhealthy: &'static [&'static str],
) -> AcceptanceAuthor {
    AcceptanceAuthor::new(AcceptanceAuthorOptions {
        providers: source.clone(),
        configured: configured.map(|(provider, model)| ConfiguredWriter {
            provider: provider.to_owned(),
            model: Some(model.to_owned()),
        }),
        is_healthy: Rc::new(move |name| !unhealthy.contains(&name)),
        streaming: Some(false),
    })
}

pub fn author(source: &Rc<Providers>) -> AcceptanceAuthor {
    author_with(source, None, &[])
}

pub const SURFACE: &str = "public interface global::Glow.IFlight\n  float GlideSpeed { get; }\n  int Flaps { get; }\npublic interface global::Glow.ILives\n  int Count { get; }";

pub fn ctx() -> AcceptanceWriteContext {
    AcceptanceWriteContext {
        milestone_id: "m2".to_owned(),
        worker_models: vec!["worker-model".to_owned()],
        harness_doc: sb_acceptance::campaign::acceptance_files::harness_api_doc(None)
            .as_str()
            .into(),
        surface_digest: SURFACE.into(),
        max_calls: None,
        rows: None,
    }
}

pub fn run<T: Clone + 'static>(future: impl std::future::Future<Output = T> + 'static) -> T {
    sb_rt::run(future).unwrap()
}
