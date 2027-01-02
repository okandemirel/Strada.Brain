//! Sessions: the identity a socket presents, the reclaim of a chat and the reconnect token.

use super::super::node_bytes::byte_len;
use sb_js::json::Value;
use sb_js::trim;
use sb_rt::{date_now, start};
use sb_security::channels::web::instance_access::{InstanceResource, InstanceSurface};
use sb_security::channels::web::web_identity_store::WebIdentity;
use sb_sqlite::DbError;
use sb_values::common::setup_contract::PostSetupBootstrapContext;

use super::super::node_bytes::{base64url, random_bytes};
use super::super::ws_protocol::{
    WS_CLOSE_POLICY_VIOLATION, WS_CLOSE_SESSION_TAKEN, WS_CLOSE_SESSION_TAKEN_REASON,
};
use super::{Client, RECONNECT_TTL_MS, WebChannel, is_uuid, log_debug, log_warn, map_set, object};

/// Rate limit window duration in ms.
pub(super) const WS_RATE_WINDOW_MS: f64 = 10_000.0;

pub(super) fn generate_reconnect_token() -> String {
    base64url(&random_bytes::<32>())
}

/// `timingSafeEqual` of two texts of one length.
pub(super) fn safe_token_equals(left: &str, right: &str) -> bool {
    byte_len(left) == byte_len(right)
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0, |differs, (a, b)| differs | (a ^ b))
            == 0
}

/// `typeof data[key] === "string" ? data[key] : ""`, as the bytes a lookup compares.
fn string_of(data: &Value, key: &str) -> String {
    data.get(key)
        .and_then(Value::as_str)
        .map_or_else(String::new, |s| s.to_string_lossy())
}

/// A profile id or token as it is compared and bound: trimmed.
fn trimmed_of(data: &Value, key: &str) -> String {
    trim(&string_of(data, key)).to_owned()
}

impl WebChannel {
    /// True when `candidate` is a profile id this channel issued; a store error says yes.
    pub(super) fn is_issued_profile_id(&self, candidate: &str) -> bool {
        self.0.identity_store.has(candidate).unwrap_or(true)
    }

    /// May `profile_id` take over chat `chat_id`?
    fn may_reclaim_chat(&self, chat_id: &str, profile_id: &str) -> bool {
        let issued_only = |candidate: Option<String>| {
            candidate.filter(|id| !id.is_empty() && self.is_issued_profile_id(id))
        };
        let live = self
            .0
            .clients
            .borrow()
            .get(chat_id)
            .map(|c| c.profile_id.borrow().clone());
        let recorded = issued_only(live)
            .or_else(|| {
                let parked = self
                    .0
                    .recently_disconnected
                    .borrow()
                    .get(chat_id)
                    .map(|s| s.profile_id.clone());
                issued_only(parked)
            })
            .or_else(|| {
                let key = chat_id.to_owned();
                self.0.profile_by_chat.borrow_mut().get(&key).cloned()
            });
        let Some(recorded) = recorded else {
            return true;
        };
        if recorded == profile_id {
            return true;
        }
        let facts = self.instance_facts();
        // The actor names no chat: the chat in question is the resource.
        let actor = self.actor_for(Some(profile_id), None, &facts);
        let resource = InstanceResource {
            profile_id: Some(recorded),
            chat_id: None,
        };
        self.decide(
            InstanceSurface::ChatFrames,
            &actor,
            Some(&resource),
            Some(&format!("chat {chat_id}").into()),
            &facts,
        )
        .allowed
    }

    fn try_reclaim_session(
        &self,
        client: &std::rc::Rc<Client>,
        old_id: &str,
        presented_token: &str,
    ) -> Option<(String, String)> {
        if !is_uuid(old_id) {
            return None;
        }
        let now = date_now();
        let parked = self.0.recently_disconnected.borrow().get(old_id).map(|s| {
            (
                s.disconnected_at,
                s.reconnect_token.clone(),
                s.msg_count,
                s.window_start,
            )
        });
        let parked_matches = parked.as_ref().is_some_and(|(at, token, _, _)| {
            now - at < RECONNECT_TTL_MS && safe_token_equals(presented_token, token)
        });
        let active = self.0.clients.borrow().get(old_id).cloned();
        let displaced = active.filter(|active| !active.ws.same(&client.ws));
        let active_matches = displaced.as_ref().is_some_and(|active| {
            safe_token_equals(presented_token, &active.reconnect_token.borrow())
        });
        if !(parked_matches || active_matches) {
            return None;
        }
        if let Some(active) = displaced {
            self.0.clients.borrow_mut().remove(old_id);
            // A code of its own, so that the displaced tab does not reconnect.
            active.ws.close(
                Some(WS_CLOSE_SESSION_TAKEN),
                WS_CLOSE_SESSION_TAKEN_REASON.as_bytes(),
            );
        }
        // The rate-limit window carries over.
        if let Some((_, _, msg_count, window_start)) = parked
            && now - window_start < WS_RATE_WINDOW_MS
        {
            client.msg_count.set(msg_count);
            client.window_start.set(window_start);
        }
        self.0.recently_disconnected.borrow_mut().remove(old_id);
        let own_id = client.chat_id.borrow().clone();
        self.0.clients.borrow_mut().remove(&own_id);
        let reconnect_token = generate_reconnect_token();
        *client.chat_id.borrow_mut() = old_id.to_owned();
        client
            .reconnect_token
            .borrow_mut()
            .clone_from(&reconnect_token);
        map_set(&mut self.0.clients.borrow_mut(), old_id, client.clone());
        Some((old_id.to_owned(), reconnect_token))
    }

