//! The connection log of one connect attempt: bounded, sanitised lines, never secret.
//!
//! Callers write only names, addresses, algorithms, fingerprints and results here: never a
//! password, passphrase, key material or keyboard-interactive answer.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use super::os_detect::clean;

/// Lines kept per attempt; the last one says the log was capped.
pub const MAX_LINES: usize = 500;
/// Characters per line, after sanitising.
pub const MAX_CHARS: usize = 300;
/// Server-sent text (keyboard-interactive prompts) is cut to this before it is quoted.
pub const MAX_QUOTE: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Milliseconds since the attempt started (saturates).
    pub at_ms: u32,
    /// The hop it is about, first hop 0; `None` for the whole attempt.
    pub hop: Option<usize>,
    pub level: LogLevel,
    pub text: String,
}

struct Inner {
    start: Instant,
    count: AtomicUsize,
    sink: Box<dyn Fn(LogLine) + Send + Sync>,
}

/// A cheap handle to one attempt's log. The sink is called inline and must not block.
#[derive(Clone, Default)]
pub struct ConnLog {
    inner: Option<Arc<Inner>>,
    hop: Option<usize>,
}

impl ConnLog {
    pub fn new(sink: impl Fn(LogLine) + Send + Sync + 'static) -> Self {
        Self {
            inner: Some(Arc::new(Inner {
                start: Instant::now(),
                count: AtomicUsize::new(0),
                sink: Box::new(sink),
            })),
            hop: None,
        }
    }

    /// A log that drops everything.
    pub fn off() -> Self {
        Self::default()
    }

    /// The same log, with lines tagged for hop `hop`.
    #[must_use]
    pub fn for_hop(&self, hop: usize) -> Self {
        Self {
            inner: self.inner.clone(),
            hop: Some(hop),
        }
    }

    pub fn info(&self, text: impl AsRef<str>) {
        self.push(LogLevel::Info, text.as_ref());
    }
    pub fn warn(&self, text: impl AsRef<str>) {
        self.push(LogLevel::Warn, text.as_ref());
    }
    pub fn error(&self, text: impl AsRef<str>) {
        self.push(LogLevel::Error, text.as_ref());
    }

    fn push(&self, level: LogLevel, text: &str) {
        let Some(i) = &self.inner else { return };
        let n = i.count.fetch_add(1, Ordering::Relaxed);
        if n >= MAX_LINES {
            return;
        }
        let (level, text) = if n == MAX_LINES - 1 {
            (
                LogLevel::Warn,
                format!("log capped at {MAX_LINES} lines; later steps are not shown"),
            )
        } else {
            (level, clean(text, MAX_CHARS))
        };
        (i.sink)(LogLine {
            at_ms: u32::try_from(i.start.elapsed().as_millis()).unwrap_or(u32::MAX),
            hop: self.hop,
            level,
            text,
        });
    }
}

/// Server-sent text, safe to quote in a line: no control or hidden characters, capped.
pub fn quote(server_text: &str) -> String {
    format!("\"{}\"", clean(server_text, MAX_QUOTE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn capture() -> (ConnLog, Arc<Mutex<Vec<LogLine>>>) {
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        (ConnLog::new(move |l| g.lock().unwrap().push(l)), got)
    }

    #[test]
    fn caps_line_count_with_a_final_notice() {
        let (log, got) = capture();
        for i in 0..MAX_LINES + 100 {
            log.info(format!("line {i}"));
        }
        let got = got.lock().unwrap();
        assert_eq!(got.len(), MAX_LINES);
        assert_eq!(got[MAX_LINES - 2].text, format!("line {}", MAX_LINES - 2));
        let last = &got[MAX_LINES - 1];
        assert_eq!(last.level, LogLevel::Warn);
        assert!(last.text.contains("capped at 500"), "{}", last.text);
    }

    #[test]
    fn hop_handles_share_the_cap() {
        let (log, got) = capture();
        let a = log.for_hop(0);
        let b = log.for_hop(1);
        for _ in 0..MAX_LINES {
            a.info("a");
            b.info("b");
        }
        assert_eq!(got.lock().unwrap().len(), MAX_LINES);
        assert_eq!(got.lock().unwrap()[1].hop, Some(1));
    }

    #[test]
    fn lines_are_sanitised_and_capped() {
        let (log, got) = capture();
        log.warn(format!(
            "a\x1b[31mb\u{202E}c\u{200B}\r\n{}",
            "x".repeat(1000)
        ));
        let got = got.lock().unwrap();
        let t = &got[0].text;
        assert_eq!(t.chars().count(), MAX_CHARS);
        assert!(t.starts_with("a[31mbc"), "{t:?}");
        assert!(!t.chars().any(char::is_control));
        assert_eq!(got[0].level, LogLevel::Warn);
        assert_eq!(got[0].hop, None);
    }

    #[test]
    fn quote_caps_server_text() {
        let q = quote(&format!("Pass\x07word: {}", "y".repeat(200)));
        assert_eq!(q.chars().count(), MAX_QUOTE + 2);
        assert!(q.starts_with("\"Password: "), "{q}");
    }

    /// Smoke test: a log with no sink (and its hop handles) accepts lines without panicking.
    #[test]
    fn off_accepts_lines_without_a_sink() {
        ConnLog::off().for_hop(3).error("nothing");
    }
}
