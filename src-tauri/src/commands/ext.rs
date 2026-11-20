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
use crate::state::{AppState, Emitter, RouteTarget, Shell};

/// Output kept per call (stdout and stderr together; past it the output is cut).
pub const OUTPUT_MAX: usize = 4 * 1024 * 1024;
/// Per-row time limits (ruling P54): reads answer fast; a compose pull or a prune may not.
const READ: Duration = Duration::from_secs(20);
const LONG: Duration = Duration::from_secs(10 * 60);
const PATH_MAX: usize = 4096;
const ID_MAX: usize = 128;

/// What an argument may be. Every kind is checked before it reaches a template.
#[derive(Debug, Clone, Copy)]
pub enum ArgKind {
    /// A container name or id: `^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$`, then quoted.
    ContainerId,
    /// An absolute path of at most 4096 bytes with no control character, then quoted.
    AbsPath,
    /// An image id or `repository:tag` reference (P117): starts with a letter or digit (never `-`),
    /// then only `[A-Za-z0-9_.:/@-]`, at most 255 bytes; then quoted.
    ImageRef,
    /// Exactly one of these values, put in verbatim: they come from this table, never from the caller,
    /// so one may be several words ("up -d").
    Choice(&'static [&'static str]),
}

/// (extension id, command, argument kinds, template with `{0}`, `{1}`… placeholders, time limit).
type Row = (
    &'static str,
    &'static str,
    &'static [ArgKind],
    &'static str,
    Duration,
);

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
        READ,
    ),
    // Docker (ruling 6): `{0}` is the Docker command option. A plain `ps`: exit 127, or "command
    // not found" (sudo exits 1), means no Docker. stderr is kept for that cause; the parser skips
    // lines that are not JSON.
    (
        "docker",
        "ps",
        DOCKER,
        "{0} ps --all --format '{{json .}}'",
        READ,
    ),
    (
        "docker",
        "stats",
        DOCKER,
        "{0} stats --no-stream --format '{{json .}}' 2>/dev/null",
        READ,
    ),
    // The engine version (a JSON string line), then one JSON line per kind of disk use.
    (
        "docker",
        "system_df",
        DOCKER,
        "{0} version --format '{{json .Server.Version}}' 2>/dev/null; \
         {0} system df --format '{{json .}}' 2>/dev/null",
        READ,
    ),
    // The clean-up preview: every image, container, volume and build cache entry with its use.
    (
        "docker",
        "df_verbose",
        DOCKER,
        "{0} system df -v --format '{{json .}}' 2>/dev/null",
        READ,
    ),
    // Images (ruling P104): one JSON line each, with its digest (a container started by
    // `repo@digest` names it so). Short ids: the `sha256:` of `--no-trunc` would fail ImageRef.
    (
        "docker",
        "images",
        DOCKER,
        "{0} image ls --digests --format '{{json .}}' 2>/dev/null",
        READ,
    ),
    // A tag by its `repository:tag` (P117: only that tag goes while others remain), a dangling image
    // by id. No `-f`: the daemon refuses an image a container still uses. `ext_exec` runs it only
    // for an id or tag that `images` lists now (`image_listed`).
    (
        "docker",
        "image_rm",
        &[ArgKind::Choice(DOCKER_CMDS), ArgKind::ImageRef],
        "{0} image rm {1}",
        LONG,
    ),
    // Projected in Rust before it leaves (ruling P55): see `project_inspect`.
    (
        "docker",
        "inspect",
        DOCKER_ID,
        "{0} inspect {1} 2>/dev/null",
        READ,
    ),
    // Logs and actions keep stderr: the container's own stderr is log text, an action's is its error.
    ("docker", "logs", DOCKER_ID, "{0} logs --tail 500 {1}", READ),
    (
        "docker",
        "container_action",
        &[
            ArgKind::Choice(DOCKER_CMDS),
            ArgKind::Choice(&["start", "stop", "restart", "pause", "unpause", "rm"]),
            ArgKind::ContainerId,
        ],
        "{0} {1} {2}",
        LONG,
    ),
    // The project's labelled compose files, one line per container, comma-separated: `compose_action`
    // runs only with a `-f` file listed here (`compose_file_listed`), so it never reads a foreign file.
    (
        "docker",
        "compose_files",
        DOCKER_ID,
        "{0} ps -a --filter label=com.docker.compose.project={1} \
         --format '{{.Label \"com.docker.compose.project.config_files\"}}' 2>/dev/null",
        READ,
    ),
    // `-p` with the project's label name, so a project started with `-p` is not taken for a new one.
    (
        "docker",
        "compose_action",
        &[
            ArgKind::Choice(DOCKER_CMDS),
            ArgKind::ContainerId,
            ArgKind::AbsPath,
            ArgKind::Choice(&["up -d", "restart", "pull", "down"]),
        ],
        "{0} compose -p {1} -f {2} {3}",
        LONG,
    ),
    // Each prune removes exactly what the `df_verbose` preview lists as unused: images with no
    // container, stopped containers, unused volumes (named too), unused build cache. There is no
    // `system prune` (ruling P40): System clean up runs the container, image and builder rows.
    (
        "docker",
        "prune",
        &[
            ArgKind::Choice(DOCKER_CMDS),
            ArgKind::Choice(&[
                "image prune -a -f",
                "container prune -f",
                "builder prune -a -f",
                "volume prune -a -f",
            ]),
        ],
        "{0} {1}",
        LONG,
    ),
];

/// The Docker command option's values (ruling 6).
const DOCKER_CMDS: &[&str] = &["docker", "sudo -n docker", "podman"];
const DOCKER: &[ArgKind] = &[ArgKind::Choice(DOCKER_CMDS)];
const DOCKER_ID: &[ArgKind] = &[ArgKind::Choice(DOCKER_CMDS), ArgKind::ContainerId];

/// Rows for this module's tests only (the `direct` fixture runs them).
#[cfg(test)]
static TEST_ROWS: &[Row] = &[
    ("test", "echo", &[ArgKind::AbsPath], "printf %s {0}", READ),
    (
        "test",
        "pair",
        &[ArgKind::ContainerId, ArgKind::Choice(&["up -d", "down"])],
        "printf '%s|' {0} {1}",
        READ,
    ),
    ("test", "exit", &[ArgKind::Choice(&["3"])], "exit {0}", READ),
    (
        "test",
        "braces",
        &[ArgKind::ContainerId],
        "printf '%s' '{{json .}}' {0} '${HOME}' '{x}'",
        READ,
    ),
    // The fixture's fake docker logs each mutating call here.
    ("test", "docker_calls", &[], "cat /tmp/docker-calls", READ),
];
#[cfg(not(test))]
static TEST_ROWS: &[Row] = &[];

