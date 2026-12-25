//! The store's retrieval methods, over `agentdb-retrieval.ts`.

use std::future::ready;
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{RetrievalMode, RetrievalOptions};
use sb_contracts::memory::unified::unified_memory_interface::UnifiedMemoryQuery;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_rt::{start, yield_now};

use super::super::agentdb_retrieval::{Hit, TfidfOptions, retrieve_semantic, retrieve_tfidf};
use super::AgentDbMemory;
use crate::memory::retrieval_filters::to_retrieval_filters;

impl AgentDbMemory {
    pub fn retrieve(
        &self,
        query: &JsString,
        options: &RetrievalOptions,
    ) -> LocalFuture<'static, Result<Vec<Hit>, AppError>> {
        if let RetrievalMode::Semantic(mode) = &options.mode {
            let options = UnifiedMemoryQuery {
                base: options.base.clone(),
                embedding: mode.embedding.clone(),
                ..UnifiedMemoryQuery::default()
            };
            return self.retrieve_semantic(query, options);
        }
        let tfidf = TfidfOptions {
            filters: to_retrieval_filters(options),
            limit: options.base.limit,
            min_score: options.base.min_score,
        };
        Box::pin(ready(retrieve_tfidf(self, query, &tfidf, None)))
    }

    pub fn retrieve_semantic(
        &self,
        query: &JsString,
        options: UnifiedMemoryQuery,
    ) -> LocalFuture<'static, Result<Vec<Hit>, AppError>> {
        let ctx = Rc::new(self.clone());
        let query = query.clone();
        Box::pin(async move {
            // The method returns the helper's promise: two more ticks.
            let found = start(retrieve_semantic(ctx, query, options, true));
            yield_now().await;
            found.await
        })
    }
}
