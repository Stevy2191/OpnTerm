// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure telnet option negotiation state machine (no I/O).

use std::collections::HashSet;

use opnterm_core::session::TermSize;

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

const OPT_BINARY: u8 = 0;
const OPT_ECHO: u8 = 1;
const OPT_SGA: u8 = 3;
const OPT_TTYPE: u8 = 24;
const OPT_NAWS: u8 = 31;

const TTYPE_IS: u8 = 0;
const TTYPE_SEND: u8 = 1;

/// Maximum subnegotiation payload kept; longer ones are discarded.
const SB_MAX: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parse {
    Data,
    Iac,
    Verb(u8),
    Sb,
    SbIac,
}

#[derive(Debug)]
pub struct Negotiator {
    term_type: String,
    size: TermSize,
    parse: Parse,
    sb: Vec<u8>,
    sb_overflow: bool,
    last_cr: bool,
    // Options we have enabled locally (we sent WILL).
    local_on: HashSet<u8>,
    // Options enabled by the server (we sent DO).
    remote_on: HashSet<u8>,
    // (verb, option) replies already sent, to avoid negotiation loops.
    replied: HashSet<(u8, u8)>,
}

impl Negotiator {
    pub fn new(term_type: &str, size: TermSize) -> Self {
        Self {
            term_type: term_type.to_owned(),
            size,
            parse: Parse::Data,
            sb: Vec::new(),
            sb_overflow: false,
            last_cr: false,
            local_on: HashSet::new(),
            remote_on: HashSet::new(),
            replied: HashSet::new(),
        }
    }

    /// Feeds bytes from the server. Returns (to terminal, to server).
    pub fn on_bytes(&mut self, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut term = Vec::with_capacity(input.len());
        let mut reply = Vec::new();
        for &b in input {
            match self.parse {
                Parse::Data => {
                    if b == IAC {
                        self.parse = Parse::Iac;
                    } else {
                        self.data_byte(b, &mut term);
                    }
                }
                Parse::Iac => match b {
                    IAC => {
                        self.last_cr = false;
                        term.push(IAC);
                        self.parse = Parse::Data;
                    }
                    WILL | WONT | DO | DONT => self.parse = Parse::Verb(b),
                    SB => {
                        self.sb.clear();
                        self.sb_overflow = false;
                        self.parse = Parse::Sb;
                    }
                    _ => self.parse = Parse::Data,
                },
                Parse::Verb(verb) => {
                    self.parse = Parse::Data;
                    self.verb(verb, b, &mut reply);
                }
                Parse::Sb => {
                    if b == IAC {
                        self.parse = Parse::SbIac;
                    } else {
                        self.sb_push(b);
                    }
                }
                Parse::SbIac => match b {
                    SE => {
                        self.parse = Parse::Data;
                        if !self.sb_overflow {
                            let sb = std::mem::take(&mut self.sb);
                            self.subneg(&sb, &mut reply);
                        }
                        self.sb.clear();
                    }
                    IAC => {
                        self.sb_push(IAC);
                        self.parse = Parse::Sb;
                    }
                    // Malformed: treat as the start of a new command.
                    _ => self.parse = Parse::Iac,
                },
            }
        }
        (term, reply)
    }

    fn data_byte(&mut self, b: u8, term: &mut Vec<u8>) {
        let binary = self.remote_on.contains(&OPT_BINARY);
        if self.last_cr && b == 0 && !binary {
            self.last_cr = false;
            return;
        }
        self.last_cr = b == b'\r';
        term.push(b);
    }

    fn sb_push(&mut self, b: u8) {
        if self.sb.len() >= SB_MAX {
            self.sb_overflow = true;
        } else {
            self.sb.push(b);
        }
    }

    fn send_once(&mut self, verb: u8, opt: u8, reply: &mut Vec<u8>) -> bool {
        if self.replied.insert((verb, opt)) {
            reply.extend_from_slice(&[IAC, verb, opt]);
            true
        } else {
            false
        }
    }

    fn verb(&mut self, verb: u8, opt: u8, reply: &mut Vec<u8>) {
        match verb {
            DO => match opt {
                OPT_SGA | OPT_TTYPE | OPT_BINARY | OPT_NAWS => {
                    if self.local_on.insert(opt) {
                        self.replied.insert((WILL, opt));
                        reply.extend_from_slice(&[IAC, WILL, opt]);
                        if opt == OPT_NAWS {
                            reply.extend_from_slice(&self.naws());
                        }
                    }
                }
                _ => {
                    self.send_once(WONT, opt, reply);
                }
            },
            DONT => {
                if self.local_on.remove(&opt) {
                    self.replied.remove(&(WILL, opt));
                    reply.extend_from_slice(&[IAC, WONT, opt]);
                }
            }
            WILL => match opt {
                OPT_ECHO | OPT_SGA | OPT_BINARY => {
                    if self.remote_on.insert(opt) {
                        self.replied.insert((DO, opt));
                        reply.extend_from_slice(&[IAC, DO, opt]);
                    }
                }
                _ => {
                    self.send_once(DONT, opt, reply);
                }
            },
            WONT if self.remote_on.remove(&opt) => {
                self.replied.remove(&(DO, opt));
                reply.extend_from_slice(&[IAC, DONT, opt]);
            }
            _ => {}
        }
    }

    fn subneg(&mut self, sb: &[u8], reply: &mut Vec<u8>) {
        if let [OPT_TTYPE, TTYPE_SEND, ..] = sb
            && self.local_on.contains(&OPT_TTYPE)
        {
            reply.extend_from_slice(&[IAC, SB, OPT_TTYPE, TTYPE_IS]);
            reply.extend_from_slice(&escape_iac(self.term_type.as_bytes()));
            reply.extend_from_slice(&[IAC, SE]);
        }
    }

    fn naws(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(4);
        payload.extend_from_slice(&self.size.cols.to_be_bytes());
        payload.extend_from_slice(&self.size.rows.to_be_bytes());
        let mut out = vec![IAC, SB, OPT_NAWS];
        out.extend_from_slice(&escape_iac(&payload));
        out.extend_from_slice(&[IAC, SE]);
        out
    }

    /// Records the new size; returns a NAWS subnegotiation if NAWS is agreed.
    pub fn resize(&mut self, size: TermSize) -> Vec<u8> {
        self.size = size;
        if self.local_on.contains(&OPT_NAWS) {
            self.naws()
        } else {
            Vec::new()
        }
    }

    /// Encodes user input: doubles IAC, CR becomes CR NUL unless binary mode.
    pub fn encode_input(&self, data: &[u8]) -> Vec<u8> {
        let binary = self.local_on.contains(&OPT_BINARY);
        let mut out = Vec::with_capacity(data.len());
        for &b in data {
            match b {
                IAC => out.extend_from_slice(&[IAC, IAC]),
                b'\r' if !binary => out.extend_from_slice(&[b'\r', 0]),
                _ => out.push(b),
            }
        }
        out
    }

    /// True unless the server has WILL ECHO.
    pub fn local_echo(&self) -> bool {
        !self.remote_on.contains(&OPT_ECHO)
    }
}

fn escape_iac(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for &b in data {
        out.push(b);
        if b == IAC {
            out.push(IAC);
        }
    }
    out
}
