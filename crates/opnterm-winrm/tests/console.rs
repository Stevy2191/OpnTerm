// SPDX-License-Identifier: GPL-3.0-or-later
//! The line editor, read through a real terminal grid: what a person sees.

use alacritty_terminal::Term;
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use opnterm_winrm::console::{Act, Ask, Console, Style};

const PROMPT: &str = "PS C:\\> ";
const LEFT: &[u8] = b"\x1b[D";
const RIGHT: &[u8] = b"\x1b[C";
const UP: &[u8] = b"\x1b[A";
const DOWN: &[u8] = b"\x1b[B";
const SHIFT_TAB: &[u8] = b"\x1b[Z";

struct Size(usize, usize);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.1
    }
    fn screen_lines(&self) -> usize {
        self.1
    }
    fn columns(&self) -> usize {
        self.0
    }
}

struct Screen {
    console: Console,
    term: Term<VoidListener>,
    parser: Processor,
}

impl Screen {
    /// A console with nothing on it yet.
    fn blank(cols: u16) -> Self {
        Self {
            console: Console::new(cols),
            term: Term::new(Config::default(), &Size(cols.into(), 12), VoidListener),
            parser: Processor::new(),
        }
    }

    /// A console at its prompt.
    fn new(cols: u16) -> Self {
        let mut s = Self::blank(cols);
        s.prompt();
        s
    }

    /// Draws what is to be drawn; gives the rest.
    fn show(&mut self, acts: Vec<Act>) -> Vec<Act> {
        let mut rest = Vec::new();
        for act in acts {
            match act {
                Act::Draw(bytes) => self.parser.advance(&mut self.term, &bytes),
                other => rest.push(other),
            }
        }
        rest
    }

    fn prompt(&mut self) -> Vec<Act> {
        let acts = self.console.prompt(PROMPT);
        self.show(acts)
    }

    fn keys(&mut self, bytes: impl AsRef<[u8]>) -> Vec<Act> {
        let acts = self.console.input(bytes.as_ref());
        self.show(acts)
    }

    fn print(&mut self, text: &str) {
        let acts = self.console.output(text, Style::Plain);
        assert!(self.show(acts).is_empty());
    }

    fn ask(&mut self, text: &str, ask: Ask) -> Vec<Act> {
        let acts = self.console.ask(text, ask);
        self.show(acts)
    }

    /// The command Enter sends.
    fn enter(&mut self) -> String {
        match self.keys("\r").as_slice() {
            [Act::Run(line)] => line.clone(),
            other => panic!("not one command: {other:?}"),
        }
    }

    fn resize(&mut self, cols: u16) {
        self.term.resize(Size(cols.into(), 12));
        let acts = self.console.resize(cols);
        assert!(self.show(acts).is_empty());
    }

    /// The rows down to the last one with text.
    fn rows(&self) -> Vec<String> {
        let grid = self.term.grid();
        let mut rows: Vec<String> = (0..12)
            .map(|line| {
                let mut row = String::new();
                for col in 0..self.term.columns() {
                    let cell = &grid[Line(line)][Column(col)];
                    if !cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                    {
                        row.push(cell.c);
                        row.extend(cell.zerowidth().into_iter().flatten());
                    }
                }
                row.trim_end().to_owned()
            })
            .collect();
        while rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows
    }

    fn cursor(&self) -> (i32, usize) {
        let point = self.term.grid().cursor.point;
        (point.line.0, point.column.0)
    }

    fn colour(&self, line: i32, col: usize) -> Color {
        self.term.grid()[Line(line)][Column(col)].fg
    }
}

fn answer(acts: &[Act]) -> &str {
    match acts {
        [Act::Answer(text)] => text,
        other => panic!("not one answer: {other:?}"),
    }
}

#[test]
fn keys_edit_the_line() {
    let mut s = Screen::new(40);
    s.keys("Get-Dte");
    s.keys(LEFT);
    s.keys(LEFT);
    s.keys("a");
    assert_eq!(s.rows(), ["PS C:\\> Get-Date"]);
    assert_eq!(s.cursor(), (0, 14));
    s.keys("\x1b[H");
    assert_eq!(s.cursor(), (0, 8));
    s.keys("\x1b[3~");
    s.keys("s");
    s.keys("\x1bOF");
    s.keys("\x7f");
    s.keys("E");
    assert_eq!(s.rows(), ["PS C:\\> set-DatE"]);
    assert_eq!(s.enter(), "set-DatE");
    assert_eq!(s.cursor(), (1, 0));
}

