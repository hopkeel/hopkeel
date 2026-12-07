//! Questions asked while connecting: the core `Prompter` emits a `prompt` event and waits
//! for `respond_prompt`, or rejects after the timeout.
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hopkeel_core::ssh::os_detect::clean;
use hopkeel_core::ssh::{CodeFill, HostKeyDecision, KiQuestion, Prompter, TotpFill};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;

use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState, Emitter, Pending};

/// Server-sent prompt text and lines of instructions are cut to this many characters.
const MAX_TEXT: usize = 300;
/// Lines of keyboard-interactive instructions shown.
const MAX_LINES: usize = 20;

/// Event name the UI listens on.
pub const PROMPT_EVENT: &str = "prompt";

#[derive(Debug, Clone, Serialize, Type)]
pub struct PromptRequest {
    pub prompt_id: String,
    pub kind: PromptKind,
    /// The `connect` attempt that asked (the UI's attempt id), so cancelling it can close the
    /// dialog; none for prompts outside a tab's connect (tunnels, Files, runs).
    pub attempt: Option<String>,
}

/// `Debug` is written by hand: it never prints the code.
#[derive(Clone, Serialize, Type)]
pub struct KiPrompt {
    pub text: String,
    pub echo: bool,
    /// A one-time code from the vault, filled in; the dialog sends it after a short countdown
    /// unless the user edits it. Codes cross IPC; the key never does.
    pub vault_code: Option<String>,
    /// Sign-in failed after a code from the vault went out: "The code from the vault was
    /// rejected" when that code was the whole answer, else "Sign-in was rejected". Ask normally.
    pub rejected_note: Option<String>,
}

impl std::fmt::Debug for KiPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KiPrompt")
            .field("text", &self.text)
            .field("echo", &self.echo)
            .field(
                "vault_code",
                &self.vault_code.as_ref().map(|_| "<redacted>"),
            )
            .field("rejected_note", &self.rejected_note)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "type")]
pub enum PromptKind {
    HostKey {
        hop: String,
        host: String,
        port: u16,
        fingerprint: String,
        randomart: String,
    },
    KeyboardInteractive {
        hop: String,
        name: String,
        instructions: String,
        prompts: Vec<KiPrompt>,
    },
    Passphrase {
        hop: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum HostKeyChoice {
    AcceptAndSave,
    AcceptOnce,
    Reject,
}

/// What the UI sends back. No Debug: it can hold answers and passphrases.
#[derive(Deserialize, Type)]
#[serde(tag = "type", content = "value")]
pub enum PromptResponse {
    HostKey(HostKeyChoice),
    /// One per prompt; an empty list cancels.
    Answers(Vec<String>),
    /// None cancels.
    Passphrase(Option<String>),
}

/// A response with its strings already wrapped in `SecretString`.
pub enum Answer {
    HostKey(HostKeyDecision),
    Answers(Vec<SecretString>),
    Passphrase(Option<SecretString>),
}

impl From<PromptResponse> for Answer {
    fn from(r: PromptResponse) -> Self {
        match r {
            PromptResponse::HostKey(c) => Answer::HostKey(match c {
                HostKeyChoice::AcceptAndSave => HostKeyDecision::AcceptAndSave,
                HostKeyChoice::AcceptOnce => HostKeyDecision::AcceptOnce,
                HostKeyChoice::Reject => HostKeyDecision::Reject,
            }),
            PromptResponse::Answers(a) => {
                Answer::Answers(a.into_iter().map(SecretString::from).collect())
            }
            PromptResponse::Passphrase(p) => Answer::Passphrase(p.map(SecretString::from)),
        }
    }
}

pub struct UiPrompter {
    pub emitter: Arc<dyn Emitter>,
    pub pending: Pending,
    pub timeout: Duration,
    /// `Prompts::generation` when this prompter was made; a lock since then refuses asks.
    pub generation: u64,
}

impl UiPrompter {
    /// None on timeout, lock, or a dropped sender. `code`: the generator behind a filled vault
    /// code, reachable through `prompt_code` while the prompt waits.
    async fn ask(&self, kind: PromptKind, code: Option<Arc<TotpFill>>) -> Option<Answer> {
        let prompt_id = hopkeel_core::model::EntityId::new().to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            // Checked under the same lock `lock()` takes, so no prompt opens after a lock.
            let mut p = guard(&self.pending);
            if !p.open || p.generation != self.generation {
                return None;
            }
            p.waiting.insert(prompt_id.clone(), tx);
            if let Some(c) = code {
                p.codes.insert(prompt_id.clone(), c);
            }
        }
        // Also on drop (a cancelled connect): a late answer then finds nothing to act on.
        let _forget = Forget {
            pending: &self.pending,
            id: prompt_id.clone(),
        };
        self.emitter.prompt(&PromptRequest {
            prompt_id,
            kind,
            attempt: None,
        });
        let got = tokio::time::timeout(self.timeout, rx).await;
        got.ok()?.ok()
    }
}

/// Removes a prompt from the waiting list when its asker finishes or is dropped.
struct Forget<'a> {
    pending: &'a Pending,
    id: String,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let mut p = guard(self.pending);
        p.waiting.remove(&self.id);
        p.codes.remove(&self.id);
    }
}

