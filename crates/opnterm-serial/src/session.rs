// SPDX-License-Identifier: GPL-3.0-or-later
//! A terminal session over a serial port.
//!
//! One thread owns the port: Windows does not read and write one port at the
//! same time, so it reads for a moment, then sends what is waiting.

use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use bytes::Bytes;
use opnterm_core::serial::{DataBits, FlowControl, Parity, SerialControl, SerialLine, StopBits};
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput};
use tokio::sync::{
    mpsc::{self, error::TryRecvError},
    watch,
};

/// How long one read waits: also the longest a key press waits.
const READ_WAIT: Duration = Duration::from_millis(10);
/// The most sent before reading again.
const PIECE: usize = 32;
/// Rest after each line of a paste: switches have small input buffers and
/// drop what comes while they work on a line.
const LINE_REST: Duration = Duration::from_millis(50);
/// Long enough for ROMMON at any speed.
const BREAK_FOR: Duration = Duration::from_millis(300);

/// The session's end when the adapter goes away.
pub const UNPLUGGED: &str = "the serial adapter was unplugged";

pub struct SerialSession {
    pub session: SessionHandle,
    /// Send Break and the line's settings, while the session runs.
    pub control: mpsc::Sender<SerialControl>,
    /// How the line is set. Told after every [`SerialControl::SetLine`],
    /// also when the port refused it and kept the line it had.
    pub line: watch::Receiver<SerialLine>,
}

/// Why a port did not open, in words for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// Another program has it.
    Busy,
    /// Linux: the user is not in the port's group.
    NotAllowed,
    NotFound,
    Other(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Busy => {
                f.write_str("Another program is using this port. Close it there and try again.")
            }
            OpenError::NotAllowed => f.write_str(
                "This account may not use serial ports. On Linux, add it to the \"dialout\" \
                 group (\"uucp\" on Arch), then sign out and in again.",
            ),
            OpenError::NotFound => f.write_str("The serial adapter is not plugged in."),
            OpenError::Other(e) => write!(f, "The port did not open: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

fn open_error(e: serialport::Error, exists: bool) -> OpenError {
    use serialport::ErrorKind as K;
    match e.kind {
        K::Io(io::ErrorKind::PermissionDenied) => OpenError::NotAllowed,
        K::Io(io::ErrorKind::NotFound) => OpenError::NotFound,
        K::NoDevice if exists => OpenError::Busy,
        K::NoDevice => OpenError::NotFound,
        _ => OpenError::Other(e.description),
    }
}

/// What the session needs of a port.
trait Port: Send {
    /// Waits [`READ_WAIT`] at most; nothing came: `TimedOut`.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    /// Sends some of `data` and says how much.
    fn write(&mut self, data: &[u8]) -> io::Result<usize>;
    fn set_line(&mut self, line: &SerialLine) -> io::Result<()>;
    fn set_break(&mut self, on: bool) -> io::Result<()>;
}

struct RealPort(Box<dyn serialport::SerialPort>);

fn data_bits(l: &SerialLine) -> serialport::DataBits {
    match l.data_bits {
        DataBits::Seven => serialport::DataBits::Seven,
        DataBits::Eight => serialport::DataBits::Eight,
    }
}

fn parity(l: &SerialLine) -> serialport::Parity {
    match l.parity {
        Parity::None => serialport::Parity::None,
        Parity::Even => serialport::Parity::Even,
        Parity::Odd => serialport::Parity::Odd,
    }
}

fn stop_bits(l: &SerialLine) -> serialport::StopBits {
    match l.stop_bits {
        StopBits::One => serialport::StopBits::One,
        StopBits::Two => serialport::StopBits::Two,
    }
}

fn flow(l: &SerialLine) -> serialport::FlowControl {
    match l.flow {
        FlowControl::None => serialport::FlowControl::None,
        FlowControl::Hardware => serialport::FlowControl::Hardware,
        FlowControl::Software => serialport::FlowControl::Software,
    }
}

impl Port for RealPort {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        io::Read::read(&mut self.0, buf)
    }

    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        io::Write::write(&mut self.0, data)
    }

    fn set_line(&mut self, line: &SerialLine) -> io::Result<()> {
        self.0.set_baud_rate(line.speed)?;
        self.0.set_data_bits(data_bits(line))?;
        self.0.set_parity(parity(line))?;
        self.0.set_stop_bits(stop_bits(line))?;
        self.0.set_flow_control(flow(line))?;
        Ok(())
    }

    fn set_break(&mut self, on: bool) -> io::Result<()> {
        if on {
            self.0.set_break()?;
        } else {
            self.0.clear_break()?;
        }
        Ok(())
    }
}