#[test]
fn keys_move_and_delete_by_word() {
    let mut s = Screen::new(60);
    s.keys("copy one two");
    s.keys("\x1b[1;5D");
    s.keys("\x1b[1;5D");
    s.keys("X");
    assert_eq!(s.rows(), ["PS C:\\> copy Xone two"]);
    s.keys("\x1b[1;5C");
    s.keys("Y");
    assert_eq!(s.rows(), ["PS C:\\> copy Xone Ytwo"]);
    s.keys("\x17");
    assert_eq!(s.rows(), ["PS C:\\> copy Xone two"]);
    s.keys("\x15");
    assert_eq!(s.rows(), ["PS C:\\> two"]);
    s.keys("\x1b");
    assert_eq!(s.rows(), ["PS C:\\>"]);
    s.keys("dir");
    assert_eq!(s.enter(), "dir");
}

#[test]
fn a_line_longer_than_the_screen_wraps_and_still_edits() {
    let mut s = Screen::new(10);
    s.keys("abcdefghijklmn");
    assert_eq!(s.rows(), ["PS C:\\> ab", "cdefghijkl", "mn"]);
    s.keys("\x1b[H");
    s.keys("X");
    assert_eq!(s.rows(), ["PS C:\\> Xa", "bcdefghijk", "lmn"]);
    assert_eq!(s.cursor(), (0, 9));
    s.keys(RIGHT);
    assert_eq!(s.cursor(), (1, 0));
    s.keys("\x1b[F");
    for _ in 0..3 {
        s.keys("\x7f");
    }
    assert_eq!(s.rows(), ["PS C:\\> Xa", "bcdefghijk"]);
    // Exactly full: the cursor waits on the next row.
    assert_eq!(s.cursor(), (2, 0));
    s.keys("z");
    assert_eq!(s.rows(), ["PS C:\\> Xa", "bcdefghijk", "z"]);
    assert_eq!(s.enter(), "Xabcdefghijkz");
    assert_eq!(s.cursor(), (3, 0));
}

#[test]
fn a_long_line_at_the_bottom_of_the_screen_scrolls() {
    let mut s = Screen::blank(10);
    s.print(&"x\n".repeat(11));
    s.prompt();
    s.keys("abcdefghijklmn");
    s.keys("\x1b[H");
    s.keys("X");
    let rows = s.rows();
    assert_eq!(rows[8..], ["x", "PS C:\\> Xa", "bcdefghijk", "lmn"]);
}

#[test]
fn wide_characters_edit_like_others() {
    let mut s = Screen::new(12);
    s.keys("a日本😀b");
    // One column is left after 日; 本 doesn't fit there.
    assert_eq!(s.rows(), ["PS C:\\> a日", "本😀b"]);
    s.keys(LEFT);
    assert_eq!(s.cursor(), (1, 4));
    s.keys(LEFT);
    s.keys(LEFT);
    assert_eq!(s.cursor(), (1, 0));
    s.keys("X");
    assert_eq!(s.rows(), ["PS C:\\> a日X", "本😀b"]);
    s.keys("\x1b[3~");
    s.keys("\x7f");
    s.keys("\x7f");
    assert_eq!(s.rows(), ["PS C:\\> a😀b"]);
    // An accent of its own goes with its letter.
    s.keys("\x1b[F");
    s.keys("e\u{301}");
    s.keys("\x7f");
    assert_eq!(s.enter(), "a😀b");
}

#[test]
fn split_keys_are_put_together() {
    let mut s = Screen::new(40);
    let text = "é日".as_bytes();
    s.keys(&text[..1]);
    s.keys(&text[1..3]);
    s.keys(&text[3..]);
    assert_eq!(s.rows(), ["PS C:\\> é日"]);
    s.keys("\x1b[");
    s.keys("D");
    s.keys("a");
    // Even when the escape character came alone, as the Esc key does.
    s.keys("\x1b");
    s.keys("[D");
    s.keys("b");
    assert_eq!(s.enter(), "éba日");
    // The Esc key, then text that only starts like a sequence.
    s.prompt();
    s.keys("junk");
    s.keys("\x1b");
    s.keys("[int]5");
    assert_eq!(s.enter(), "[int]5");
}

