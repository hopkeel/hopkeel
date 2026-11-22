//! Terminal output as plain text, for saving a session's output to a file (P96). Escape sequences
//! (colours, cursor moves, titles, clipboard writes) and control characters other than newline and
//! tab are dropped, C1 controls included in both encodings (8-bit and UTF-8 `C2 80..9F`), so the
//! file never holds a sequence a terminal would act on when it is viewed. Sequences end as a real
//! terminal ends them (ECMA-48): a string at BEL or ST, any sequence aborted by CAN or SUB, and an
//! ESC inside a string starts the next sequence, so no text the screen showed goes missing. A lone
//! carriage return becomes a line break (progress lines stay readable). Works on bytes and keeps
//! its state between chunks; UTF-8 text passes through unchanged.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Text,
    /// After ESC.
    Esc,
    /// ESC followed by intermediate bytes (`ESC ( B`): ends at the final byte.
    EscInter,
    /// CSI: ends at a byte in 0x40..=0x7E.
    Csi,
    /// OSC, DCS, SOS, PM, APC: ends at BEL or ST.
    Str,
    /// ESC inside a string: `\` is ST; anything else starts a new sequence.
    StrEsc,
}

/// One decoded unit of output.
enum Unit<'a> {
    /// An ASCII byte (C0 controls included).
    Ascii(u8),
    /// A C1 control (0x80..=0x9F), 8-bit or UTF-8 encoded.
    C1(u8),
    /// A complete multi-byte UTF-8 character.
    Char(&'a [u8]),
}

const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ST: u8 = 0x9c;

/// Streaming stripper; feed it each chunk in order.
#[derive(Debug, Default)]
pub struct PlainText {
    state: State,
    /// A multi-byte character so far, and how many continuation bytes it still needs.
    pending: Vec<u8>,
    need: usize,
    /// The last thing written was a line break for a carriage return: a `\n` right after it
    /// belongs to it.
    after_cr: bool,
}

impl PlainText {
    /// Appends the plain text of `input` to `out`.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) {
        for &b in input {
            if self.need > 0 {
                if (0x80..=0xbf).contains(&b) {
                    self.pending.push(b);
                    self.need -= 1;
                    if self.need == 0 {
                        let ch = std::mem::take(&mut self.pending);
                        match ch[..] {
                            [0xc2, c @ 0x80..=0x9f] => self.unit(Unit::C1(c), out),
                            _ => self.unit(Unit::Char(&ch), out),
                        }
                    }
                    continue;
                }
                // A broken character is dropped; this byte starts afresh.
                self.pending.clear();
                self.need = 0;
            }
            match b {
                0x00..=0x7f => self.unit(Unit::Ascii(b), out),
                0x80..=0x9f => self.unit(Unit::C1(b), out),
                0xc0..=0xdf => (self.pending, self.need) = (vec![b], 1),
                0xe0..=0xef => (self.pending, self.need) = (vec![b], 2),
                0xf0..=0xf7 => (self.pending, self.need) = (vec![b], 3),
                // A stray continuation byte or an invalid lead: not text.
                _ => {}
            }
        }
    }

    fn unit(&mut self, u: Unit<'_>, out: &mut Vec<u8>) {
        self.state = match (self.state, u) {
            (State::Text, Unit::Ascii(0x1b)) => State::Esc,
            (State::Text, Unit::Ascii(b'\n')) => {
                if !std::mem::take(&mut self.after_cr) {
                    out.push(b'\n');
                }
                State::Text
            }
            (State::Text, Unit::Ascii(b'\r')) => {
                if !self.after_cr {
                    out.push(b'\n');
                    self.after_cr = true;
                }
                State::Text
            }
            (State::Text, Unit::Ascii(b @ (b'\t' | 0x20..=0x7e))) => {
                out.push(b);
                self.after_cr = false;
                State::Text
            }
            (State::Text, Unit::Char(c)) => {
                out.extend_from_slice(c);
                self.after_cr = false;
                State::Text
            }
            (State::Text, Unit::Ascii(_)) => State::Text,
            // CAN and SUB abort any sequence; an ESC starts a new one; a C1 control is its own.
            (_, Unit::Ascii(CAN | SUB)) => State::Text,
            (State::Esc | State::EscInter | State::Csi, Unit::Ascii(0x1b)) => State::Esc,
            (State::Text | State::Esc | State::EscInter | State::Csi, Unit::C1(c)) => c1(c),
            (State::Esc, Unit::Ascii(b'[')) => State::Csi,
            (State::Esc, Unit::Ascii(b']' | b'P' | b'_' | b'^' | b'X')) => State::Str,
            (State::Esc | State::EscInter, Unit::Ascii(0x20..=0x2f)) => State::EscInter,
            (State::Esc | State::EscInter, _) => State::Text,
            (State::Csi, Unit::Ascii(0x40..=0x7e)) => State::Text,
            (State::Csi, _) => State::Csi,
            (State::Str, Unit::Ascii(0x07)) | (State::Str, Unit::C1(ST)) => State::Text,
            (State::Str, Unit::Ascii(0x1b)) => State::StrEsc,
            (State::Str, _) => State::Str,
            (State::StrEsc, Unit::Ascii(b'\\')) => State::Text,
            (State::StrEsc, u) => {
                // Not ST: the ESC began a new sequence, and this unit continues it.
                self.state = State::Esc;
                return self.unit(u, out);
            }
        };
    }
}

