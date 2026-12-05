//! Guacamole protocol instructions: `LENGTH.VALUE,LENGTH.VALUE,…;`, the first element being the
//! opcode. Each LENGTH counts the value's Unicode code points (not bytes, and not UTF-16 code
//! units), as the protocol reference and the 1.6.0 JavaScript parser both do.
//!
//! The relay forwards instruction text unchanged; it parses only to find instruction
//! boundaries, read the few opcodes it acts on, and refuse anything malformed.
use std::ops::Range;

use crate::{CoreError, Result};

/// The largest instruction accepted from the server. Drawing data arrives in `blob` chunks of a
/// few KiB; this leaves ample room while bounding memory for a broken or hostile server.
pub const MAX_INSTRUCTION: usize = 4 * 1024 * 1024;
/// The most elements in one instruction.
const MAX_ELEMENTS: usize = 4096;
/// The most digits in a LENGTH (enough for [`MAX_INSTRUCTION`]).
const MAX_LENGTH_DIGITS: usize = 8;

/// One complete instruction: its text (with the final `;`) and where each element sits in it.
#[derive(Clone, PartialEq, Eq)]
pub struct Instruction {
    text: String,
    elements: Vec<Range<usize>>,
}

impl Instruction {
    /// The opcode (empty for the tunnel's own internal instructions).
    #[must_use]
    pub fn opcode(&self) -> &str {
        self.element(0).unwrap_or_default()
    }

    /// Argument `i` (0 is the first after the opcode).
    #[must_use]
    pub fn arg(&self, i: usize) -> Option<&str> {
        self.element(i + 1)
    }

    /// How many arguments follow the opcode.
    #[must_use]
    pub fn arg_count(&self) -> usize {
        self.elements.len().saturating_sub(1)
    }

    /// The instruction as sent, ending in `;`.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The instruction's text, moved out.
    #[must_use]
    pub fn into_text(self) -> String {
        self.text
    }

    fn element(&self, i: usize) -> Option<&str> {
        self.elements.get(i).map(|r| &self.text[r.clone()])
    }
}

/// Only the opcode: arguments can be drawing data, or typed text and clipboard contents.
impl std::fmt::Debug for Instruction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Instruction")
            .field("opcode", &self.opcode())
            .field("args", &self.arg_count())
            .finish()
    }
}

/// `opcode,args…` as one instruction.
#[must_use]
pub fn encode(opcode: &str, args: &[&str]) -> String {
    let mut out = String::new();
    for (i, e) in std::iter::once(&opcode).chain(args).enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&e.chars().count().to_string());
        out.push('.');
        out.push_str(e);
    }
    out.push(';');
    out
}