#[test]
fn history_comes_back_with_the_arrows() {
    let mut s = Screen::new(40);
    for line in ["one", "two", "two"] {
        s.keys(line);
        assert_eq!(s.enter(), line);
        s.prompt();
    }
    s.keys("unfin");
    s.keys(UP);
    assert_eq!(s.rows().last().unwrap(), "PS C:\\> two");
    s.keys(UP);
    assert_eq!(s.rows().last().unwrap(), "PS C:\\> one");
    s.keys(UP);
    assert_eq!(s.rows().last().unwrap(), "PS C:\\> one");
    s.keys(DOWN);
    s.keys(DOWN);
    s.keys(DOWN);
    assert_eq!(s.rows().last().unwrap(), "PS C:\\> unfin");
}

#[test]
fn history_keeps_a_thousand_lines() {
    let mut s = Screen::new(40);
    for n in 0..1005 {
        s.keys(format!("n{n}\r"));
        s.prompt();
    }
    for _ in 0..1100 {
        s.keys(UP);
    }
    assert_eq!(s.enter(), "n5");
}

#[test]
fn answers_never_enter_the_history() {
    let mut s = Screen::new(40);
    s.keys("first\r");
    s.ask("Name: ", Ask::Line);
    assert_eq!(answer(&s.keys("a name\r")), "a name");
    s.ask("Password: ", Ask::Secret);
    s.keys(UP);
    assert_eq!(answer(&s.keys("made-up\r")), "made-up");
    s.prompt();
    s.keys(UP);
    assert_eq!(s.enter(), "first");
    s.prompt();
    s.keys(UP);
    s.keys(UP);
    assert_eq!(s.enter(), "first");
}

#[test]
fn a_secret_shows_stars() {
    let mut s = Screen::blank(40);
    s.ask("Password: ", Ask::Secret);
    s.keys("abç");
    s.keys("\x7f");
    s.keys("d");
    assert_eq!(s.rows(), ["Password: ***"]);
    assert_eq!(answer(&s.keys("\r")), "abd");
    assert_eq!(s.rows(), ["Password: ***"]);
}

#[test]
fn a_debug_print_shows_no_secret() {
    let act = Act::Answer("made-up".to_owned().into());
    assert!(!format!("{act:?}").contains("made-up"));
}

#[test]
fn a_question_follows_the_text_before_it() {
    let mut s = Screen::blank(40);
    s.print("line\nName: ");
    s.ask("", Ask::Line);
    s.keys("ab");
    s.keys(LEFT);
    s.keys("x");
    assert_eq!(s.rows(), ["line", "Name: axb"]);
}

#[test]
fn a_choice_takes_its_letter_or_enter_for_the_default() {
    let choice = || Ask::Choice {
        labels: vec!["&Yes".into(), "Yes to &All".into(), "&No".into()],
        default: Some(2),
    };
    let mut s = Screen::blank(80);
    s.ask("Are you sure?", choice());
    assert_eq!(
        s.rows(),
        [
            "Are you sure?",
            "[Y] Yes  [A] Yes to All  [N] No  (default is \"N\"):"
        ]
    );
    assert_eq!(answer(&s.keys("a\r")), "1");
    s.ask("Are you sure?", choice());
    assert_eq!(answer(&s.keys("\r")), "2");
    s.ask("Are you sure?", choice());
    assert_eq!(answer(&s.keys("yes\r")), "0");
    // Anything else asks again.
    s.ask("Are you sure?", choice());
    assert!(s.keys("q\r").is_empty());
    assert_eq!(answer(&s.keys("y\r")), "0");
    // Without a default, Enter alone answers nothing.
    s.ask(
        "Which?",
        Ask::Choice {
            labels: vec!["&One".into()],
            default: None,
        },
    );
    assert!(s.keys("\r").is_empty());
    assert_eq!(answer(&s.keys("o\r")), "0");
}

#[test]
fn a_paste_is_one_block() {
    let mut s = Screen::new(40);
    assert!(s.term.mode().contains(TermMode::BRACKETED_PASTE));
    assert!(s.keys("\x1b[200~if (1) {\r\n'a'").is_empty());
    assert!(s.keys("\r\n}\x1b[20").is_empty());
    assert!(s.keys("1~").is_empty());
    assert_eq!(s.rows(), ["PS C:\\> if (1) {", ">> 'a'", ">> }"]);
    assert_eq!(s.enter(), "if (1) {\n'a'\n}");
    assert!(!s.term.mode().contains(TermMode::BRACKETED_PASTE));
    assert_eq!(s.cursor(), (3, 0));
}