/// Opens the port `path` and runs a session over it. Blocks for a moment:
/// not for the UI thread.
pub fn open(path: &str, line: &SerialLine) -> Result<SerialSession, OpenError> {
    let port = serialport::new(path, line.speed)
        .data_bits(data_bits(line))
        .parity(parity(line))
        .stop_bits(stop_bits(line))
        .flow_control(flow(line))
        .timeout(READ_WAIT)
        // Some switches only talk while the terminal says it is there.
        .dtr_on_open(true)
        .open()
        .map_err(|e| {
            let listed = || {
                serialport::available_ports()
                    .is_ok_and(|all| all.iter().any(|p| p.port_name == path))
            };
            open_error(e, std::path::Path::new(path).exists() || listed())
        })?;
    start(RealPort(port), line.clone()).map_err(|e| OpenError::Other(e.to_string()))
}

fn start(port: impl Port + 'static, line: SerialLine) -> io::Result<SerialSession> {
    let (event_tx, events) = mpsc::channel(256);
    let (input, input_rx) = mpsc::channel(64);
    let (control, control_rx) = mpsc::channel(8);
    let (line_tx, line_rx) = watch::channel(line.clone());
    std::thread::Builder::new()
        .name("serial".into())
        .spawn(move || {
            let reason = run(port, line, &event_tx, input_rx, control_rx, &line_tx);
            let _ = event_tx.blocking_send(SessionEvent::Closed { reason });
        })?;
    Ok(SerialSession {
        session: SessionHandle { events, input },
        control,
        line: line_rx,
    })
}

