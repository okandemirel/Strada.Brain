// The supervisor routing half of `replay_routing.rs`, included there.

impl PickedProviders for Manager {
    fn get_active_info(&self, key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(self.info(key))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.trace.push("listAvailable");
        Ok(self.listed("available"))
    }
    fn can_build_picked(&self) -> bool {
        flag(&self.spec, "canBuild") == Some(true)
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        _order: Option<&[String]>,
    ) -> Result<Option<Provider>, AppError> {
        if !self.can_build_picked() {
            return Ok(None);
        }
        self.trace.push(format!(
            "build {} {} from {} {}",
            pick.seat, pick.model, baseline.seat, baseline.model
        ));
        Ok(Some(stub(
            &format!("built:{}:{}", pick.seat, pick.model),
            &pick.seat,
            &self.trace,
        )))
    }
}

impl RoutingProviders for Manager {
    fn get_provider(&self, key: &str) -> Result<Provider, AppError> {
        self.trace.push(format!("getProvider {}", quoted(key)));
        if flag(&self.spec, "getProviderThrows") == Some(true) {
            return Err(AppError::new("no provider"));
        }
        Ok(stub("current", "current-name", &self.trace))
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        let model = model.unwrap_or("-");
        self.trace.push(format!("byName {name} {model}"));
        Ok(self
            .known(name)
            .then(|| stub(&format!("p:{name}:{model}"), name, &self.trace)))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        if flag(&self.spec, "primary") != Some(true) {
            return Ok(None);
        }
        let model = model.unwrap_or("-");
        self.trace.push(format!("primary {name} {model}"));
        Ok(self
            .known(&sb_js::to_lower_case(name.trim()))
            .then(|| stub(&format!("primary:{name}:{model}"), name, &self.trace)))
    }
    fn get_routing_metadata(
        &self,
        name: &str,
        model: Option<&str>,
        key: &str,
    ) -> Result<Option<ProviderRoutingDecision>, AppError> {
        let Some(m) = self.spec.get("metadata") else {
            return Ok(None);
        };
        self.trace.push(format!(
            "metadata {name} {} {}",
            model.unwrap_or("-"),
            quoted(key)
        ));
        let c = m.get("catalog").unwrap();
        Ok(Some(ProviderRoutingDecision {
            provider: string(m, "provider"),
            model: string(m, "model"),
            reason: String::new(),
            timestamp: 0.0,
            assignment_version: num(m, "assignmentVersion").unwrap(),
            catalog: RoutingCatalogState {
                stale: flag(c, "stale").unwrap(),
                degraded: flag(c, "degraded").unwrap(),
                freshness_score: 1.0,
                alignment_score: 1.0,
                updated_at: num(c, "updatedAt"),
            },
        }))
    }
    fn list_execution_candidates(&self, key: &str) -> Result<Vec<AvailableProvider>, AppError> {
        if self.spec.get("execution").is_none() {
            return Ok(Vec::new());
        }
        self.trace
            .push(format!("executionCandidates {}", quoted(key)));
        Ok(self.listed("execution"))
    }
    fn list_routable(&self) -> Result<Option<Vec<AvailableProvider>>, AppError> {
        if self.spec.get("routable").is_none() {
            return Ok(None);
        }
        self.trace.push("listRoutable");
        Ok(Some(self.listed("routable")))
    }
}

struct Router {
    spec: Value,
    asked: Cell<usize>,
    trace: Rc<Trace>,
}

impl Router {
    fn route(
        &self,
        kind: &str,
        task: TaskClassification,
        phase: Option<&str>,
        request: RoutingRequest<'_>,
    ) -> Result<RoutedProvider, AppError> {
        let options = array([
            s(request.identity_key),
            str_or_null(request.task_description),
            str_or_null(request.project_world_fingerprint),
        ]);
        self.trace.push(format!(
            "{kind} {} {} {}",
            task.r#type.as_str(),
            phase.unwrap_or("-"),
            json(&options)
        ));
        let answers = list(&self.spec, "answers");
        let answer = &answers[self.asked.get() % answers.len()];
        self.asked.set(self.asked.get() + 1);
        if let Some(message) = text(answer, "throws") {
            return Err(AppError::new(message));
        }
        Ok(RoutedProvider {
            provider: string(answer, "provider"),
            reason: string(answer, "reason"),
            model: text(answer, "model"),
            assignment_version: num(answer, "assignmentVersion"),
        })
    }
}

