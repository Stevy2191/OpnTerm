// SPDX-License-Identifier: GPL-3.0-or-later
//! PowerShell on a Windows host in this terminal, to try the crate by hand:
//!
//! ```sh
//! cargo run -p opnterm-winrm --example shell -- win-01 'CORP\admin'
//! cargo run -p opnterm-winrm --example shell -- win-01 admin --http
//! ```
//!
//! It asks for the password, or takes `OPNTERM_WINRM_PASSWORD`.

use std::io::{Read, Write};
use std::process::Command;
use std::sync::Arc;

use opnterm_core::session::{SessionEvent, SessionInput, TermSize};
use opnterm_winrm::{BoxFuture, Dial, Io, WinRmOptions, certificate, open};
use tokio::net::TcpStream;

struct Tcp(String, u16);

impl Dial for Tcp {
    fn dial(&self) -> BoxFuture<'static, std::io::Result<Box<dyn Io>>> {
        let to = (self.0.clone(), self.1);
        Box::pin(async move { Ok(Box::new(TcpStream::connect(to).await?) as Box<dyn Io>) })
    }
}

fn stty(arguments: &[&str]) -> String {
    let output = Command::new("stty")
        .args(arguments)
        .stdin(std::process::Stdio::inherit())
        .output();
    output.map_or_else(
        |_| String::new(),
        |o| String::from_utf8_lossy(&o.stdout).trim().to_owned(),
    )
}

/// Gives the terminal back as it was.
struct Raw(String);

impl Drop for Raw {
    fn drop(&mut self) {
        stty(&[&self.0]);
    }
}

fn size() -> TermSize {
    let text = stty(&["size"]);
    let mut numbers = text.split(' ').filter_map(|n| n.parse().ok());
    let rows = numbers.next().unwrap_or(24);
    TermSize {
        cols: numbers.next().unwrap_or(80),
        rows,
        px_width: 0,
        px_height: 0,
    }
}

fn ask(text: &str, hidden: bool) -> std::io::Result<String> {
    print!("{text}");
    std::io::stdout().flush()?;
    let kept = hidden.then(|| Raw(stty(&["-g"])));
    if hidden {
        stty(&["-echo"]);
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    if kept.is_some() {
        println!();
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let https = !arguments.iter().any(|a| a == "--http");
    let mut names = arguments.iter().filter(|a| *a != "--http");
    let (Some(address), Some(username)) = (names.next(), names.next()) else {
        return Err("usage: shell HOST USER [--http]".into());
    };
    let port = if https { 5986 } else { 5985 };
    let dial = Arc::new(Tcp(address.clone(), port));
    let pin = if https {
        let pin = certificate(&*dial, address).await?;
        if ask(
            &format!("Certificate SHA-256 {pin}\nAccept it? (y/n) "),
            false,
        )? != "y"
        {
            return Ok(());
        }
        Some(pin)
    } else {
        None
    };
    let password = match std::env::var("OPNTERM_WINRM_PASSWORD") {
        Ok(password) => password,
        Err(_) => ask("Password: ", true)?,
    };
    let options = WinRmOptions {
        address: address.clone(),
        port,
        https,
        username: username.clone(),
        domain: None,
        password: password.into(),
        pin,
    };
    let mut handle = open(options, dial, size()).await?;

    let raw = Raw(stty(&["-g"]));
    stty(&["raw", "-echo"]);
    let input = handle.input.clone();
    std::thread::spawn(move || {
        let mut shown = size();
        let mut bytes = [0; 4096];
        while let Ok(count @ 1..) = std::io::stdin().read(&mut bytes) {
            // A new size counts from the next key on; enough to try it.
            let now = size();
            if now != shown {
                shown = now;
                let _ = input.blocking_send(SessionInput::Resize(now));
            }
            let data = SessionInput::Data(bytes[..count].to_vec().into());
            if input.blocking_send(data).is_err() {
                return;
            }
        }
        let _ = input.blocking_send(SessionInput::Close);
    });
    while let Some(event) = handle.events.recv().await {
        match event {
            SessionEvent::Data(data) => {
                std::io::stdout().write_all(&data)?;
                std::io::stdout().flush()?;
            }
            SessionEvent::Closed { reason } => {
                drop(raw);
                println!("\nClosed: {reason:?}");
                // The thread still waits for a key.
                std::process::exit(0);
            }
        }
    }
    Ok(())
}