fn run(
    mut port: impl Port,
    mut line: SerialLine,
    events: &mpsc::Sender<SessionEvent>,
    mut input: mpsc::Receiver<SessionInput>,
    mut control: mpsc::Receiver<SerialControl>,
    set: &watch::Sender<SerialLine>,
) -> CloseReason {
    // What is typed, cut after each Enter, as it goes out.
    let mut waiting: VecDeque<Outgoing> = VecDeque::new();
    let mut rest_until = Instant::now();
    // When what is written so far has left the wire: the system takes it
    // much faster than that.
    let mut out_at = Instant::now();
    let mut buf = [0u8; 4096];
    let show = |bytes: Bytes| events.blocking_send(SessionEvent::Data(bytes)).is_ok();
    loop {
        loop {
            match input.try_recv() {
                Ok(SessionInput::Data(typed)) => {
                    if line.local_echo && !show(echo(&typed)) {
                        return CloseReason::Exited(None);
                    }
                    // Ctrl-C stops what is still waiting of a paste, too.
                    if typed[..] == b"\x03"[..] {
                        waiting.clear();
                        rest_until = Instant::now();
                    }
                    for part in typed.split_inclusive(|b| *b == b'\r') {
                        waiting.push_back(Outgoing {
                            bytes: line.encode(part),
                            sent: 0,
                            ends_line: part.ends_with(b"\r"),
                        });
                    }
                }
                // A serial line has no size.
                Ok(SessionInput::Resize(_)) => {}
                Err(TryRecvError::Empty) => break,
                Ok(SessionInput::Close) | Err(TryRecvError::Disconnected) => {
                    return CloseReason::Exited(None);
                }
            }
        }
        while let Ok(c) = control.try_recv() {
            let done = match c {
                SerialControl::Break => send_break(&mut port),
                SerialControl::SetLine(new) => {
                    let done = port.set_line(&new);
                    if done.is_ok() {
                        line = new;
                    } else {
                        let _ = port.set_line(&line);
                    }
                    set.send_replace(line.clone());
                    done
                }
            };
            if let Err(e) = done {
                let said = format!("\r\n[The serial port refused: {e}]\r\n");
                if !show(Bytes::from(said)) {
                    return CloseReason::Exited(None);
                }
            }
        }
        if Instant::now() >= rest_until
            && let Some(next) = waiting.front_mut()
        {
            let end = next.bytes.len().min(next.sent + PIECE);
            match port.write(&next.bytes[next.sent..end]) {
                Ok(n) => {
                    next.sent += n;
                    out_at = out_at.max(Instant::now()) + line.wire_time(n);
                }
                // The other end holds the line (flow control): try again.
                Err(e) if passing(&e) => {}
                Err(_) => return CloseReason::Error(UNPLUGGED.into()),
            }
            if next.sent == next.bytes.len() {
                if next.ends_line {
                    rest_until = out_at.max(Instant::now()) + LINE_REST;
                }
                waiting.pop_front();
            }
        }
        match port.read(&mut buf) {
            Ok(0) => return CloseReason::Error(UNPLUGGED.into()),
            Ok(n) => {
                if !show(Bytes::copy_from_slice(&buf[..n])) {
                    return CloseReason::Exited(None);
                }
            }
            Err(e) if passing(&e) => {}
            Err(_) => return CloseReason::Error(UNPLUGGED.into()),
        }
    }
}

struct Outgoing {
    bytes: Vec<u8>,
    sent: usize,
    ends_line: bool,
}