    /// The identity the socket presents, else a new one; `None` when issuance is rate limited.
    fn resolve_web_identity(
        &self,
        data: &Value,
        remote_address: Option<&str>,
    ) -> Result<Option<WebIdentity>, DbError> {
        let profile_id = trimmed_of(data, "profileId");
        let profile_token = trimmed_of(data, "profileToken");
        if is_uuid(&profile_id)
            && !profile_token.is_empty()
            && self.0.identity_store.verify(&profile_id, &profile_token)?
        {
            self.record_identity_activity(self.0.identity_store.mark_seen(&profile_id, None));
            return Ok(Some(WebIdentity {
                profile_id,
                profile_token,
            }));
        }
        let taken = self
            .0
            .identity_issue_limiter
            .borrow_mut()
            .try_take(remote_address.unwrap_or("unknown"), date_now());
        if !taken {
            return Ok(None);
        }
        let legacy = resolve_legacy_profile_id(data);
        // A legacy id is adopted only while nobody holds it: the id is a public value.
        if let Some(legacy) = legacy
            && !self.0.identity_store.has(&legacy)?
        {
            return self.0.identity_store.issue(Some(&legacy)).map(Some);
        }
        self.0.identity_store.issue(None).map(Some)
    }

    /// The original's tests call the private `resolveWebIdentity`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn test_resolve_web_identity(&self, data: &Value) -> Result<Option<WebIdentity>, DbError> {
        self.resolve_web_identity(data, None)
    }

    /// Identity activity bookkeeping is best-effort.
    pub(super) fn record_identity_activity(&self, recorded: Result<(), DbError>) {
        if let Err(error) = recorded {
            log_debug(
                "[WebChannel] identity activity not recorded",
                &[("error", error.message().to_owned().into())],
            );
        }
    }

    /// `session_init` / `reconnect`: answers with the chat this connection now has.
    pub(super) fn initialize_session(
        &self,
        client: &std::rc::Rc<Client>,
        data: &Value,
    ) -> Result<String, DbError> {
        let requested_chat_id = string_of(data, "chatId");
        let requested_token = string_of(data, "reconnectToken");

        // The identity is resolved before the reclaim.
        let Some(identity) = self.resolve_web_identity(data, client.remote_address.as_deref())?
        else {
            log_warn(
                "[WebChannel] new identity refused: issuance rate limit for this address",
                &[(
                    "remoteAddress",
                    client
                        .remote_address
                        .as_deref()
                        .map_or(Value::Null, Value::from)
                        .into(),
                )],
            );
            client.ws.close(
                Some(WS_CLOSE_POLICY_VIOLATION),
                b"Too many new sessions from this address; try again later",
            );
            return Ok(client.chat_id.borrow().clone());
        };
        client
            .profile_id
            .borrow_mut()
            .clone_from(&identity.profile_id);
        client.session_initialized.set(true);

        let mut chat_id = client.chat_id.borrow().clone();
        let mut reconnect_token = client.reconnect_token.borrow().clone();
        if !requested_chat_id.is_empty()
            && !requested_token.is_empty()
            && self.may_reclaim_chat(&requested_chat_id, &identity.profile_id)
            && let Some((id, token)) =
                self.try_reclaim_session(client, &requested_chat_id, &requested_token)
        {
            chat_id = id;
            reconnect_token = token;
        }
        self.0
            .profile_by_chat
            .borrow_mut()
            .set(chat_id.clone(), identity.profile_id.clone());
        let language = match sb_config::config::config::load_config_safe() {
            Ok(config) => config.language.as_str().to_owned(),
            Err(error) => {
                log_warn(
                    "Failed to load config for language preference, defaulting to en",
                    &[("error", error.into())],
                );
                "en".to_owned()
            }
        };
        self.send_json(
            &client.ws,
            &object([
                ("type", "connected".into()),
                ("chatId", chat_id.as_str().into()),
                ("reconnectToken", reconnect_token.into()),
                ("profileId", identity.profile_id.as_str().into()),
                ("profileToken", identity.profile_token.as_str().into()),
                ("language", language.into()),
            ]),
        );
        // The monitor state, then the answers that found no socket.
        self.replay_monitor_state(&client.ws, &identity.profile_id);
        self.flush_pending_delivery(&chat_id, &client.ws);

        self.consume_post_setup_bootstrap(PostSetupBootstrapContext {
            chat_id: chat_id.clone(),
            profile_id: identity.profile_id,
            profile_token: Some(identity.profile_token),
        });

        let provider = self.0.build_status_provider.borrow().clone();
        if let Some(provider) = provider {
            let status = start(provider(false));
            let (channel, ws) = (self.clone(), client.ws.clone());
            status.react(move |status| match status {
                Ok(status) => channel.send_json(
                    &ws,
                    &object([
                        ("type", "campaign:status".into()),
                        ("payload", status.clone()),
                        ("timestamp", date_now().into()),
                    ]),
                ),
                Err(error) => log_warn(
                    "[WebChannel] build status push failed",
                    &[("error", error.message.clone().into())],
                ),
            });
        }
        Ok(chat_id)
    }
}

fn resolve_legacy_profile_id(data: &Value) -> Option<String> {
    let text = |key: &str| data.get(key).and_then(Value::as_str);
    let legacy = text("legacyProfileChatId")
        .or_else(|| text("profileChatId"))
        .map_or_else(String::new, |s| trim(&s.to_string_lossy()).to_owned());
    is_uuid(&legacy).then_some(legacy)
}
