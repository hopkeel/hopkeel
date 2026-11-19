//! `ext_exec`: the only way a built-in extension runs anything on a host (ruling 4). It runs a fixed
//! command template from `ALLOWED`, looked up by (extension, command); every argument is typed,
//! validated and quoted, and the template is filled in one pass. Nothing free-form reaches a shell.
use std::sync::Arc;
use std::time::Duration;

use hopline_core::shell::quote;
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, State};

use super::session::AppEmitter;
use crate::error::{AppError, Result};
use crate::state::{AppState, Emitter, RouteTarget};

/// Output kept per call (stdout and stderr together; past it the output is cut).
pub const OUTPUT_MAX: usize = 4 * 1024 * 1024;
pub const TIMEOUT: Duration = Duration::from_secs(20);
const PATH_MAX: usize = 4096;
const ID_MAX: usize = 128;

/// What an argument may be. Every kind is checked before it reaches a template.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Tasks 15 and 16 add the first production rows that use these"
    )
)]
pub enum ArgKind {
    /// A container name or id: `^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$`, then quoted.
    ContainerId,
    /// An absolute path of at most 4096 bytes with no control character, then quoted.
    AbsPath,
    /// Exactly one of these values, put in verbatim: they come from this table, never from the caller,
    /// so one may be several words ("up -d").
    Choice(&'static [&'static str]),
}

/// (extension id, command, argument kinds, template with `{0}`, `{1}`… placeholders).
type Row = (&'static str, &'static str, &'static [ArgKind], &'static str);

/// Every command an extension may run. A row's output that is parsed should end in `2>/dev/null`:
/// stderr arrives mixed into `stdout`.
pub static ALLOWED: &[Row] = &[
    // Host Stats: memory, mounts, load and the busiest processes in one call, between `@@` marker
    // lines. `sh -c` so a fish or csh login shell runs it too. `top` takes two samples one second
    // apart (the second block is the CPU use over that second). procps gets full command lines (-c -w 512),
    // busybox has neither flag and falls back to plain `top`. No `head`: a cut-off output would hide the second sample.
    // stderr is dropped so nothing but the markers and their data reaches the parser.
    (
        "hoststats",
        "probe",
        &[],
        "sh -c 'echo @@mem; cat /proc/meminfo; echo @@df; df -kP; echo @@load; cat /proc/loadavg; \
         echo @@ps; top -b -n 2 -d 1 -c -w 512 2>/dev/null || top -b -n 2 -d 1' 2>/dev/null",
    ),
];

/// Rows for this module's tests only (the `direct` fixture runs them).
#[cfg(test)]
static TEST_ROWS: &[Row] = &[
    ("test", "echo", &[ArgKind::AbsPath], "printf %s {0}"),
    (
        "test",
        "pair",
        &[ArgKind::ContainerId, ArgKind::Choice(&["up -d", "down"])],
        "printf '%s|' {0} {1}",
    ),
    ("test", "exit", &[ArgKind::Choice(&["3"])], "exit {0}"),
    (
        "test",
        "braces",
        &[ArgKind::ContainerId],
        "printf '%s' '{{json .}}' {0} '${HOME}' '{x}'",
    ),
];
#[cfg(not(test))]
static TEST_ROWS: &[Row] = &[];

fn container_id(a: &str) -> bool {
    let mut cs = a.chars();
    cs.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && a.len() <= ID_MAX
        && cs.all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn abs_path(a: &str) -> bool {
    a.starts_with('/') && a.len() <= PATH_MAX && !a.chars().any(char::is_control)
}

/// A `Choice` value goes into the command verbatim, so the table may hold only plain words: letters,
/// digits and ` _./=-`, single spaces between words, and no leading `-` ("sudo -n docker" is fine).
fn choice_ok(v: &str) -> bool {
    !v.is_empty()
        && !v.starts_with('-')
        && v.split(' ').all(|w| !w.is_empty())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || " _./=-".contains(c))
}

fn word(kind: ArgKind, a: &str) -> Result<String> {
    let ok = match kind {
        ArgKind::ContainerId if container_id(a) => return Ok(quote(a)),
        ArgKind::AbsPath if abs_path(a) => return Ok(quote(a)),
        ArgKind::Choice(list) if list.contains(&a) => return Ok(a.to_owned()),
        ArgKind::ContainerId => "a container name or id",
        ArgKind::AbsPath => "an absolute path",
        ArgKind::Choice(_) => "one of the listed choices",
    };
    Err(AppError::invalid(format!("an argument is not {ok}")))
}