#[async_trait]
impl Prompter for UiPrompter {
    async fn host_key(
        &self,
        hop: &str,
        host: &str,
        port: u16,
        fingerprint: &str,
        randomart: &str,
    ) -> HostKeyDecision {
        let kind = PromptKind::HostKey {
            hop: hop.into(),
            host: host.into(),
            port,
            fingerprint: fingerprint.into(),
            randomart: randomart.into(),
        };
        match self.ask(kind, None).await {
            Some(Answer::HostKey(d)) => d,
            // A mismatched answer is treated as Reject.
            _ => HostKeyDecision::Reject,
        }
    }

    async fn keyboard_interactive(
        &self,
        hop: &str,
        name: &str,
        instructions: &str,
        prompts: Vec<KiQuestion>,
    ) -> Option<Vec<SecretString>> {
        let n = prompts.len();
        // At most one prompt per round is filled.
        let code = prompts.iter().find_map(|q| match &q.fill {
            CodeFill::Vault(_, t) => Some(t.clone()),
            _ => None,
        });
        // Server-sent text: no control, bidi or zero-width characters reach the dialog.
        let kind = PromptKind::KeyboardInteractive {
            hop: hop.into(),
            name: clean(name, MAX_TEXT),
            instructions: instructions
                .lines()
                .map(|l| clean(l, MAX_TEXT))
                .take(MAX_LINES)
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string(),
            prompts: prompts
                .into_iter()
                .map(|q| KiPrompt {
                    text: clean(&q.text, MAX_TEXT),
                    echo: q.echo,
                    // The code leaves its SecretString here, to be shown and sent by the dialog.
                    vault_code: match &q.fill {
                        CodeFill::Vault(c, _) => Some(c.expose_secret().to_string()),
                        _ => None,
                    },
                    rejected_note: match q.fill {
                        CodeFill::Rejected { vault_code: true } => {
                            Some("The code from the vault was rejected".into())
                        }
                        CodeFill::Rejected { vault_code: false } => {
                            Some("Sign-in was rejected".into())
                        }
                        _ => None,
                    },
                })
                .collect(),
        };
        match self.ask(kind, code).await {
            Some(Answer::Answers(a)) if a.len() == n => Some(a),
            _ => None,
        }
    }

    async fn key_passphrase(&self, hop: &str) -> Option<SecretString> {
        match self
            .ask(PromptKind::Passphrase { hop: hop.into() }, None)
            .await
        {
            Some(Answer::Passphrase(p)) => p,
            _ => None,
        }
    }
}

impl AppState {
    pub fn prompter(&self, emitter: Arc<dyn Emitter>) -> UiPrompter {
        UiPrompter {
            emitter,
            pending: self.prompts.clone(),
            timeout: self.prompt_timeout,
            generation: guard(&self.prompts).generation,
        }
    }