/// The sequence a C1 control starts (CSI, or a string), or none.
fn c1(c: u8) -> State {
    match c {
        0x9b => State::Csi,
        0x90 | 0x98 | 0x9d | 0x9e | 0x9f => State::Str,
        _ => State::Text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(chunks: &[&[u8]]) -> String {
        let mut p = PlainText::default();
        let mut out = vec![];
        for c in chunks {
            p.feed(c, &mut out);
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn colours_titles_and_carriage_returns_go() {
        assert_eq!(
            strip(&[b"\x1b[1;31mred\x1b[0m plain\r\n\x1b]0;title\x07next\ttab\x1b(B\x07\x08\n"]),
            "red plain\nnext\ttab\n"
        );
    }

    #[test]
    fn a_sequence_split_across_chunks_is_still_removed() {
        assert_eq!(
            strip(&[b"a\x1b", b"[3", b"2mb\x1b]2;t", b"itle\x1b", b"\\c"]),
            "abc"
        );
    }

    #[test]
    fn utf8_passes_through() {
        assert_eq!(strip(&["héllo ✓\n".as_bytes()]), "héllo ✓\n");
    }

    /// Every case, whole and split at every byte: the result never depends on chunking.
    fn same_split_anywhere(input: &[u8], want: &str) {
        assert_eq!(strip(&[input]), want, "whole {input:?}");
        for i in 0..=input.len() {
            let (a, b) = input.split_at(i);
            assert_eq!(strip(&[a, b]), want, "split at {i} of {input:?}");
        }
    }

    #[test]
    fn c1_controls_never_reach_the_file() {
        // OSC 52 (clipboard) and its ST as UTF-8-encoded C1.
        same_split_anywhere("x\u{9d}52;c;aGk=\u{9c}y".as_bytes(), "xy");
        // 8-bit CSI, OSC and DCS.
        same_split_anywhere(b"x\x9b31my", "xy");
        same_split_anywhere(b"x\x9d0;t\x07y", "xy");
        same_split_anywhere(b"x\x90q\x9cy", "xy");
        // A lone C1 control.
        same_split_anywhere("a\u{85}b".as_bytes(), "ab");
    }

    #[test]
    fn continuation_bytes_in_the_c1_range_stay_text() {
        // ✓ is E2 9C 93 and ─ is E2 94 80: not ST or a C1 control.
        same_split_anywhere("✓ ─ ok\n".as_bytes(), "✓ ─ ok\n");
        // A title holding ✓ is still one string, ended by its BEL.
        same_split_anywhere("a\x1b]0;✓ done\x07b".as_bytes(), "ab");
    }

    #[test]
    fn an_esc_inside_a_string_starts_a_new_sequence() {
        same_split_anywhere(b"a\x1b]0;t\x1b[31mvisible\nmore\n", "avisible\nmore\n");
    }

    #[test]
    fn can_and_sub_abort_any_sequence() {
        same_split_anywhere(b"a\x1b]0;t\x18visible\n", "avisible\n");
        same_split_anywhere(b"a\x1b[31\x1avisible\n", "avisible\n");
        same_split_anywhere(b"a\x1bP1$r\x18visible\n", "avisible\n");
    }

    #[test]
    fn a_lone_carriage_return_is_a_new_line() {
        same_split_anywhere(b"10%\r20%\rdone\n", "10%\n20%\ndone\n");
        same_split_anywhere(b"a\r\nb\r\n", "a\nb\n");
        // Clear-line between them: still one line break.
        same_split_anywhere(b"a\r\x1b[K\nb", "a\nb");
    }
}
