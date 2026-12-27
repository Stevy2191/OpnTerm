// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads along with the host's calls, for what the library leaves out: the
//! colours of `Write-Host`, whether a question's answer is a password, and
//! the code of `exit`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use psrp_rs::fragment::Reassembler;
use psrp_rs::message::{MessageType, PsrpMessage};
use psrp_rs::{PsObject, PsValue, PsrpTransport, Result, parse_clixml};
use uuid::Uuid;

// The methods of MS-PSRP 2.2.3.17 that matter here.
const SET_SHOULD_EXIT: i64 = 6;
const WRITE_1: i64 = 13;
const WRITE_2: i64 = 14;
const WRITE_LINE_1: i64 = 15;
const WRITE_LINE_2: i64 = 16;
const WRITE_LINE_3: i64 = 17;
const PROMPT: i64 = 23;

/// The largest message read along; the library reads the rest.
const LARGEST: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct Seen {
    /// Text written, with its colours as an escape sequence.
    writes: VecDeque<(String, String)>,
    /// For each question, which of its fields are passwords.
    prompts: VecDeque<Vec<bool>>,
    exit: Option<i32>,
}

/// What was seen, shared by the transport and the host.
#[derive(Clone, Default)]
pub(crate) struct Calls(Arc<Mutex<Seen>>);

impl Calls {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The colours `text` was written with; empty for the terminal's own.
    pub(crate) fn colours(&self, text: &str) -> String {
        let mut seen = self.seen();
        // Those before it belong to a command that was stopped.
        match seen.writes.iter().position(|(t, _)| t == text) {
            Some(at) => seen.writes.drain(..=at).next_back().unwrap_or_default().1,
            None => String::new(),
        }
    }

    /// Which fields of the question being asked are passwords.
    pub(crate) fn secrets(&self) -> Vec<bool> {
        self.seen().prompts.pop_front().unwrap_or_default()
    }

    /// The code of an `exit` since the last call.
    pub(crate) fn take_exit(&self) -> Option<i32> {
        self.seen().exit.take()
    }

    fn reset(&self) {
        let mut seen = self.seen();
        seen.writes.clear();
        seen.prompts.clear();
    }

    fn add(&self, message: &PsrpMessage) {
        let Some(call) = parse_clixml(&message.data)
            .ok()
            .and_then(|values| values.into_iter().next())
        else {
            return;
        };
        let Some(call) = call.as_object() else { return };
        let method = call.get("mi").and_then(number);
        let arguments = call.get("mp").map(items).unwrap_or_default();
        let text = || {
            let texts: Vec<&str> = arguments.iter().filter_map(PsValue::as_str).collect();
            texts.join(" ")
        };
        let mut seen = self.seen();
        match method {
            Some(SET_SHOULD_EXIT) => {
                let code = arguments.first().and_then(number).unwrap_or(0);
                seen.exit = Some(code as i32);
            }
            Some(WRITE_1 | WRITE_LINE_1 | WRITE_LINE_2) => {
                seen.writes.push_back((text(), String::new()));
            }
            Some(WRITE_2 | WRITE_LINE_3) => {
                let colour = |at: usize| arguments.get(at).and_then(number);
                seen.writes
                    .push_back((text(), escape(colour(0), colour(1))));
            }
            Some(PROMPT) => {
                let fields = arguments.get(2).map(items).unwrap_or_default();
                let secrets = fields.iter().filter_map(PsValue::as_object).map(is_secret);
                seen.prompts.push_back(secrets.collect());
            }
            _ => {}
        }
    }
}

fn is_secret(field: &PsObject) -> bool {
    field.properties.iter().any(|(name, value)| {
        name.to_ascii_lowercase().starts_with("parametertype")
            && value.as_str().is_some_and(|t| t.contains("SecureString"))
    })
}

/// A number, or an enum's.
fn number(value: &PsValue) -> Option<i64> {
    let value = match value {
        PsValue::Object(object) => object.get("_value")?,
        plain => plain,
    };
    value.as_i64().or_else(|| value.as_i32().map(i64::from))
}

fn items(value: &PsValue) -> &[PsValue] {
    let list = match value {
        PsValue::Object(object) => object.get("_value"),
        plain => Some(plain),
    };
    list.and_then(PsValue::as_list).unwrap_or_default()
}