/// The command line for `(ext, command)` with `args`, or `invalid` for an unknown pair, the wrong
/// number of arguments or any argument that fails its kind.
fn build(ext: &str, command: &str, args: &[String]) -> Result<String> {
    let (_, _, kinds, template) = ALLOWED
        .iter()
        .chain(TEST_ROWS)
        .find(|r| r.0 == ext && r.1 == command)
        .ok_or_else(|| AppError::invalid("unknown extension command"))?;
    if kinds.len() != args.len() {
        return Err(AppError::invalid(format!(
            "{ext}.{command} takes {} arguments",
            kinds.len()
        )));
    }
    debug_assert!(
        kinds.iter().all(|k| match k {
            ArgKind::Choice(l) => l.iter().all(|v| choice_ok(v)),
            _ => true,
        }),
        "{ext}.{command} has a Choice value that is not plain words"
    );
    let words = kinds
        .iter()
        .zip(args)
        .map(|(&k, a)| word(k, a))
        .collect::<Result<Vec<_>>>()?;
    // One pass over the template: an argument holding "{1}" is copied, never re-expanded. Only
    // `{digits}` is a placeholder; any other brace ("{{json .}}", "${HOME}") is template text.
    let mut out = String::new();
    let mut rest = *template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let digits = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        match after[..digits].parse::<usize>() {
            Ok(n) if after[digits..].starts_with('}') => {
                out.push_str(
                    words.get(n).ok_or_else(|| {
                        AppError::new("Internal", "bad extension command template")
                    })?,
                );
                rest = &after[digits + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// How an extension command ended. `stdout` is lossy UTF-8 of stdout and stderr together, at most
/// 4 MiB (untrusted remote text); `exit` is `None` when it was killed or its output cut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ExecOutput {
    pub stdout: String,
    pub exit: Option<u32>,
    pub truncated: bool,
    /// "the accepted host key was not saved: …" when dialling the host gave one.
    pub warning: Option<String>,
}

impl AppState {
    /// Runs the allowlisted `(ext, command)` with `args` over `route`; arguments are checked
    /// before anything is dialled.
    pub async fn ext_exec(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        route: RouteTarget,
        ext: String,
        command: String,
        args: Vec<String>,
    ) -> Result<ExecOutput> {
        let cmd = build(&ext, &command, &args)?;
        let routed = self.route(emitter, route).await?;
        let o = routed.conn.exec_run(&cmd, OUTPUT_MAX, TIMEOUT).await?;
        Ok(ExecOutput {
            stdout: String::from_utf8_lossy(&o.output).into_owned(),
            exit: o.exit,
            truncated: o.truncated,
            warning: routed.warning,
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn ext_exec(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    route: RouteTarget,
    ext: String,
    command: String,
    args: Vec<String>,
) -> Result<ExecOutput> {
    state
        .inner()
        .ext_exec(Arc::new(AppEmitter(app)), route, ext, command, args)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::session::tests::{direct_host, live, AutoAnswer};
    use crate::state::test_support::*;

    fn kind(r: Result<String>) -> String {
        r.unwrap_err().kind
    }

    /// Review Focus 5: shell metacharacters never become shell syntax.
    #[test]
    fn ext_exec_rejects_injection() {
        for bad in [
            "x; rm -rf ~",
            "$(id)",
            "-v",
            "a\nb",
            "",
            "a b",
            "`id`",
            "x'y",
        ] {
            assert_eq!(
                kind(build("test", "pair", &[bad.into(), "down".into()])),
                "InvalidInput",
                "{bad:?}"
            );
        }
        assert_eq!(
            kind(build("test", "pair", &["a".repeat(129), "down".into()])),
            "InvalidInput"
        );
        // The longest legal id, and the characters one may hold.
        let id = format!("A{}", "z".repeat(127));
        assert!(build("test", "pair", &[id, "down".into()]).is_ok());
        assert_eq!(
            build("test", "pair", &["web_1.app-2".into(), "down".into()]).unwrap(),
            "printf '%s|' 'web_1.app-2' down"
        );
        // An AbsPath with a quote and metacharacters stays one literal word.
        assert_eq!(
            build("test", "echo", &["/srv/it's; $(id)\\".into()]).unwrap(),
            "printf %s '/srv/it'\\''s; $(id)\\'"
        );
        for bad in ["relative", "", "/a\nb", "/a\0b", "/a\tb"] {
            assert_eq!(
                kind(build("test", "echo", &[bad.into()])),
                "InvalidInput",
                "{bad:?}"
            );
        }
        assert_eq!(
            kind(build("test", "echo", &[format!("/{}", "a".repeat(4096))])),
            "InvalidInput"
        );
        assert!(build("test", "echo", &[format!("/{}", "a".repeat(4095))]).is_ok());
    }

    #[test]
    fn choice_is_an_exact_match_and_goes_in_verbatim() {
        assert_eq!(
            build("test", "pair", &["web".into(), "up -d".into()]).unwrap(),
            "printf '%s|' 'web' up -d"
        );
        for bad in ["up", "up -d; id", "DOWN", " down"] {
            assert_eq!(
                kind(build("test", "pair", &["web".into(), bad.into()])),
                "InvalidInput",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn placeholders_in_arguments_are_not_expanded() {
        assert_eq!(
            build("test", "echo", &["/{0}{1}".into()]).unwrap(),
            "printf %s '/{0}{1}'"
        );
    }

    #[test]
    fn unknown_ext_command_is_invalid() {
        assert_eq!(kind(build("test", "nope", &[])), "InvalidInput");
        assert_eq!(kind(build("nope", "echo", &["/a".into()])), "InvalidInput");
        // The right pair with the wrong number of arguments.
        assert_eq!(kind(build("test", "echo", &[])), "InvalidInput");
        assert_eq!(
            kind(build("test", "echo", &["/a".into(), "/b".into()])),
            "InvalidInput"
        );
    }

    #[test]
    fn other_braces_are_template_text() {
        assert_eq!(
            build("test", "braces", &["web".into()]).unwrap(),
            "printf '%s' '{{json .}}' 'web' '${HOME}' '{x}'"
        );
    }

    /// Every row uses each of its arguments and builds with a legal value for each kind.
    #[test]
    fn production_rows_are_well_formed() {
        for (ext, cmd, kinds, template) in ALLOWED.iter().chain(TEST_ROWS) {
            let used = placeholders(template);
            assert_eq!(used, (0..kinds.len()).collect::<Vec<_>>(), "{ext}.{cmd}");
            let args: Vec<String> = kinds
                .iter()
                .map(|k| match k {
                    ArgKind::ContainerId => "a".into(),
                    ArgKind::AbsPath => "/a".into(),
                    ArgKind::Choice(l) => l[0].into(),
                })
                .collect();
            assert!(build(ext, cmd, &args).is_ok(), "{ext}.{cmd}");
            for k in *kinds {
                if let ArgKind::Choice(l) = k {
                    assert!(l.iter().all(|v| choice_ok(v)), "{ext}.{cmd}: {l:?}");
                }
            }
        }
    }

    /// Review Focus 5: a table row whose Choice holds shell syntax fails the check.
    #[test]
    fn bad_choice_values_fail_the_check() {
        for bad in [
            "ps; id", "$(id)", "-v", " docker", "docker ", "a  b", "a\nb", "a|b", "", "`id`",
        ] {
            assert!(!choice_ok(bad), "{bad:?}");
        }
        for ok in [
            "up -d",
            "sudo -n docker",
            "docker",
            "/usr/bin/docker",
            "a=b",
            "3",
        ] {
            assert!(choice_ok(ok), "{ok:?}");
        }
    }

    fn placeholders(t: &str) -> Vec<usize> {
        let mut out: Vec<usize> = t
            .split('{')
            .skip(1)
            .filter_map(|s| s.split_once('}')?.0.parse().ok())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Live: the built string runs on the `direct` fixture; a quote-laden path comes back literally,
    /// and a non-zero exit is a result, not an error.
    #[tokio::test]
    async fn ext_exec_runs_on_direct() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let host = direct_host(&s).await;
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let path = "/tmp/it's a $(id) `x` {1}";
        let o = s
            .ext_exec(
                auto.clone(),
                RouteTarget::Host(host.clone()),
                "test".into(),
                "echo".into(),
                vec![path.into()],
            )
            .await
            .unwrap();
        assert_eq!(
            (o.stdout.as_str(), o.exit, o.truncated),
            (path, Some(0), false)
        );
        let o = s
            .ext_exec(
                auto.clone(),
                RouteTarget::Host(host.clone()),
                "test".into(),
                "exit".into(),
                vec!["3".into()],
            )
            .await
            .unwrap();
        assert_eq!(o.exit, Some(3));
        let e = s
            .ext_exec(
                auto,
                RouteTarget::Host(host),
                "test".into(),
                "pair".into(),
                vec!["$(id)".into(), "down".into()],
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
    }

    /// Live: the Host Stats probe runs on the alpine (busybox) fixture, prints every marker and the
    /// busybox `top` table, and its stdout is not polluted by stderr.
    #[tokio::test]
    async fn hoststats_probe_runs_on_alpine_fixture() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let host = direct_host(&s).await;
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let o = s
            .ext_exec(
                auto,
                RouteTarget::Host(host),
                "hoststats".into(),
                "probe".into(),
                vec![],
            )
            .await
            .unwrap();
        assert_eq!((o.exit, o.truncated), (Some(0), false), "{}", o.stdout);
        let marks: Vec<&str> = o.stdout.lines().filter(|l| l.starts_with("@@")).collect();
        assert_eq!(marks, ["@@mem", "@@df", "@@load", "@@ps"]);
        for want in ["MemTotal:", "Mounted on", "COMMAND"] {
            assert!(o.stdout.contains(want), "{want}: {}", o.stdout);
        }
        // Two `top` samples, and stderr stays out: the first line is a marker, no tool error lines.
        assert_eq!(o.stdout.matches("%CPU").count(), 2, "{}", o.stdout);
        assert_eq!(o.stdout.lines().next(), Some("@@mem"));
        assert!(!o
            .stdout
            .lines()
            .any(|l| l.starts_with("ps:") || l.starts_with("top:")));
    }
}
