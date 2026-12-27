// SPDX-License-Identifier: GPL-3.0-or-later
//! What scripts write and ask, passed on to the console or a run's log.

use std::sync::Arc;

use psrp_rs::{HostDefaultData, HostInfo, PsHost, PsValue, PsrpError, Result, Size};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::console::{Ask, Style};
use crate::watch::Calls;

/// From the host's side to the terminal's.
pub(crate) enum Msg {
    Output(String, Style),
    Prompt(String),
    Ask {
        text: String,
        ask: Ask,
        answer: oneshot::Sender<Zeroizing<String>>,
    },
    Incomplete(String),
    Completed {
        start: usize,
        len: usize,
        options: Vec<String>,
    },
}

/// Wide enough for a log, and what Windows itself has.
const COLUMNS: u16 = 120;

/// The side of a session that faces Windows. Channels are short and writes
/// wait, so a command can't print faster than the terminal draws.
#[derive(Clone)]
pub struct HostSide {
    pub(crate) host: Arc<dyn PsHost>,
    pub(crate) calls: Calls,
    pub(crate) msgs: mpsc::Sender<Msg>,
}

impl HostSide {
    pub(crate) fn new(cols: u16, rows: u16, attended: bool) -> (Self, mpsc::Receiver<Msg>) {
        let (msgs, received) = mpsc::channel(64);
        let calls = Calls::default();
        let host = Arc::new(Host {
            msgs: msgs.clone(),
            calls: calls.clone(),
            attended,
            size: Size::new(cols.max(4).into(), rows.max(1).into()),
        });
        (Self { host, calls, msgs }, received)
    }

    /// For work nobody watches: every question is refused.
    pub(crate) fn unattended() -> (Self, mpsc::Receiver<Msg>) {
        Self::new(COLUMNS, 50, false)
    }
}

struct Host {
    msgs: mpsc::Sender<Msg>,
    calls: Calls,
    attended: bool,
    size: Size,
}

impl Host {
    async fn print(&self, text: String, style: Style) {
        // Nobody listens once the session ends.
        let _ = self.msgs.send(Msg::Output(text, style)).await;
    }

    async fn ask(&self, text: String, ask: Ask) -> Result<Zeroizing<String>> {
        if !self.attended {
            return Err(PsrpError::Protocol(
                "This run is unattended, so nobody can answer.".into(),
            ));
        }
        let (answer, answered) = oneshot::channel();
        let _ = self.msgs.send(Msg::Ask { text, ask, answer }).await;
        answered
            .await
            .map_err(|_| PsrpError::Protocol("The question was cancelled.".into()))
    }

    /// The title and the text above a question.
    async fn introduce(&self, caption: &str, message: &str) {
        for text in [caption, message] {
            if self.attended && !text.is_empty() {
                self.print(format!("{text}\n"), Style::Plain).await;
            }
        }
    }
}

#[async_trait::async_trait]
impl PsHost for Host {
    fn host_info(&self) -> HostInfo {
        HostInfo::with_default_data(HostDefaultData {
            buffer_size: Size::new(self.size.width, 3000),
            window_size: self.size,
            max_window_size: self.size,
            max_physical_window_size: self.size,
            ..HostDefaultData::default()
        })
    }

    async fn write_line(&self, text: &str) {
        let colours = self.calls.colours(text);
        let end = if colours.is_empty() { "" } else { "\x1b[0m" };
        self.print(format!("{colours}{text}{end}\n"), Style::Plain)
            .await;
    }

    async fn write(&self, text: &str) {
        let colours = self.calls.colours(text);
        let end = if colours.is_empty() { "" } else { "\x1b[0m" };
        self.print(format!("{colours}{text}{end}"), Style::Plain)
            .await;
    }

    async fn write_error_line(&self, text: &str) {
        self.print(format!("{text}\n"), Style::Error).await;
    }

    async fn write_warning_line(&self, text: &str) {
        self.print(format!("WARNING: {text}\n"), Style::Warning)
            .await;
    }

    async fn write_verbose_line(&self, text: &str) {
        self.print(format!("VERBOSE: {text}\n"), Style::Verbose)
            .await;
    }

    async fn write_debug_line(&self, text: &str) {
        self.print(format!("DEBUG: {text}\n"), Style::Debug).await;
    }

    async fn read_line(&self) -> Result<String> {
        let line = self.ask(String::new(), Ask::Line).await?;
        Ok(line.to_string())
    }

    async fn read_line_as_secure_string(&self) -> Result<String> {
        let line = self.ask(String::new(), Ask::Secret).await?;
        Ok(line.to_string())
    }

    async fn prompt_for_choice(
        &self,
        caption: &str,
        message: &str,
        choices: &[(String, String)],
        default: i32,
    ) -> Result<i32> {
        self.introduce(caption, message).await;
        let ask = Ask::Choice {
            labels: choices.iter().map(|(label, _)| label.clone()).collect(),
            default: usize::try_from(default).ok(),
        };
        let answer = self.ask(String::new(), ask).await?;
        Ok(answer.parse().unwrap_or(default))
    }

    async fn prompt(
        &self,
        caption: &str,
        message: &str,
        fields: &[String],
    ) -> Result<Vec<PsValue>> {
        let secrets = self.calls.secrets();
        self.introduce(caption, message).await;
        let mut answers = Vec::new();
        for (at, field) in fields.iter().enumerate() {
            let text = format!("{field}: ");
            answers.push(if secrets.get(at) == Some(&true) {
                PsValue::SecureString(self.ask(text, Ask::Secret).await?.to_string())
            } else {
                PsValue::String(self.ask(text, Ask::Line).await?.to_string())
            });
        }
        Ok(answers)
    }

    async fn get_credential(
        &self,
        caption: &str,
        message: &str,
        user: &str,
    ) -> Result<(String, String)> {
        self.introduce(caption, message).await;
        let user = if user.is_empty() {
            self.ask("User: ".into(), Ask::Line).await?.to_string()
        } else {
            user.to_owned()
        };
        let text = format!("Password for user {user}: ");
        let password = self.ask(text, Ask::Secret).await?;
        Ok((user, password.to_string()))
    }
}
