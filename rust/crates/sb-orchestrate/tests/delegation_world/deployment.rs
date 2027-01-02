//! The deployment of a recorded scenario: its providers, answered here, its catalog, its model
//! selection and its log.

use super::*;

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let chunk: Task<Result<Option<Vec<u8>>, Thrown>> = Task::pending();
        chunk.settle(Ok(self.0.borrow_mut().take()));
        chunk
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let done: Task<Result<(), Thrown>> = Task::pending();
        done.settle(Ok(()));
        done
    }
}

pub(super) struct Sink {
    pub(super) show_brief: bool,
    pub(super) inject: Rc<Inject>,
    pub(super) answers: RefCell<VecDeque<Value>>,
    pub(super) asked: Trace,
}

fn reply(status: f64, body: &str) -> Response {
    Response::new(
        status,
        Headers::from_init(&[("content-type".to_owned(), "application/json".to_owned())]).unwrap(),
        Some(Rc::new(Once(RefCell::new(Some(body.as_bytes().to_vec()))))),
    )
}

impl Fetch for Sink {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(FetchBody::Text(body)) => parse(body).unwrap(),
            Some(FetchBody::Bytes(body)) => parse(&String::from_utf8_lossy(body)).unwrap(),
            None => obj(Vec::new()),
        };
        let tools: Vec<Value> = list(&body, "tools")
            .iter()
            .map(|t| t.get("function").unwrap_or(t).get("name").unwrap().clone())
            .collect();
        self.inject.fire("asked");
        let mut asked = vec![
            ("url", s(url)),
            ("model", body.get("model").unwrap().clone()),
            ("tools", Value::Array(tools)),
        ];
        if self.show_brief {
            let brief = list(&body, "messages")
                .iter()
                .find(|m| text(m, "role").as_deref() == Some("user"))
                .and_then(|m| m.get("content"));
            // Without the turn context the orchestrator adds.
            let own = brief.map(|brief| match brief.as_str() {
                Some(text) => {
                    let mark = JsString::from("\n\n[Turn context");
                    let units = text.units();
                    let end = units
                        .windows(mark.units().len())
                        .position(|part| part == mark.units());
                    Value::String(JsString::from_units(
                        units[..end.unwrap_or(units.len())].to_vec(),
                    ))
                }
                None => brief.clone(),
            });
            asked.extend(own.map(|brief| ("brief", brief)));
        }
        self.asked.borrow_mut().push(obj(asked));
        let answer = {
            let mut answers = self.answers.borrow_mut();
            if answers.len() > 1 {
                answers.pop_front().unwrap()
            } else {
                answers.front().cloned().unwrap()
            }
        };
        let done: Task<Result<Response, Thrown>> = Task::pending();
        if answer.get("hang").is_some() {
            if let Some(signal) = init.signal.filter(|_| answer.get("deaf").is_none()) {
                let done = done.clone();
                signal.add_listener(move |reason| {
                    done.settle(Err(Thrown::from_reason(reason)));
                    Ok(())
                });
            }
            return done;
        }
        let response = match num(&answer, "status") {
            Some(status) => (
                status,
                r#"{"error":{"message":"bad request from the sink"}}"#.to_owned(),
            ),
            None => {
                let said = answer.get("text").cloned().unwrap_or_else(|| s("Done."));
                let message =
                    |content: Value| obj(vec![("role", s("assistant")), ("content", content)]);
                let n = Value::Number;
                let body = if url.ends_with("/v1/messages") {
                    let part = obj(vec![("type", s("text")), ("text", said)]);
                    obj(vec![
                        ("type", s("message")),
                        ("role", s("assistant")),
                        ("content", Value::Array(vec![part])),
                        ("stop_reason", s("end_turn")),
                        (
                            "usage",
                            obj(vec![
                                ("input_tokens", n(1000.0)),
                                ("output_tokens", n(200.0)),
                            ]),
                        ),
                    ])
                } else if url.ends_with("/api/chat") {
                    obj(vec![
                        ("message", message(said)),
                        ("done", Value::Bool(true)),
                        ("prompt_eval_count", n(1000.0)),
                        ("eval_count", n(200.0)),
                    ])
                } else {
                    let choice = obj(vec![
                        ("message", message(said)),
                        ("finish_reason", s("stop")),
                    ]);
                    obj(vec![
                        ("choices", Value::Array(vec![choice])),
                        (
                            "usage",
                            obj(vec![
                                ("prompt_tokens", n(1000.0)),
                                ("completion_tokens", n(200.0)),
                                ("total_tokens", n(1200.0)),
                            ]),
                        ),
                    ])
                };
                (200.0, sb_js::json::stringify(&body).unwrap())
            }
        };
        match num(&answer, "delayMs") {
            Some(delay) => {
                let done = done.clone();
                set_timeout(delay, move || {
                    done.settle(Ok(reply(response.0, &response.1)));
                });
            }
            None => done.settle(Ok(reply(response.0, &response.1))),
        }
        done
    }
}