    /// The current code for a waiting prompt whose code was filled from the vault: the dialog's
    /// "Refresh code" after it waited behind another prompt. Codes cross IPC; the key never does.
    pub fn prompt_code(&self, prompt_id: &str) -> Result<String> {
        let code = guard(&self.prompts)
            .codes
            .get(prompt_id)
            .cloned()
            .ok_or_else(|| AppError::not_found("prompt (answered or timed out)"))?;
        Ok(code
            .code_now(crate::commands::totp::unix_now())
            .expose_secret()
            .to_owned())
    }

    pub fn respond_prompt(&self, prompt_id: String, response: PromptResponse) -> Result<()> {
        let answer = Answer::from(response);
        let tx = guard(&self.prompts)
            .waiting
            .remove(&prompt_id)
            .ok_or_else(|| AppError::not_found("prompt (answered or timed out)"))?;
        // The asker may have just timed out; that is the same as expired.
        tx.send(answer)
            .map_err(|_| AppError::not_found("prompt (answered or timed out)"))
    }
}

/// The current one-time code for a waiting prompt filled from the vault. Unknown, answered or
/// expired ids give `NotFound`.
#[tauri::command]
#[specta::specta]
pub async fn prompt_code(state: State<'_, Arc<AppState>>, prompt_id: String) -> Result<String> {
    state.prompt_code(&prompt_id)
}

