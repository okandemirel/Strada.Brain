//! This run's local operator credential: written when the dashboard listens, removed when
//! it stops.

use sb_instance::core::daemon_dashboard_client::dashboard_base_url;
use sb_instance::core::operator_credential::{
    CredentialError, OperatorCredential, generate_operator_token, publish_operator_credential,
    withdraw_operator_credential,
};
use sb_js::json::Value;
use sb_log::get_logger_safe;
use sb_rt::start;

use super::DashboardServer;

impl DashboardServer {
    /// Writes the credential now that the port is known. A write that fails is logged: the
    /// dashboard serves as before, and the shell's `strada daemon` commands that change
    /// state cannot reach this runtime.
    pub(super) async fn publish_operator_credential(self) -> Result<(), CredentialError> {
        let Some(file) = self.0.operator_credential_file.clone() else {
            return Ok(());
        };
        let token = generate_operator_token()?;
        let credential = OperatorCredential {
            base_url: dashboard_base_url(&self.0.bind_host, f64::from(self.bound_port())).into(),
            pid: f64::from(std::process::id()),
            token: token.clone().into(),
        };
        let target = file.clone();
        let published =
            start(async move { publish_operator_credential(&target, &credential).await });
        match published.await {
            Ok(bytes) => {
                *self.0.operator_credential_bytes.borrow_mut() = Some(bytes);
                *self.0.operator_token.borrow_mut() = Some(token);
            }
            Err(error) => {
                let meta = [
                    ("file", Value::from(file)),
                    ("error", error.to_string().into()),
                ];
                let _ = get_logger_safe().warn(
                    "Dashboard could not write the local operator credential; `strada daemon` commands that change state cannot reach this runtime",
                    Some(meta.into_iter().collect()),
                );
            }
        }
        Ok(())
    }

    /// Stops accepting this run's token and removes its file, if the file is still ours.
    pub(super) async fn withdraw_operator_credential(self) {
        let file = self.0.operator_credential_file.clone();
        self.0.operator_token.borrow_mut().take();
        let bytes = self.0.operator_credential_bytes.borrow_mut().take();
        let (Some(file), Some(bytes)) = (file, bytes) else {
            return;
        };
        // A failed removal is `false`, which nothing reads.
        let _ = withdraw_operator_credential(&file, &bytes).await;
    }
}