impl ProviderRouting for Router {
    fn resolve(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        request: RoutingRequest<'_>,
    ) -> Result<RoutedProvider, AppError> {
        self.route("resolve", task, phase, request)
    }
    fn resolve_with_catalog(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        request: RoutingRequest<'_>,
    ) -> Option<Result<RoutedProvider, AppError>> {
        (flag(&self.spec, "withCatalog") == Some(true))
            .then(|| self.route("resolveWithCatalog", task, phase, request))
    }
    fn record_decision(&self, d: RoutingDecision) -> Result<(), AppError> {
        if flag(&self.spec, "records") == Some(true) {
            self.trace.push(format!("record {}", decision_line(&d)));
        }
        Ok(())
    }
}

struct Classifier(TaskClassification, Rc<Trace>);

impl TaskClassifying for Classifier {
    fn classify(&self, prompt: &str) -> TaskClassification {
        self.1.push(format!("classify {}", quoted(prompt)));
        self.0
    }
}

struct Accounts(Rc<Trace>);

impl UsageMetrics for Accounts {
    fn record_token_usage(&self, input: f64, output: f64, provider: &str) {
        self.0.push(format!("metrics {input} {output} {provider}"));
    }
}

impl UsageRateLimiter for Accounts {
    fn record_token_usage(
        &self,
        u: sb_values::common::cost_model::CacheableTokenUsage,
        provider: &str,
    ) -> Result<(), AppError> {
        let line = array([
            Value::Number(u.input_tokens),
            Value::Number(u.output_tokens),
            number_or_null(u.cache_creation_input_tokens),
            number_or_null(u.cache_read_input_tokens),
            str_or_null(u.model.as_deref()),
        ]);
        self.0.push(format!("limiter {} {provider}", json(&line)));
        Ok(())
    }
}

fn assignment_value(a: &SupervisorAssignment) -> Value {
    array([
        s(a.role.as_str()),
        s(a.provider_name.as_str()),
        str_or_null(a.model_id.as_deref()),
        s(a.reason.as_str()),
        str_or_null(a.trace_source.as_ref().map(|t| t.as_str())),
        number_or_null(a.assignment_version),
        str_or_null(a.catalog_version.as_deref()),
        null_or(a.substitution.as_ref().map(|sub| {
            array([
                s(sub.pick.seat.as_str()),
                s(sub.pick.model.as_str()),
                s(sub.baseline.seat.as_str()),
                s(sub.baseline.model.as_str()),
            ])
        })),
    ])
}

fn task_of(v: &Value) -> TaskClassification {
    TaskClassification {
        r#type: TaskType::parse(&string(v, "type")).unwrap(),
        complexity: TaskComplexity::parse(&string(v, "complexity")).unwrap(),
        criticality: TaskCriticality::parse(&string(v, "criticality")).unwrap(),
    }
}

