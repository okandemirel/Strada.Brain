//! Owner list W10-13: the commands of the dashboard, for which the product registers none.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{self, Object, Value, truthy};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Task, Thrown, detach};

use super::{Client, WebSocketDashboardServer, js_string_of};

/// `(command, data) => Promise<unknown> | unknown`. `data` and the result are `None` for
/// `undefined`, and an error is the thrown value's message: the outer one is thrown by the call
/// itself, the inner one is the rejection.
pub type CommandHandler =
    Rc<dyn Fn(&str, Option<Value>) -> Result<Task<Result<Option<Value>, String>>, String>>;

/// What a command is refused with where nobody may run one.
pub(super) fn refusal(command_auth_enabled: bool) -> &'static str {
    if command_auth_enabled {
        "Not authenticated"
    } else {
        "Dashboard command mode requires DASHBOARD_AUTH_TOKEN"
    }
}

impl WebSocketDashboardServer {
    pub fn register_command_handler(&self, command: &str, handler: CommandHandler) {
        let mut handlers = self.0.command_handlers.borrow_mut();
        match handlers.get_mut(command) {
            Some(slot) => *slot = handler,
            None => {
                handlers.insert(command.to_owned(), handler);
            }
        }
        let _ = get_logger_safe().debug(format!("Registered command handler: {command}"), None);
    }

    pub fn unregister_command_handler(&self, command: &str) {
        self.0.command_handlers.borrow_mut().remove(command);
    }

    /// `JSON.stringify(commands)`, the names the page offers buttons for.
    pub(super) fn bootstrap_commands(&self) -> String {
        let mut names: Vec<JsString> = Vec::new();
        if self.0.command_auth_enabled {
            let handlers = self.0.command_handlers.borrow();
            names.extend(handlers.keys().map(|name| JsString::from(name.as_str())));
        }
        names.sort_by(|a, b| a.units().cmp(b.units()));
        let names = names.into_iter().map(Value::String).collect();
        json::stringify(&Value::Array(names)).unwrap_or_default()
    }

    /// `void this.handleCommand(client, message)`.
    pub(super) fn handle_command(&self, client: &Rc<Client>, message: &Object) {
        let server = self.clone();
        let client = client.clone();
        let id = message.get("id").cloned();
        let payload = message.get("payload").cloned();
        detach("handleCommand", async move {
            server.run_command(&client, id, payload).await
        });
    }

    async fn run_command(
        &self,
        client: &Client,
        id: Option<Value>,
        payload: Option<Value>,
    ) -> Result<(), Thrown> {
        if !client.can_execute_commands.get() {
            let error = refusal(self.0.command_auth_enabled);
            self.send_error(client, error.into(), id);
            return Ok(());
        }
        let fields = match &payload {
            Some(Value::Object(fields)) => Some(fields),
            // An array is an object, with no `command`.
            Some(Value::Array(_)) => None,
            _ => {
                let error = "Command payload must be an object";
                self.send_error(client, error.into(), id);
                return Ok(());
            }
        };
        let command = fields.and_then(|fields| fields.get("command"));
        let data = fields.and_then(|fields| fields.get("data")).cloned();
        let Some(command) = command.filter(|command| truthy(command)) else {
            self.send_error(client, "Command name required".into(), id);
            return Ok(());
        };
        let found = command
            .as_str()
            .and_then(|name| name.to_utf8())
            .and_then(|name| {
                let handler = self.0.command_handlers.borrow().get(&name).cloned();
                handler.map(|handler| (name, handler))
            });
        let Some((command, handler)) = found else {
            let name = js_string_of(command).map_err(Thrown)?;
            let mut error = JsString::from("Unknown command: ");
            error.push(&name);
            self.send_error(client, error, id);
            return Ok(());
        };
        let mut meta = Meta::new();
        meta.insert("clientId", client.client_id.as_str());
        meta.insert("command", command.as_str());
        let _ = get_logger_safe().debug("Executing command", Some(meta));
        let result = match handler(&command, data) {
            Ok(answer) => answer.await,
            Err(thrown) => Err(thrown),
        };
        let mut answer = Object::new();
        answer.insert("command", command.as_str());
        match result {
            Ok(result) => {
                answer.insert("success", true);
                if let Some(result) = result {
                    answer.insert("result", result);
                }
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("clientId", client.client_id.as_str());
                meta.insert("command", command.as_str());
                meta.insert("error", error.as_str());
                let _ = get_logger_safe().error("Command execution failed", Some(meta));
                answer.insert("success", false);
                answer.insert("error", error.as_str());
            }
        }
        self.send(client, "command_result", id, Some(Value::Object(answer)));
        Ok(())
    }
}
