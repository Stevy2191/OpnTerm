// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading an answer that comes line by line.

use opnterm_proto::server_sessions::ScriptLine;

/// Puts the pieces of an answer together again, wherever they were cut.
#[derive(Default)]
pub struct Lines {
    partial: Vec<u8>,
}

impl Lines {
    /// The lines that `bytes` complete. Empty ones only keep the request
    /// open, and are left out.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<ScriptLine>, String> {
        self.partial.extend_from_slice(bytes);
        let Some(end) = self.partial.iter().rposition(|b| *b == b'\n') else {
            return Ok(Vec::new());
        };
        let rest = self.partial.split_off(end + 1);
        let whole = std::mem::replace(&mut self.partial, rest);
        whole
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| {
                serde_json::from_slice(l)
                    .map_err(|_| "the server's answer could not be read".to_string())
            })
            .collect()
    }

    /// The last line of an answer that has ended, where nothing closed it:
    /// a refusal is one line on its own.
    pub fn finish(&mut self) -> Result<Vec<ScriptLine>, String> {
        self.feed(b"\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::server_sessions::ScriptEnd;

    #[test]
    fn lines_are_put_together() {
        let all = "\n{\"out\":\"gr\u{fc}n\\n\"}\n\n{\"end\":{\"status\":0}}\n".as_bytes();
        // Cut anywhere, also inside a character.
        for at in 0..=all.len() {
            let mut lines = Lines::default();
            let mut got = lines.feed(&all[..at]).unwrap();
            got.extend(lines.feed(&all[at..]).unwrap());
            assert_eq!(
                got,
                [
                    ScriptLine::Out("gr\u{fc}n\n".into()),
                    ScriptLine::End(ScriptEnd::Status(0))
                ]
            );
        }
        let mut lines = Lines::default();
        let refused = br#"{"refused":{"status":"failed","message":"no"}}"#;
        assert_eq!(lines.feed(refused).unwrap(), []);
        assert!(matches!(
            lines.finish().unwrap()[..],
            [ScriptLine::Refused(_)]
        ));
        assert_eq!(lines.finish().unwrap(), []);
        assert!(Lines::default().feed(b"<html>\n").is_err());
    }
}
