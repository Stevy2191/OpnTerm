// SPDX-License-Identifier: GPL-3.0-or-later
//! Sessions and scripts against a scripted host.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD as BASE64;
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_winrm::{script, session};
use psrp_rs::crypto::SessionKey;
use psrp_rs::fragment::{Reassembler, encode_message};
use psrp_rs::message::{Destination, MessageType, PsrpMessage};
use psrp_rs::{PsObject, PsValue, PsrpError, PsrpTransport, Result, parse_clixml, to_clixml};
use rsa::{BoxedUint, Pkcs1v15Encrypt, PublicKey};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

const SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};

enum Did {
    /// A pipeline started; its message, commands and parameters in it.
    Start(String),
    /// A question was answered.
    Answer(String),
    Stop,
}

/// What the host's end of a session encrypts passwords with.
const KEY: [u8; 32] = [7; 32];

/// [`KEY`] for the client that sent this public key (MS-PSRP 2.2.2.3 and 4).
fn wrapped_key(message: &PsrpMessage) -> String {
    let values = parse_clixml(&message.data).unwrap();
    let text = values[0].as_object().unwrap().get("PublicKey").unwrap();
    let blob = BASE64.decode(text.as_str().unwrap()).unwrap();
    let exponent = u32::from_le_bytes(blob[16..20].try_into().unwrap());
    let modulus = BoxedUint::from_le_slice(&blob[20..], 2048).unwrap();
    let public = PublicKey::new(modulus, BoxedUint::from(exponent)).unwrap();
    let mut key = public
        .encrypt(&mut rand::rng(), Pkcs1v15Encrypt, &KEY)
        .unwrap();
    key.reverse();
    let mut wrapped = vec![1, 2, 0, 0, 0x10, 0x66, 0, 0, 0, 0xa4, 0, 0];
    wrapped.extend(key);
    BASE64.encode(wrapped)
}

type Script = dyn Fn(&Fake, Did) + Send + Sync;

/// A host that does what its script says.
#[derive(Clone)]
struct Fake {
    inbox: Arc<Mutex<VecDeque<Vec<u8>>>>,
    /// What belongs to no command: as over WinRM, it can't be read while a
    /// command runs.
    aside: Arc<Mutex<VecDeque<Vec<u8>>>>,
    running: Arc<Mutex<bool>>,
    arrived: Arc<Notify>,
    sent: Arc<Mutex<Vec<PsrpMessage>>>,
    ids: Arc<Mutex<(Uuid, Uuid, u64)>>,
    closed: Arc<Mutex<bool>>,
    broken: Arc<Mutex<bool>>,
    script: Arc<Script>,
}

impl Fake {
    /// `script` gets what the usual commands of a session don't take: the
    /// prompt is `PS C:\> `, and every block is complete.
    fn new(script: impl Fn(&Fake, Did) + Send + Sync + 'static) -> Self {
        let fake = Self {
            inbox: Arc::default(),
            aside: Arc::default(),
            running: Arc::default(),
            arrived: Arc::default(),
            sent: Arc::default(),
            ids: Arc::new(Mutex::new((Uuid::nil(), Uuid::nil(), 1))),
            closed: Arc::default(),
            broken: Arc::default(),
            script: Arc::new(script),
        };
        let state = PsObject::new().with("RunspaceState", PsValue::I32(2));
        fake.send(MessageType::RunspacePoolState, PsValue::Object(state));
        fake
    }

    fn send(&self, kind: MessageType, value: PsValue) {
        let (rpid, pid, id) = {
            let mut ids = self.ids.lock().unwrap();
            ids.2 += 1;
            *ids
        };
        let pool = matches!(
            kind,
            MessageType::RunspacePoolState | MessageType::EncryptedSessionKey
        );
        let message = PsrpMessage {
            destination: Destination::Client,
            message_type: kind,
            rpid,
            pid: if pool { Uuid::nil() } else { pid },
            data: to_clixml(&value),
        };
        let bytes = encode_message(id, &message.encode());
        let inbox = if pool { &self.aside } else { &self.inbox };
        inbox.lock().unwrap().push_back(bytes);
        self.arrived.notify_one();
    }

