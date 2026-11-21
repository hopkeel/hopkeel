//! `hopkeel://` links (M3-R22). A link arrives as a launch argument (first launch, or forwarded
//! from a second launch by the single-instance plugin) or, on macOS, from the OS. It is parsed in
//! Rust (`hopkeel_core::deeplink`), and only the latest one is kept, waiting behind unlock. The UI
//! hears `LINK_EVENT` and takes it with `pending_deep_link`, which opens a screen prefilled: a
//! link never clones, connects, approves or runs anything without the user's click. No command
//! takes a link from the webview.
use std::sync::{Arc, Mutex};

use hopkeel_core::deeplink::{self, DeepLink};
use secrecy::ExposeSecret;
use serde::Serialize;
use specta::Type;
use tauri::State;

use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState};

/// A link was kept (take it with `pending_deep_link` once unlocked) or dropped (`LinkEvent`).
pub const LINK_EVENT: &str = "deep-link";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum LinkEvent {
    Ready,
    /// Refused whole; the reason is for a notice.
    Dropped {
        reason: String,
    },
}

/// What the UI opens for the pending link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum DeepLinkDto {
    /// Join team vault, prefilled. `invite` is the invite text (secret: it carries the code); Join
    /// sends it back through `join_vault`, which parses it again.
    Join {
        invite: String,
        url: String,
        admin: String,
    },
    /// Pair this device, cloning the personal vault from `url` (`ca`: the https server's CA
    /// certificate fingerprint, to compare with the PEM the user gives). No code in a link.
    Pair { url: String, ca: Option<String> },
    /// The connect confirm: "Open a session to <label> in <vault> (<target>, via <via>)?".
    Connect {
        vault_id: String,
        host_id: String,
        label: String,
        vault: String,
        /// `user@address[:port]`.
        target: String,
        /// The first jump host's label.
        via: Option<String>,
    },
    /// Nothing to open: "No host with this link in your vaults".
    Notice { message: String },
}

/// The latest link, parsed, or why the latest was refused; a newer one replaces it (one pending
/// connect confirm at most). A refusal is kept too: at cold start its `Dropped` event comes before
/// the window listens, so the notice is taken like a link once the UI is ready.
#[derive(Default)]
pub struct Links(Mutex<Option<std::result::Result<DeepLink, String>>>);

/// Hears what a link did: the app emits `LINK_EVENT`; tests record.
pub trait LinkSink {
    fn link(&self, e: &LinkEvent);
}

/// The `hopkeel:` launch arguments in `args` (the binary name first), each kept or dropped as a
/// link; other arguments are not links and are ignored.
pub fn handle_args(links: &Links, sink: &dyn LinkSink, args: &[String]) {
    for a in args.iter().skip(1) {
        if a.get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("hopkeel:"))
        {
            handle(links, sink, a);
        }
    }
}

/// Parses `url` and keeps it, or drops it with a notice.
pub fn handle(links: &Links, sink: &dyn LinkSink, url: &str) {
    match deeplink::parse(url) {
        Ok(l) => {
            *guard(&links.0) = Some(Ok(l));
            sink.link(&LinkEvent::Ready);
        }
        Err(e) => {
            let reason = e.to_string();
            *guard(&links.0) = Some(Err(reason.clone()));
            sink.link(&LinkEvent::Dropped { reason });
        }
    }
}

/// Emits `LINK_EVENT` to the window.
pub struct AppSink(pub tauri::AppHandle);

impl LinkSink for AppSink {
    fn link(&self, e: &LinkEvent) {
        let _ = tauri::Emitter::emit(&self.0, LINK_EVENT, e);
    }
}

