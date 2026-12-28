// SPDX-License-Identifier: GPL-3.0-or-later
//! Against a real Windows host. It changes nothing there, except that one
//! test makes one failed sign-in, for a user that doesn't exist.
//!
//! ```sh
//! OPNTERM_WINRM_HOST=win-01 OPNTERM_WINRM_USER=admin OPNTERM_WINRM_PASSWORD=… \
//!     cargo test -p opnterm-winrm --test windows -- --ignored --nocapture
//! ```
//!
//! `OPNTERM_WINRM_DOMAIN` is for a domain account. Everything runs over HTTP
//! (5985), and over HTTPS (5986) too if the host answers there.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_winrm::{
    BoxFuture, Dial, Io, WinRmError, WinRmOptions, certificate, open, run_script, test,
};
use tokio::net::TcpStream;
use tokio::sync::watch;

struct Tcp(String, u16);

impl Dial for Tcp {
    fn dial(&self) -> BoxFuture<'static, std::io::Result<Box<dyn Io>>> {
        let to = (self.0.clone(), self.1);
        Box::pin(async move {
            let limit = Duration::from_secs(10);
            let stream = tokio::time::timeout(limit, TcpStream::connect(to)).await;
            let stream = stream.map_err(|_| std::io::ErrorKind::TimedOut)??;
            Ok(Box::new(stream) as Box<dyn Io>)
        })
    }
}

fn setting(name: &str) -> Option<String> {
    let value = std::env::var(format!("OPNTERM_WINRM_{name}")).ok();
    value.filter(|v| !v.is_empty())
}

struct Target {
    https: bool,
    pin: Option<String>,
}

impl Target {
    fn port(&self) -> u16 {
        if self.https { 5986 } else { 5985 }
    }

    fn options(&self) -> WinRmOptions {
        let need = |name| setting(name).unwrap_or_else(|| panic!("OPNTERM_WINRM_{name} not set"));
        WinRmOptions {
            address: need("HOST"),
            port: self.port(),
            https: self.https,
            username: need("USER"),
            domain: setting("DOMAIN"),
            password: need("PASSWORD").into(),
            pin: self.pin.clone(),
        }
    }

    fn dial(&self) -> Arc<dyn Dial> {
        Arc::new(Tcp(self.options().address, self.port()))
    }

    async fn script(&self, body: &str) -> (Option<u32>, Vec<String>) {
        let mut log = Vec::new();
        let mut add = |line| log.push(line);
        let (_stop, stop) = watch::channel(false);
        let values = BTreeMap::from([("Name".to_owned(), "it's \"$é日\"".to_owned())]);
        let run = run_script(self.options(), self.dial(), body, &values, &mut add, stop);
        let status = run.await.unwrap();
        (status, log)
    }
}

async fn targets() -> Vec<Target> {
    // CI runs ignored tests too, and has no Windows host.
    if setting("HOST").is_none() {
        eprintln!("NOT tested: OPNTERM_WINRM_HOST is not set");
        return Vec::new();
    }
    let mut targets = vec![Target {
        https: false,
        pin: None,
    }];
    let mut https = Target {
        https: true,
        pin: None,
    };
    let address = https.options().address;
    match certificate(&*https.dial(), &address).await {
        Ok(pin) => {
            https.pin = Some(pin);
            targets.push(https);
        }
        Err(e) => eprintln!("HTTPS is NOT tested: {e}"),
    }
    targets
}

struct Terminal {
    handle: SessionHandle,
    seen: String,
}

impl Terminal {
    async fn open(target: &Target) -> Self {
        let size = TermSize {
            cols: 100,
            rows: 30,
            px_width: 0,
            px_height: 0,
        };
        let handle = open(target.options(), target.dial(), size).await.unwrap();
        let mut terminal = Self {
            handle,
            seen: String::new(),
        };
        terminal.prompt().await;
        terminal
    }

    async fn keys(&self, keys: &str) {
        let data = SessionInput::Data(keys.to_owned().into());
        self.handle.input.send(data).await.unwrap();
    }

