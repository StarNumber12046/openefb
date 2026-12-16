//! The commands that the connector sends to the window of efbX.
//!
//! The original connector owns the window of efbX and closes it when the
//! frontend asks for it through `GET /efbx/admin/killgui`. It also starts
//! itself again when the frontend asks for a logout or for a retry of the
//! authentication.
//!
//! The port of efbX splits the connector and the window: the connector runs
//! in a thread of its own and the window runs in the thread of the user
//! interface. The connector therefore publishes the command in a shared
//! object and the shell polls it.

use std::sync::{Arc, Mutex};

/// A command that the window of efbX has to carry out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuiCommand {
    /// The window of efbX has to close, while the connector keeps running.
    ///
    /// The original enters its host mode when the window closes.
    KillGui,
    /// The application of efbX has to start again and this instance has to
    /// leave.
    Restart,
    /// The application of efbX has to leave.
    ///
    /// The original shuts the whole application down when the frontend asks
    /// for it through `GET /efbx/admin/shutdown`.
    Shutdown,
}

/// The shared object that carries the commands of the connector.
#[derive(Clone, Default)]
pub struct GuiControl {
    command: Arc<Mutex<Option<GuiCommand>>>,
}

impl GuiControl {
    /// A control without a pending command.
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the window of efbX to close.
    ///
    /// The original closes the window of efbX and keeps the connector in its
    /// host mode.
    pub fn request_kill_gui(&self) {
        self.set(GuiCommand::KillGui);
    }

    /// Asks the application of efbX to start again.
    ///
    /// The original starts itself again with the arguments
    /// `--efbx-launched-by-launcher` and `--efbx-restart-wait=<the process>`
    /// and leaves.
    pub fn request_restart(&self) {
        self.set(GuiCommand::Restart);
    }

    /// Asks the application of efbX to leave.
    ///
    /// The original shuts the whole application down, the connector and the
    /// window of efbX together.
    pub fn request_shutdown(&self) {
        self.set(GuiCommand::Shutdown);
    }

    /// The command that the window of efbX has to carry out.
    ///
    /// The command is taken, so that the same command is not carried out
    /// twice.
    pub fn take(&self) -> Option<GuiCommand> {
        self.command
            .lock()
            .ok()
            .and_then(|mut command| command.take())
    }

    /// Whether a command is waiting for the window of efbX.
    pub fn is_pending(&self) -> bool {
        self.command
            .lock()
            .ok()
            .is_some_and(|command| command.is_some())
    }

    /// Publishes a command.
    ///
    /// The shutdown of the application wins over every other command, because
    /// the application leaves in every case. The restart wins over a request
    /// to close the window, because the application leaves in both cases and
    /// the restart is the stronger request.
    fn set(&self, command: GuiCommand) {
        let Ok(mut pending) = self.command.lock() else {
            return;
        };
        match (*pending, command) {
            (Some(GuiCommand::Shutdown), _) => {}
            (_, GuiCommand::Shutdown) => *pending = Some(GuiCommand::Shutdown),
            (Some(GuiCommand::Restart), _) => {}
            _ => *pending = Some(command),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{GuiCommand, GuiControl};

    #[test]
    fn carries_the_command_of_the_connector_once() {
        let control = GuiControl::new();
        assert!(!control.is_pending());

        control.request_kill_gui();
        assert!(control.is_pending());
        assert_eq!(control.take(), Some(GuiCommand::KillGui));
        assert_eq!(control.take(), None);
    }

    #[test]
    fn prefers_the_restart_over_the_closing_of_the_window() {
        let control = GuiControl::new();
        control.request_kill_gui();
        control.request_restart();
        assert_eq!(control.take(), Some(GuiCommand::Restart));
    }

    #[test]
    fn keeps_the_restart_when_the_window_is_closed_again() {
        let control = GuiControl::new();
        control.request_restart();
        control.request_kill_gui();
        assert_eq!(control.take(), Some(GuiCommand::Restart));
    }

    #[test]
    fn prefers_the_shutdown_over_every_other_command() {
        let control = GuiControl::new();
        control.request_restart();
        control.request_shutdown();
        assert_eq!(control.take(), Some(GuiCommand::Shutdown));

        let control = GuiControl::new();
        control.request_shutdown();
        control.request_restart();
        assert_eq!(control.take(), Some(GuiCommand::Shutdown));
    }
}
