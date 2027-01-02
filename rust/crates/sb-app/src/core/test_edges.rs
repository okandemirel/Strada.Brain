//! What a golden run replaces of the boot (`vi.mock` of `bootstrap-channels` and
//! `framework-vault-targets`, in the original's tests). Never in a product build.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

use sb_channels::channels::hub::hub_channel::HubMember;
use sb_retrieval::vault::framework_vault_targets::FrameworkVaultTarget;

/// What `initializeChannel` calls.
pub type ChannelFactory = Rc<dyn Fn() -> Rc<dyn HubMember>>;

#[derive(Default)]
struct Edges {
    channel: Option<ChannelFactory>,
    no_framework_targets: bool,
    /// The address of each unified budget manager the boot built.
    budgets: Vec<usize>,
    /// The address of the manager each wiring of model selection was handed.
    selection_budgets: Vec<usize>,
}

thread_local! {
    static EDGES: RefCell<Edges> = RefCell::default();
}

/// How long making the reasoning loop takes, as the original's imports there do.
static CORE_LOADING_MS: AtomicU64 = AtomicU64::new(0);

/// The reasoning loop is made `ms` later from now on (W12-CMP4).
pub fn load_core_slowly(ms: u64) {
    CORE_LOADING_MS.store(ms, SeqCst);
}

pub(crate) fn core_loading() {
    let ms = CORE_LOADING_MS.load(SeqCst);
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// `initializeChannel` hands out what `channel` builds from now on.
pub fn replace_channel(channel: ChannelFactory) {
    EDGES.with_borrow_mut(|edges| edges.channel = Some(channel));
}

/// `frameworkVaultTargets` offers no target from now on.
pub fn no_framework_vault_targets() {
    EDGES.with_borrow_mut(|edges| edges.no_framework_targets = true);
}

pub(crate) fn budget_built(at: usize) {
    EDGES.with_borrow_mut(|edges| edges.budgets.push(at));
}

pub(crate) fn selection_wired(budget: usize) {
    EDGES.with_borrow_mut(|edges| edges.selection_budgets.push(budget));
}

/// The managers built, and those handed to model selection, since the last [`reset`].
pub fn budgets() -> (Vec<usize>, Vec<usize>) {
    EDGES.with_borrow(|edges| (edges.budgets.clone(), edges.selection_budgets.clone()))
}

/// Every replacement is undone.
pub fn reset() {
    EDGES.take();
}

pub(crate) fn channel() -> Option<Rc<dyn HubMember>> {
    let factory = EDGES.with_borrow(|edges| edges.channel.clone());
    factory.map(|build| build())
}

pub(crate) fn framework_targets(targets: Vec<FrameworkVaultTarget>) -> Vec<FrameworkVaultTarget> {
    if EDGES.with_borrow(|edges| edges.no_framework_targets) {
        Vec::new()
    } else {
        targets
    }
}

/// The chat services of the shadow comparison (W10-CMP3): with `SB_FAKE_CHAT`, the port of a
/// fake server on loopback, the channels talk to it over plain HTTP in place of theirs.
pub(crate) mod fake_chat {
    use std::rc::Rc;

    use sb_channels::channels::discord::bot::{DiscordDeps, ProcessMedia};
    use sb_channels::channels::slack::bolt::app::{Environment, app_factory};
    use sb_channels::channels::telegram::channel::TelegramDeps;
    use sb_channels::channels::telegram::client::HttpBotApi;
    use sb_contracts::AppError;
    use sb_net::net::{SocketTransport, TlsTrust};
    use sb_net::utils::media_processor::{MediaNet, download_media};
    use sb_rt::{Task, start};
    use sb_security::security::browser_security::{
        DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport, ResolvedAddress,
        TargetResolver,
    };

    use crate::core::bootstrap_channels::ChannelHost;

    /// A public address, which the check against private ones passes.
    const ADDRESS: &str = "93.184.216.34";
    const HOSTS: [&str; 3] = [
        "https://api.telegram.org",
        "https://cdn.discordapp.com",
        "https://files.slack.com",
    ];

    struct Redirected {
        inner: SocketTransport,
        fake: String,
    }

    impl PinnedTransport for Redirected {
        fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
            self.inner.agent(lookup)
        }

        fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
            let url = HOSTS
                .iter()
                .find_map(|host| url.strip_prefix(host))
                .map_or_else(|| url.to_owned(), |rest| format!("{}{rest}", self.fake));
            self.inner.fetch(&url, request)
        }
    }

    pub(crate) fn replaced(
        host: ChannelHost,
        env: &std::collections::HashMap<String, String>,
    ) -> ChannelHost {
        let Some(port) = env.get("SB_FAKE_CHAT").cloned() else {
            return host;
        };
        let fake = format!("http://127.0.0.1:{port}");
        let resolver: TargetResolver = Rc::new(|_| {
            let found = Task::pending();
            found.settle(Ok(vec![ResolvedAddress {
                address: ADDRESS.to_owned(),
                family: 4,
            }]));
            found
        });
        let net = MediaNet {
            transport: Rc::new(Redirected {
                inner: SocketTransport::new(TlsTrust::default()),
                fake: fake.clone(),
            }),
            resolver: Some(resolver),
        };
        let slack = host.slack.clone();
        let (slack_api, slack_net) = (format!("{fake}/api/"), net.clone());
        let mut discord = DiscordDeps::process(Some(format!("127.0.0.1:{port}")));
        discord.media = Rc::new(ProcessMedia::over(net.clone()));
        ChannelHost {
            telegram: Rc::new(move |token| {
                let mut deps = TelegramDeps::process(token)?;
                deps.api = Rc::new(HttpBotApi::new(token, fake.clone())?);
                let net = net.clone();
                deps.download = Rc::new(move |url| {
                    let net = net.clone();
                    Box::pin(async move {
                        start(download_media(net, url, None))
                            .await
                            .map_err(|e| AppError::new(e.to_string()))
                    })
                });
                Ok(deps)
            }),
            discord,
            slack: Rc::new(move || {
                let mut deps = slack();
                deps.app = app_factory(Environment {
                    api_url: slack_api.clone(),
                    random: deps.random.clone(),
                });
                let net = slack_net.clone();
                deps.download = Rc::new(move |url, headers| {
                    let net = net.clone();
                    Box::pin(async move {
                        start(download_media(net, url, Some(headers)))
                            .await
                            .map_err(|e| AppError::new(e.to_string()))
                    })
                });
                deps
            }),
            ..host
        }
    }
}