/// Nothing is wrong with the port: it only had nothing to do.
fn passing(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn send_break(port: &mut impl Port) -> io::Result<()> {
    port.set_break(true)?;
    std::thread::sleep(BREAK_FOR);
    port.set_break(false)
}

/// `typed` as the terminal shows it: Enter starts a new line.
fn echo(typed: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(typed.len() + 2);
    for &b in typed {
        out.push(b);
        if b == b'\r' {
            out.push(b'\n');
        }
    }
    Bytes::from(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::serial::EnterSends;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, PartialEq, Clone)]
    enum Did {
        Wrote(Vec<u8>),
        Line(u32),
        Break(bool),
    }

    /// A port whose other end is the test.
    #[derive(Clone, Default)]
    struct Fake {
        did: Arc<Mutex<Vec<(Instant2, Did)>>>,
        incoming: Arc<Mutex<VecDeque<io::Result<Vec<u8>>>>>,
        /// The speed it refuses.
        refuses: u32,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Instant2(Instant);

    impl Fake {
        fn note(&self, d: Did) {
            self.did.lock().unwrap().push((Instant2(Instant::now()), d));
        }
        fn sends(&self, r: io::Result<Vec<u8>>) {
            self.incoming.lock().unwrap().push_back(r);
        }
        fn wrote(&self) -> Vec<u8> {
            let did = self.did.lock().unwrap();
            did.iter()
                .filter_map(|(_, d)| match d {
                    Did::Wrote(w) => Some(w.clone()),
                    _ => None,
                })
                .flatten()
                .collect()
        }
    }

    impl Port for Fake {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.incoming.lock().unwrap().pop_front() {
                Some(r) => r.map(|d| {
                    buf[..d.len()].copy_from_slice(&d);
                    d.len()
                }),
                None => {
                    std::thread::sleep(Duration::from_millis(1));
                    Err(io::ErrorKind::TimedOut.into())
                }
            }
        }
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            // A slow port takes a few bytes at a time.
            let n = data.len().min(20);
            self.note(Did::Wrote(data[..n].to_vec()));
            Ok(n)
        }
        fn set_line(&mut self, line: &SerialLine) -> io::Result<()> {
            if line.speed == self.refuses {
                return Err(io::Error::other("no such speed"));
            }
            self.note(Did::Line(line.speed));
            Ok(())
        }
        fn set_break(&mut self, on: bool) -> io::Result<()> {
            self.note(Did::Break(on));
            Ok(())
        }
    }

    async fn next(s: &mut SerialSession) -> SessionEvent {
        tokio::time::timeout(Duration::from_secs(5), s.session.events.recv())
            .await
            .expect("an event in time")
            .expect("the session still runs")
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        for _ in 0..500 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never: {what}");
    }

    async fn type_in(s: &SerialSession, text: &str) {
        let data = SessionInput::Data(Bytes::copy_from_slice(text.as_bytes()));
        s.session.input.send(data).await.unwrap();
    }

    fn data(text: &str) -> SessionEvent {
        SessionEvent::Data(Bytes::copy_from_slice(text.as_bytes()))
    }

    #[tokio::test]
    async fn what_the_switch_sends_is_shown_and_typing_reaches_it() {
        let port = Fake::default();
        port.sends(Ok(b"Switch>".to_vec()));
        let mut s = start(port.clone(), SerialLine::default()).unwrap();
        assert_eq!(next(&mut s).await, data("Switch>"));
        type_in(&s, "enable\r").await;
        until("typed", || port.wrote() == b"enable\r").await;
    }

    #[tokio::test]
    async fn a_paste_rests_after_each_line_and_loses_nothing() {
        let port = Fake::default();
        let s = start(port.clone(), SerialLine::default()).unwrap();
        let text = format!("{}\rvlan 2\r", "x".repeat(100));
        type_in(&s, &text).await;
        until("all sent", || port.wrote() == text.as_bytes()).await;
        let did = port.did.lock().unwrap();
        let end_of_first = did
            .iter()
            .position(|(_, d)| matches!(d, Did::Wrote(w) if w.ends_with(b"\r")))
            .unwrap();
        let rest = did[end_of_first + 1].0.0 - did[end_of_first].0.0;
        assert!(rest >= LINE_REST, "rested {rest:?}");
        // The system takes a line faster than the wire does: the rest comes
        // after its last character is out (100 at 9600: 105 ms).
        let whole = did[end_of_first + 1].0.0 - did[0].0.0;
        let wire = SerialLine::default().wire_time(101);
        assert!(whole >= wire + LINE_REST, "next line after {whole:?}");
    }

    #[tokio::test]
    async fn control_c_drops_the_rest_of_a_paste() {
        let port = Fake::default();
        let s = start(port.clone(), SerialLine::default()).unwrap();
        type_in(&s, &"vlan 1\r".repeat(50)).await;
        until("begun", || port.wrote().len() > 10).await;
        type_in(&s, "\x03").await;
        until("stopped", || port.wrote().ends_with(b"\x03")).await;
        assert!(port.wrote().len() < 200);
    }

    #[tokio::test]
    async fn enter_and_local_echo_follow_the_line() {
        let port = Fake::default();
        let line = SerialLine {
            enter: EnterSends::Lf,
            local_echo: true,
            ..SerialLine::default()
        };
        let mut s = start(port.clone(), line).unwrap();
        type_in(&s, "ab\r").await;
        assert_eq!(next(&mut s).await, data("ab\r\n"));
        until("sent", || port.wrote() == b"ab\n").await;
    }

    #[tokio::test]
    async fn send_break_holds_the_line_then_lets_go() {
        let port = Fake::default();
        let s = start(port.clone(), SerialLine::default()).unwrap();
        s.control.send(SerialControl::Break).await.unwrap();
        until("let go", || port.did.lock().unwrap().len() == 2).await;
        let did = port.did.lock().unwrap().clone();
        assert_eq!(
            (&did[0].1, &did[1].1),
            (&Did::Break(true), &Did::Break(false))
        );
        assert!(did[1].0.0 - did[0].0.0 >= BREAK_FOR);
    }

    #[tokio::test]
    async fn the_speed_changes_while_it_runs_and_a_refused_one_keeps_the_session() {
        let port = Fake {
            refuses: 7,
            ..Fake::default()
        };
        let mut s = start(port.clone(), SerialLine::default()).unwrap();
        let speed = |speed| {
            SerialControl::SetLine(SerialLine {
                speed,
                ..SerialLine::default()
            })
        };
        s.control.send(speed(115_200)).await.unwrap();
        until("changed", || !port.did.lock().unwrap().is_empty()).await;
        assert_eq!(port.did.lock().unwrap()[0].1, Did::Line(115_200));
        s.control.send(speed(7)).await.unwrap();
        let SessionEvent::Data(said) = next(&mut s).await else {
            panic!("closed");
        };
        assert!(String::from_utf8_lossy(&said).contains("no such speed"));
        // Whoever asked hears which speed it has.
        assert!(s.line.has_changed().unwrap());
        assert_eq!(s.line.borrow_and_update().speed, 115_200);
        // Back on the line that worked.
        until("put back", || {
            port.did.lock().unwrap().last().map(|d| d.1.clone()) == Some(Did::Line(115_200))
                && port.did.lock().unwrap().len() == 2
        })
        .await;
    }

    #[tokio::test]
    async fn unplugging_closes_the_session_and_says_so() {
        for gone in [
            Ok(Vec::new()),
            Err(io::Error::other("Device not configured")),
        ] {
            let port = Fake::default();
            port.sends(gone);
            let mut s = start(port, SerialLine::default()).unwrap();
            assert_eq!(
                next(&mut s).await,
                SessionEvent::Closed {
                    reason: CloseReason::Error(UNPLUGGED.into())
                }
            );
        }
    }

    #[tokio::test]
    async fn closing_ends_it_and_lets_the_port_go() {
        let port = Fake::default();
        let mut s = start(port.clone(), SerialLine::default()).unwrap();
        s.session.input.send(SessionInput::Close).await.unwrap();
        assert_eq!(
            next(&mut s).await,
            SessionEvent::Closed {
                reason: CloseReason::Exited(None)
            }
        );
        until("port dropped", || Arc::strong_count(&port.did) == 1).await;
    }

    #[test]
    fn a_port_that_does_not_open_says_what_to_do() {
        use serialport::{Error, ErrorKind as K};
        let e = |k, there| open_error(Error::new(k, "x"), there);
        assert_eq!(e(K::NoDevice, true), OpenError::Busy);
        assert_eq!(e(K::NoDevice, false), OpenError::NotFound);
        assert_eq!(
            e(K::Io(io::ErrorKind::PermissionDenied), true),
            OpenError::NotAllowed
        );
        assert!(OpenError::NotAllowed.to_string().contains("dialout"));
    }

    /// The real library over a pseudo-terminal.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_real_port_carries_both_ways() {
        use std::io::{Read, Write};
        let (mut far, near) = serialport::TTYPort::pair().unwrap();
        let mut s = start(RealPort(Box::new(near)), SerialLine::default()).unwrap();
        far.write_all(b"Switch>").unwrap();
        assert_eq!(next(&mut s).await, data("Switch>"));
        type_in(&s, "en\r").await;
        serialport::SerialPort::set_timeout(&mut far, Duration::from_secs(5)).unwrap();
        let mut got = [0; 3];
        far.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"en\r");
        drop(far);
        assert_eq!(
            next(&mut s).await,
            SessionEvent::Closed {
                reason: CloseReason::Error(UNPLUGGED.into())
            }
        );
    }
}