#[test]
fn a_paste_with_a_line_end_waits_for_enter() {
    let mut s = Screen::new(40);
    assert!(s.keys("\x1b[200~Get-Date\r\n\x1b[201~").is_empty());
    assert_eq!(s.rows(), ["PS C:\\> Get-Date"]);
    assert_eq!(s.enter(), "Get-Date");
}

#[test]
fn an_unfinished_block_goes_on() {
    let mut s = Screen::new(40);
    s.keys("if (1) {");
    let block = s.enter();
    let acts = s.console.incomplete(block);
    assert!(s.show(acts).is_empty());
    assert_eq!(s.rows(), ["PS C:\\> if (1) {", ">>"]);
    assert_eq!(s.cursor(), (1, 3));
    s.keys("5 }");
    assert_eq!(s.enter(), "if (1) {\n5 }");
    s.prompt();
    s.keys(UP);
    assert_eq!(s.enter(), "if (1) {\n5 }");
    // It is in the history once, and its first half not at all.
    s.prompt();
    s.keys(UP);
    s.keys(UP);
    assert_eq!(s.enter(), "if (1) {\n5 }");
}

#[test]
fn keys_typed_while_a_command_runs_wait_for_the_prompt() {
    let mut s = Screen::new(40);
    s.keys("one\r");
    assert!(s.keys("two\rthr").is_empty());
    s.print("out\n");
    assert_eq!(s.rows(), ["PS C:\\> one", "out"]);
    assert!(matches!(s.prompt().as_slice(), [Act::Run(line)] if line == "two"));
    assert!(s.prompt().is_empty());
    let rows = ["PS C:\\> one", "out", "PS C:\\> two", "PS C:\\> thr"];
    assert_eq!(s.rows(), rows);
}

#[test]
fn ctrl_c_gives_a_new_prompt_or_interrupts() {
    let mut s = Screen::new(40);
    s.keys("abc");
    assert!(s.keys("\x03").is_empty());
    assert_eq!(s.rows(), ["PS C:\\> abc^C", "PS C:\\>"]);
    assert_eq!(s.cursor(), (1, 8));
    s.keys("one\rwaiting");
    assert!(matches!(s.keys("\x03").as_slice(), [Act::Interrupt]));
    // What was typed ahead is gone.
    s.prompt();
    assert_eq!(s.rows().last().unwrap(), "PS C:\\>");
    // A question is part of a command.
    s.keys("two\r");
    s.ask("Name: ", Ask::Line);
    assert!(matches!(s.keys("\x03").as_slice(), [Act::Interrupt]));
}

#[test]
fn ctrl_d_and_exit_end_the_session() {
    let mut s = Screen::new(40);
    s.keys("a");
    s.keys(LEFT);
    assert!(s.keys("\x04").is_empty());
    assert_eq!(s.rows(), ["PS C:\\>"]);
    assert!(matches!(s.keys("\x04").as_slice(), [Act::Exit]));
    for line in ["exit", " EXIT ", "exit 3"] {
        let mut s = Screen::new(40);
        assert!(matches!(
            s.keys(format!("{line}\r")).as_slice(),
            [Act::Exit]
        ));
    }
    let mut s = Screen::new(40);
    s.keys("exit-now");
    assert_eq!(s.enter(), "exit-now");
}

#[test]
fn clearing_the_screen_runs_nothing() {
    for line in ["cls", "Clear-Host", "clear"] {
        let mut s = Screen::blank(40);
        s.print("old\n");
        s.prompt();
        assert!(s.keys(format!("{line}\r")).is_empty());
        assert_eq!(s.rows(), ["PS C:\\>"]);
        assert_eq!(s.cursor(), (0, 8));
    }
}

#[test]
fn an_empty_line_runs_nothing() {
    let mut s = Screen::new(40);
    assert!(s.keys("  \r").is_empty());
    assert_eq!(s.rows(), ["PS C:\\>", "PS C:\\>"]);
}

