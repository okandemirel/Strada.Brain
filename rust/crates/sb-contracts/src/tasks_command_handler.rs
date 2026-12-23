//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct ChatCaller {
    pub chat_id: String,
    pub user_id: Option<String>,
    pub channel_type: Option<String>,
}

pub type ChatCommandGate = std::rc::Rc<
    dyn Fn(
        crate::tasks_command_handler::ChatCaller,
        crate::tasks_types::TaskCommand,
        Vec<String>,
    ) -> bool,
>;