/// The escape sequence for two of .NET's console colours. Gray on black is
/// what the host was told the terminal has, so it stands for "no colour".
fn escape(foreground: Option<i64>, background: Option<i64>) -> String {
    // .NET counts blue as 1 and red as 4, a terminal the other way round.
    let ansi = |colour: i64| {
        let swapped = (colour & 0b0010) | (colour & 1) << 2 | (colour & 4) >> 2;
        (swapped, colour & 8 != 0)
    };
    let mut codes = Vec::new();
    if let Some(colour @ (0..=6 | 8..=15)) = foreground {
        let (colour, bright) = ansi(colour);
        codes.push((colour + if bright { 90 } else { 30 }).to_string());
    }
    if let Some(colour @ 1..=15) = background {
        let (colour, bright) = ansi(colour);
        codes.push((colour + if bright { 100 } else { 40 }).to_string());
    }
    if codes.is_empty() {
        String::new()
    } else {
        format!("\x1b[{}m", codes.join(";"))
    }
}

/// A transport that shows [`Calls`] all that comes in.
pub(crate) struct Watched<T> {
    inner: T,
    calls: Calls,
    parts: Reassembler,
}

impl<T> Watched<T> {
    pub(crate) fn new(inner: T, calls: Calls) -> Self {
        Self {
            inner,
            calls,
            parts: Reassembler::with_max_message_size(LARGEST),
        }
    }
}

#[async_trait::async_trait]
impl<T: PsrpTransport + Sync> PsrpTransport for Watched<T> {
    async fn send_fragment(&self, bytes: &[u8]) -> Result<()> {
        self.inner.send_fragment(bytes).await
    }

    async fn send_pipeline_fragment(&mut self, bytes: &[u8], pipeline_id: Uuid) -> Result<()> {
        self.inner.send_pipeline_fragment(bytes, pipeline_id).await
    }

    async fn recv_chunk(&mut self) -> Result<Vec<u8>> {
        let bytes = self.inner.recv_chunk().await?;
        match self.parts.feed(&bytes) {
            Ok(messages) => {
                for message in messages.iter().filter_map(|m| PsrpMessage::decode(m).ok()) {
                    if matches!(
                        message.message_type,
                        MessageType::PipelineHostCall | MessageType::RunspacePoolHostCall
                    ) {
                        self.calls.add(&message);
                    }
                }
            }
            // The library sees the same bytes, and says so if it matters.
            Err(_) => self.parts.clear(),
        }
        Ok(bytes)
    }

    async fn signal_stop(&self) -> Result<()> {
        self.inner.signal_stop().await
    }

    async fn close_shell(&mut self) -> Result<()> {
        self.inner.close_shell().await
    }

    async fn execute_pipeline(&mut self, bytes: &[u8], pipeline_id: Uuid) -> Result<()> {
        // A command that was stopped may have left half a message.
        self.parts.clear();
        self.calls.reset();
        self.inner.execute_pipeline(bytes, pipeline_id).await
    }

    fn pipeline_has_its_own_stream(&self) -> bool {
        self.inner.pipeline_has_its_own_stream()
    }

    async fn abandon_pipeline(&mut self) {
        self.inner.abandon_pipeline().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_the_terminals() {
        assert_eq!(escape(Some(7), Some(0)), "");
        assert_eq!(escape(Some(12), Some(0)), "\x1b[91m");
        assert_eq!(escape(Some(4), None), "\x1b[31m");
        assert_eq!(escape(Some(1), Some(14)), "\x1b[34;103m");
        assert_eq!(escape(Some(6), Some(2)), "\x1b[33;42m");
        assert_eq!(escape(Some(15), Some(99)), "\x1b[97m");
    }

    /// As Windows writes the call: the method and the list are objects.
    fn seen(method: i64, arguments: &str) -> Calls {
        let data = format!(
            r#"<Obj RefId="0"><MS><I64 N="ci">1</I64><Obj N="mi" RefId="1"><TN RefId="0"><T>System.Management.Automation.Remoting.RemoteHostMethodId</T><T>System.Enum</T></TN><ToString>x</ToString><I32>{method}</I32></Obj><Obj N="mp" RefId="2"><TN RefId="1"><T>System.Collections.ArrayList</T><T>System.Object</T></TN><LST>{arguments}</LST></Obj></MS></Obj>"#
        );
        let calls = Calls::default();
        calls.add(&PsrpMessage {
            destination: psrp_rs::message::Destination::Client,
            message_type: MessageType::PipelineHostCall,
            rpid: Uuid::nil(),
            pid: Uuid::nil(),
            data,
        });
        calls
    }

    #[test]
    fn the_calls_with_colours_are_known() {
        let red = "<I32>12</I32><I32>0</I32><S>red</S>";
        // Write2 and WriteLine3; WriteLine2 has only a text.
        assert_eq!(seen(14, red).colours("red"), "\x1b[91m");
        assert_eq!(seen(17, red).colours("red"), "\x1b[91m");
        assert_eq!(seen(16, "<S>red</S>").colours("red"), "");
    }
}