#[test]
fn escape_sequences_from_the_host_keep_only_colours() {
    let mut s = Screen::blank(40);
    let acts = s.console.output(
        "a\x1b[31mb\x1b[0mc\x1b[2J\x1b[5;5H\x1b]0;title\x07\x1b]52;c;eA==\x1b\\\x1b[6n\x1b[?1049h\
         \x1bc\x08\x07\u{9b}2Jd\x1bPq\x1b\\e\u{9d}0;t\u{9c}f\x1b]8;;http://win-01\x07g\n",
        Style::Plain,
    );
    let drawn: Vec<u8> = acts
        .iter()
        .flat_map(|a| match a {
            Act::Draw(bytes) => bytes.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    let drawn = String::from_utf8(drawn).unwrap();
    assert!(drawn.contains("a\x1b[31mb\x1b[0mcdefg"), "{drawn:?}");
    s.show(acts);
    assert_eq!(s.rows(), ["abcdefg"]);
    assert_eq!(s.colour(0, 1), Color::Named(NamedColor::Red));
    // Nor can the prompt, a question or a completion do more.
    let acts = s.console.prompt("\x1b]0;t\x07\x1b[2JPS> ");
    s.show(acts);
    assert_eq!(s.rows(), ["abcdefg", "PS>"]);
    s.keys("x\t");
    let acts = s.console.completed(0, 1, vec!["y\x1b[2J\nz".into()]);
    s.show(acts);
    assert_eq!(s.rows(), ["abcdefg", "PS> yz"]);
}

#[test]
fn a_colour_left_on_does_not_reach_the_prompt() {
    let mut s = Screen::blank(40);
    s.print("\x1b[31mred");
    s.prompt();
    assert_eq!(s.rows(), ["red", "PS C:\\>"]);
    assert_eq!(s.colour(1, 0), Color::Named(NamedColor::Foreground));
}

#[test]
fn styles_have_the_skins_colours() {
    for (style, colour) in [
        (Style::Error, NamedColor::Red),
        (Style::Warning, NamedColor::Yellow),
        (Style::Verbose, NamedColor::Yellow),
        (Style::Debug, NamedColor::Yellow),
    ] {
        let mut s = Screen::blank(40);
        let acts = s.console.output("text\n", style);
        s.show(acts);
        assert_eq!(s.colour(0, 0), Color::Named(colour));
    }
}

#[test]
fn late_output_goes_above_the_line_being_typed() {
    let mut s = Screen::new(10);
    s.keys("abcd");
    s.print("日本語 late\n");
    assert_eq!(s.rows(), ["日本語 lat", "e", "PS C:\\> ab", "cd"]);
    s.keys("e");
    assert_eq!(s.enter(), "abcde");
}

#[test]
fn a_resize_keeps_the_line() {
    let mut s = Screen::new(12);
    s.print("top\n");
    s.keys("abcdefgh");
    s.resize(20);
    assert_eq!(s.rows(), ["top", "PS C:\\> abcdefgh"]);
    // The grid itself moves `top` into its history here.
    s.resize(10);
    assert_eq!(s.rows(), ["PS C:\\> ab", "cdefgh"]);
    s.keys(LEFT);
    s.keys("X");
    assert_eq!(s.rows(), ["PS C:\\> ab", "cdefgXh"]);
}

#[test]
fn tab_goes_through_the_options() {
    let mut s = Screen::new(40);
    s.keys("dir; é Get-Ser x");
    s.keys(LEFT);
    s.keys(LEFT);
    let acts = s.keys("\t");
    // Counted as .NET counts, in UTF-16 units.
    assert!(
        matches!(acts.as_slice(), [Act::Complete { line, cursor: 14 }] if line == "dir; é Get-Ser x"),
        "{acts:?}"
    );
    let options = vec!["Get-Service".into(), "Get-ServerInfo".into()];
    let acts = s.console.completed(7, 7, options);
    s.show(acts);
    assert_eq!(s.rows(), ["PS C:\\> dir; é Get-Service x"]);
    assert!(s.keys("\t").is_empty());
    assert_eq!(s.rows(), ["PS C:\\> dir; é Get-ServerInfo x"]);
    s.keys("\t");
    assert_eq!(s.rows(), ["PS C:\\> dir; é Get-Service x"]);
    s.keys(SHIFT_TAB);
    assert_eq!(s.rows(), ["PS C:\\> dir; é Get-ServerInfo x"]);
    s.keys("!");
    assert_eq!(s.enter(), "dir; é Get-ServerInfo! x");
}

#[test]
fn options_that_come_too_late_are_dropped() {
    let mut s = Screen::new(40);
    s.keys("Get-\t");
    s.keys("X");
    let acts = s.console.completed(0, 4, vec!["Get-Date".into()]);
    s.show(acts);
    assert_eq!(s.rows(), ["PS C:\\> Get-X"]);
    // An impossible place in the line, too.
    s.keys("\t");
    let acts = s.console.completed(3, 400, vec!["Get-Date".into()]);
    s.show(acts);
    assert_eq!(s.enter(), "Get-X");
}