#[cfg(test)]
thread_local! {
    /// Characters the parser has looked at, for the test that it never rescans.
    static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts characters looked at (tests only).
#[inline]
fn scanned(_n: usize) {
    #[cfg(test)]
    SCANNED.with(|c| c.set(c.get() + _n));
}

fn malformed(why: &str) -> CoreError {
    CoreError::Guac(format!(
        "sent a remote desktop instruction Hopkeel can't read ({why})"
    ))
}

/// Reads instructions from text that may break anywhere, including inside an element. It keeps
/// where it was between pushes, so every character is looked at once (review M3).
#[derive(Default)]
pub struct Parser {
    /// The instructions not yet handed out: the current partial one starts at `start`.
    buf: String,
    /// Where the current instruction starts in `buf`.
    start: usize,
    /// How far `buf` has been read.
    pos: usize,
    /// The current instruction's elements so far, as ranges in `buf`.
    elements: Vec<Range<usize>>,
    at: At,
}

/// Where in an instruction the parser is.
#[derive(Default, Clone, Copy)]
enum At {
    /// Reading a LENGTH that started at this byte.
    #[default]
    Length,
    /// Reading a VALUE that started at `from`, with `owed` code points still to come.
    Value { from: usize, owed: usize },
    /// After a VALUE: `,` or `;`.
    Separator,
}

impl Parser {
    /// A parser with nothing buffered.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `text` and returns every instruction it completes, in order. A partial instruction
    /// at the end is kept for the next call.
    ///
    /// Errors: `Guac` for text that isn't Guacamole instructions, or one larger than
    /// [`MAX_INSTRUCTION`]. The parser is unusable after an error.
    pub fn push(&mut self, text: &str) -> Result<Vec<Instruction>> {
        self.buf.push_str(text);
        let mut out = vec![];
        let mut length_from = self.length_start();
        loop {
            match self.at {
                At::Length => {
                    let b = self.buf.as_bytes();
                    let digits = b[self.pos..]
                        .iter()
                        .take_while(|c| c.is_ascii_digit())
                        .count();
                    scanned(digits + 1);
                    self.pos += digits;
                    if self.pos - length_from > MAX_LENGTH_DIGITS {
                        return Err(malformed("length too long"));
                    }
                    if self.pos == b.len() {
                        break;
                    }
                    if self.pos == length_from || b[self.pos] != b'.' {
                        return Err(malformed("expected a length"));
                    }
                    let owed: usize = self.buf[length_from..self.pos]
                        .parse()
                        .map_err(|_| malformed("expected a length"))?;
                    if owed > MAX_INSTRUCTION {
                        return Err(malformed("too large"));
                    }
                    self.pos += 1;
                    self.at = At::Value {
                        from: self.pos,
                        owed,
                    };
                }
                At::Value { from, mut owed } => {
                    let mut chars = self.buf[self.pos..].chars();
                    while owed > 0 {
                        let Some(c) = chars.next() else { break };
                        scanned(1);
                        self.pos += c.len_utf8();
                        owed -= 1;
                    }
                    if owed > 0 {
                        self.at = At::Value { from, owed };
                        break;
                    }
                    self.elements.push(from..self.pos);
                    if self.elements.len() > MAX_ELEMENTS {
                        return Err(malformed("too many elements"));
                    }
                    self.at = At::Separator;
                }
                At::Separator => {
                    scanned(1);
                    match self.buf.as_bytes().get(self.pos) {
                        None => break,
                        Some(b',') => {
                            self.pos += 1;
                            length_from = self.pos;
                            self.at = At::Length;
                        }
                        Some(b';') => {
                            self.pos += 1;
                            let start = self.start;
                            out.push(Instruction {
                                text: self.buf[start..self.pos].to_string(),
                                elements: self
                                    .elements
                                    .drain(..)
                                    .map(|r| r.start - start..r.end - start)
                                    .collect(),
                            });
                            self.start = self.pos;
                            length_from = self.pos;
                            self.at = At::Length;
                        }
                        Some(_) => return Err(malformed("a value is longer than its length")),
                    }
                }
            }
        }
        // Drop what was handed out, once per push: the partial instruction moves to the front.
        let shift = self.start;
        if shift > 0 {
            self.buf.drain(..shift);
            self.pos -= shift;
            self.start = 0;
            for r in &mut self.elements {
                *r = r.start - shift..r.end - shift;
            }
            if let At::Value { from, owed } = self.at {
                self.at = At::Value {
                    from: from - shift,
                    owed,
                };
            }
        }
        if self.buf.len() > MAX_INSTRUCTION {
            return Err(malformed("too large"));
        }
        Ok(out)
    }

    /// Where the LENGTH being read started: after the last `,`, or the instruction's start.
    fn length_start(&self) -> usize {
        match self.at {
            At::Length => {
                // Back over the digits read so far.
                let b = self.buf.as_bytes();
                let mut i = self.pos;
                while i > self.start && b[i - 1].is_ascii_digit() {
                    i -= 1;
                }
                i
            }
            _ => self.pos,
        }
    }

    /// Whether part of an instruction is waiting for the rest.
    #[must_use]
    pub fn is_mid_instruction(&self) -> bool {
        !self.buf.is_empty()
    }
}

/// Every instruction in `text`, which must hold complete instructions and nothing else.
///
/// Errors: `Guac` (malformed, or ending mid-instruction).
pub fn parse_all(text: &str) -> Result<Vec<Instruction>> {
    let mut p = Parser::new();
    let out = p.push(text)?;
    if p.is_mid_instruction() {
        return Err(malformed("cut off"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(v: &[Instruction]) -> Vec<String> {
        v.iter().map(|i| i.opcode().to_string()).collect()
    }

    #[test]
    fn instructions_are_read_whole() {
        let v = parse_all("4.sync,8.12345678;4.size,1.0,4.1024,3.768;").unwrap();
        assert_eq!(ops(&v), ["sync", "size"]);
        assert_eq!(v[0].arg(0), Some("12345678"));
        assert_eq!(v[1].arg_count(), 3);
        assert_eq!(v[1].arg(2), Some("768"));
        assert_eq!(v[1].arg(3), None);
        assert_eq!(v[1].text(), "4.size,1.0,4.1024,3.768;");
    }

    #[test]
    fn lengths_count_code_points_not_bytes_or_utf16_units() {
        // "é" is 2 bytes and 1 UTF-16 unit; "😀" is 4 bytes and 2 UTF-16 units: one code point each.
        let v = parse_all("9.clipboard,4.aé😀b;").unwrap();
        assert_eq!(v[0].arg(0), Some("aé😀b"));
        // Counted as UTF-16 units the same value would claim 5 and run past the terminator.
        assert!(parse_all("9.clipboard,5.aé😀b;").is_err());
        assert_eq!(encode("clipboard", &["aé😀b"]), "9.clipboard,4.aé😀b;");
    }

    #[test]
    fn the_internal_opcode_is_empty() {
        let v = parse_all("0.,36.0f9c3a5e-1111-2222-3333-444455556666;").unwrap();
        assert_eq!(v[0].opcode(), "");
        assert_eq!(v[0].arg(0).unwrap().len(), 36);
        assert_eq!(encode("", &["ping", "1"]), "0.,4.ping,1.1;");
    }

    #[test]
    fn instructions_split_anywhere_are_reassembled() {
        let whole = "4.sync,3.123;5.mouse,2.10,2.20;9.clipboard,2.é😀;";
        // Split at every char boundary, including inside lengths, values and multi-byte chars'
        // neighbours.
        let cuts: Vec<usize> = whole.char_indices().map(|(i, _)| i).collect();
        for &at in &cuts {
            let mut p = Parser::new();
            let mut got = p.push(&whole[..at]).unwrap();
            got.extend(p.push(&whole[at..]).unwrap());
            assert!(!p.is_mid_instruction(), "cut at {at}");
            assert_eq!(ops(&got), ["sync", "mouse", "clipboard"], "cut at {at}");
            assert_eq!(got[2].arg(0), Some("é😀"), "cut at {at}");
        }
        // One char at a time.
        let mut p = Parser::new();
        let mut got = vec![];
        for c in whole.chars() {
            got.extend(p.push(&c.to_string()).unwrap());
        }
        assert_eq!(ops(&got), ["sync", "mouse", "clipboard"]);
    }

    #[test]
    fn malformed_input_is_refused() {
        for bad in [
            "sync;",
            "4sync;",
            ".sync;",
            "4.sync",       // cut off
            "4.syn;",       // value shorter than its length: ';' is read as a value char…
            "4.sync,1.ab;", // value longer than its length
            "4.sync:1.a;",  // wrong separator
            "-1.a;",
            "4.sync,;",
            "123456789.x;", // length with too many digits
            "99999999.x;",  // length beyond the cap
            " 4.sync;",
        ] {
            assert!(parse_all(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_huge_partial_instruction_is_refused() {
        let mut p = Parser::new();
        let head = format!("4.blob,1.0,{}.", MAX_INSTRUCTION - 64);
        assert!(p.push(&head).unwrap().is_empty());
        let chunk = "A".repeat(1024 * 1024);
        let mut failed = false;
        for _ in 0..8 {
            if p.push(&chunk).is_err() {
                failed = true;
                break;
            }
        }
        assert!(failed, "a partial instruction must not grow past the cap");
    }

    #[test]
    fn a_big_instruction_in_small_pieces_is_scanned_once() {
        // Review M3: rescanning the buffered part on every push is quadratic; a server sending
        // a 4 MiB instruction in 4 KiB pieces would stall the relay.
        SCANNED.with(|c| c.set(0));
        // 512 KiB in 1 KiB pieces: the shape is what matters, and the quadratic version must
        // still finish quickly enough to fail.
        let value = "A".repeat(MAX_INSTRUCTION / 8);
        let whole = encode("blob", &["1", &value]);
        let mut p = Parser::new();
        let mut got = vec![];
        for piece in whole.as_bytes().chunks(1024) {
            got.extend(p.push(std::str::from_utf8(piece).unwrap()).unwrap());
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].arg(1).map(str::len), Some(value.len()));
        let looked = SCANNED.with(std::cell::Cell::get);
        assert!(
            looked <= 2 * whole.len(),
            "looked at {looked} characters for an instruction of {}",
            whole.len()
        );
    }

    #[test]
    fn many_small_instructions_in_one_push_are_cheap() {
        SCANNED.with(|c| c.set(0));
        let one = "4.sync,3.123;";
        let text = one.repeat(100_000);
        let got = parse_all(&text).unwrap();
        assert_eq!(got.len(), 100_000);
        assert!(SCANNED.with(std::cell::Cell::get) <= 2 * text.len());
    }

    #[test]
    fn debug_shows_the_opcode_only() {
        let v = parse_all("9.clipboard,11.hunter2-pwd;").unwrap();
        let shown = format!("{v:?}");
        assert!(
            shown.contains("clipboard") && !shown.contains("hunter2"),
            "{shown}"
        );
    }
}