    fn output(&self, value: impl Into<PsValue>) {
        self.send(MessageType::PipelineOutput, value.into());
    }

    fn state(&self, state: i32) {
        *self.running.lock().unwrap() = false;
        let state = PsObject::new().with("PipelineState", PsValue::I32(state));
        self.send(MessageType::PipelineState, PsValue::Object(state));
    }

    fn done(&self) {
        self.state(4);
    }

    fn call(&self, method: i32, arguments: Vec<PsValue>) {
        let call = PsObject::new()
            .with("ci", PsValue::I64(1))
            .with("mi", PsValue::I32(method))
            .with("mp", PsValue::List(arguments));
        self.send(MessageType::PipelineHostCall, PsValue::Object(call));
    }

    fn note(&self, bytes: &[u8]) -> Vec<PsrpMessage> {
        let messages: Vec<PsrpMessage> = Reassembler::new()
            .feed(bytes)
            .unwrap()
            .iter()
            .map(|m| PsrpMessage::decode(m).unwrap())
            .collect();
        self.sent.lock().unwrap().extend(messages.clone());
        messages
    }

    fn check(&self) -> Result<()> {
        if *self.broken.lock().unwrap() {
            return Err(PsrpError::Fragment("the line is dead".into()));
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl PsrpTransport for Fake {
    async fn send_fragment(&self, bytes: &[u8]) -> Result<()> {
        self.check()?;
        for message in self.note(bytes) {
            if message.message_type == MessageType::PublicKey {
                let key = PsObject::new().with("EncryptedSessionKey", wrapped_key(&message).into());
                self.send(MessageType::EncryptedSessionKey, PsValue::Object(key));
            }
        }
        Ok(())
    }

    async fn send_pipeline_fragment(&mut self, bytes: &[u8], _: Uuid) -> Result<()> {
        self.check()?;
        for message in self.note(bytes) {
            if message.message_type == MessageType::PipelineHostResponse {
                (self.script.clone())(self, Did::Answer(message.data));
            }
        }
        Ok(())
    }

    async fn execute_pipeline(&mut self, bytes: &[u8], _: Uuid) -> Result<()> {
        self.check()?;
        let message = self.note(bytes).remove(0);
        *self.running.lock().unwrap() = true;
        {
            let mut ids = self.ids.lock().unwrap();
            (ids.0, ids.1) = (message.rpid, message.pid);
        }
        let text = message.data;
        if text.contains(">prompt<") {
            self.output("PS C:\\> ");
            self.done();
        } else if text.contains("IncompleteInput") {
            self.output(PsValue::Bool(text.contains("{ unfinished")));
            self.done();
        } else {
            (self.script.clone())(self, Did::Start(text));
        }
        Ok(())
    }

    async fn recv_chunk(&mut self) -> Result<Vec<u8>> {
        loop {
            self.check()?;
            if let Some(bytes) = self.inbox.lock().unwrap().pop_front() {
                return Ok(bytes);
            }
            if !*self.running.lock().unwrap()
                && let Some(bytes) = self.aside.lock().unwrap().pop_front()
            {
                return Ok(bytes);
            }
            self.arrived.notified().await;
        }
    }

    async fn signal_stop(&self) -> Result<()> {
        // What was still on its way is gone.
        self.inbox.lock().unwrap().clear();
        (self.script.clone())(self, Did::Stop);
        self.state(3);
        Ok(())
    }

    async fn close_shell(&mut self) -> Result<()> {
        *self.closed.lock().unwrap() = true;
        Ok(())
    }
}

struct Terminal {
    handle: SessionHandle,
    seen: String,
}

impl Terminal {
    async fn open(fake: &Fake) -> Self {
        let handle = session::over(fake.clone(), SIZE).await.unwrap();
        let mut terminal = Self {
            handle,
            seen: String::new(),
        };
        terminal.wait("PS C:\\> ").await;
        terminal
    }

    async fn keys(&self, keys: &str) {
        let data = SessionInput::Data(keys.to_owned().into());
        self.handle.input.send(data).await.unwrap();
    }

    async fn next(&mut self) -> SessionEvent {
        tokio::time::timeout(Duration::from_secs(5), self.handle.events.recv())
            .await
            .unwrap_or_else(|_| panic!("nothing more after {:?}", self.seen))
            .expect("no Closed")
    }

    /// Reads until `text` is there; forgets all up to its end.
    async fn wait(&mut self, text: &str) -> String {
        loop {
            if let Some(at) = self.seen.find(text) {
                let rest = self.seen.split_off(at + text.len());
                return std::mem::replace(&mut self.seen, rest);
            }
            match self.next().await {
                SessionEvent::Data(data) => self.seen.push_str(std::str::from_utf8(&data).unwrap()),
                SessionEvent::Closed { reason } => {
                    panic!("closed ({reason:?}) after {:?}", self.seen)
                }
            }
        }
    }

    async fn closed(&mut self) -> CloseReason {
        let reason = loop {
            match self.next().await {
                SessionEvent::Data(data) => self.seen.push_str(std::str::from_utf8(&data).unwrap()),
                SessionEvent::Closed { reason } => break reason,
            }
        };
        assert!(self.handle.events.recv().await.is_none());
        reason
    }
}

fn field(name: &str, kind: &str) -> PsValue {
    let field = PsObject::new()
        .with("name", name.into())
        .with("parameterTypeName", kind.into())
        .with(
            "parameterTypeFullName",
            format!("System.Security.{kind}").into(),
        );
    PsValue::List(vec![PsValue::Object(field)])
}

#[tokio::test]
async fn a_command_runs_and_the_prompt_returns() {
    let fake = Fake::new(|fake, did| {
        let Did::Start(text) = did else { return };
        assert!(text.contains("Get-Date &lt;now&gt;") && text.contains("Out-String"));
        // The width the terminal has now.
        assert!(text.contains(">100<"), "{text}");
        fake.output("Sunday");
        fake.output("");
        fake.done();
    });
    let mut t = Terminal::open(&fake).await;
    let wider = TermSize { cols: 100, ..SIZE };
    t.handle
        .input
        .send(SessionInput::Resize(wider))
        .await
        .unwrap();
    t.keys("Get-Date <now>\r").await;
    let shown = t.wait("PS C:\\> ").await + &t.wait("PS C:\\> ").await;
    assert!(shown.contains("Sunday\r\n\r\n"), "{shown:?}");
}

#[tokio::test]
async fn errors_and_messages_are_shown() {
    let fake = Fake::new(|fake, did| {
        let Did::Start(_) = did else { return };
        let exception = PsObject::new().with("Message", "Cannot find it.".into());
        let record = PsObject::new()
            .with("Exception", PsValue::Object(exception))
            .with("FullyQualifiedErrorId", "PathNotFound".into())
            .with(
                "ErrorCategory_Message",
                "ObjectNotFound: (x:String) []".into(),
            );
        fake.send(MessageType::ErrorRecord, PsValue::Object(record));
        fake.call(22, vec!["careful".into()]);
        // Write-Host -ForegroundColor Red
        let colours = |f| vec![PsValue::I32(f), PsValue::I32(0), "loud".into()];
        fake.call(17, colours(12));
        fake.call(17, colours(7));
        fake.done();
    });
    let mut t = Terminal::open(&fake).await;
    t.keys("x\r").await;
    let shown = t.wait("\x1b[91mloud\x1b[0m").await + &t.wait("PS C:\\> ").await;
    assert!(shown.contains("\x1b[31mCannot find it.\r\n"), "{shown:?}");
    assert!(shown.contains("+ FullyQualifiedErrorId : PathNotFound"));
    assert!(shown.contains("\x1b[33mWARNING: careful\r\n"));
    assert!(shown.contains("\r\n\x1b[0mloud\r\n"), "{shown:?}");
}

#[tokio::test]
async fn an_unfinished_block_asks_for_more() {
    let fake = Fake::new(|fake, did| {
        if let Did::Start(text) = did {
            assert!(text.contains("5 }"));
            fake.output("five");
            fake.done();
        }
    });
    let mut t = Terminal::open(&fake).await;
    t.keys("{ unfinished\r").await;
    t.wait(">> ").await;
    // The fake calls every block with those words unfinished.
    t.keys("\x03").await;
    t.wait("PS C:\\> ").await;
    t.keys("5 }\r").await;
    t.wait("five\r\n").await;
}

#[tokio::test]
async fn a_scripts_questions_are_answered() {
    let fake = Fake::new(|fake, did| match did {
        // Read-Host, Read-Host "Name", a confirmation: one after the other.
        Did::Start(_) => fake.call(11, vec![]),
        Did::Answer(data) if data.contains("first") => {
            fake.call(23, vec!["".into(), "".into(), field("Name", "String")]);
        }
        Did::Answer(data) if data.contains("second") => {
            let choice = |label: &str| PsValue::Object(PsObject::new().with("label", label.into()));
            let choices = PsValue::List(vec![choice("&Yes"), choice("&No")]);
            let texts = vec!["Confirm".into(), "Sure?".into(), choices, PsValue::I32(0)];
            fake.call(26, texts);
        }
        Did::Answer(data) => {
            assert!(data.contains(">1</I32>"), "{data}");
            fake.output("thanks");
            fake.done();
        }
        Did::Stop => {}
    });
    let mut t = Terminal::open(&fake).await;
    t.keys("ask\r").await;
    t.wait("\x1b[?2004l").await;
    t.wait("\x1b[?2004h").await;
    t.keys("first\r").await;
    t.wait("Name: ").await;
    t.keys("second\r").await;
    t.wait("Confirm\r\nSure?\r\n").await;
    t.wait("[Y] Yes  [N] No  (default is \"Y\"): ").await;
    t.keys("n\r").await;
    t.wait("thanks").await;
}

/// Neither shown nor sent as it is, and the command goes on.
#[tokio::test]
async fn passwords_are_neither_shown_nor_sent_in_the_clear() {
    // -AsSecureString without and with a text, and Get-Credential.
    let question: [fn(&Fake); 3] = [
        |fake| fake.call(12, vec![]),
        |fake| fake.call(23, vec!["".into(), "".into(), field("Key", "SecureString")]),
        |fake| {
            fake.call(
                24,
                vec!["c".into(), "m".into(), "CORP\\admin".into(), "".into()],
            )
        },
    ];
    for ask in question {
        let fake = Fake::new(move |fake, did| match did {
            Did::Start(_) => ask(fake),
            Did::Answer(data) => {
                let sealed = SessionKey::from_bytes(KEY).encrypt_secure_string("made-up");
                assert!(data.contains(&BASE64.encode(sealed)), "{data}");
                fake.output("thanks");
                fake.done();
            }
            Did::Stop => {}
        });
        let mut t = Terminal::open(&fake).await;
        t.keys("ask\r").await;
        t.wait("\x1b[?2004l").await;
        t.wait("\x1b[?2004h").await;
        t.keys("made-up\r").await;
        let shown = t.wait("*******").await;
        assert!(!shown.contains("made-up"));
        t.wait("thanks").await;
        let sent = fake.sent.lock().unwrap();
        assert!(sent.iter().all(|m| !m.data.contains("made-up")));
    }
}

#[tokio::test]
async fn ctrl_c_ends_a_question() {
    let fake = Fake::new(|fake, did| {
        if let Did::Start(_) = did {
            fake.call(23, vec!["".into(), "".into(), field("Name", "String")]);
        }
    });
    let mut t = Terminal::open(&fake).await;
    t.keys("ask\r").await;
    t.wait("Name: ").await;
    t.keys("half\x03").await;
    t.wait("^C\r\n").await;
    t.wait("PS C:\\> ").await;
}

#[tokio::test]
async fn endless_output_stops_on_ctrl_c() {
    let running = Arc::new(Mutex::new(false));
    let (runs, sent) = (running.clone(), Arc::new(Mutex::new(0usize)));
    let count = sent.clone();
    let fake = Fake::new(move |fake, did| match did {
        Did::Start(text) if text.contains("while(1)") => {
            *runs.lock().unwrap() = true;
            let (fake, runs, sent) = (fake.clone(), runs.clone(), sent.clone());
            tokio::spawn(async move {
                while *runs.lock().unwrap() {
                    // As Windows does, it waits until what it sent is read.
                    if fake.inbox.lock().unwrap().len() < 50 {
                        fake.output("1");
                        *sent.lock().unwrap() += 1;
                    }
                    tokio::task::yield_now().await;
                }
            });
        }
        Did::Stop => *runs.lock().unwrap() = false,
        _ => {}
    });
    let mut t = Terminal::open(&fake).await;
    t.keys("while(1){1}\r").await;
    t.wait("1\r\n1\r\n").await;
    // The terminal takes nothing: the host stops too, soon and for good.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = *count.lock().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*count.lock().unwrap(), before);
    assert!(*running.lock().unwrap());
    // Ctrl+C arrives even so.
    t.keys("\x03").await;
    let stopped = async {
        while *running.lock().unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(1), stopped)
        .await
        .expect("still running");
    tokio::time::timeout(Duration::from_secs(1), t.wait("PS C:\\> "))
        .await
        .expect("no prompt");
}

#[tokio::test]
async fn tab_completes() {
    let fake = Fake::new(|fake, did| {
        let Did::Start(text) = did else { return };
        assert!(text.contains("TabExpansion2") && text.contains(">Get-Ser<"));
        // In a scope of its own, or its variables replace the user's.
        assert!(text.contains("&amp; { param($Line, $Cursor)"), "{text}");
        fake.output(PsValue::I32(0));
        fake.output(PsValue::I32(7));
        fake.output("Get-Service");
        fake.done();
    });
    let mut t = Terminal::open(&fake).await;
    t.keys("Get-Ser\t").await;
    t.wait("Get-Service").await;
}

#[tokio::test]
async fn closing_the_terminal_closes_the_shell() {
    // Even while a command runs.
    let fake = Fake::new(|_, _| {});
    let mut t = Terminal::open(&fake).await;
    t.keys("sleep\r").await;
    t.handle.input.send(SessionInput::Close).await.unwrap();
    assert_eq!(t.closed().await, CloseReason::Exited(None));
    assert!(*fake.closed.lock().unwrap());

    // And when the terminal is simply gone.
    let fake = Fake::new(|_, _| {});
    drop(Terminal::open(&fake).await);
    let closed = async {
        while !*fake.closed.lock().unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(2), closed)
        .await
        .expect("the shell stayed open");
}

#[tokio::test]
async fn exit_ends_the_session() {
    let fake = Fake::new(|_, _| {});
    let mut t = Terminal::open(&fake).await;
    t.keys("exit\r").await;
    assert_eq!(t.closed().await, CloseReason::Exited(None));
    assert!(*fake.closed.lock().unwrap());

    // From inside a script too.
    let fake = Fake::new(|fake, did| {
        if let Did::Start(_) = did {
            fake.call(6, vec![PsValue::I32(3)]);
            fake.done();
        }
    });
    let mut t = Terminal::open(&fake).await;
    t.keys("& { exit 3 }\r").await;
    assert_eq!(t.closed().await, CloseReason::Exited(None));
}

#[tokio::test]
async fn a_lost_connection_is_an_error() {
    let fake = Fake::new(|fake, did| {
        if let Did::Start(_) = did {
            *fake.broken.lock().unwrap() = true;
            fake.arrived.notify_one();
        }
    });
    let mut t = Terminal::open(&fake).await;
    t.keys("x\r").await;
    let reason = t.closed().await;
    assert!(
        matches!(&reason, CloseReason::Error(text) if text.contains("the line is dead")),
        "{reason:?}"
    );
}

async fn run(fake: &Fake, stop: watch::Receiver<bool>) -> (Option<u32>, Vec<String>) {
    let values = BTreeMap::from([("Name".to_owned(), "it's \"$x\"".to_owned())]);
    let mut log = Vec::new();
    let mut add = |line| log.push(line);
    let status = script::over(fake.clone(), "param($Name) 'x'", &values, &mut add, stop)
        .await
        .unwrap();
    assert!(*fake.closed.lock().unwrap());
    (status, log)
}

#[tokio::test]
async fn a_script_gets_its_values_and_gives_its_status() {
    let (_stop, stop) = watch::channel(false);
    // The last program's code.
    let fake = Fake::new(|fake, did| match did {
        Did::Start(text) if text.contains("LASTEXITCODE") => {
            fake.output(PsValue::I32(5));
            fake.done();
        }
        Did::Start(text) => {
            assert!(text.contains("param($Name) &apos;x&apos;"), "{text}");
            assert!(text.contains(">Name<") && text.contains("$x"), "{text}");
            fake.output("one");
            fake.call(13, vec!["tw".into()]);
            fake.call(15, vec!["\u{1b}[31mo".into()]);
            fake.done();
        }
        _ => {}
    });
    let (status, log) = run(&fake, stop.clone()).await;
    assert_eq!((status, log), (Some(5), vec!["one".into(), "two".into()]));

    // `exit 3`.
    let fake = Fake::new(|fake, did| {
        if let Did::Start(_) = did {
            fake.call(6, vec![PsValue::I32(3)]);
            fake.done();
        }
    });
    assert_eq!(run(&fake, stop.clone()).await.0, Some(3));

    // Nothing of the kind.
    let fake = Fake::new(|fake, did| {
        if let Did::Start(_) = did {
            fake.done();
        }
    });
    assert_eq!(run(&fake, stop.clone()).await.0, Some(0));

    // An error nobody caught.
    let fake = Fake::new(|fake, did| {
        if let Did::Start(_) = did {
            fake.state(5);
        }
    });
    let (status, log) = run(&fake, stop).await;
    assert_eq!(status, Some(1));
    assert_eq!(log.len(), 1);
}

#[tokio::test]
async fn a_scripts_question_is_refused() {
    let fake = Fake::new(|fake, did| match did {
        Did::Start(text) if text.contains("LASTEXITCODE") => fake.done(),
        Did::Start(_) => fake.call(11, vec![]),
        Did::Answer(data) => {
            assert!(data.contains("unattended"), "{data}");
            fake.done();
        }
        Did::Stop => {}
    });
    let (_stop, stop) = watch::channel(false);
    assert_eq!(run(&fake, stop).await.0, Some(0));
}

#[tokio::test]
async fn a_stopped_script_has_no_status() {
    let fake = Fake::new(|fake, did| {
        if let Did::Start(_) = did {
            fake.output("begun");
        }
    });
    let (stop, stopped) = watch::channel(false);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        stop.send(true).unwrap();
        // Kept, so that only the value ends it.
        std::future::pending::<()>().await;
    });
    assert_eq!(run(&fake, stopped).await, (None, vec!["begun".into()]));
}