    /// Reads until `text` is there; gives all up to its end.
    async fn wait(&mut self, text: &str) -> String {
        let limit = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(at) = self.seen.find(text) {
                let rest = self.seen.split_off(at + text.len());
                return std::mem::replace(&mut self.seen, rest);
            }
            let left = limit.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, self.handle.events.recv()).await {
                Ok(Some(SessionEvent::Data(data))) => {
                    self.seen.push_str(std::str::from_utf8(&data).unwrap());
                }
                other => panic!("no {text:?}: {other:?} after {:?}", self.seen),
            }
        }
    }

    /// Reads to the next prompt; gives what came before it.
    async fn prompt(&mut self) -> String {
        // Turned on with each prompt, and with nothing else but a question.
        let before = self.wait("\x1b[?2004h").await;
        before + &self.wait("> ").await
    }

    /// Runs one command; gives all that was shown for it.
    async fn run(&mut self, line: &str) -> String {
        self.keys(&format!("{line}\r")).await;
        self.wait("\x1b[?2004l").await;
        self.prompt().await
    }

    async fn close(mut self) {
        self.handle.input.send(SessionInput::Close).await.unwrap();
        loop {
            match self.handle.events.recv().await {
                Some(SessionEvent::Data(_)) => {}
                Some(SessionEvent::Closed { reason }) => {
                    assert_eq!(reason, CloseReason::Exited(None));
                    return;
                }
                None => panic!("no Closed"),
            }
        }
    }
}