/// Takes this launch's link (Linux, Windows: a launch argument) and, on macOS, the OS's. In
/// `tauri dev` on Linux and Windows the scheme is registered at runtime (a bundle registers it at
/// install).
pub fn listen(app: &tauri::AppHandle, state: &Arc<AppState>) {
    // Never `args()`: it panics on a non-UTF-8 argument. Such an argument is no link.
    let args: Vec<String> = std::env::args_os()
        .map(|a| a.into_string().unwrap_or_default())
        .collect();
    handle_args(&state.links, &AppSink(app.clone()), &args);
    #[cfg(all(debug_assertions, any(target_os = "linux", windows)))]
    {
        use tauri_plugin_deep_link::DeepLinkExt;
        let _ = app.deep_link().register_all();
    }
    #[cfg(target_os = "macos")]
    {
        use tauri_plugin_deep_link::DeepLinkExt;
        let (s, a) = (state.clone(), app.clone());
        app.deep_link().on_open_url(move |e| {
            for u in e.urls() {
                handle(&s.links, &AppSink(a.clone()), u.as_str());
            }
        });
    }
}

const NO_HOST: &str = "No host with this link in your vaults";

impl AppState {
    /// The pending link, taken. While locked it stays (`Locked`): it waits behind unlock. A
    /// connect link resolves only to a host in the named open vault, by both ids; anything else
    /// is a notice and nothing is dialled.
    pub fn pending_deep_link(&self) -> Result<Option<DeepLinkDto>> {
        // A new install's start screen takes a pair link (it opens Pair this device, prefilled);
        // every other link waits behind setup and unlock.
        if self.app_status() == super::vault::AppStatus::Setup {
            let mut held = guard(&self.links.0);
            return match held.take() {
                None => Ok(None),
                Some(Ok(DeepLink::Pair { url, ca })) => Ok(Some(DeepLinkDto::Pair { url, ca })),
                other => {
                    *held = other;
                    Err(AppError::new("Locked", "set up Hopkeel first"))
                }
            };
        }
        self.with(|u| {
            let l = match guard(&self.links.0).take() {
                None => return Ok(None),
                Some(Err(message)) => return Ok(Some(DeepLinkDto::Notice { message })),
                Some(Ok(l)) => l,
            };
            Ok(Some(match l {
                DeepLink::Join(t) => DeepLinkDto::Join {
                    invite: hopkeel_core::invite::invite_text(
                        &t.url,
                        t.ca.as_deref(),
                        &t.admin_fp,
                        &t.code,
                    )
                    .expose_secret()
                    .to_owned(),
                    url: t.url,
                    admin: t.admin_fp,
                },
                DeepLink::Pair { url, ca } => DeepLinkDto::Pair { url, ca },
                DeepLink::Connect { vault, host } => {
                    let found = u.vaults.get(vault).and_then(|o| {
                        let v = &o.vault;
                        let h = v.host(host)?;
                        let user = h.username.clone().or_else(|| {
                            v.identity_of(host)
                                .and_then(|i| v.identity(i))
                                .map(|i| i.username.clone())
                        });
                        let mut target = match user.filter(|u| !u.is_empty()) {
                            Some(u) => format!("{u}@{}", h.hostname),
                            None => h.hostname.clone(),
                        };
                        if let Some(p) = h.port.filter(|p| *p != 22) {
                            target.push_str(&format!(":{p}"));
                        }
                        let via = v
                            .resolve_host(host)
                            .ok()
                            .and_then(|r| r.jump.first().copied())
                            .and_then(|j| v.host(j))
                            .map(|j| j.label.clone());
                        Some(DeepLinkDto::Connect {
                            vault_id: vault.to_string(),
                            host_id: host.to_string(),
                            label: h.label.clone(),
                            vault: v.name().to_owned(),
                            target,
                            via,
                        })
                    });
                    found.unwrap_or_else(|| DeepLinkDto::Notice {
                        message: NO_HOST.into(),
                    })
                }
            }))
        })
    }
}