/// The live catalog of a scenario.
pub(super) struct Catalog {
    pub(super) models: Value,
    pub(super) prices: Option<Value>,
}

impl ModelIntelligenceLookup for Catalog {
    fn get_model_info(&self, model_id: &str) -> Option<ModelCapabilitySnapshot> {
        let m = self.models.get(model_id)?;
        let flag = |key: &str| m.get(key) == Some(&Value::Bool(true));
        Some(ModelCapabilitySnapshot {
            context_window: num(m, "contextWindow").unwrap(),
            max_output_tokens: num(m, "maxOutputTokens"),
            input_price_per_million: num(m, "inputPricePerMillion"),
            output_price_per_million: num(m, "outputPricePerMillion"),
            supports_vision: flag("supportsVision"),
            supports_thinking: flag("supportsThinking"),
            supports_tool_calling: flag("supportsToolCalling"),
            supports_streaming: flag("supportsStreaming"),
        })
    }
    fn has_seat_price(&self) -> bool {
        self.prices.is_some()
    }
    fn get_seat_price(&self, seat: &str, model: &str) -> Option<ModelRates> {
        let price = self.prices.as_ref()?.get(&format!("{seat}::{model}"))?;
        Some(ModelRates {
            input: num(price, "input").unwrap(),
            output: num(price, "output").unwrap(),
        })
    }
}

struct NoSeats;

impl ProbeSeats for NoSeats {
    fn list(&self) -> Vec<ConfiguredSeat> {
        Vec::new()
    }
    fn sends_schema(&self, _: &str) -> bool {
        true
    }
    fn create(&self, _: &str, _: &str) -> Option<ProbeProvider> {
        None
    }
}

/// Model selection as it is on by default, with nothing to choose from: today's choice stands.
pub(super) fn install_selection(db: &sb_sqlite::Db) -> Box<dyn Fn()> {
    let price: PriceOf = Rc::new(|_, _| {
        Some(ModelRates {
            input: 1.0,
            output: 1.0,
        })
    });
    let seats = Rc::new(NoSeats);
    let limits = OwnerLimits::new(OwnerLimitsDeps {
        settings: ModelSelectionConfig {
            mode: ModelSelectionMode::Auto,
            pins: Vec::new(),
            exclude: Vec::new(),
            price_ceiling: None,
            probes_per_day: 3.0,
        },
        seats: seats.clone(),
        configured_specs: Vec::new(),
        price: price.clone(),
    });
    let chooser = RosterChooser::new(ChooserDeps {
        limits: Rc::new(limits),
        seats,
        served: Box::new(|_| Vec::new()),
        roster: Rc::new(ModelRosterStore::new(db.clone(), ":memory:").unwrap()),
        records: Box::new(|| Ok(Vec::new())),
        price,
        facts: Box::new(|_, _| None),
        available: Box::new(|_| true),
        weights: Box::new(|| routing_preset(RoutingPreset::Balanced)),
        now: Box::new(date_now),
    });
    install_model_selector(Rc::new(ModelSelector::new(
        Rc::new(chooser),
        Box::new(|_| Ok(())),
        Rc::new(date_now),
    )))
}

/// The entries of `input[key]`, an object of strings.
pub(super) fn pairs(input: &Value, key: &str) -> Option<Vec<(String, String)>> {
    let object = input.get(key)?.as_object()?;
    let entry =
        |(k, v): (&JsString, &Value)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy());
    Some(object.iter().map(entry).collect())
}

/// The pairs of `input[key]`, a list of `[a, b]`.
pub(super) fn couples(input: &Value, key: &str) -> Vec<(String, String)> {
    list(input, key)
        .iter()
        .map(|pair| {
            let word = |i: usize| {
                pair.as_array().unwrap()[i]
                    .as_str()
                    .unwrap()
                    .to_string_lossy()
            };
            (word(0), word(1))
        })
        .collect()
}

pub(super) fn tool_result(result: ToolExecutionResult) -> Value {
    let mut fields = vec![("content", Value::String(result.content))];
    fields.extend(result.is_error.map(|e| ("isError", Value::Bool(e))));
    fields.extend(
        result
            .metadata
            .map(|m| ("metadata", Value::Object(m.extra))),
    );
    obj(fields)
}

pub(super) const LOG_MARK: &str = "--- a scenario starts";

/// What delegation logged since the scenario started.
pub(super) fn logged() -> Value {
    let ring = get_log_ring_buffer();
    let start = ring.iter().rposition(|line| line.message == LOG_MARK);
    ring.iter()
        .skip(start.unwrap() + 1)
        .filter(|line| line.message.to_string_lossy().starts_with("Delegat"))
        .map(|line| {
            let mut fields = vec![
                ("level", s(line.level.name())),
                ("message", Value::String(line.message.clone())),
            ];
            fields.extend(line.meta.clone().map(|meta| ("meta", Value::Object(meta))));
            obj(fields)
        })
        .collect::<Vec<_>>()
        .into()
}
