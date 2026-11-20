//! Building remote shell command lines from untrusted words.
use crate::error::{CoreError, Result};

/// POSIX single-quote form: `'` becomes `'\''`. Rejects nothing; validate with `check_word` first.
#[must_use]
pub fn quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// Accepts a non-empty word of at most `max` bytes with no NUL or control character and no leading `-`
/// (which a remote command would read as an option).
pub fn check_word(arg: &str, max: usize) -> Result<&str> {
    let bad = if arg.is_empty() {
        "is empty"
    } else if arg.len() > max {
        "is too long"
    } else if arg.chars().any(char::is_control) {
        "has a control character"
    } else if arg.starts_with('-') {
        "starts with '-'"
    } else {
        return Ok(arg);
    };
    Err(CoreError::Parse(format!("argument {bad}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_handles_single_quote_and_metachars() {
        assert_eq!(quote("a'b; $(x)"), "'a'\\''b; $(x)'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn check_word_rejects_dash_newline_nul() {
        for bad in ["", "-rf", "a\nb", "a\0b", "a\tb", "a\u{7f}b", "abcdef"] {
            assert!(check_word(bad, 5).is_err(), "{bad:?}");
        }
        assert_eq!(check_word("a-b c", 5).unwrap(), "a-b c");
        assert_eq!(check_word("abcde", 5).unwrap(), "abcde");
    }
}
