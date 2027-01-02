//! The TLS of this process's connections to Slack.

use super::SlackError;

/// Node's: Mozilla's roots plus `NODE_EXTRA_CA_CERTS`.
pub fn client_config() -> Result<rustls::ClientConfig, SlackError> {
    sb_net::net::node_client_config(&[]).map_err(SlackError::new)
}
