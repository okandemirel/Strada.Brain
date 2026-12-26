//! `channels/slack/app.ts`: `SlackChannel`, the adapter over Bolt.

pub mod auth;
pub mod chat_id;
pub mod config;
pub mod confirmations;
pub mod feedback;
pub mod inbound;
pub mod lifecycle;
pub mod outbound;
pub mod streaming;

pub use chat_id::{ParsedSlackChatId, compose_slack_chat_id, parse_slack_chat_id};
pub use config::{DEFAULT_SLACK_HTTP_PORT, SlackConfig, resolve_slack_http_port};
pub use lifecycle::{SlackChannel, SlackDeps};
