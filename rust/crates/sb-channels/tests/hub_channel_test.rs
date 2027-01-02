//! `channels/hub/hub-channel.test.ts`. A test whose hub opens the default owner store runs in
//! a process of its own with a home made up for it, as the original fakes the home. The
//! logger's lines are the process's, so the tests take turns.
#![allow(clippy::unwrap_used)]

mod common;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use common::*;
use sb_channels::channels::hub::hub_channel::{HubChannel, HubMember, Optional, OwnerStoreOption};
use sb_channels::channels::hub::owner_store::{HUB_OWNERS_DB_FILE, HubOwnerStore};
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver,
    IChannelRichMessaging, IChannelSender, IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{
    Channel, IChannelAdapter, InstanceStanding, WorkspaceBusEmitter,
};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::learning::feedback::response_attribution::ResponseFeedbackPort;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::TempDir;

const DAY: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const SNOWFLAKE: &str = "1203456789012345678";

type Claims = fn(&str) -> bool;

fn integer(id: &str) -> bool {
    let digits = id.strip_prefix('-').unwrap_or(id);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn digits(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

fn uuid_shape(id: &str) -> bool {
    sb_js::len16(id) == 36 && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
}

fn safe_integer(id: &str) -> bool {
    integer(id) && sb_js::number::to_number(id).abs() <= 9_007_199_254_740_991.0
}

fn guest() -> InstanceStanding {
    InstanceStanding {
        facts: InstanceFacts {
            shared: true,
            owner_profile_id: Some("owner".to_owned()),
        },
        role: InstanceRole::Guest,
    }
}

/// `fake(name, extras)`. A method the original adds through `extras` exists when its flag is
/// set; setters are kept by every fake and read only where the original adds them.
#[derive(Default)]
struct Fake {
    name: String,
    claims: Option<Claims>,
    attachments: bool,
    streams: bool,
    typing: bool,
    interactive: bool,
    delivers: bool,
    standing: bool,
    unhealthy: bool,
    connect_fails: Option<&'static str>,
    handler: RefCell<Option<MessageHandler>>,
    sent: RefCell<Vec<(String, &'static str, String)>>,
    markdown_options: RefCell<Vec<Option<SendMarkdownOptions>>>,
    attached: Cell<u32>,
    delivered: RefCell<Vec<(String, String)>>,
    disconnects: Cell<u32>,
    emitters: RefCell<Vec<WorkspaceBusEmitter>>,
    broadcasts: RefCell<Vec<String>>,
    providers: RefCell<Vec<Rc<dyn Any>>>,
    feedback: RefCell<Vec<Rc<dyn ResponseFeedbackPort>>>,
}

fn fake(name: &str) -> Fake {
    Fake {
        name: name.to_owned(),
        ..Fake::default()
    }
}

impl Fake {
    fn sent(&self) -> Vec<(String, &'static str, String)> {
        self.sent.borrow().clone()
    }

    async fn incoming(&self, chat_id: &str, channel_type: &str) {
        let message = IncomingMessage {
            channel_type: ChannelType::from(channel_type),
            chat_id: chat_id.to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: "u".to_owned(),
            text: JsString::from("hi"),
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: sb_rt::date_now(),
        };
        let handler = self.handler.borrow().clone().unwrap();
        handler(message).await.unwrap();
    }
}

fn line(chat_id: &str, kind: &'static str, text: &str) -> (String, &'static str, String) {
    (chat_id.to_owned(), kind, text.to_owned())
}

fn done<'a>() -> Optional<'a> {
    Some(Box::pin(async { Ok(()) }))
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Fake {
    fn name(&self) -> String {
        self.name.clone()
    }
    async fn connect(&self) -> Result<(), AppError> {
        self.connect_fails.map_or(Ok(()), |why| Err(error(why)))
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        self.disconnects.set(self.disconnects.get() + 1);
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        !self.unhealthy
    }
}

impl IChannelReceiver for Fake {
    fn on_message(&self, handler: MessageHandler) {
        self.handler.replace(Some(handler));
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Fake {
    async fn send_text(&self, chat_id: &str, value: &JsString) -> Result<(), AppError> {
        self.sent
            .borrow_mut()
            .push(line(chat_id, "text", &value.to_string_lossy()));
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.markdown_options.borrow_mut().push(options);
        self.sent
            .borrow_mut()
            .push(line(chat_id, "markdown", &markdown.to_string_lossy()));
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Fake {
    async fn request_confirmation(&self, _req: ConfirmationRequest) -> Result<JsString, AppError> {
        Ok(JsString::from("Yes"))
    }
}

impl Channel for Fake {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        self.interactive.then_some(self as &dyn IChannelInteractive)
    }
}

impl IChannelAdapter for Fake {
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        self.claims.map(|claims| claims(chat_id))
    }
    fn set_workspace_bus_emitter(&self, emitter: Option<WorkspaceBusEmitter>) {
        self.emitters.borrow_mut().extend(emitter);
    }
    fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        self.feedback.borrow_mut().extend(port);
    }
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<InstanceStanding> {
        (self.standing && caller.channel_type.as_deref() == Some("web")).then(guest)
    }
}

impl HubMember for Fake {
    fn markdown_delivered<'a>(
        &'a self,
        chat_id: &'a str,
        markdown: &'a JsString,
    ) -> Optional<'a, bool> {
        if !self.delivers {
            return None;
        }
        self.delivered
            .borrow_mut()
            .push((chat_id.to_owned(), markdown.to_string_lossy()));
        Some(Box::pin(async { Ok(false) }))
    }
    fn typing_indicator<'a>(&'a self, _chat_id: &'a str) -> Optional<'a> {
        if self.typing { done() } else { None }
    }
    fn attachment<'a>(&'a self, _chat_id: &'a str, _attachment: Attachment) -> Optional<'a> {
        if !self.attachments {
            return None;
        }
        self.attached.set(self.attached.get() + 1);
        done()
    }
    fn stream_start<'a>(&'a self, _chat_id: &'a str) -> Optional<'a, Option<String>> {
        if !self.streams {
            return None;
        }
        Some(Box::pin(async { Ok(Some("stream-1".to_owned())) }))
    }
    fn broadcast_raw(&self, message: &JsString) {
        self.broadcasts.borrow_mut().push(message.to_string_lossy());
    }
    fn set_build_status_provider(&self, provider: Rc<dyn Any>) {
        self.providers.borrow_mut().push(provider);
    }
}

fn hub_of(members: &[&Rc<Fake>], store: OwnerStoreOption) -> Result<HubChannel, AppError> {
    let members = members
        .iter()
        .map(|m| Rc::clone(m) as Rc<dyn HubMember>)
        .collect();
    HubChannel::new(members, store)
}

fn memory(members: &[&Rc<Fake>]) -> HubChannel {
    hub_of(members, OwnerStoreOption::None).unwrap()
}

fn given(members: &[&Rc<Fake>], store: &Rc<HubOwnerStore>) -> HubChannel {
    hub_of(members, OwnerStoreOption::Given(store.clone())).unwrap()
}

fn listen(hub: &HubChannel) {
    hub.on_message(Rc::new(|_| Box::pin(async { Ok(()) })));
}

fn text(value: &str) -> JsString {
    JsString::from(value)
}

async fn markdown(hub: &HubChannel, chat_id: &str, value: &str) {
    hub.send_markdown(chat_id, &text(value), None)
        .await
        .unwrap();
}

fn names(hub: &HubChannel) -> BTreeMap<String, String> {
    hub.owner_names().into_iter().collect()
}

fn load(store: &HubOwnerStore) -> BTreeMap<String, String> {
    store
        .load_entries()
        .into_iter()
        .map(|e| (e.chat_id, e.channel_type))
        .collect()
}

fn open(path: &Path) -> Rc<HubOwnerStore> {
    Rc::new(HubOwnerStore::new(path.to_string_lossy().into_owned()))
}

fn warnings() -> Vec<String> {
    events_starting("log warn ")
}

fn test<F: Future<Output = ()> + 'static>(body: impl FnOnce() -> F + 'static) {
    let _turn = serial();
    reset_events();
    run_virtual(async move { body().await });
}

/// The default store's place under the fake home.
fn default_db() -> PathBuf {
    // Windows keeps the Strada home under the local application data.
    let (under, strada) = if cfg!(windows) {
        ("LOCALAPPDATA", "Strada")
    } else {
        ("HOME", ".strada")
    };
    PathBuf::from(std::env::var(under).unwrap())
        .join(strada)
        .join(HUB_OWNERS_DB_FILE)
}

/// [`test`] in a process with a home of its own.
fn test_at_home<F: Future<Output = ()> + 'static>(name: &str, body: impl FnOnce() -> F + 'static) {
    let home = TempDir::new().unwrap();
    let home = PathBuf::from(home.path());
    let local = home.join("AppData").join("Local");
    let env: [(&str, &Path); 3] = [
        ("HOME", &home),
        ("USERPROFILE", &home),
        ("LOCALAPPDATA", &local),
    ];
    in_child(name, &env, &["STRADA_HOME"], || {
        // Nothing is opened unless it lands under the fake home.
        assert_eq!(
            HubOwnerStore::default_path(),
            default_db().to_string_lossy()
        );
        test(body);
    });
}

/// `track(new HubChannel(members))`; the caller disconnects at the end.
fn tracked(members: &[&Rc<Fake>]) -> HubChannel {
    hub_of(members, OwnerStoreOption::Default).unwrap()
}

#[test]
fn needs_at_least_two_members_and_names_itself_after_them() {
    test_at_home(
        "needs_at_least_two_members_and_names_itself_after_them",
        || async {
            let web = Rc::new(fake("web"));
            let one = hub_of(&[&web], OwnerStoreOption::Default);
            assert!(one.err().unwrap().message.contains("at least two"));
            let hub = tracked(&[&Rc::new(fake("web")), &Rc::new(fake("telegram"))]);
            assert_eq!(hub.name(), "web+telegram");
            hub.disconnect().await.unwrap();
        },
    );
}

#[test]
fn delivers_every_members_messages_to_the_one_handler_and_replies_on_the_member_the_chat_arrived_on()
 {
    test_at_home(
        "delivers_every_members_messages_to_the_one_handler_and_replies_on_the_member_the_chat_arrived_on",
        || async {
            let uuid = "6f9619ff-8b86-d011-b42d-00c04fc964ff";
            let (web, tg) = (Rc::new(fake("web")), Rc::new(fake("telegram")));
            let hub = tracked(&[&web, &tg]);
            let received: Rc<RefCell<Vec<String>>> = Rc::default();
            let kept = received.clone();
            hub.on_message(Rc::new(move |msg| {
                kept.borrow_mut()
                    .push(format!("{}:{}", msg.channel_type.as_str(), msg.chat_id));
                Box::pin(async { Ok(()) })
            }));

            tg.incoming("12345", "telegram").await;
            web.incoming(uuid, "web").await;
            assert_eq!(
                *received.borrow(),
                ["telegram:12345".to_owned(), format!("web:{uuid}")]
            );

            markdown(&hub, "12345", "for telegram").await;
            hub.send_text(uuid, &text("for web")).await.unwrap();
            assert_eq!(tg.sent(), [line("12345", "markdown", "for telegram")]);
            assert_eq!(web.sent(), [line(uuid, "text", "for web")]);
            assert!(warnings().is_empty(), "{:?}", warnings());
            hub.disconnect().await.unwrap();
        },
    );
}

#[test]
fn routes_a_chat_it_never_saw_to_the_member_that_claims_the_ids_shape_else_to_the_primary_with_one_warning()
 {
    test_at_home(
        "routes_a_chat_it_never_saw_to_the_member_that_claims_the_ids_shape_else_to_the_primary_with_one_warning",
        || async {
            let web = Rc::new(Fake {
                claims: Some(uuid_shape),
                ..fake("web")
            });
            let tg = Rc::new(Fake {
                claims: Some(integer),
                ..fake("telegram")
            });
            let hub = tracked(&[&web, &tg]);

            markdown(&hub, "-100999", "persisted campaign chat").await;
            assert_eq!(tg.sent().len(), 1);
            assert_eq!(web.sent().len(), 0);

            markdown(&hub, "cli-local", "guardian note").await;
            markdown(&hub, "cli-local", "second note").await;
            let notes: Vec<String> = web.sent().into_iter().map(|s| s.2).collect();
            assert_eq!(notes, ["guardian note", "second note"]);
            let warned = warnings();
            assert_eq!(warned.len(), 1, "{warned:?}");
            assert!(warned[0].contains("\"chatId\":\"cli-local\""));
            assert!(warned[0].contains("\"primary\":\"web\""));
            hub.disconnect().await.unwrap();
        },
    );
}

fn image(url: Option<&str>) -> Attachment {
    Attachment {
        r#type: AttachmentType::Image,
        name: "shot.png".to_owned().into(),
        url: url.map(str::to_owned),
        data: None,
        mime_type: None,
        size: None,
    }
}

#[test]
fn degrades_per_chat_capabilities_a_member_lacks_explicitly_instead_of_dropping_them() {
    test_at_home(
        "degrades_per_chat_capabilities_a_member_lacks_explicitly_instead_of_dropping_them",
        || async {
            let uuid = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
            let tg = Rc::new(Fake {
                claims: Some(digits),
                ..fake("telegram")
            });
            let web = Rc::new(Fake {
                attachments: true,
                streams: true,
                typing: true,
                ..fake("web")
            });
            let hub = tracked(&[&web, &tg]);
            listen(&hub);
            web.incoming(uuid, "web").await;

            hub.send_attachment("777", image(Some("https://x/shot.png")))
                .await
                .unwrap();
            assert_eq!(
                tg.sent(),
                [line(
                    "777",
                    "markdown",
                    "📎 image: shot.png — https://x/shot.png"
                )]
            );
            hub.send_attachment(uuid, image(None)).await.unwrap();
            assert_eq!(web.attached.get(), 1);

            assert_eq!(hub.start_streaming_message("777").await.unwrap(), None);
            assert_eq!(
                hub.start_streaming_message(uuid).await.unwrap().as_deref(),
                Some("stream-1")
            );
            hub.finalize_streaming_message("777", "none", &text("final text"))
                .await
                .unwrap();
            assert_eq!(tg.sent()[1], line("777", "markdown", "final text"));

            hub.send_typing_indicator("777").await.unwrap();
            let refused = hub
                .request_confirmation(ConfirmationRequest {
                    chat_id: "777".to_owned(),
                    user_id: None,
                    question: text(""),
                    options: Vec::new(),
                    details: None,
                })
                .await
                .unwrap_err();
            assert!(refused.message.contains("cannot ask for confirmation"));
            hub.disconnect().await.unwrap();
        },
    );
}

#[test]
fn fans_setters_and_broadcasts_out_to_every_member_that_implements_them() {
    test_at_home(
        "fans_setters_and_broadcasts_out_to_every_member_that_implements_them",
        || async {
            let (web, tg) = (Rc::new(fake("web")), Rc::new(fake("telegram")));
            let hub = tracked(&[&web, &tg]);
            let emitter: WorkspaceBusEmitter = Rc::new(|_: &str, _: Value| Some(true));
            hub.set_workspace_bus_emitter(Some(emitter.clone()));
            hub.broadcast_raw(&text("{\"type\":\"campaign:status\"}"));
            hub.set_build_status_provider(Rc::new("provider"));
            let feedback: Rc<dyn ResponseFeedbackPort> = Rc::new(KeptFeedback::default());
            hub.set_feedback_handler(Some(feedback.clone()));

            assert!(Rc::ptr_eq(&web.emitters.borrow()[0], &emitter));
            assert_eq!(*web.broadcasts.borrow(), ["{\"type\":\"campaign:status\"}"]);
            assert_eq!(
                web.providers.borrow()[0].downcast_ref::<&str>(),
                Some(&"provider")
            );
            assert!(Rc::ptr_eq(&web.feedback.borrow()[0], &feedback));
            assert!(Rc::ptr_eq(&tg.feedback.borrow()[0], &feedback));
            hub.disconnect().await.unwrap();
        },
    );
}

#[test]
fn asks_the_member_that_knows_a_caller_how_it_stands_and_nobody_else() {
    test_at_home(
        "asks_the_member_that_knows_a_caller_how_it_stands_and_nobody_else",
        || async {
            let web = Rc::new(Fake {
                standing: true,
                ..fake("web")
            });
            let tg = Rc::new(fake("telegram"));
            let hub = tracked(&[&tg, &web]);
            let caller = |user: &str, channel: &str| ChatCaller {
                chat_id: "c".to_owned(),
                user_id: Some(user.to_owned()),
                channel_type: Some(channel.to_owned()),
            };
            assert_eq!(hub.instance_standing_of(&caller("p", "web")), Some(guest()));
            assert_eq!(hub.instance_standing_of(&caller("111", "telegram")), None);
            hub.disconnect().await.unwrap();
        },
    );
}

#[test]
fn passes_a_final_responses_attribution_through_to_the_owning_member() {
    test(|| async {
        let tg = Rc::new(Fake {
            claims: Some(digits),
            ..fake("telegram")
        });
        let hub = memory(&[&Rc::new(fake("web")), &tg]);
        let options = SendMarkdownOptions {
            response_attribution: Some(attribution_of("run-1", "u")),
        };
        hub.send_markdown("777", &text("the answer"), Some(options.clone()))
            .await
            .unwrap();
        assert_eq!(tg.sent(), [line("777", "markdown", "the answer")]);
        let passed = tg.markdown_options.borrow()[0].clone().unwrap();
        assert_eq!(passed.response_attribution, options.response_attribution);
    });
}

#[test]
fn keeps_the_first_owner_of_a_chat_id_when_a_later_inbound_arrives_on_another_member_and_binds_by_owner_row()
 {
    test(|| async {
        let (slack, tg) = (Rc::new(fake("slack")), Rc::new(fake("telegram")));
        let hub = memory(&[&slack, &tg]);
        listen(&hub);

        slack.incoming("shared-id", "slack").await;
        tg.incoming("shared-id", "telegram").await;
        markdown(&hub, "shared-id", "reply").await;
        assert_eq!(slack.sent(), [line("shared-id", "markdown", "reply")]);
        assert!(tg.sent().is_empty());

        assert_eq!(hub.bind_owner("persisted", "telegram"), Some(Some(true)));
        assert_eq!(
            hub.bind_owner("persisted", "no-such-member"),
            Some(Some(false))
        );
        hub.send_text("persisted", &text("goal done"))
            .await
            .unwrap();
        assert_eq!(tg.sent(), [line("persisted", "text", "goal done")]);
        assert!(warnings().is_empty(), "{:?}", warnings());
    });
}

#[test]
fn never_records_a_shape_guess_the_first_inbound_binds_the_chat_and_nothing_guessed_is_persisted() {
    test(|| async {
        let store = Rc::new(HubOwnerStore::new(":memory:"));
        let tg = Rc::new(Fake {
            claims: Some(integer),
            ..fake("telegram")
        });
        let discord = Rc::new(fake("discord"));
        let hub = given(&[&tg, &discord], &store);
        listen(&hub);

        markdown(&hub, SNOWFLAKE, "task result before any inbound").await;
        assert_eq!(tg.sent().len(), 1);
        assert!(!names(&hub).contains_key(SNOWFLAKE));
        assert!(!load(&store).contains_key(SNOWFLAKE));

        discord.incoming(SNOWFLAKE, "discord").await;
        markdown(&hub, SNOWFLAKE, "reply").await;
        assert_eq!(discord.sent(), [line(SNOWFLAKE, "markdown", "reply")]);
        assert_eq!(tg.sent().len(), 1);
        assert_eq!(load(&store)[SNOWFLAKE], "discord");
        store.close();
    });
}

#[test]
fn lets_an_inbound_take_back_a_chat_whose_recorded_member_disowns_the_ids_shape_a_guess_an_older_hub_persisted()
 {
    test(|| async {
        let store = Rc::new(HubOwnerStore::new(":memory:"));
        store.bind(SNOWFLAKE, "telegram");
        let tg = Rc::new(Fake {
            claims: Some(safe_integer),
            ..fake("telegram")
        });
        let discord = Rc::new(fake("discord"));
        let hub = given(&[&tg, &discord], &store);
        listen(&hub);

        discord.incoming(SNOWFLAKE, "discord").await;
        markdown(&hub, SNOWFLAKE, "reply").await;
        assert_eq!(discord.sent(), [line(SNOWFLAKE, "markdown", "reply")]);
        assert!(tg.sent().is_empty());
        assert_eq!(load(&store)[SNOWFLAKE], "discord");
        store.close();
    });
}

#[test]
fn asks_the_owning_member_whether_a_markdown_message_left_and_answers_yes_only_for_one_that_cannot_queue()
 {
    fn own(id: &str) -> bool {
        id == "6f9619ff-8b86-d011-b42d-00c04fc964ff"
    }
    test(|| async {
        let uuid = "6f9619ff-8b86-d011-b42d-00c04fc964ff";
        let web = Rc::new(Fake {
            claims: Some(own),
            delivers: true,
            ..fake("web")
        });
        let tg = Rc::new(Fake {
            claims: Some(digits),
            ..fake("telegram")
        });
        let hub = memory(&[&tg, &web]);
        let report = text("Your game is ready.");

        let left = hub.markdown_delivered(uuid, &report).unwrap().await;
        assert!(!left.unwrap());
        assert_eq!(
            *web.delivered.borrow(),
            [(uuid.to_owned(), "Your game is ready.".to_owned())]
        );
        assert!(web.sent().is_empty());

        let left = hub.markdown_delivered("777", &report).unwrap().await;
        assert!(left.unwrap());
        assert_eq!(tg.sent(), [line("777", "markdown", "Your game is ready.")]);
    });
}

#[test]
fn restores_chat_ownership_from_the_owner_store_after_a_simulated_restart() {
    test(|| async {
        let chat = "C123:1700000000.000100";
        let dir = TempDir::new().unwrap();
        let path = Path::new(&dir.path()).join(HUB_OWNERS_DB_FILE);
        let store = open(&path);
        let (slack1, tg1) = (Rc::new(fake("slack")), Rc::new(fake("telegram")));
        let hub1 = given(&[&tg1, &slack1], &store);
        listen(&hub1);
        slack1.incoming(chat, "slack").await;
        hub1.disconnect().await.unwrap();
        store.close();

        let (slack2, tg2) = (Rc::new(fake("slack")), Rc::new(fake("telegram")));
        let store2 = open(&path);
        let hub2 = given(&[&tg2, &slack2], &store2);
        listen(&hub2);
        markdown(&hub2, chat, "goal finished").await;
        assert_eq!(slack2.sent(), [line(chat, "markdown", "goal finished")]);
        assert!(tg2.sent().is_empty());
        assert!(warnings().is_empty(), "{:?}", warnings());
        assert_eq!(names(&hub2)[chat], "slack");
        store2.close();
    });
}

#[test]
fn persists_ownership_under_the_strada_home_by_default() {
    test_at_home(
        "persists_ownership_under_the_strada_home_by_default",
        || async {
            let (web, tg) = (Rc::new(fake("web")), Rc::new(fake("telegram")));
            let hub = tracked(&[&web, &tg]);
            listen(&hub);
            tg.incoming("4242", "telegram").await;
            assert!(default_db().exists());
            let persisted = open(&default_db());
            assert_eq!(load(&persisted)["4242"], "telegram");
            persisted.close();
            hub.disconnect().await.unwrap();
        },
    );
}

#[test]
fn says_per_chat_whether_a_question_can_be_put_by_the_member_that_owns_the_chat() {
    test(|| async {
        let web = Rc::new(Fake {
            interactive: true,
            ..fake("web")
        });
        let discord = Rc::new(fake("discord"));
        let hub = memory(&[&web, &discord]);
        listen(&hub);
        web.incoming("asks", "web").await;
        discord.incoming("cannot", "discord").await;
        assert!(hub.can_request_confirmation("asks"));
        assert!(!hub.can_request_confirmation("cannot"));
    });
}

#[test]
fn closes_the_default_owner_store_it_opened_when_it_disconnects() {
    test_at_home(
        "closes_the_default_owner_store_it_opened_when_it_disconnects",
        || async {
            let hub = tracked(&[&Rc::new(fake("web")), &Rc::new(fake("telegram"))]);
            if Path::new("/proc/self/fd").exists() {
                assert!(open_descriptors_on(&default_db()) > 0);
            }
            hub.disconnect().await.unwrap();
            assert_eq!(open_descriptors_on(&default_db()), 0);
        },
    );
}

#[test]
fn leaves_a_store_the_caller_passed_in_open_for_the_caller_to_close() {
    test(|| async {
        let dir = TempDir::new().unwrap();
        let store = open(&Path::new(&dir.path()).join(HUB_OWNERS_DB_FILE));
        let hub = given(&[&Rc::new(fake("web")), &Rc::new(fake("telegram"))], &store);
        hub.disconnect().await.unwrap();
        store.bind("after-disconnect", "web");
        assert_eq!(load(&store)["after-disconnect"], "web");
        store.close();
    });
}

#[test]
fn connects_members_in_order_rolls_back_on_a_failure_and_is_healthy_only_when_all_are() {
    test_at_home(
        "connects_members_in_order_rolls_back_on_a_failure_and_is_healthy_only_when_all_are",
        || async {
            let web = Rc::new(fake("web"));
            let tg = Rc::new(Fake {
                connect_fails: Some("401 bad token"),
                ..fake("telegram")
            });
            let hub = tracked(&[&web, &tg]);
            let failed = hub.connect().await.unwrap_err().message;
            assert!(
                failed.contains("\"telegram\" failed to connect: 401 bad token"),
                "{failed}"
            );
            assert_eq!(web.disconnects.get(), 1);

            let sick = Rc::new(Fake {
                unhealthy: true,
                ..fake("telegram")
            });
            let ok = tracked(&[&Rc::new(fake("web")), &sick]);
            assert!(!ok.is_healthy());
            assert_eq!(
                ok.member_health(),
                [("web".to_owned(), true), ("telegram".to_owned(), false)]
            );
            ok.disconnect().await.unwrap();
            hub.disconnect().await.unwrap();
        },
    );
}

#[test]
fn two_hubs_writing_at_once_keep_both_bindings_and_neither_resurrects_a_chat_the_other_rebound() {
    test(|| async {
        let chat = "C111:1700000000.000100";
        let dir = TempDir::new().unwrap();
        let path = Path::new(&dir.path()).join(HUB_OWNERS_DB_FILE);
        let (store_a, store_b) = (open(&path), open(&path));
        let (slack_a, tg_a) = (Rc::new(fake("slack")), Rc::new(fake("telegram")));
        let hub_a = given(&[&tg_a, &slack_a], &store_a);
        listen(&hub_a);
        let (slack_b, tg_b) = (Rc::new(fake("slack")), Rc::new(fake("telegram")));
        let hub_b = given(&[&tg_b, &slack_b], &store_b);
        listen(&hub_b);

        slack_a.incoming(chat, "slack").await;
        tg_b.incoming("222333", "telegram").await;

        let on_disk = open(&path);
        assert_eq!(load(&on_disk)[chat], "slack");
        assert_eq!(load(&on_disk)["222333"], "telegram");
        on_disk.close();

        assert!(hub_b.bind_owner_name(chat, "telegram"));
        tg_a.incoming("444555", "telegram").await;
        let after = open(&path);
        assert_eq!(load(&after)[chat], "telegram");
        assert_eq!(load(&after)["444555"], "telegram");
        after.close();
        store_a.close();
        store_b.close();
    });
}

#[test]
fn drops_persisted_bindings_unused_past_the_ttl_when_it_loads_them() {
    test(|| async {
        let dir = TempDir::new().unwrap();
        let path = Path::new(&dir.path()).join(HUB_OWNERS_DB_FILE);
        let seed = open(&path);
        seed.bind("stale-chat", "slack");
        seed.bind("fresh-chat", "slack");
        seed.close();
        let raw = sb_sqlite::Connection::open(&path).unwrap();
        raw.execute_batch(&format!(
            "UPDATE hub_owners SET updated_at = {} WHERE chat_id = 'stale-chat'",
            (sb_rt::date_now() - 120.0 * DAY) as i64
        ))
        .unwrap();
        drop(raw);

        let store = open(&path);
        let hub = given(
            &[&Rc::new(fake("telegram")), &Rc::new(fake("slack"))],
            &store,
        );
        let kept: Vec<String> = hub.owner_names().into_iter().map(|o| o.0).collect();
        assert_eq!(kept, ["fresh-chat"]);
        let stored: Vec<String> = store
            .load_entries()
            .into_iter()
            .map(|e| e.chat_id)
            .collect();
        assert_eq!(stored, ["fresh-chat"]);
        store.close();
    });
}

#[test]
fn forgets_a_binding_unused_past_the_ttl_while_running() {
    test(|| async {
        let hub = memory(&[&Rc::new(fake("telegram")), &Rc::new(fake("slack"))]);
        assert!(hub.bind_owner_name("chat-1", "slack"));
        advance(91.0 * DAY).await;
        assert_eq!(hub.owner_of("chat-1").name(), "telegram");
        assert!(!names(&hub).contains_key("chat-1"));
    });
}

#[test]
fn keeps_at_most_10000_bindings_least_recently_used_dropped_first() {
    test(|| async {
        let hub = memory(&[&Rc::new(fake("telegram")), &Rc::new(fake("slack"))]);
        for i in 0..=10_000 {
            hub.bind_owner_name(&format!("chat-{i}"), "slack");
        }
        let names = names(&hub);
        assert_eq!(names.len(), 10_000);
        assert!(!names.contains_key("chat-0"));
        assert!(names.contains_key("chat-10000"));
    });
}
