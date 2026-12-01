//! Runs `claude plugin` commands for Settings → Recommended Plugins in a visible terminal tab;
//! when it ends, the page detects again and a failure goes to the error journal.

use std::collections::BTreeMap;

use claude_integration::plugins::commands::{self, Step};
use gpui_kit::*;

use super::Workspace;
use crate::claude::{self, Binary};
use crate::terminal::{RunExit, TerminalEvent};

impl Workspace {
    // reason: `_subscriptions` keeps the Finished handler alive with the window.
    #[allow(clippy::used_underscore_binding)]
    /// Runs `steps` one by one in a new "Claude · …" tab. `ids` are the plugins involved.
    pub fn run_plugin_steps(
        &mut self,
        title: &str,
        steps: &[Step],
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let claude = match &claude::state(cx).binary {
            Binary::Found { path, .. } => path.to_string_lossy().into_owned(),
            Binary::Missing(reason) => {
                return self.notify_error(
                    format!("{reason}. Set its path in Settings → Claude Code."),
                    window,
                    cx,
                );
            }
            Binary::Detecting => {
                return self.notify_error(
                    "claude is still being detected; try again in a moment.".into(),
                    window,
                    cx,
                );
            }
        };
        let name = format!("Claude · {title}");
        let before = self.terminals.len();
        let script = commands::script(&claude, steps);
        self.open_run_tab(
            name.clone(),
            &script,
            self.root.clone(),
            &BTreeMap::new(),
            window,
            cx,
        );
        let Some(terminal) = self
            .terminals
            .get(before)
            .filter(|_| self.terminals.len() > before)
            .cloned()
        else {
            return; // the tab could not start; open_run_tab has notified
        };
        crate::plugins::start_batch(&ids, cx);
        let subscription = cx.subscribe(&terminal, move |_, terminal, event: &TerminalEvent, cx| {
            if !matches!(event, TerminalEvent::Finished) {
                return;
            }
            let exit = terminal.read(cx).run_state().and_then(|run| run.exit);
            if exit != Some(RunExit::Code(Some(0))) {
                let message = format!(
                    "{name}: one or more `claude plugin` commands failed ({exit:?}); see that terminal tab"
                );
                error_journal::report_message(&message, "Recommended Plugins");
            }
            crate::plugins::finish_batch(&ids, cx);
        });
        self._subscriptions.push(subscription);
    }
}