/// Answers a `prompt` event. Unknown or expired ids give `NotFound`.
#[tauri::command]
#[specta::specta]
pub async fn respond_prompt(
    state: State<'_, Arc<AppState>>,
    prompt_id: String,
    response: PromptResponse,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.respond_prompt(prompt_id, response)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::*;

    #[tokio::test]
    async fn prompt_times_out_to_reject() {
        let (_d, mut s) = unlocked().await;
        s.prompt_timeout = Duration::from_millis(50);
        let rec = Arc::new(RecordingEmitter::default());
        let p = s.prompter(rec.clone());
        let d = p
            .host_key("web", "web.example.com", 22, "SHA256:x", "art")
            .await;
        assert_eq!(d, HostKeyDecision::Reject);
        let id = guard(&rec.prompts)[0].prompt_id.clone();
        assert!(
            guard(&s.prompts).waiting.is_empty(),
            "pending entry removed"
        );
        let e = s
            .respond_prompt(id, PromptResponse::HostKey(HostKeyChoice::AcceptOnce))
            .unwrap_err();
        assert_eq!(e.kind, "NotFound");
        assert!(p.key_passphrase("web").await.is_none());
    }

    /// Task R: an ask dropped mid-wait (its connect was cancelled) leaves nothing to answer.
    #[tokio::test]
    async fn dropped_ask_forgets_its_prompt() {
        let (_d, s) = unlocked().await;
        let rec = Arc::new(RecordingEmitter::default());
        let p = Arc::new(s.prompter(rec.clone()));
        let ask = {
            let p = p.clone();
            tokio::spawn(async move { p.host_key("web", "h", 22, "SHA256:x", "art").await })
        };
        let id = loop {
            if let Some(r) = guard(&rec.prompts).first() {
                break r.prompt_id.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        ask.abort();
        let _ = ask.await;
        assert!(guard(&s.prompts).waiting.is_empty());
        let e = s
            .respond_prompt(id, PromptResponse::HostKey(HostKeyChoice::AcceptAndSave))
            .unwrap_err();
        assert_eq!(e.kind, "NotFound");
    }

    #[tokio::test]
    async fn prompt_after_lock_rejects_without_emitting() {
        let (_d, s) = unlocked().await;
        let rec = Arc::new(RecordingEmitter::default());
        let p = s.prompter(rec.clone());
        s.lock().await.unwrap();
        let t = std::time::Instant::now();
        let d = p.host_key("web", "h", 22, "SHA256:x", "art").await;
        assert_eq!(d, HostKeyDecision::Reject);
        assert!(t.elapsed() < Duration::from_secs(1), "answered at once");
        assert!(guard(&rec.prompts).is_empty(), "nothing shown after lock");
        assert!(guard(&s.prompts).waiting.is_empty());
    }

    #[tokio::test]
    async fn prompt_answered_by_respond() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let rec = Arc::new(RecordingEmitter::default());
        let p = s.prompter(rec.clone());
        let source = Arc::new(hopkeel_core::ssh::TotpFill {
            secret: hopkeel_core::totp::TotpSecret::new(zeroize::Zeroizing::new(
                b"12345678901234567890".to_vec(),
            )),
            params: hopkeel_core::totp::TotpParams::default(),
            auto_send: false,
        });
        let answer = {
            let (s, rec, source) = (s.clone(), rec.clone(), source.clone());
            tokio::spawn(async move {
                loop {
                    let id = guard(&rec.prompts).first().map(|r| r.prompt_id.clone());
                    if let Some(id) = id {
                        // M1: a waiting dialog can ask for the current code; the key stays here.
                        let now = crate::commands::totp::unix_now();
                        let fresh = s.prompt_code(&id).unwrap();
                        assert!(
                            fresh == source.code_now(now).expose_secret()
                                || fresh == source.code_now(now + 1).expose_secret()
                        );
                        let r = PromptResponse::Answers(vec!["123456".into()]);
                        s.respond_prompt(id.clone(), r)?;
                        return Ok::<_, AppError>(id);
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
        };
        let got = p
            .keyboard_interactive(
                "web",
                "",
                "",
                vec![KiQuestion {
                    text: "Verification code: ".into(),
                    echo: false,
                    fill: CodeFill::Vault(SecretString::from("482913".to_string()), source),
                }],
            )
            .await
            .unwrap();
        let id = answer.await.unwrap().unwrap();
        assert_eq!(
            s.prompt_code(&id).unwrap_err().kind,
            "NotFound",
            "gone once answered"
        );
        assert!(guard(&s.prompts).codes.is_empty());
        assert_eq!(got[0].expose_secret(), "123456");
        let json = serde_json::to_string(&guard(&rec.prompts)[0]).unwrap();
        assert!(json.contains("\"type\":\"KeyboardInteractive\""), "{json}");
        assert!(json.contains("\"vault_code\":\"482913\""), "{json}");
        assert!(!format!("{:?}", guard(&rec.prompts)[0]).contains("482913"));
    }

    #[tokio::test]
    async fn server_prompt_text_is_sanitised_and_rejections_worded() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let rec = Arc::new(RecordingEmitter::default());
        let p = s.prompter(rec.clone());
        let ask = {
            let p = Arc::new(p);
            tokio::spawn(async move {
                p.keyboard_interactive(
                    "web",
                    "Login\u{202E}evil",
                    "Line one\u{200B}\n\u{1b}[31mLine two\n",
                    vec![
                        KiQuestion {
                            text: "Verification\u{202E} code:\u{7}".into(),
                            echo: false,
                            fill: CodeFill::Rejected { vault_code: true },
                        },
                        KiQuestion {
                            text: "Second factor: ".into(),
                            echo: false,
                            fill: CodeFill::Rejected { vault_code: false },
                        },
                    ],
                )
                .await
            })
        };
        let req = loop {
            if let Some(r) = guard(&rec.prompts).first().cloned() {
                break r;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let PromptKind::KeyboardInteractive {
            name,
            instructions,
            prompts,
            ..
        } = &req.kind
        else {
            panic!("{req:?}")
        };
        assert_eq!(name, "Loginevil");
        assert_eq!(instructions, "Line one\n[31mLine two");
        assert_eq!(prompts[0].text, "Verification code:");
        assert_eq!(
            prompts[0].rejected_note.as_deref(),
            Some("The code from the vault was rejected")
        );
        assert_eq!(
            prompts[1].rejected_note.as_deref(),
            Some("Sign-in was rejected")
        );
        s.respond_prompt(req.prompt_id.clone(), PromptResponse::Answers(vec![]))
            .unwrap();
        assert!(ask.await.unwrap().is_none());
    }
}
