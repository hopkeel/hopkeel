//! Snippets: saved command text, optionally with `{{name}}` placeholders the UI fills in.
use std::sync::Arc;

use hopkeel_core::model::Snippet;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;

use crate::commands::hosts::create_vault;
use crate::error::{AppError, Result};
use crate::state::{blocking, parse_id, AppState};

const LABEL_MAX: usize = 80;
const BODY_MAX: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Type)]
pub struct SnippetDto {
    pub id: String,
    pub vault_id: String,
    pub label: String,
    pub body: String,
}

#[derive(Debug, Clone, Deserialize, Type)]
pub struct SnippetForm {
    pub id: Option<String>,
    /// The vault a new snippet goes in; required without `id`, ignored with it.
    pub vault_id: Option<String>,
    pub label: String,
    pub body: String,
}

impl AppState {
    pub fn list_snippets(&self) -> Result<Vec<SnippetDto>> {
        self.with(|u| {
            Ok(u.vaults
                .iter()
                .flat_map(|o| o.vault.snippets().map(move |s| (o.vault.id(), s)))
                .map(|(v, s)| SnippetDto {
                    id: s.id.to_string(),
                    vault_id: v.to_string(),
                    label: s.label.clone(),
                    body: s.body.clone(),
                })
                .collect())
        })
    }

    pub fn save_snippet(&self, form: SnippetForm) -> Result<String> {
        let id = form.id.as_deref().map(parse_id).transpose()?;
        let label = form.label.trim().to_string();
        if label.is_empty() || label.chars().count() > LABEL_MAX {
            return Err(AppError::invalid("label must be 1 to 80 characters"));
        }
        if form.body.is_empty() || form.body.len() > BODY_MAX {
            return Err(AppError::invalid("body must be 1 to 64 KiB"));
        }
        self.with(|u| {
            let (vid, id) = match id {
                Some(id) => (
                    u.vaults
                        .find_snippet(id)?
                        .map(|(v, _)| v)
                        .ok_or_else(|| AppError::not_found("snippet"))?,
                    id,
                ),
                None => (
                    create_vault(form.vault_id.as_deref())?,
                    hopkeel_core::model::EntityId::new(),
                ),
            };
            // A new body (or a new snippet) is this device's own writing; a rename isn't.
            let wrote = u
                .vaults
                .vault(vid)?
                .snippet(id)
                .is_none_or(|s| s.body != form.body);
            // The hosts running it before this save, for carrying their approvals to the new body.
            let running = super::run_on_connect::running(u.vaults.vault(vid)?, id);
            u.vaults.vault_mut(vid)?.put_snippet(Snippet {
                id,
                slug: String::new(),
                label,
                body: form.body,
            })?;
            // Under this same lock: a host approved with the old body is approved with the new.
            if wrote {
                super::run_on_connect::snippet_saved(
                    &self.paths.trust,
                    u.vaults.vault(vid)?,
                    &running,
                )?;
            }
            Ok(id.to_string())
        })
    }

    pub fn delete_snippet(&self, id: String) -> Result<()> {
        let id = parse_id(&id)?;
        self.with(|u| {
            u.vaults.of_mut(id)?.delete_snippet(id)?;
            Ok(())
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_snippets(state: State<'_, Arc<AppState>>) -> Result<Vec<SnippetDto>> {
    blocking(state.inner(), move |s| s.list_snippets()).await
}

/// Returns the snippet id.
#[tauri::command]
#[specta::specta]
pub async fn save_snippet(state: State<'_, Arc<AppState>>, form: SnippetForm) -> Result<String> {
    blocking(state.inner(), move |s| s.save_snippet(form)).await
}

/// Refused with `Conflict` while a host or folder uses the snippet as its startup snippet.
#[tauri::command]
#[specta::specta]
pub async fn delete_snippet(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.delete_snippet(id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::hosts::{FolderSettingsForm, HostForm};
    use crate::state::test_support::*;

    fn form(label: &str, body: &str) -> SnippetForm {
        SnippetForm {
            vault_id: None,
            id: None,
            label: label.into(),
            body: body.into(),
        }
    }

    #[tokio::test]
    async fn save_validates_and_roundtrips() {
        let (_d, s) = unlocked().await;
        assert_eq!(
            s.save_snippet(form("", "ls").in_vault(&s))
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        assert_eq!(
            s.save_snippet(form(&"a".repeat(81), "ls").in_vault(&s))
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        assert_eq!(
            s.save_snippet(form("a", "").in_vault(&s)).unwrap_err().kind,
            "InvalidInput"
        );
        assert_eq!(
            s.save_snippet(form("a", &"x".repeat(64 * 1024 + 1)).in_vault(&s))
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        let id = s
            .save_snippet(form("Tail", "tail -f {{file:/var/log/syslog}}").in_vault(&s))
            .unwrap();
        let mut edit = form("Tail log", "tail -n 5 x").in_vault(&s);
        edit.id = Some(id.clone());
        assert_eq!(s.save_snippet(edit).unwrap(), id);
        let l = s.list_snippets().unwrap();
        assert_eq!((l.len(), l[0].label.as_str()), (1, "Tail log"));
    }

    #[tokio::test]
    async fn delete_snippet_refused_while_used_as_startup() {
        let (_d, s) = unlocked().await;
        let id = s
            .save_snippet(form("Hello", "echo hi").in_vault(&s))
            .unwrap();
        let host = s
            .save_host(HostForm {
                vault_id: pid(&s),
                id: None,
                label: "web".into(),
                hostname: "web.example.com".into(),
                port: None,
                username: None,
                folder: vec![],
                identity: None,
                no_identity: false,
                proxy: None,
                no_proxy: false,
                no_startup_snippet: false,
                jump: None,
                env: Default::default(),
                startup_snippet: Some(id.clone()),
                tags: vec![],
                terminal: None,
                detect_os: None,
                agent_forward: None,
                startup_seen: None,
            })
            .unwrap();
        let e = s.delete_snippet(id.clone()).unwrap_err();
        assert_eq!(e.kind, "Conflict");
        assert!(e.message.contains("web"), "{}", e.message);
        assert_eq!(s.list_snippets().unwrap().len(), 1);

        // A folder reference blocks too, and the message names it.
        let mut h = s.get_host(host).unwrap();
        h.startup_snippet = None;
        s.save_host(h).unwrap();
        s.save_folder_settings(
            pv(&s),
            vec!["prod".into()],
            FolderSettingsForm {
                startup_snippet: Some(id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let e = s.delete_snippet(id.clone()).unwrap_err();
        assert!(e.message.contains("prod"), "{}", e.message);

        s.save_folder_settings(pv(&s), vec!["prod".into()], FolderSettingsForm::default())
            .unwrap();
        s.delete_snippet(id).unwrap();
        assert!(s.list_snippets().unwrap().is_empty());
    }
}