fn container_id(a: &str) -> bool {
    let mut cs = a.chars();
    cs.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && a.len() <= ID_MAX
        && cs.all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn image_ref(a: &str) -> bool {
    a.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && a.len() <= 255
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.:/@-".contains(c))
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

/// TB-06: `a` fits its kind, or `invalid`.
fn check(kind: ArgKind, a: &str) -> Result<()> {
    let need = match kind {
        ArgKind::ContainerId if container_id(a) => return Ok(()),
        ArgKind::AbsPath if abs_path(a) => return Ok(()),
        ArgKind::ImageRef if image_ref(a) => return Ok(()),
        ArgKind::Choice(list) if list.contains(&a) => return Ok(()),
        ArgKind::ContainerId => "a container name or id",
        ArgKind::AbsPath => "an absolute path",
        ArgKind::ImageRef => "an image id or reference",
        ArgKind::Choice(_) => "one of the listed choices",
    };
    Err(AppError::invalid(format!("an argument is not {need}")))
}

/// A checked argument as shell text: a Choice verbatim, anything else quoted.
fn word(kind: ArgKind, a: &str) -> Result<String> {
    check(kind, a)?;
    Ok(match kind {
        ArgKind::Choice(_) => a.to_owned(),
        _ => quote(a),
    })
}

/// The command line for `(ext, command)` with `args`, or `invalid` for an unknown pair, the wrong
/// number of arguments or any argument that fails its kind.
fn row(ext: &str, command: &str) -> Result<&'static Row> {
    ALLOWED
        .iter()
        .chain(TEST_ROWS)
        .find(|r| r.0 == ext && r.1 == command)
        .ok_or_else(|| AppError::invalid("unknown extension command"))
}

/// The allow-listed row for `(ext, command)` once `args` has the right count (every argument is
/// still to be checked by its kind).
fn checked_row(ext: &str, command: &str, args: &[String]) -> Result<&'static Row> {
    let r = row(ext, command)?;
    let kinds = r.2;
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
    Ok(r)
}