#[track_caller]
fn has(shown: &str, text: &str) {
    assert!(shown.contains(text), "no {text:?} in {shown:?}");
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn the_sign_in_works() {
    for target in targets().await {
        assert_eq!(test(target.options(), target.dial()).await, Ok(()));
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn commands_share_one_session() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        t.run("$a = 40; cd C:\\Windows").await;
        let shown = t.run("\"<$($a + 2)|$(Get-Location)>\"").await;
        has(&shown, "<42|C:\\Windows>\r\n");
        has(&shown, "PS C:\\Windows>");
        let shown = t.run("Get-Service | Select-Object -First 3").await;
        has(&shown, "DisplayName");
        has(&shown, "------");
        // 3 letters, and 26085 for the second.
        has(
            &t.run("'é日本'.Length * 100000 + [int]'é日本'[1]").await,
            "326085",
        );
        has(
            &t.run("'<' + [char]0x65E5 + [char]0xE9 + '>'").await,
            "<日é>",
        );
        // Several lines, and one that isn't finished.
        t.keys("if ($a) {\r").await;
        t.wait(">> ").await;
        has(&t.run("'yes' * 2 }").await, "yesyes");
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn messages_come_once_and_in_colour() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        let shown = t.run("Write-Warning ('w' + '1')").await;
        assert_eq!(shown.matches("WARNING: w1").count(), 1, "{shown:?}");
        let shown = t.run("$VerbosePreference = 'Continue'; Write-Verbose ('v' + '1')");
        assert_eq!(shown.await.matches("VERBOSE: v1").count(), 1);
        let shown = t.run("Write-Host ('r' + 'ed') -ForegroundColor Red").await;
        assert_eq!(shown.matches("\x1b[91mred\x1b[0m").count(), 1, "{shown:?}");
        let shown = t.run("Write-Host ('pl' + 'ain')").await;
        assert!(shown.starts_with("plain\r\n"), "{shown:?}");
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn errors_come_once() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        let shown = t.run("Get-Item C:\\not-there").await;
        has(&shown, "\x1b[31m");
        assert_eq!(
            shown.matches("FullyQualifiedErrorId").count(),
            1,
            "{shown:?}"
        );
        let shown = t.run("throw ('o' + 'ops')").await;
        assert_eq!(shown.matches("oops").count(), 1, "{shown:?}");
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn a_password_is_answered() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        t.keys("$s = Read-Host -AsSecureString 'Key'; \"<$($s.Length)>\"\r")
            .await;
        t.wait("Key: ").await;
        t.keys("made-up\r").await;
        let shown = t.wait("<7>").await;
        assert!(!shown.contains("made-up"), "{shown:?}");
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn a_question_is_answered() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        t.keys("$n = Read-Host 'Name'; \"<$n>\"\r").await;
        t.wait("Name: ").await;
        t.keys("é日\r").await;
        t.wait("<é日>").await;
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn a_confirmation_is_answered() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        // A file of its own: a wrong answer would delete it.
        t.run("$f = (New-TemporaryFile).FullName").await;
        t.keys("Remove-Item $f -Confirm\r").await;
        t.wait("[N] No").await;
        t.keys("n\r").await;
        t.prompt().await;
        has(&t.run("\"<$(Test-Path $f)>\"").await, "<True>");
        t.run("Remove-Item $f").await;
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn ctrl_c_returns_the_prompt_within_a_second() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        for line in ["while(1){1}", "Start-Sleep 60"] {
            t.keys(&format!("{line}\r")).await;
            t.wait("\x1b[?2004l").await;
            let until = Instant::now() + Duration::from_secs(2);
            while let Ok(Some(_)) =
                tokio::time::timeout(until - Instant::now(), t.handle.events.recv()).await
            {
            }
            t.seen.clear();
            let pressed = Instant::now();
            t.keys("\x03").await;
            t.prompt().await;
            let took = pressed.elapsed();
            eprintln!("{line}: the prompt came back after {took:?}");
            assert!(took < Duration::from_secs(1), "{line}: {took:?}");
        }
        has(&t.run("6 * 7").await, "42");
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn tab_completes() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        t.keys("Get-Ser\t").await;
        t.wait("Get-Service").await;
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn the_users_variables_are_left_alone() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        t.run("$Errors = 'mine1'; $Found = 'mine2'; $Line = 'mine3'; $Block = 'mine4'")
            .await;
        t.keys("Get-Ser\t").await;
        t.wait("Get-Service").await;
        t.keys("\x03").await;
        t.prompt().await;
        let shown = t.run("\"<$Errors $Found $Line $Block>\"").await;
        has(&shown, "<mine1 mine2 mine3 mine4>");
        t.close().await;
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn a_wrong_password_is_tried_once() {
    for target in targets().await {
        let start = "(Get-Date).ToString('o')";
        let start = target.script(start).await.1.remove(0);
        let mut options = target.options();
        options.username = format!("opnterm-{}", std::process::id());
        options.domain = None;
        options.password = "made-up".into();
        let user = options.username.clone();
        let refused = test(options, target.dial()).await;
        assert_eq!(refused, Err(WinRmError::SignIn));
        tokio::time::sleep(Duration::from_secs(2)).await;
        let count = format!(
            "@(Get-WinEvent -FilterHashtable @{{LogName='Security';Id=4625;\
             StartTime=[datetime]'{start}'}} | Where-Object Message -like '*{user}*').Count"
        );
        let (_, log) = target.script(&count).await;
        assert_eq!(log, ["1"]);
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn scripts_give_their_status() {
    for target in targets().await {
        let (status, log) = target.script("param($Name) \"<$Name>\"; exit 3").await;
        assert_eq!((status, log), (Some(3), vec!["<it's \"$é日\">".into()]));
        assert_eq!(target.script("cmd /c exit 5").await.0, Some(5));
        assert_eq!(target.script("'fine'").await.0, Some(0));
        let (status, log) = target.script("Write-Host 'a'; throw 'oops'").await;
        assert_eq!(status, Some(1));
        assert_eq!(log[0], "a");
        assert!(log[1].contains("oops"), "{log:?}");
        let (_, log) = target.script("Read-Host 'Name'").await;
        assert!(log.concat().contains("unattended"), "{log:?}");
    }
}

#[tokio::test]
#[ignore = "needs a Windows host"]
async fn closing_leaves_nothing_behind() {
    for target in targets().await {
        let mut t = Terminal::open(&target).await;
        let shown = t.run("\"<$PID>\"").await;
        let id = shown.split('<').nth(1).unwrap().split('>').next().unwrap();
        let look = format!("[bool](Get-Process -Id {id} -ErrorAction Ignore)");
        assert_eq!(target.script(&look).await.1, ["True"]);
        t.close().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(target.script(&look).await.1, ["False"]);
    }
}
