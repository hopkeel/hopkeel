//! Terminal output as plain text, for saving a session's output to a file (P96): escape sequences
//! (colours, cursor moves, titles) and control characters other than newline and tab are dropped.
//! Works on bytes and keeps its state between chunks, so a sequence split across two reads is
//! still removed. UTF-8 passes through unchanged.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Text,
    /// After ESC.
    Esc,
    /// ESC followed by intermediate bytes (`ESC ( B`): ends at the final byte.
    EscInter,
    /// `ESC [`: ends at a byte in 0x40..=0x7E.
    Csi,
    /// `ESC ]`, `ESC P`, `ESC _`, `ESC ^`, `ESC X`: ends at BEL or `ESC \`.
    Str,
    /// ESC inside a string: `\` ends it.
    StrEsc,
}

/// Streaming stripper; feed it each chunk in order.
#[derive(Debug, Default)]
pub struct PlainText {
    state: State,
}

impl PlainText {
    /// Appends the plain text of `input` to `out`.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) {
        for &b in input {
            self.state = match (self.state, b) {
                (State::Text, 0x1b) => State::Esc,
                (State::Text, b'\n' | b'\t') | (State::Text, 0x20..=0x7e | 0x80..) => {
                    out.push(b);
                    State::Text
                }
                (State::Text, _) => State::Text,
                (State::Esc, b'[') => State::Csi,
                (State::Esc, b']' | b'P' | b'_' | b'^' | b'X') => State::Str,
                (State::Esc | State::EscInter, 0x20..=0x2f) => State::EscInter,
                // An ESC inside a sequence starts a new one.
                (State::Esc | State::EscInter | State::Csi, 0x1b) => State::Esc,
                (State::Esc | State::EscInter, _) => State::Text,
                (State::Csi, 0x40..=0x7e) => State::Text,
                (State::Csi, _) => State::Csi,
                (State::Str, 0x07) => State::Text,
                (State::Str, 0x1b) => State::StrEsc,
                (State::Str, _) => State::Str,
                (State::StrEsc, b'\\') => State::Text,
                (State::StrEsc, _) => State::Str,
            };
        }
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
}