async fn supervisor(v: Value, trace: Rc<Trace>) -> Value {
    let health = ProviderHealthRegistry::new(Default::default(), Default::default());
    for name in texts(&v, "down") {
        for _ in 0..6 {
            health.record_failure(&name.to_string_lossy(), "boom");
        }
    }
    trace.logs.take();
    let ctx = SupervisorRoutingContext {
        provider_manager: Rc::new(Manager {
            spec: v.clone(),
            trace: Rc::clone(&trace),
        }),
        provider_router: v.get("router").map(|r| {
            Rc::new(Router {
                spec: r.clone(),
                asked: Cell::new(0),
                trace: Rc::clone(&trace),
            }) as Rc<dyn ProviderRouting>
        }),
        model_intelligence: None,
        metrics: Some(Rc::new(Accounts(Rc::clone(&trace)))),
        rate_limiter: Some(Rc::new(Accounts(Rc::clone(&trace)))),
        task_classifier: Rc::new(Classifier(
            task_of(v.get("task").unwrap()),
            Rc::clone(&trace),
        )),
        health,
    };
    let installed = selector(&v, &trace);
    let identity = string(&v, "identityKey");
    let mut result: Vec<(&str, Option<Value>)> = Vec::new();
    let done: Result<(), AppError> = async {
        let fallback = stub("fallback", &string(&v, "fallback"), &trace);
        let strategy = build_supervisor_execution_strategy(
            &ctx,
            &string(&v, "prompt"),
            &identity,
            &fallback,
            text(&v, "fingerprint").as_deref(),
        )?;
        let roles = [
            &strategy.planner,
            &strategy.executor,
            &strategy.reviewer,
            &strategy.synthesizer,
        ];
        result.push((
            "strategy",
            Some(array(roles.iter().map(|a| assignment_value(a)))),
        ));
        result.push((
            "flags",
            Some(array([
                Value::Bool(strategy.uses_multiple_providers),
                null_or(strategy.provider_pinned.then_some(Value::Bool(true))),
                s(strategy.task.r#type.as_str()),
            ])),
        ));
        for role in roles {
            use_provider(Rc::clone(&role.provider), &["chat".to_owned()], &trace).await;
        }
        let pinned = match string(&v, "pinnedRole").as_str() {
            "planner" => Some(&strategy.planner),
            "executor" => Some(&strategy.executor),
            "reviewer" => Some(&strategy.reviewer),
            "synthesizer" => Some(&strategy.synthesizer),
            _ => None,
        };
        let phase =
            sb_contracts::agents::agent_state::AgentPhase::parse(&string(&v, "phase")).unwrap();
        result.push((
            "pinned",
            Some(assignment_value(&get_pinned_tool_turn_assignment(
                &strategy, phase, pinned,
            ))),
        ));
        let mut prompts = Vec::new();
        for role in roles {
            prompts.push(s(
                build_supervisor_role_prompt(&ctx, &strategy, role)?.as_str()
            ));
        }
        result.push(("prompts", Some(Value::Array(prompts))));
        let review = resolve_consensus_review_assignment(
            &ctx,
            &strategy.reviewer,
            &strategy.executor,
            &identity,
        )?;
        result.push((
            "review",
            Some(null_or(review.as_ref().map(assignment_value))),
        ));
        if let Some(review) = review {
            use_provider(review.provider, &["chat".to_owned()], &trace).await;
        }
        let used = v.get("usage").map(|u| TokenUsage {
            input_tokens: num(u, "inputTokens").unwrap(),
            output_tokens: num(u, "outputTokens").unwrap(),
            total_tokens: 0.0,
            cache_creation_input_tokens: num(u, "cacheCreationInputTokens"),
            cache_read_input_tokens: num(u, "cacheReadInputTokens"),
            cache_read_field: None,
        });
        let events = Rc::clone(&trace);
        let on_usage = move |u: TaskUsageEvent| {
            let line = array([
                s(u.provider.as_str()),
                str_or_null(u.model.as_deref()),
                Value::Number(u.input_tokens),
                Value::Number(u.output_tokens),
                number_or_null(u.cache_creation_input_tokens),
                number_or_null(u.cache_read_input_tokens),
            ]);
            events.push(format!("usage {}", json(&line)));
        };
        record_provider_usage(
            ctx.metrics.as_deref(),
            ctx.rate_limiter.as_deref(),
            &strategy.executor.provider_name,
            used.as_ref(),
            Some(&on_usage),
            strategy.executor.model_id.as_deref(),
        )
    }
    .await;
    if let Err(e) = done {
        result.push(("thrown", Some(s(e.message.as_str()))));
    }
    let fallback_name = string(&v, "fallback");
    let alone = resolve_supervisor_assignment(
        &ctx,
        &SupervisorAssignmentRequest {
            role: SupervisorRole::Reviewer,
            task: task_of(v.get("task").unwrap()),
            phase: Some("reflecting"),
            identity_key: &identity,
            fallback_name: &fallback_name,
            fallback_provider: &stub("fallback", &fallback_name, &trace),
            task_description: Some(&string(&v, "prompt")),
            project_world_fingerprint: text(&v, "fingerprint").as_deref(),
        },
    )
    .unwrap();
    result.push(("alone", Some(assignment_value(&alone))));
    use_provider(alone.provider, &["chat".to_owned()], &trace).await;
    if let Some(remove) = installed {
        remove();
    }
    trace.push("end");
    // The trace stands first in the recorded object.
    let mut all = vec![("trace", Some(trace.value()))];
    all.append(&mut result);
    of(all)
}
