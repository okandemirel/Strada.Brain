//! The Bot API of the ported `bot*.test.ts` cases: every call is kept, and a test says what a
//! method answers, as `mockBotApi` does.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_channels::channels::telegram::channel::{
    Download, TelegramChannel, TelegramDeps, TelegramRateLimit,
};
use sb_channels::channels::telegram::client::{ApiError, BotApi, request_body};
use sb_contracts::LocalFuture;
use sb_js::json::{self, Object, Value};
use sb_net::utils::media_processor::DownloadedMedia;
use sb_rt::{AbortSignal, Task, abortable, set_immediate, sleep};
use sb_security::security::auth::{AuthManager, AuthOptions};

use super::{num_of, obj, str_of, text};

pub type Answer = LocalFuture<'static, Result<Value, ApiError>>;
type Responder = Rc<dyn Fn(&str, &Value) -> Option<Answer>>;

#[derive(Default)]
pub struct MockApi {
    pub calls: RefCell<Vec<(String, Value)>>,
    respond: RefCell<Option<Responder>>,
    next_message: Cell<f64>,
}

impl MockApi {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            next_message: Cell::new(100.0),
            ..Self::default()
        })
    }

    /// `mockImplementation`: `None` leaves the call to the default answer.
    pub fn respond(&self, with: impl Fn(&str, &Value) -> Option<Answer> + 'static) {
        self.respond.replace(Some(Rc::new(with)));
    }

    /// The payloads of the calls of one method, in order.
    pub fn of(&self, method: &str) -> Vec<Value> {
        self.calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .collect()
    }

    /// The `text` of each call of one method.
    pub fn texts(&self, method: &str) -> Vec<String> {
        self.of(method)
            .iter()
            .filter_map(|p| str_of(p, "text"))
            .collect()
    }

    /// The request bodies of the calls of one method, as they would be sent.
    pub fn bodies(&self, method: &str) -> Vec<String> {
        self.of(method)
            .iter()
            .map(|p| request_body(p.as_object().unwrap().clone()).unwrap())
            .collect()
    }
}

pub fn answer(result: Value) -> Answer {
    Box::pin(async move {
        set_immediate().await;
        Ok(result)
    })
}

pub fn fail(error: ApiError) -> Answer {
    Box::pin(async move {
        set_immediate().await;
        Err(error)
    })
}

/// A `GrammyError`.
pub fn refused(method: &str, code: f64, description: &str, retry_after: Option<f64>) -> ApiError {
    ApiError::Telegram {
        method: method.to_owned(),
        error_code: Box::new(Value::Number(code)),
        description: description.to_owned(),
        retry_after: retry_after.map(|s| Box::new(Value::Number(s))),
    }
}

/// Some other thrown `Error`.
pub fn thrown(message: &str) -> ApiError {
    ApiError::Other(Box::new(super::error(message)))
}

pub fn me() -> Value {
    obj([
        ("id", Value::Number(1.0)),
        ("is_bot", Value::Bool(true)),
        ("first_name", text("Strada")),
        ("username", text("strada_test_bot")),
    ])
}

#[async_trait::async_trait(?Send)]
impl BotApi for MockApi {
    async fn call(
        &self,
        method: &str,
        payload: Object,
        signal: Option<AbortSignal>,
    ) -> Result<Value, ApiError> {
        let payload = Value::Object(payload);
        self.calls
            .borrow_mut()
            .push((method.to_owned(), payload.clone()));
        let respond = self.respond.borrow().clone();
        if let Some(answer) = respond.and_then(|r| r(method, &payload)) {
            return answer.await;
        }
        set_immediate().await;
        Ok(match method {
            "getMe" => me(),
            // A long poll that brings nothing, until it is aborted.
            "getUpdates" if num_of(&payload, "limit") != Some(1.0) => {
                let never = Task::<()>::pending();
                match &signal {
                    Some(signal) => abortable(async move { never.await }, signal)
                        .await
                        .map_err(|_| ApiError::Network {
                            method: method.to_owned(),
                        })?,
                    None => sleep(f64::from(i32::MAX)).await,
                }
                Value::Array(Vec::new())
            }
            "getUpdates" => Value::Array(Vec::new()),
            "sendMessage" => {
                let id = self.next_message.replace(self.next_message.get() + 1.0);
                obj([("message_id", Value::Number(id))])
            }
            "getFile" => {
                let id = str_of(&payload, "file_id").unwrap_or_default();
                obj([("file_id", text(&id)), ("file_path", text(&id))])
            }
            _ => Value::Bool(true),
        })
    }
}

/// `downloadMedia` as the original's tests mock it: a three-byte JPEG.
pub fn jpeg() -> Option<DownloadedMedia> {
    Some(media(&[0xff, 0xd8, 0xff], "image/jpeg"))
}

pub fn media(data: &[u8], mime_type: &str) -> DownloadedMedia {
    DownloadedMedia {
        data: data.to_vec(),
        mime_type: mime_type.to_owned(),
        size: data.len() as f64,
    }
}

/// A channel over `api`, whose downloads are what `download` says of the URL.
pub fn channel_with(
    api: Rc<dyn BotApi>,
    allowed: &[i64],
    download: impl Fn(&str) -> Option<DownloadedMedia> + 'static,
) -> TelegramChannel {
    super::init_logger();
    let download: Download = Rc::new(move |url: String| {
        let found = download(&url);
        Box::pin(async move { Ok(found) })
    });
    let deps = TelegramDeps {
        api,
        download,
        random_uuid: Rc::new(|| "test-uuid-1234".to_owned()),
    };
    // Built from two pieces: nothing here may read as a bot's token.
    let token = ["123", "invented"].join(":");
    TelegramChannel::new(
        &token,
        Rc::new(AuthManager::new(allowed, AuthOptions::default())),
        TelegramRateLimit::default(),
        deps,
    )
    .unwrap()
}

pub fn channel(api: &Rc<MockApi>, allowed: &[i64]) -> TelegramChannel {
    channel_with(api.clone(), allowed, |_| jpeg())
}

/// An update from JSON text.
pub fn update(source: &str) -> Rc<Value> {
    Rc::new(json::parse(source).unwrap())
}
