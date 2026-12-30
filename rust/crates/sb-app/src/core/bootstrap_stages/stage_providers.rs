//! Boot stage: auth, embeddings, then the providers, memory and channel side by side.

use std::rc::Rc;

use sb_channels::channels::hub::hub_channel::HubMember;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_retrieval::rag::embeddings::embedding_cache::CachedEmbeddingProvider;
use sb_rt::start;

use super::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, EmbeddingState, ProviderInitResult, ProviderRuntimeStageDeps,
    ProviderRuntimeStageResult,
};
use crate::core::bootstrap_memory::BootMemory;
use crate::core::promise::started;

/// The embedder the startup check talks to.
pub trait VerifiedEmbedder: IEmbeddingProvider {
    fn adopt_measured_dimensions(&self, dimensions: f64);
}

impl VerifiedEmbedder for CachedEmbeddingProvider {
    fn adopt_measured_dimensions(&self, dimensions: f64) {
        CachedEmbeddingProvider::adopt_measured_dimensions(self, dimensions);
    }
}

/// A memory the stage can give back when a sibling fails.
pub trait StageMemory {
    fn shutdown_memory(self: Rc<Self>) -> impl Future<Output = Result<(), AppError>> + 'static;
}

impl StageMemory for BootMemory {
    fn shutdown_memory(self: Rc<Self>) -> impl Future<Output = Result<(), AppError>> + 'static {
        async move {
            // The result it answers is not read; only a throw counts.
            self.manager.shutdown().await.map(drop)
        }
    }
}

/// A channel the stage can give back when a sibling fails.
pub trait StageChannel {
    fn disconnect_channel(self: Rc<Self>) -> impl Future<Output = Result<(), AppError>> + 'static;
}

impl StageChannel for dyn HubMember {
    fn disconnect_channel(self: Rc<Self>) -> impl Future<Output = Result<(), AppError>> + 'static {
        async move { IChannelCore::disconnect(&*self).await }
    }
}

/// A provider manager the stage can give back when a sibling fails.
pub trait StageProviders {
    fn shutdown_providers(&self) -> Result<(), AppError>;
}

impl StageProviders for ProviderManager {
    fn shutdown_providers(&self) -> Result<(), AppError> {
        self.shutdown();
        Ok(())
    }
}

pub struct VerifiedEmbedding<E> {
    pub cached_embedding_provider: Option<Rc<E>>,
    pub embedding_status: BootstrapEmbeddingStatus,
}

pub async fn verify_embedding_provider_connection<E: VerifiedEmbedder + 'static>(
    cached_embedding_provider: Option<Rc<E>>,
    embedding_status: BootstrapEmbeddingStatus,
    logger: &'static Logger,
    is_transient: impl Fn(&str) -> bool,
) -> VerifiedEmbedding<E> {
    let Some(provider) = cached_embedding_provider else {
        return VerifiedEmbedding {
            cached_embedding_provider: None,
            embedding_status,
        };
    };

    let asked = provider.clone();
    let probe = start(async move { asked.embed(vec![JsString::from("test")]).await }).await;
    match probe {
        Ok(probe) => {
            // A reply proves the endpoint, not the size every index is built at.
            let declared = provider.dimensions();
            let measured = probe.embeddings.first().map(|vector| vector.len() as f64);
            if let Some(measured) = measured
                && measured > 0.0
                && measured != declared
            {
                provider.adopt_measured_dimensions(measured);
                let notice = format!(
                    "Embedding provider {} declared {} dimensions but returns {}; using {}.",
                    provider.name(),
                    number_to_string(declared),
                    number_to_string(measured),
                    number_to_string(measured),
                );
                let _ = logger.warn(notice.as_str(), None);
                return VerifiedEmbedding {
                    cached_embedding_provider: Some(provider),
                    embedding_status: BootstrapEmbeddingStatus {
                        verified: true,
                        active_dimensions: Some(measured),
                        notice: Some(notice),
                        ..embedding_status
                    },
                };
            }
            let _ = logger.info("Embedding provider verified", None);
            VerifiedEmbedding {
                cached_embedding_provider: Some(provider),
                embedding_status: BootstrapEmbeddingStatus {
                    verified: true,
                    ..embedding_status
                },
            }
        }
        Err(error) => {
            if is_transient(&error.message) {
                let notice = format!(
                    "Embedding provider could not be verified at startup ({}). Keeping live embeddings enabled and retrying on demand.",
                    error.message
                );
                let _ = logger.warn(notice.as_str(), None);
                return VerifiedEmbedding {
                    cached_embedding_provider: Some(provider),
                    embedding_status: BootstrapEmbeddingStatus {
                        verified: false,
                        using_hash_fallback: false,
                        notice: Some(notice),
                        ..embedding_status
                    },
                };
            }

            let notice = format!(
                "Embedding provider unreachable, falling back to hash embeddings: {}",
                error.message
            );
            let _ = logger.warn(notice.as_str(), None);
            VerifiedEmbedding {
                cached_embedding_provider: None,
                embedding_status: BootstrapEmbeddingStatus {
                    state: EmbeddingState::Degraded,
                    verified: false,
                    using_hash_fallback: true,
                    notice: Some(notice),
                    ..embedding_status
                },
            }
        }
    }
}