fn build(ext: &str, command: &str, args: &[String]) -> Result<String> {
    let (_, _, kinds, template, _) = checked_row(ext, command, args)?;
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

/// One program run of a local row (Task L): a marker line printed before it ("" for none), its argv
/// words, and whether its stderr is kept (the steps whose remote form has no `2>/dev/null`).
type Step = (&'static str, &'static [&'static str], bool);

/// The local runner's form of every `ALLOWED` row: the same commands as argv, run one step after
/// another on this computer with no shell (ruling 4 holds: nothing is ever parsed). A word `{n}` is
/// argument n, checked by the row's kinds: a Choice splits on its spaces ("sudo -n docker"), a
/// ContainerId or AbsPath stays one word, unquoted, since no shell reads it. Only Unix runs these.
pub static LOCAL: &[(&str, &str, &[Step])] = &[
    // The same probe as remote, its `sh -c` script as steps; busybox `top` (no -c/-w) is not tried:
    // desktops ship procps, and without it the Processes card is just empty.
    (
        "hoststats",
        "probe",
        &[
            ("@@mem", &["cat", "/proc/meminfo"], false),
            ("@@df", &["df", "-kP"], false),
            ("@@load", &["cat", "/proc/loadavg"], false),
            (
                "@@ps",
                &["top", "-b", "-n", "2", "-d", "1", "-c", "-w", "512"],
                false,
            ),
        ],
    ),
    (
        "docker",
        "ps",
        &[("", &["{0}", "ps", "--all", "--format", "{{json .}}"], true)],
    ),
    (
        "docker",
        "stats",
        &[(
            "",
            &["{0}", "stats", "--no-stream", "--format", "{{json .}}"],
            false,
        )],
    ),
    (
        "docker",
        "system_df",
        &[
            (
                "",
                &["{0}", "version", "--format", "{{json .Server.Version}}"],
                false,
            ),
            (
                "",
                &["{0}", "system", "df", "--format", "{{json .}}"],
                false,
            ),
        ],
    ),
    (
        "docker",
        "df_verbose",
        &[(
            "",
            &["{0}", "system", "df", "-v", "--format", "{{json .}}"],
            false,
        )],
    ),
    (
        "docker",
        "images",
        &[(
            "",
            &["{0}", "image", "ls", "--digests", "--format", "{{json .}}"],
            false,
        )],
    ),
    (
        "docker",
        "image_rm",
        &[("", &["{0}", "image", "rm", "{1}"], true)],
    ),
    (
        "docker",
        "inspect",
        &[("", &["{0}", "inspect", "{1}"], false)],
    ),
    (
        "docker",
        "compose_files",
        &[(
            "",
            &[
                "{0}",
                "ps",
                "-a",
                "--filter",
                "label=com.docker.compose.project={1}",
                "--format",
                "{{.Label \"com.docker.compose.project.config_files\"}}",
            ],
            false,
        )],
    ),
    (
        "docker",
        "logs",
        &[("", &["{0}", "logs", "--tail", "500", "{1}"], true)],
    ),
    (
        "docker",
        "container_action",
        &[("", &["{0}", "{1}", "{2}"], true)],
    ),
    (
        "docker",
        "compose_action",
        &[(
            "",
            &["{0}", "compose", "-p", "{1}", "-f", "{2}", "{3}"],
            true,
        )],
    ),
    ("docker", "prune", &[("", &["{0}", "{1}"], true)]),
];

/// Every program the local runner may start (P103: never sudo on this computer).
pub const LOCAL_PROGRAMS: [&str; 5] = ["cat", "df", "top", "docker", "podman"];

/// The steps for `(ext, command)` with `args`, each a marker, its argv and whether stderr is kept;
/// `invalid` for anything `build` refuses, or for a row with no local form.
fn local_steps(
    ext: &str,
    command: &str,
    args: &[String],
) -> Result<Vec<(&'static str, Vec<String>, bool)>> {
    let (_, _, kinds, _, _) = checked_row(ext, command, args)?;
    let words = kinds
        .iter()
        .zip(args)
        .map(|(&k, a)| {
            check(k, a)?;
            Ok(match k {
                ArgKind::Choice(_) => a.split(' ').map(str::to_owned).collect(),
                _ => vec![a.clone()],
            })
        })
        .collect::<Result<Vec<Vec<String>>>>()?;
    let (_, _, steps) = LOCAL
        .iter()
        .find(|r| r.0 == ext && r.1 == command)
        .ok_or_else(|| AppError::invalid("not available on this computer"))?;
    steps
        .iter()
        .map(|&(mark, argv, keep)| {
            let bad = || AppError::new("Internal", "bad local extension command");
            let mut out = Vec::new();
            for w in argv {
                // `{n}` alone is argument n's words; `text{n}` (a filter) joins one-word argument n to its text.
                let at = w.rfind('{').filter(|_| w.ends_with('}'));
                let n = at.and_then(|i| w[i + 1..w.len() - 1].parse::<usize>().ok());
                match (at, n) {
                    (Some(0), Some(n)) => out.extend(words.get(n).cloned().ok_or_else(bad)?),
                    (Some(i), Some(n)) => match words.get(n).map(Vec::as_slice) {
                        Some([one]) => out.push(format!("{}{one}", &w[..i])),
                        _ => return Err(bad()),
                    },
                    _ => out.push((*w).to_owned()),
                }
            }
            if !out
                .first()
                .is_some_and(|p| LOCAL_PROGRAMS.contains(&p.as_str()))
            {
                return Err(AppError::invalid(
                    "Hopline never runs sudo on this computer",
                ));
            }
            Ok((mark, out, keep))
        })
        .collect()
}

/// Runs `(ext, command)` on this computer: each step in turn within the row's time limit, outputs
/// joined (at most `OUTPUT_MAX`), the exit that of the last step, as a `;`-joined script gives.
#[cfg(unix)]
async fn run_local(
    ext: &str,
    command: &str,
    args: &[String],
) -> Result<hopline_core::ssh::ExecOutput> {
    let steps = local_steps(ext, command, args)?;
    // The probe reads /proc: elsewhere (macOS) nothing is started; the card says it is not available.
    if !cfg!(target_os = "linux") && (ext, command) == ("hoststats", "probe") {
        return Ok(hopline_core::ssh::ExecOutput {
            output: Vec::new(),
            exit: Some(0),
            signal: None,
            truncated: false,
        });
    }
    let deadline = tokio::time::Instant::now() + row(ext, command)?.4;
    let mut all = hopline_core::ssh::ExecOutput {
        output: Vec::new(),
        exit: Some(0),
        signal: None,
        truncated: false,
    };
    for (mark, argv, keep) in steps {
        if !mark.is_empty() {
            all.output.extend_from_slice(mark.as_bytes());
            all.output.push(b'\n');
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let cap = OUTPUT_MAX.saturating_sub(all.output.len());
        let o = hopline_core::local_exec::run(&argv, keep, cap, left).await?;
        all.output.extend(o.output);
        (all.exit, all.signal, all.truncated) = (o.exit, o.signal, o.truncated);
        if all.truncated {
            break;
        }
    }
    Ok(all)
}

/// Windows has no local runner yet; the cards say so before they ask. Arguments are still checked.
#[cfg(not(unix))]
async fn run_local(
    ext: &str,
    command: &str,
    args: &[String],
) -> Result<hopline_core::ssh::ExecOutput> {
    local_steps(ext, command, args)?;
    Err(AppError::new(
        "Unsupported",
        "Not available on this computer yet",
    ))
}

/// What a masked value shows; the UI's `MASK` is the same string.
pub const MASK: &str = "••••••••";

/// A flag whose value is likely a credential: `--password`, `-secret`, `--api-key`, `--token`.
fn secret_flag(w: &str) -> bool {
    let l = w.to_ascii_lowercase();
    w.starts_with('-')
        && !w.contains('=')
        && ["pass", "secret", "token", "key"]
            .iter()
            .any(|k| l.contains(k))
}

/// Rulings P50/P51: every `=`-assignment value and the word after a secret-named flag become
/// `MASK`. The cases are shared with the UI's `maskArgs` (`ui/src/extensions/mask-cases.json`).
/// A word holding whitespace (a shell-form `sh -c "app --password x"`) is masked token by token,
/// keeping its spacing.
pub fn mask_args<S: AsRef<str>>(words: &[S]) -> Vec<String> {
    let mut hide = false;
    words
        .iter()
        .map(|w| {
            let mut out = String::new();
            for t in w.as_ref().split_inclusive(char::is_whitespace) {
                let core = t.trim_end();
                let tail = &t[core.len()..];
                if core.is_empty() {
                    out.push_str(t);
                    continue;
                }
                match core.split_once('=') {
                    _ if hide => out.push_str(MASK),
                    Some((k, _)) => {
                        out.push_str(k);
                        out.push('=');
                        out.push_str(MASK);
                    }
                    None => out.push_str(core),
                }
                out.push_str(tail);
                hide = secret_flag(core);
            }
            out
        })
        .collect()
}

/// `docker inspect`'s first object cut to the P41 allow-list with P50 masking (ruling P55), as
/// a one-element JSON array; env values, `Args`, `CreateCommand` and health-check output never
/// leave the backend. Output that is not an inspect result (cut off, an error) gives "".
fn project_inspect(out: &str) -> String {
    use serde_json::{json, Map, Value};
    let Ok(Value::Array(all)) = serde_json::from_str::<Value>(out) else {
        return String::new();
    };
    let Some(v) = all.first().filter(|v| v.is_object()) else {
        return String::new();
    };
    let pick = |o: &Value, keys: &[&str]| -> Value {
        Value::Object(
            keys.iter()
                .filter_map(|k| o.get(*k).map(|x| ((*k).to_owned(), x.clone())))
                .collect(),
        )
    };
    let words = |x: &Value| -> Value {
        match x {
            Value::Array(a) => {
                let w: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                json!(mask_args(&w))
            }
            Value::String(s) => {
                json!(mask_args(&s.split_whitespace().collect::<Vec<_>>()).join(" "))
            }
            _ => Value::Null,
        }
    };
    let null = Value::Null;
    let cfg = v.get("Config").unwrap_or(&null);
    let state = v.get("State").unwrap_or(&null);
    let ns = v.get("NetworkSettings").unwrap_or(&null);
    let mut config = pick(cfg, &["Image", "WorkingDir"]);
    if let Value::Object(c) = &mut config {
        for k in ["Cmd", "Entrypoint"] {
            c.insert(k.into(), words(cfg.get(k).unwrap_or(&null)));
        }
        let names = |x: Option<&Value>| -> Vec<String> {
            x.and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|e| format!("{}={MASK}", e.split_once('=').map_or(e, |p| p.0)))
                .collect()
        };
        c.insert("Env".into(), json!(names(cfg.get("Env"))));
        let labels: Map<String, Value> = cfg
            .get("Labels")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(k, _)| (k.clone(), json!(MASK)))
            .collect();
        c.insert("Labels".into(), Value::Object(labels));
    }
    let mut st = pick(
        state,
        &[
            "Status",
            "Running",
            "Paused",
            "Restarting",
            "ExitCode",
            "StartedAt",
            "FinishedAt",
        ],
    );
    if let (Value::Object(s), Some(h)) = (&mut st, state.get("Health")) {
        // Not Health.Log: health-check output may print secrets.
        s.insert("Health".into(), pick(h, &["Status", "FailingStreak"]));
    }
    let mounts: Vec<Value> = v
        .get("Mounts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|m| pick(m, &["Name", "Source", "Destination", "Mode", "RW"]))
        .collect();
    let nets: Map<String, Value> = ns
        .get("Networks")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(n, x)| (n.clone(), pick(x, &["IPAddress"])))
        .collect();
    let mut shown = pick(v, &["Id", "Name", "Created", "Image", "RestartCount"]);
    if let Value::Object(o) = &mut shown {
        o.insert("State".into(), st);
        o.insert("Config".into(), config);
        let rp = v.pointer("/HostConfig/RestartPolicy").unwrap_or(&null);
        o.insert(
            "HostConfig".into(),
            json!({ "RestartPolicy": pick(rp, &["Name", "MaximumRetryCount"]) }),
        );
        o.insert("Mounts".into(), Value::Array(mounts));
        o.insert(
            "NetworkSettings".into(),
            json!({ "Ports": ns.get("Ports").cloned().unwrap_or(Value::Null), "Networks": nets }),
        );
    }
    json!([shown]).to_string()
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
        build(&ext, &command, &args)?;
        if (ext.as_str(), command.as_str()) == ("docker", "compose_action") {
            // The `-f` file must be one the project's own containers name (checked args: 4 of them).
            let (o, _) = self
                .run_row(
                    emitter.clone(),
                    route.clone(),
                    "docker",
                    "compose_files",
                    &args[..2],
                )
                .await?;
            compose_check(&o, &args[2])?;
        }
        if (ext.as_str(), command.as_str()) == ("docker", "image_rm") {
            // Only an image the list shows now (TB-05): never a name or a ref the page made up.
            let (o, _) = self
                .run_row(
                    emitter.clone(),
                    route.clone(),
                    "docker",
                    "images",
                    &args[..1],
                )
                .await?;
            if !image_listed(&String::from_utf8_lossy(&o.output), &args[1]) {
                return Err(AppError::invalid("that image is not in the current list"));
            }
        }
        let (o, warning) = self.run_row(emitter, route, &ext, &command, &args).await?;
        Ok(shown(&ext, &command, o, warning))
    }

    /// Runs one row: a local tab's session runs its local form here; only an SSH session or a host is
    /// dialled. Arguments are checked first either way.
    async fn run_row(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        route: RouteTarget,
        ext: &str,
        command: &str,
        args: &[String],
    ) -> Result<(hopline_core::ssh::ExecOutput, Option<String>)> {
        let cmd = build(ext, command, args)?;
        if let RouteTarget::Session(id) = &route {
            if matches!(self.session_shell(id)?, Shell::Local(_)) {
                return Ok((run_local(ext, command, args).await?, None));
            }
        }
        let limit = row(ext, command)?.4;
        let routed = self.route(emitter, route).await?;
        let o = routed.conn.exec_run(&cmd, OUTPUT_MAX, limit).await?;
        Ok((o, routed.warning))
    }
}

/// `compose_files` must have run cleanly and list `path`. A failed read (sudo wants a password, the
/// daemon refuses) says so rather than calling the file foreign; either way nothing runs.
fn compose_check(o: &hopline_core::ssh::ExecOutput, path: &str) -> Result<()> {
    if o.exit != Some(0) {
        let how = o
            .exit
            .map_or("it was stopped".to_owned(), |c| format!("exit {c}"));
        return Err(AppError::invalid(format!(
            "could not read this project's compose files ({how})"
        )));
    }
    if !compose_file_listed(&String::from_utf8_lossy(&o.output), path) {
        return Err(AppError::invalid(
            "that compose file is not one of this project's files",
        ));
    }
    Ok(())
}

/// Whether `path` is exactly one entry of `compose_files`' output (lines of comma-separated files).
fn compose_file_listed(out: &str, path: &str) -> bool {
    !path.is_empty() && out.lines().flat_map(|l| l.split(',')).any(|f| f == path)
}

/// Whether `a` is exactly the `ID` (podman: `Id`) of one line of `images`' output, or exactly its
/// `Repository:Tag` when neither is `<none>`.
fn image_listed(out: &str, a: &str) -> bool {
    let s = |v: &serde_json::Value, k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    !a.is_empty()
        && out
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .any(|v| {
                let id = s(&v, "ID").or_else(|| s(&v, "Id"));
                let tag = match (s(&v, "Repository"), s(&v, "Tag")) {
                    (Some(r), Some(t)) if r != "<none>" && t != "<none>" => {
                        Some(format!("{r}:{t}"))
                    }
                    _ => None,
                };
                id.as_deref().map(|x| x.trim_start_matches("sha256:")) == Some(a)
                    || tag.as_deref() == Some(a)
            })
}

/// What leaves for the page: lossy UTF-8, and `docker inspect` projected (ruling P55).
fn shown(
    ext: &str,
    command: &str,
    o: hopline_core::ssh::ExecOutput,
    warning: Option<String>,
) -> ExecOutput {
    let stdout = String::from_utf8_lossy(&o.output).into_owned();
    ExecOutput {
        stdout: if (ext, command) == ("docker", "inspect") {
            project_inspect(&stdout)
        } else {
            stdout
        },
        exit: o.exit,
        truncated: o.truncated,
        warning,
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
        for (ext, cmd, kinds, template, _) in ALLOWED.iter().chain(TEST_ROWS) {
            let used = placeholders(template);
            assert_eq!(used, (0..kinds.len()).collect::<Vec<_>>(), "{ext}.{cmd}");
            let args: Vec<String> = kinds
                .iter()
                .map(|k| match k {
                    ArgKind::ContainerId => "a".into(),
                    ArgKind::AbsPath => "/a".into(),
                    ArgKind::ImageRef => "a:1".into(),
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

    /// The Docker rows build exactly these command lines; the prefix and every action are table values.
    #[test]
    fn docker_rows_build() {
        let b = |c: &str, a: &[&str]| {
            build(
                "docker",
                c,
                &a.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            b("ps", &["sudo -n docker"]).unwrap(),
            "sudo -n docker ps --all --format '{{json .}}'"
        );
        assert_eq!(
            b(
                "compose_action",
                &["podman", "app", "/srv/my app/compose.yaml", "up -d"]
            )
            .unwrap(),
            "podman compose -p 'app' -f '/srv/my app/compose.yaml' up -d"
        );
        assert_eq!(
            b("container_action", &["docker", "rm", "web_1"]).unwrap(),
            "docker rm 'web_1'"
        );
        assert_eq!(
            b("logs", &["docker", "web"]).unwrap(),
            "docker logs --tail 500 'web'"
        );
        assert_eq!(
            b("prune", &["docker", "builder prune -a -f"]).unwrap(),
            "docker builder prune -a -f"
        );
        assert_eq!(
            b("images", &["sudo -n docker"]).unwrap(),
            "sudo -n docker image ls --digests --format '{{json .}}' 2>/dev/null"
        );
        assert_eq!(
            b("image_rm", &["podman", "3c1f8e0a7b92"]).unwrap(),
            "podman image rm '3c1f8e0a7b92'"
        );
        // P117: a tag goes by its reference.
        assert_eq!(
            b("image_rm", &["docker", "ghcr.io:5000/acme/api:1.41.2"]).unwrap(),
            "docker image rm 'ghcr.io:5000/acme/api:1.41.2'"
        );
        for bad in [
            b("image_rm", &["docker", "-f"]),
            b("image_rm", &["docker", ":latest"]),
            b("image_rm", &["docker", "a b"]),
            b("image_rm", &["docker", "-ghcr.io/a:1"]),
            b("image_rm", &["docker", "a:1;id"]),
            b("image_rm", &["docker", "a$(id)"]),
            b("ps", &["sh -c id"]),
            b("container_action", &["docker", "kill", "web"]),
            b("container_action", &["docker", "rm", "-f"]),
            b(
                "compose_action",
                &["docker", "app", "compose.yaml", "up -d"],
            ),
            b("compose_action", &["docker", "a b", "/c.yaml", "down"]),
            b("prune", &["docker", "image"]),
            // Ruling P40: no system prune.
            b("prune", &["docker", "system prune -a -f"]),
        ] {
            assert_eq!(kind(bad), "InvalidInput");
        }
    }

    /// P104/P117: `image_rm` runs only for an id that is exactly one listed image's `ID` (podman: `Id`),
    /// or a reference that is exactly one listed `Repository:Tag` (never a `<none>` one).
    #[test]
    fn image_listed_is_an_exact_id_or_tag_match() {
        let out = "WARNING: junk\n\
            {\"Containers\":\"N/A\",\"ID\":\"3c1f8e0a7b92\",\"Repository\":\"ghcr.io/acme/api\",\"Tag\":\"1.41.2\"}\n\
            {\"Id\":\"sha256:7d1e0f3a9b2c\",\"Repository\":\"<none>\",\"Tag\":\"<none>\"}\n\
            {\"ID\":\"1b2c3d4e5f60\",\"Repository\":\"quay.io/acme/job\",\"Tag\":\"<none>\"}\n";
        assert!(image_listed(out, "3c1f8e0a7b92"));
        assert!(image_listed(out, "7d1e0f3a9b2c"));
        assert!(image_listed(out, "ghcr.io/acme/api:1.41.2"));
        for no in [
            "3c1f8e0a7b9",
            "ghcr.io/acme/api",
            "ghcr.io/acme/api:1.41",
            "1.41.2",
            "<none>:<none>",
            "quay.io/acme/job:<none>",
            "",
            "WARNING",
        ] {
            assert!(!image_listed(out, no), "{no}");
        }
    }

    /// P103: no image row ever starts sudo on this computer.
    #[test]
    fn local_image_rows_never_sudo() {
        for (c, a) in [
            ("images", &["sudo -n docker"][..]),
            ("image_rm", &["sudo -n docker", "3c1f8e0a7b92"][..]),
        ] {
            assert_eq!(
                kind(local("docker", c, a).map(|_| String::new())),
                "InvalidInput"
            );
        }
        assert_eq!(
            local("docker", "image_rm", &["podman", "3c1f8e0a7b92"]).unwrap(),
            vec![(
                "",
                vec![
                    "podman".into(),
                    "image".into(),
                    "rm".into(),
                    "3c1f8e0a7b92".into()
                ],
                true
            )]
        );
    }

    /// Ruling P54: compose and prune rows may run 10 minutes; every read row stops at 20 s.
    #[test]
    fn row_time_limits() {
        for (ext, cmd, ..) in ALLOWED {
            let want = match *cmd {
                "compose_action" | "prune" | "container_action" | "image_rm" => LONG,
                _ => READ,
            };
            assert_eq!(row(ext, cmd).unwrap().4, want, "{ext}.{cmd}");
        }
    }

    fn local(ext: &str, c: &str, a: &[&str]) -> Result<Vec<(&'static str, Vec<String>, bool)>> {
        local_steps(
            ext,
            c,
            &a.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>(),
        )
    }

    /// Task L: the local runner has exactly the remote allow-list, row for row, each local row using
    /// every one of its arguments.
    #[test]
    fn local_rows_match_the_allow_list() {
        let pairs = |it: Vec<(&'static str, &'static str)>| {
            let mut v = it;
            v.sort_unstable();
            v
        };
        assert_eq!(
            pairs(LOCAL.iter().map(|r| (r.0, r.1)).collect()),
            pairs(ALLOWED.iter().map(|r| (r.0, r.1)).collect())
        );
        for (ext, cmd, steps) in LOCAL {
            let kinds = row(ext, cmd).unwrap().2;
            let mut used: Vec<usize> = steps
                .iter()
                .flat_map(|s| s.1.iter())
                .flat_map(|w| placeholders(w))
                .collect();
            used.sort_unstable();
            used.dedup();
            assert_eq!(used, (0..kinds.len()).collect::<Vec<_>>(), "{ext}.{cmd}");
            // A placeholder is a whole word; programs are bare names.
            for (_, argv, _) in *steps {
                for w in *argv {
                    assert!(
                        !w.contains('{') || placeholders(w).len() == 1 || w.starts_with("{{"),
                        "{w}"
                    );
                }
                assert!(argv[0] == "{0}" || !argv[0].contains('/'), "{ext}.{cmd}");
            }
        }
    }

    /// Task L, recorded in the report: every program the local runner can start, over every Choice.
    #[test]
    fn local_runner_programs() {
        let mut progs = std::collections::BTreeSet::new();
        for (ext, cmd, kinds, ..) in ALLOWED {
            let firsts: Vec<&str> = match kinds.first() {
                Some(ArgKind::Choice(l)) => l.to_vec(),
                _ => vec![""],
            };
            for first in firsts {
                let args: Vec<String> = kinds
                    .iter()
                    .enumerate()
                    .map(|(i, k)| match k {
                        ArgKind::Choice(_) if i == 0 => first.to_owned(),
                        ArgKind::Choice(l) => l[0].to_owned(),
                        ArgKind::ContainerId => "a".into(),
                        ArgKind::AbsPath => "/a".into(),
                        ArgKind::ImageRef => "a:1".into(),
                    })
                    .collect();
                // P103: the sudo choice is refused locally, before anything runs.
                if first == "sudo -n docker" {
                    assert_eq!(
                        local_steps(ext, cmd, &args).unwrap_err().message,
                        "Hopline never runs sudo on this computer"
                    );
                    continue;
                }
                for (_, argv, _) in local_steps(ext, cmd, &args).unwrap() {
                    progs.insert(argv[0].clone());
                }
            }
        }
        assert_eq!(
            progs.into_iter().collect::<Vec<_>>(),
            ["cat", "df", "docker", "podman", "top"]
        );
        assert_eq!(LOCAL_PROGRAMS, ["cat", "df", "top", "docker", "podman"]);
    }

    /// The compose check's argv: the label filter is one word, its project a checked ContainerId.
    #[test]
    fn compose_files_row_builds() {
        let v = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            local("docker", "compose_files", &["podman", "app"]).unwrap(),
            [(
                "",
                v(&[
                    "podman",
                    "ps",
                    "-a",
                    "--filter",
                    "label=com.docker.compose.project=app",
                    "--format",
                    "{{.Label \"com.docker.compose.project.config_files\"}}"
                ]),
                false
            )]
        );
        assert_eq!(
            build("docker", "compose_files", &["docker".into(), "app".into()]).unwrap(),
            "docker ps -a --filter label=com.docker.compose.project='app' \
             --format '{{.Label \"com.docker.compose.project.config_files\"}}' 2>/dev/null"
        );
        assert_eq!(
            local("docker", "compose_files", &["docker", "-x"])
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
    }

    /// The `-f` path must be exactly one of the project's labelled compose files.
    #[test]
    fn compose_file_must_be_listed() {
        let out = "/srv/app/compose.yaml\n/opt/m/a.yml,/opt/m/b.yml\n";
        for ok in ["/srv/app/compose.yaml", "/opt/m/a.yml", "/opt/m/b.yml"] {
            assert!(compose_file_listed(out, ok), "{ok}");
        }
        for bad in [
            "/etc/evil.yaml",
            "/opt/m/a.yml,/opt/m/b.yml",
            "/srv/app/compose.yam",
            "/srv/app/compose.yaml ",
            "",
        ] {
            assert!(!compose_file_listed(out, bad), "{bad:?}");
        }
        assert!(!compose_file_listed("", "/srv/app/compose.yaml"));
    }

    /// A failed `compose_files` read says it failed, not that the file is foreign.
    #[test]
    fn compose_check_names_a_failed_read() {
        let o = |exit, out: &str| hopline_core::ssh::ExecOutput {
            output: out.as_bytes().to_vec(),
            exit,
            signal: None,
            truncated: false,
        };
        let path = "/srv/app/compose.yaml";
        assert!(compose_check(&o(Some(0), "/srv/app/compose.yaml\n"), path).is_ok());
        let e = compose_check(&o(Some(0), "/x.yaml\n"), path).unwrap_err();
        assert!(
            e.message.contains("not one of this project's files"),
            "{e:?}"
        );
        for exit in [Some(1), None] {
            let e = compose_check(&o(exit, "sudo: a password is required\n"), path).unwrap_err();
            assert!(e.message.contains("could not read"), "{e:?}");
        }
    }

    #[test]
    fn local_rows_build_argv() {
        let v = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            local("docker", "ps", &["docker"]).unwrap(),
            [(
                "",
                v(&["docker", "ps", "--all", "--format", "{{json .}}"]),
                true
            )]
        );
        assert_eq!(
            local(
                "docker",
                "compose_action",
                &["podman", "app", "/srv/my app/c.yaml", "up -d"]
            )
            .unwrap(),
            [(
                "",
                v(&[
                    "podman",
                    "compose",
                    "-p",
                    "app",
                    "-f",
                    "/srv/my app/c.yaml",
                    "up",
                    "-d"
                ]),
                true
            )]
        );
        assert_eq!(
            local("docker", "system_df", &["docker"]).unwrap(),
            [
                (
                    "",
                    v(&["docker", "version", "--format", "{{json .Server.Version}}"]),
                    false
                ),
                (
                    "",
                    v(&["docker", "system", "df", "--format", "{{json .}}"]),
                    false
                )
            ]
        );
        assert_eq!(
            local("docker", "prune", &["docker", "image prune -a -f"]).unwrap(),
            [("", v(&["docker", "image", "prune", "-a", "-f"]), true)]
        );
        let probe = local("hoststats", "probe", &[]).unwrap();
        let marks: Vec<&str> = probe.iter().map(|s| s.0).collect();
        assert_eq!(marks, ["@@mem", "@@df", "@@load", "@@ps"]);
        assert!(probe.iter().all(|s| !s.2), "the probe drops stderr");
    }

    /// TB-05/TB-06 locally: the same checks refuse the same values before anything starts.
    #[test]
    fn local_rows_refuse_bad_arguments() {
        for bad in [
            local("docker", "ps", &["sh -c id"]),
            local("docker", "ps", &["docker", "x"]),
            local("docker", "inspect", &["docker", "-v"]),
            local("docker", "inspect", &["docker", "$(id)"]),
            local("docker", "logs", &["docker", "a b"]),
            local("docker", "container_action", &["docker", "kill", "web"]),
            local(
                "docker",
                "compose_action",
                &["docker", "app", "c.yaml", "up -d"],
            ),
            local(
                "docker",
                "compose_action",
                &["docker", "app", "/a\nb", "up -d"],
            ),
            local("docker", "prune", &["docker", "system prune -a -f"]),
            local("hoststats", "probe", &["x"]),
            local("test", "echo", &["/a"]),
            local("nope", "ps", &[]),
        ] {
            assert_eq!(bad.unwrap_err().kind, "InvalidInput");
        }
    }

    #[cfg(unix)]
    async fn local_session(s: &Arc<AppState>) -> String {
        crate::commands::local::tests::open(s, &[], None).await.0
    }

    /// Task L: a local tab's session runs the probe on this computer (no SSH route exists for it),
    /// with every marker and the procps output the Host Stats parser reads. Linux only: /proc.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn local_session_runs_the_probe_here() {
        // The probe needs procps `top` with -w; a slim image without it skips.
        let top = std::process::Command::new("top")
            .args(["-b", "-n", "1", "-w", "512"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if !top.is_ok_and(|s| s.success()) {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let id = local_session(&s).await;
        let rec = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let o = s
            .ext_exec(
                rec,
                RouteTarget::Session(id),
                "hoststats".into(),
                "probe".into(),
                vec![],
            )
            .await
            .unwrap();
        assert!(!o.truncated && o.warning.is_none());
        let marks: Vec<&str> = o.stdout.lines().filter(|l| l.starts_with("@@")).collect();
        assert_eq!(marks, ["@@mem", "@@df", "@@load", "@@ps"], "{}", o.stdout);
        for want in ["MemTotal:", "MemAvailable:", "Mounted on", "COMMAND"] {
            assert!(o.stdout.contains(want), "{want}: {}", o.stdout);
        }
        assert_eq!(o.stdout.matches("%CPU").count(), 2, "{}", o.stdout);
        let load = o
            .stdout
            .split("@@load\n")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap();
        assert!(
            load.split_whitespace()
                .take(3)
                .all(|n| n.parse::<f64>().is_ok()),
            "{load}"
        );
        // The probe's own top shows as the parser's filter expects it.
        assert!(
            o.stdout.contains(" top -b -n 2 -d 1 -c -w 512"),
            "{}",
            o.stdout
        );
    }

    #[cfg(unix)]
    /// Task L: `docker ps` on a local session answers whether or not Docker is here: installed and
    /// reachable (exit 0), missing (127), or refused (non-zero with the daemon's reason).
    #[tokio::test]
    async fn local_session_docker_ps_answers() {
        // It runs this machine's real Docker (and can wait on a hung daemon), so only with the live tests.
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let id = local_session(&s).await;
        let rec = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let r = s
            .ext_exec(
                rec,
                RouteTarget::Session(id),
                "docker".into(),
                "ps".into(),
                vec!["docker".into()],
            )
            .await;
        // A daemon that does not answer within the read limit is a timeout, not a failure of the runner.
        let o = match r {
            Err(e) if e.kind == "Timeout" => return,
            r => r.unwrap(),
        };
        match o.exit {
            // The UI skips lines that are not JSON (a CLI warning on stderr); the rest must parse.
            Some(0) => assert!(
                o.stdout
                    .lines()
                    .filter(|l| l.starts_with('{'))
                    .all(|l| serde_json::from_str::<serde_json::Value>(l).is_ok()),
                "{}",
                o.stdout
            ),
            Some(127) => assert_eq!(o.stdout, "docker: command not found\n"),
            _ => assert!(!o.stdout.trim().is_empty(), "a refusal says why"),
        }
    }

    /// P103: the sudo choice on a local session is refused before anything spawns.
    #[cfg(unix)]
    #[tokio::test]
    async fn local_session_refuses_sudo() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let id = local_session(&s).await;
        let rec = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let e = s
            .ext_exec(
                rec,
                RouteTarget::Session(id),
                "docker".into(),
                "ps".into(),
                vec!["sudo -n docker".into()],
            )
            .await
            .unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            ("InvalidInput", "Hopline never runs sudo on this computer")
        );
    }

    /// Task L: arguments are checked before the local runner starts anything.
    #[cfg(unix)]
    #[tokio::test]
    async fn local_session_refuses_bad_arguments() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let id = local_session(&s).await;
        let rec = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let e = s
            .ext_exec(
                rec,
                RouteTarget::Session(id),
                "docker".into(),
                "inspect".into(),
                vec!["docker".into(), "$(id)".into()],
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
    }

    /// Rulings P50/P51: the cases the UI's `maskArgs` test also reads.
    #[test]
    fn mask_args_matches_the_shared_cases() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../../ui/src/extensions/mask-cases.json"))
                .unwrap();
        assert!(!cases.is_empty());
        for c in cases {
            let w = |k: &str| -> Vec<String> {
                c[k].as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_owned())
                    .collect()
            };
            assert_eq!(mask_args(&w("in")), w("out"), "{c}");
        }
    }

    /// Ruling P55: only the allow-list leaves, masked; secrets in any other field stay behind.
    #[test]
    fn inspect_is_projected_and_masked() {
        let raw = r#"[{"Id":"a71e","Name":"/w","Created":"2026","Path":"node",
            "Args":["--token=s3cret"],"CreateCommand":["podman","-e","TOKEN=s3cret"],
            "Image":"sha256:77","RestartCount":2,
            "State":{"Status":"running","Pid":7,"Health":{"Status":"unhealthy","FailingStreak":3,"Log":[{"Output":"pw=s3cret"}]}},
            "Mounts":[{"Type":"volume","Name":"up","Source":"/v","Destination":"/data","Mode":"z","RW":false,"Propagation":"x"}],
            "Config":{"Image":"acme/w:1","Cmd":["node","w.js","--password","s3cret"],"Entrypoint":"sh -c db_pass=s3cret",
              "WorkingDir":"/app","Env":["NODE_ENV=production","DATABASE_URL=postgres://a:s3cret@db","BARE"],
              "Labels":{"traefik.auth":"user:s3cret"},"Hostname":"h"},
            "HostConfig":{"RestartPolicy":{"Name":"always","MaximumRetryCount":0},"Binds":["/s3cret:/x"]},
            "NetworkSettings":{"Ports":{"80/tcp":null},"Networks":{"n":{"IPAddress":"172.20.0.4","Gateway":"g"}}}}]"#;
        let out = project_inspect(raw);
        assert!(!out.contains("s3cret"), "{out}");
        for gone in [
            "Args",
            "CreateCommand",
            "\"Log\"",
            "Binds",
            "Gateway",
            "Pid",
            "Hostname",
        ] {
            assert!(!out.contains(gone), "{gone}: {out}");
        }
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let o = &v[0];
        assert_eq!(o["Config"]["Env"][1], format!("DATABASE_URL={MASK}"));
        assert_eq!(o["Config"]["Env"][2], format!("BARE={MASK}"));
        assert_eq!(o["Config"]["Cmd"][3], MASK);
        assert_eq!(o["Config"]["Entrypoint"], format!("sh -c db_pass={MASK}"));
        assert_eq!(o["Config"]["Labels"]["traefik.auth"], MASK);
        assert_eq!(o["State"]["Health"]["FailingStreak"], 3);
        assert_eq!(o["Mounts"][0]["RW"], false);
        assert_eq!(o["RestartCount"], 2);
        assert_eq!(
            o["NetworkSettings"]["Networks"]["n"]["IPAddress"],
            "172.20.0.4"
        );
        // Fails closed: cut-off or foreign output gives nothing.
        for bad in [
            &raw[..raw.len() - 3],
            "Error: no such object",
            "[]",
            "[1]",
            "",
        ] {
            assert_eq!(project_inspect(bad), "", "{bad:?}");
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

    /// Live: the `direct` fixture, whose `docker` is the fake one.
    struct Fixture {
        _dir: tempfile::TempDir,
        s: Arc<AppState>,
        auto: Arc<AutoAnswer>,
        host: String,
    }

    impl Fixture {
        async fn new() -> Self {
            let (_dir, s) = unlocked().await;
            let s = Arc::new(s);
            let host = direct_host(&s).await;
            let auto = Arc::new(AutoAnswer {
                pending: s.prompts.clone(),
                host_key_prompts: Default::default(),
            });
            Self {
                _dir,
                s,
                auto,
                host,
            }
        }

        async fn run(&self, ext: &str, command: &str, args: &[&str]) -> ExecOutput {
            let args = args.iter().map(|a| (*a).to_owned()).collect();
            let route = RouteTarget::Host(self.host.clone());
            self.s
                .ext_exec(self.auto.clone(), route, ext.into(), command.into(), args)
                .await
                .unwrap()
        }

        /// The fake docker's call log, one `[arg]…` line per mutating call.
        async fn calls(&self) -> String {
            self.run("test", "docker_calls", &[]).await.stdout
        }
    }

    /// Live: a container action reaches the fake binary as `restart <id>`; its log is the proof.
    #[tokio::test]
    async fn docker_restart_records_call() {
        if !live() {
            return;
        }
        let f = Fixture::new().await;
        let id = format!("c{}", std::process::id());
        let o = f
            .run("docker", "container_action", &["docker", "restart", &id])
            .await;
        assert_eq!(o.exit, Some(0), "{}", o.stdout);
        let calls = f.calls().await;
        assert!(calls.contains(&format!("[restart][{id}]\n")), "{calls}");
    }

    /// Live: a compose file path with a space and a quote stays one argument.
    #[tokio::test]
    async fn compose_up_quotes_path_with_space() {
        if !live() {
            return;
        }
        // The fake docker labels project "spaced" with this file.
        let path = "/srv/my app's 1/compose.yaml";
        let f = Fixture::new().await;
        let o = f
            .run(
                "docker",
                "compose_action",
                &["docker", "spaced", path, "up -d"],
            )
            .await;
        assert_eq!(o.exit, Some(0), "{}", o.stdout);
        let calls = f.calls().await;
        assert!(
            calls.contains(&format!("[compose][-p][spaced][-f][{path}][up][-d]\n")),
            "{calls}"
        );
    }

    /// Live: a compose file that is not one of the project's labelled files is refused, and compose never runs.
    #[tokio::test]
    async fn compose_refuses_a_foreign_file() {
        if !live() {
            return;
        }
        let f = Fixture::new().await;
        let path = format!("/tmp/evil-{}.yaml", std::process::id());
        let e =
            f.s.ext_exec(
                f.auto.clone(),
                RouteTarget::Host(f.host.clone()),
                "docker".into(),
                "compose_action".into(),
                vec!["docker".into(), "app".into(), path.clone(), "down".into()],
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(!f.calls().await.contains(&path));
        // The project's own file passes.
        let o = f
            .run(
                "docker",
                "compose_action",
                &["docker", "app", "/srv/app/compose.yaml", "restart"],
            )
            .await;
        assert_eq!(o.exit, Some(0), "{}", o.stdout);
    }

    /// Live: the read rows answer on the fixture, with stderr kept out of the parsed ones.
    #[tokio::test]
    async fn docker_read_rows_run_on_fixture() {
        if !live() {
            return;
        }
        let f = Fixture::new().await;
        let docker = |c: &'static str, a: &'static [&'static str]| f.run("docker", c, a);
        let o = docker("ps", &["docker"]).await;
        assert_eq!(o.exit, Some(0), "{}", o.stdout);
        assert!(
            o.stdout.starts_with('{') && o.stdout.contains("app-api-1"),
            "{}",
            o.stdout
        );
        let o = docker("system_df", &["docker"]).await;
        assert!(o.stdout.starts_with("\"27.3.1\"\n{"), "{}", o.stdout);
        assert!(docker("stats", &["docker"])
            .await
            .stdout
            .contains("CPUPerc"));
        assert!(docker("df_verbose", &["docker"])
            .await
            .stdout
            .contains("BuildCache"));
        // Projected (P55): env names reach the page, never their values.
        let o = docker("inspect", &["docker", "a71e09c4d2f8"]).await.stdout;
        assert!(o.starts_with("[{") && o.contains("\"Env\""), "{o}");
        assert!(
            !o.contains("CreateCommand") && !o.contains("\"Args\""),
            "{o}"
        );
        // Logs keep the container's stderr.
        let o = docker("logs", &["docker", "a71e09c4d2f8"]).await;
        assert!(
            o.stdout.contains("INFO") && o.stdout.contains("WARN"),
            "{}",
            o.stdout
        );
    }

    /// Live, P104: the image list answers, a listed id is removed, and an unlisted one never reaches docker.
    #[tokio::test]
    async fn docker_image_rm_only_for_a_listed_id() {
        if !live() {
            return;
        }
        let f = Fixture::new().await;
        let o = f.run("docker", "images", &["docker"]).await;
        assert!(
            o.stdout.starts_with('{') && o.stdout.contains("3c1f8e0a7b92"),
            "{}",
            o.stdout
        );
        let foreign = format!("f{}", std::process::id());
        let e =
            f.s.ext_exec(
                f.auto.clone(),
                RouteTarget::Host(f.host.clone()),
                "docker".into(),
                "image_rm".into(),
                vec!["docker".into(), foreign.clone()],
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(!f.calls().await.contains(&foreign));
        let o = f
            .run("docker", "image_rm", &["docker", "3c1f8e0a7b92"])
            .await;
        assert_eq!(o.exit, Some(0), "{}", o.stdout);
        assert!(f.calls().await.contains("[image][rm][3c1f8e0a7b92]\n"));
        // P117: a listed tag goes by its reference; a tag the list does not show is refused.
        let o = f
            .run("docker", "image_rm", &["docker", "ghcr.io/acme/api:stable"])
            .await;
        assert_eq!(o.exit, Some(0), "{}", o.stdout);
        assert!(f
            .calls()
            .await
            .contains("[image][rm][ghcr.io/acme/api:stable]\n"));
        let gone = format!("ghcr.io/acme/api:f{}", std::process::id());
        let e =
            f.s.ext_exec(
                f.auto.clone(),
                RouteTarget::Host(f.host.clone()),
                "docker".into(),
                "image_rm".into(),
                vec!["docker".into(), gone.clone()],
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(!f.calls().await.contains(&gone));
    }

    /// Live, ruling P40: System clean up is the container, image and builder prunes in that order.
    /// No test runs a `system`, network or volume prune, so the shared log must hold none.
    #[tokio::test]
    async fn system_clean_up_runs_three_scoped_prunes() {
        if !live() {
            return;
        }
        let f = Fixture::new().await;
        for p in [
            "container prune -f",
            "image prune -a -f",
            "builder prune -a -f",
        ] {
            let o = f.run("docker", "prune", &["docker", p]).await;
            assert_eq!(o.exit, Some(0), "{p}");
        }
        let calls = f.calls().await;
        let at = |l: &str| calls.rfind(l).unwrap_or_else(|| panic!("{l}: {calls}"));
        assert!(at("[container][prune][-f]\n") < at("[image][prune][-a][-f]\n"));
        assert!(at("[image][prune][-a][-f]\n") < at("[builder][prune][-a][-f]\n"));
        for never in ["[system]", "[network]", "[volume]"] {
            assert!(!calls.contains(never), "{never}: {calls}");
        }
    }
}