/// The pending `hopkeel://` link, resolved (`Locked` while locked: it waits).
#[tauri::command]
#[specta::specta]
pub async fn pending_deep_link(state: State<'_, Arc<AppState>>) -> Result<Option<DeepLinkDto>> {
    blocking(state.inner(), |s| s.pending_deep_link()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::vaults::tests::{app, bare, emitter, form, host};
    use hopkeel_core::model::EntityId;

    #[derive(Default)]
    struct Rec(Mutex<Vec<LinkEvent>>);
    impl LinkSink for Rec {
        fn link(&self, e: &LinkEvent) {
            guard(&self.0).push(e.clone());
        }
    }

    const PAIR_A: &str = "hopkeel://pair?v=1&url=ssh%3A%2F%2Fgit%40h.example%2Fa.git";

    fn args(a: &[&str]) -> Vec<String> {
        std::iter::once("hopkeel")
            .chain(a.iter().copied())
            .map(str::to_owned)
            .collect()
    }

    #[tokio::test]
    async fn link_while_locked_waits_for_unlock() {
        let (_d, s) = app().await;
        let rec = Rec::default();
        handle_args(&s.links, &rec, &args(&[PAIR_A]));
        assert_eq!(guard(&rec.0).clone(), vec![LinkEvent::Ready]);
        let keep = guard(&s.inner).take();
        assert_eq!(s.pending_deep_link().unwrap_err().kind, "Locked");
        *guard(&s.inner) = keep;
        assert_eq!(
            s.pending_deep_link().unwrap(),
            Some(DeepLinkDto::Pair {
                url: "ssh://git@h.example/a.git".into(),
                ca: None
            })
        );
        assert_eq!(s.pending_deep_link().unwrap(), None, "taken once");
    }

    /// At a new install's start screen only a pair link is taken (Pair this device opens,
    /// prefilled, and does nothing on its own); any other link waits behind setup.
    #[tokio::test]
    async fn pair_link_is_taken_at_the_start_screen() {
        let (_d, s) = crate::state::test_support::state();
        assert_eq!(s.app_status(), super::super::vault::AppStatus::Setup);
        handle_args(&s.links, &Rec::default(), &args(&["hopkeel://run?cmd=ls"]));
        assert_eq!(s.pending_deep_link().unwrap_err().kind, "Locked");
        handle_args(&s.links, &Rec::default(), &args(&[PAIR_A]));
        assert_eq!(
            s.pending_deep_link().unwrap(),
            Some(DeepLinkDto::Pair {
                url: "ssh://git@h.example/a.git".into(),
                ca: None
            })
        );
        assert_eq!(s.pending_deep_link().unwrap(), None, "taken once");
    }

    #[tokio::test]
    async fn oversized_or_unknown_links_are_dropped_with_a_notice() {
        let (_d, s) = app().await;
        let rec = Rec::default();
        let long = format!("{PAIR_A}&x={}", "A".repeat(5000));
        handle_args(
            &s.links,
            &rec,
            &args(&["hopkeel://run?cmd=ls", &long, "--verbose", "/tmp/file"]),
        );
        let ev = guard(&rec.0).clone();
        assert_eq!(ev.len(), 2, "non-links are ignored: {ev:?}");
        assert!(ev.iter().all(|e| matches!(e, LinkEvent::Dropped { .. })));
        // The latest refusal waits to be told, once.
        assert!(matches!(
            s.pending_deep_link().unwrap(),
            Some(DeepLinkDto::Notice { .. })
        ));
        assert_eq!(s.pending_deep_link().unwrap(), None);
    }

    /// A link refused at cold start emits `Dropped` before the window listens: its notice waits
    /// behind unlock like a kept link, and is told once.
    #[tokio::test]
    async fn link_refused_at_cold_start_is_told_once_ready() {
        let (_d, s) = app().await;
        handle_args(&s.links, &Rec::default(), &args(&["hopkeel://run?cmd=ls"]));
        let keep = guard(&s.inner).take();
        assert_eq!(s.pending_deep_link().unwrap_err().kind, "Locked");
        *guard(&s.inner) = keep;
        let Some(DeepLinkDto::Notice { message }) = s.pending_deep_link().unwrap() else {
            panic!("a notice");
        };
        assert!(message.contains("unknown action"), "{message}");
        assert_eq!(s.pending_deep_link().unwrap(), None, "once");
        // A kept link after it replaces the notice.
        handle_args(&s.links, &Rec::default(), &args(&["hopkeel://run?x"]));
        handle_args(&s.links, &Rec::default(), &args(&[PAIR_A]));
        assert!(matches!(
            s.pending_deep_link().unwrap(),
            Some(DeepLinkDto::Pair { .. })
        ));
    }

    /// The single-instance callback hands a second launch's argv to `handle_args`: the newest
    /// link replaces an older one (one pending confirm at most).
    #[tokio::test]
    async fn second_launch_forwards_to_running_instance() {
        let (_d, s) = app().await;
        let rec = Rec::default();
        handle_args(&s.links, &rec, &args(&[PAIR_A]));
        handle_args(
            &s.links,
            &rec,
            &args(&[PAIR_A.replace("a.git", "b.git").as_str()]),
        );
        assert_eq!(
            s.pending_deep_link().unwrap(),
            Some(DeepLinkDto::Pair {
                url: "ssh://git@h.example/b.git".into(),
                ca: None
            })
        );
    }

    #[tokio::test]
    async fn deep_link_join_opens_the_prefilled_screen_only() {
        let (_d, s) = app().await;
        let rec = Rec::default();
        let code = hopkeel_core::invite::InviteCode::generate();
        let fp = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let text = hopkeel_core::invite::invite_text("ssh://git@h.example/t.git", None, fp, &code);
        handle(&s.links, &rec, text.expose_secret());
        let before = s.list_vaults().unwrap().len();
        let Some(DeepLinkDto::Join { invite, url, admin }) = s.pending_deep_link().unwrap() else {
            panic!("a join screen");
        };
        assert_eq!(
            (url.as_str(), admin.as_str()),
            ("ssh://git@h.example/t.git", fp)
        );
        assert_eq!(invite, text.expose_secret());
        assert_eq!(s.list_vaults().unwrap().len(), before, "nothing cloned");
    }

    async fn vault_with_host(s: &Arc<AppState>) -> (String, String) {
        let (r, url) = bare();
        std::mem::forget(r);
        let v = s
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let mut f = host(&v.id, "db");
        f.username = Some("deploy".into());
        let h = s.save_host(f).unwrap();
        (v.id, h)
    }

    #[tokio::test]
    async fn connect_link_needs_confirm_before_dialling() {
        let (_d, s) = app().await;
        let (v, h) = vault_with_host(&s).await;
        let rec = Rec::default();
        handle(&s.links, &rec, &format!("hopkeel://connect/{v}/{h}"));
        let got = s.pending_deep_link().unwrap().unwrap();
        assert_eq!(
            got,
            DeepLinkDto::Connect {
                vault_id: v,
                host_id: h,
                label: "db".into(),
                vault: "Platform".into(),
                target: "deploy@db.example.com".into(),
                via: None,
            }
        );
        assert!(guard(&s.sessions).is_empty(), "nothing dialled");
    }

    #[tokio::test]
    async fn connect_link_with_wrong_vault_dials_nothing() {
        let (_d, s) = app().await;
        let (_v, h) = vault_with_host(&s).await;
        let personal = s.with(|u| Ok(u.vaults.personal().id())).unwrap();
        let rec = Rec::default();
        for vault in [personal, EntityId::new()] {
            handle(&s.links, &rec, &format!("hopkeel://connect/{vault}/{h}"));
            assert_eq!(
                s.pending_deep_link().unwrap(),
                Some(DeepLinkDto::Notice {
                    message: NO_HOST.into()
                })
            );
        }
        assert!(guard(&s.sessions).is_empty());
    }

    #[tokio::test]
    async fn connect_link_for_unknown_host_dials_nothing() {
        let (_d, s) = app().await;
        let (v, h) = vault_with_host(&s).await;
        let rec = Rec::default();
        handle(
            &s.links,
            &rec,
            &format!("hopkeel://connect/{v}/{}", EntityId::new()),
        );
        assert_eq!(
            s.pending_deep_link().unwrap(),
            Some(DeepLinkDto::Notice {
                message: NO_HOST.into()
            })
        );
        // A deleted host is unknown too.
        s.delete_host(h.clone()).unwrap();
        handle(&s.links, &rec, &format!("hopkeel://connect/{v}/{h}"));
        assert!(matches!(
            s.pending_deep_link().unwrap(),
            Some(DeepLinkDto::Notice { .. })
        ));
        assert!(guard(&s.sessions).is_empty());
    }
}