fn warn_dispose(logger: &'static Logger, message: &str, error: &AppError) {
    let meta: Meta = [("error", Value::from(error.message.as_str()))]
        .into_iter()
        .collect();
    let _ = logger.warn(message, Some(meta));
}

pub async fn initialize_provider_runtime_stage<M, Mem, Ch, E>(
    channel_type: String,
    config: Rc<Config>,
    logger: &'static Logger,
    deps: Rc<ProviderRuntimeStageDeps<M, Mem, Ch, E>>,
) -> Result<ProviderRuntimeStageResult<M, Mem, Ch, E>, AppError>
where
    M: StageProviders + 'static,
    Mem: StageMemory + ?Sized + 'static,
    Ch: StageChannel + ?Sized + 'static,
    E: VerifiedEmbedder + 'static,
{
    let auth = (deps.initialize_auth)(&config, &channel_type)?;
    let embedding = started((deps.resolve_and_cache_embeddings)(config.clone())).await?;
    let check = deps.clone();
    let verified = start_verification(
        embedding.cached_provider.clone(),
        embedding.status.clone(),
        logger,
        check,
    )
    .await;

    // Each of these takes hold of files, databases or sockets, so none may be left behind
    // when a sibling fails: all three settle before anything is thrown.
    let provider = started((deps.initialize_ai_provider)(config.clone()));
    let memory = started((deps.initialize_memory)(
        config.clone(),
        verified.cached_embedding_provider.clone(),
    ));
    let channel = started((deps.initialize_channel)(
        channel_type,
        config.clone(),
        auth,
    ));
    let provider: Result<ProviderInitResult<M>, AppError> = provider.await;
    let memory = memory.await;
    let channel = channel.await;

    let (provider_init, memory_manager, channel) = match (provider, memory, channel) {
        (Ok(provider), Ok(memory), Ok(channel)) => (provider, memory, channel),
        (provider, memory, channel) => {
            let (provider, first) = split(provider, None);
            let (memory, first) = split(memory, first);
            let (channel, first) = split(channel, first);

            if let Some(memory) = memory.flatten()
                && let Err(error) = started(memory.shutdown_memory()).await
            {
                warn_dispose(
                    logger,
                    "Failed to dispose memory after provider-runtime stage error",
                    &error,
                );
            }
            if let Some(channel) = channel
                && let Err(error) = started(channel.disconnect_channel()).await
            {
                warn_dispose(
                    logger,
                    "Failed to disconnect channel after provider-runtime stage error",
                    &error,
                );
            }
            if let Some(provider) = provider
                && let Err(error) = provider.manager.shutdown_providers()
            {
                warn_dispose(
                    logger,
                    "Failed to shut down provider manager after provider-runtime stage error",
                    &error,
                );
            }

            return Err(first
                .unwrap_or_else(|| AppError::new("Provider runtime stage initialization failed")));
        }
    };

    let mut startup_notices = provider_init.notices.clone();
    let own = embedding.notice.clone().filter(|notice| !notice.is_empty());
    if let Some(notice) = &own {
        startup_notices.push(notice.clone());
    }
    // A live but unverified provider is said at startup too.
    if let Some(notice) = &verified.embedding_status.notice
        && !notice.is_empty()
        && Some(notice) != embedding.notice.as_ref()
    {
        startup_notices.push(notice.clone());
    }

    Ok(ProviderRuntimeStageResult {
        provider_init,
        memory_manager,
        channel,
        cached_embedding_provider: verified.cached_embedding_provider,
        embedding_status: verified.embedding_status,
        startup_notices,
    })
}

/// The value of a settled step, and the first failure so far.
fn split<T>(
    settled: Result<T, AppError>,
    first: Option<AppError>,
) -> (Option<T>, Option<AppError>) {
    match settled {
        Ok(value) => (Some(value), first),
        Err(error) => (None, first.or(Some(error))),
    }
}

fn start_verification<M, Mem, Ch, E>(
    provider: Option<Rc<E>>,
    status: BootstrapEmbeddingStatus,
    logger: &'static Logger,
    deps: Rc<ProviderRuntimeStageDeps<M, Mem, Ch, E>>,
) -> impl Future<Output = VerifiedEmbedding<E>> + 'static
where
    M: 'static,
    Mem: ?Sized + 'static,
    Ch: ?Sized + 'static,
    E: VerifiedEmbedder + 'static,
{
    started(verify_embedding_provider_connection(
        provider,
        status,
        logger,
        move |message| (deps.is_transient_embedding_verification_error)(message),
    ))
}
