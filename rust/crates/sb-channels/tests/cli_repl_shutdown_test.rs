//! `channels/cli/repl.shutdown.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::*;
use sb_channels::channels::cli::repl::CliChannel;
use sb_contracts::channels::channel_core_interface::IChannelCore;

#[test]
fn invokes_the_registered_sigint_handler_instead_of_killing_the_process() {
    reset_events();
    run_virtual(async {
        let terminal = Rc::new(FakeTerminal::default());
        let process = Rc::new(FakeProcess { listener: true });
        let channel = CliChannel::new(terminal.clone(), process);
        channel.connect().await.unwrap();
        terminal.closed();
        assert_eq!(events_starting("SIGINT listener").len(), 1);
        assert!(events_starting("kill ").is_empty());
        assert!(!channel.is_healthy());
    });
}
