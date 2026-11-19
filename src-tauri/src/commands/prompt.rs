//! Questions asked while connecting: the core `Prompter` emits a `prompt` event and waits
//! for `respond_prompt`, or rejects after the timeout.
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hopline_core::ssh::{CodeFill, HostKeyDecision, KiQuestion, Prompter};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;

use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState, Emitter, Pending};

/// Event name the UI listens on.
pub const PROMPT_EVENT: &str = "prompt";

#[derive(Debug, Clone, Serialize, Type)]
pub struct PromptRequest {
    pub prompt_id: String,
    pub kind: PromptKind,
}

/// `Debug` is written by hand: it never prints the code.
#[derive(Clone, Serialize, Type)]
pub struct KiPrompt {
    pub text: String,
    pub echo: bool,
    /// A one-time code from the vault, filled in; the dialog sends it after a short countdown
    /// unless the user edits it. Codes cross IPC; the key never does.
    pub vault_code: Option<String>,
    /// The code from the vault was just rejected: ask normally and say so.
    pub code_rejected: bool,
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
            .field("code_rejected", &self.code_rejected)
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
    /// None on timeout, lock, or a dropped sender.
    async fn ask(&self, kind: PromptKind) -> Option<Answer> {
        let prompt_id = hopline_core::model::EntityId::new().to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            // Checked under the same lock `lock()` takes, so no prompt opens after a lock.
            let mut p = guard(&self.pending);
            if !p.open || p.generation != self.generation {
                return None;
            }
            p.waiting.insert(prompt_id.clone(), tx);
        }
        self.emitter.prompt(&PromptRequest {
            prompt_id: prompt_id.clone(),
            kind,
        });
        let got = tokio::time::timeout(self.timeout, rx).await;
        guard(&self.pending).waiting.remove(&prompt_id);
        got.ok()?.ok()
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
        match self.ask(kind).await {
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
        let kind = PromptKind::KeyboardInteractive {
            hop: hop.into(),
            name: name.into(),
            instructions: instructions.into(),
            prompts: prompts
                .into_iter()
                .map(|q| KiPrompt {
                    text: q.text,
                    echo: q.echo,
                    // The code leaves its SecretString here, to be shown and sent by the dialog.
                    vault_code: match &q.fill {
                        CodeFill::Vault(c) => Some(c.expose_secret().to_string()),
                        _ => None,
                    },
                    code_rejected: matches!(q.fill, CodeFill::Rejected),
                })
                .collect(),
        };
        match self.ask(kind).await {
            Some(Answer::Answers(a)) if a.len() == n => Some(a),
            _ => None,
        }
    }

    async fn key_passphrase(&self, hop: &str) -> Option<SecretString> {
        match self.ask(PromptKind::Passphrase { hop: hop.into() }).await {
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
    use std::sync::Mutex;

    #[tokio::test]
    async fn prompt_times_out_to_reject() {
        let (_d, mut s) = unlocked().await;
        s.prompt_timeout = Duration::from_millis(50);
        let rec = Arc::new(Recorder(Mutex::new(vec![])));
        let p = s.prompter(rec.clone());
        let d = p
            .host_key("web", "web.example.com", 22, "SHA256:x", "art")
            .await;
        assert_eq!(d, HostKeyDecision::Reject);
        let id = guard(&rec.0)[0].prompt_id.clone();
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

    #[tokio::test]
    async fn prompt_after_lock_rejects_without_emitting() {
        let (_d, s) = unlocked().await;
        let rec = Arc::new(Recorder(Mutex::new(vec![])));
        let p = s.prompter(rec.clone());
        s.lock().await.unwrap();
        let t = std::time::Instant::now();
        let d = p.host_key("web", "h", 22, "SHA256:x", "art").await;
        assert_eq!(d, HostKeyDecision::Reject);
        assert!(t.elapsed() < Duration::from_secs(1), "answered at once");
        assert!(guard(&rec.0).is_empty(), "nothing shown after lock");
        assert!(guard(&s.prompts).waiting.is_empty());
    }

    #[tokio::test]
    async fn prompt_answered_by_respond() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let rec = Arc::new(Recorder(Mutex::new(vec![])));
        let p = s.prompter(rec.clone());
        let answer = {
            let (s, rec) = (s.clone(), rec.clone());
            tokio::spawn(async move {
                loop {
                    let id = guard(&rec.0).first().map(|r| r.prompt_id.clone());
                    if let Some(id) = id {
                        let r = PromptResponse::Answers(vec!["123456".into()]);
                        return s.respond_prompt(id, r);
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
                    fill: CodeFill::Vault(SecretString::from("482913".to_string())),
                }],
            )
            .await
            .unwrap();
        answer.await.unwrap().unwrap();
        use secrecy::ExposeSecret;
        assert_eq!(got[0].expose_secret(), "123456");
        let json = serde_json::to_string(&guard(&rec.0)[0]).unwrap();
        assert!(json.contains("\"type\":\"KeyboardInteractive\""), "{json}");
        assert!(json.contains("\"vault_code\":\"482913\""), "{json}");
        assert!(!format!("{:?}", guard(&rec.0)[0]).contains("482913"));
    }
}
