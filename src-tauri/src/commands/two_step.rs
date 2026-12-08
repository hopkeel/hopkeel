//! Two-step unlock (Task 32): the one-time code after the passphrase, and its setup in Settings › Security.
use std::sync::Arc;
use std::time::{Duration, Instant};

use hopkeel_core::crypto::{qr_matrix, KeyStore, UnlockCode};
use hopkeel_core::CoreError;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;
use zeroize::Zeroizing;

use crate::commands::totp::unix_now;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState, CodeLimit};

/// Wrong codes allowed before the first lockout.
const FREE_TRIES: u32 = 5;
const LOCKOUT_FIRST: u64 = 30;
const LOCKOUT_MAX: u64 = 300;
/// Wrong codes in one `NeedsCode` before the key store is dropped and the passphrase is asked again.
const MAX_FAILURES: u32 = 10;

/// The answer to a submitted unlock code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum CodeOutcome {
    Unlocked,
    Wrong,
    /// Too many wrong codes: try again in this many seconds.
    LockedOut(u32),
    /// Too many wrong codes in all: the key store was dropped; enter the passphrase again.
    StartOver,
}

/// The setup key text, shown only during setup. Zeroized when dropped; tauri's serialized copy is not (as
/// `RecoveryText`).
#[derive(Type)]
#[specta(transparent)]
pub struct KeyText(#[specta(type = String)] Zeroizing<String>);

impl Serialize for KeyText {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

/// What the setup panel shows: the key grouped in fours and the scan code's modules (row-major, true = dark).
#[derive(Serialize, Type)]
pub struct TwoStepSetup {
    pub key: KeyText,
    pub qr_width: u32,
    pub qr_dark: Vec<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Type)]
pub struct TwoStepStatus {
    pub on: bool,
    /// Unix seconds; null when off or when the file cannot be read.
    pub set_up_at: Option<f64>,
}

/// How turning two-step off is proven.
#[derive(Deserialize, Type)]
#[serde(tag = "type", content = "value")]
pub enum TwoStepProof {
    Code(String),
    Passphrase(String),
}

fn check_code(code: &str) -> Result<()> {
    if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(AppError::invalid("the code is 6 digits"))
    }
}

fn wrong_code() -> AppError {
    AppError::new("WrongCode", "That code is not correct")
}

/// "JBSW Y3DP …": easier to type from the screen.
fn grouped(key: &SecretString) -> Zeroizing<String> {
    let k = key.expose_secret();
    let mut out = Zeroizing::new(String::with_capacity(k.len() + k.len() / 4));
    for (i, c) in k.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

impl AppState {
    /// Verify the one-time code in `NeedsCode` (±1 step, replay refused). `unix` is for the code, `mono` for the
    /// lockout (a clock change cannot shorten it). A correct code persists the used step before unlocking; if that
    /// write fails the app stays in `NeedsCode` (fail closed).
    pub fn submit_unlock_code(
        &self,
        code: String,
        unix: u64,
        mono: Instant,
    ) -> Result<CodeOutcome> {
        let code = Zeroizing::new(code);
        check_code(&code)?;
        let _writer = guard(&self.key_file_lock);
        // Held until `inner` is set: `lock` clears `needs_code` first, so it either wins (no key store here) or waits
        // and then locks what this unlocked.
        let mut nc = guard(&self.needs_code);
        let Some(p) = nc.as_mut() else {
            return Err(AppError::locked());
        };
        let mut limit = guard(&self.code_limit);
        if let Some(left) = limit.until.and_then(|u| u.checked_duration_since(mono)) {
            if !left.is_zero() {
                return Ok(CodeOutcome::LockedOut(secs_up(left)));
            }
        }
        if p.code.accept(&code, unix) {
            p.code.save(&self.paths.keys, &p.keys)?;
            *limit = CodeLimit::default();
            drop(limit);
            let Some(p) = nc.take() else {
                return Err(AppError::locked());
            };
            #[cfg(test)]
            if let Some((parked, resume)) = guard(&self.hooks.park_submit).take() {
                let _ = parked.send(());
                let _ = resume.recv();
            }
            self.open_unlocked(p.keys)?;
            drop(nc);
            return Ok(CodeOutcome::Unlocked);
        }
        limit.streak += 1;
        p.failures += 1;
        let wait = (limit.streak >= FREE_TRIES)
            .then(|| (LOCKOUT_FIRST << (limit.streak - FREE_TRIES).min(4)).min(LOCKOUT_MAX));
        if let Some(w) = wait {
            limit.until = Some(mono + Duration::from_secs(w));
        }
        if p.failures >= MAX_FAILURES {
            nc.take();
            return Ok(CodeOutcome::StartOver);
        }
        Ok(wait.map_or(CodeOutcome::Wrong, |w| CodeOutcome::LockedOut(secs(w))))
    }

    pub fn two_step_status(&self) -> Result<TwoStepStatus> {
        let on = self.with(|_| Ok(UnlockCode::is_on(&self.paths.keys)?))?;
        let set_up_at = if on {
            self.with(|u| Ok(UnlockCode::load(&self.paths.keys, &u.keys).ok()))?
                .map(|c| c.set_up_at() as f64)
        } else {
            None
        };
        Ok(TwoStepStatus { on, set_up_at })
    }

    /// A fresh key, held in memory until `confirm_two_step_setup`. Replaces any setup in progress.
    pub fn begin_two_step_setup(&self, now: u64) -> Result<TwoStepSetup> {
        let name = self.with(|u| Ok(u.keys.device_name().to_owned()))?;
        if UnlockCode::is_on(&self.paths.keys)? {
            return Err(AppError::new("Conflict", "two-step unlock is already on"));
        }
        let code = UnlockCode::generate(now);
        let qr = qr_matrix(code.uri(&name).expose_secret().as_bytes())?;
        let key = KeyText(grouped(&code.secret_base32()));
        *guard(&self.two_step_setup) = Some(code);
        Ok(TwoStepSetup {
            key,
            qr_width: u32::try_from(qr.width).unwrap_or(0),
            qr_dark: qr.dark,
        })
    }

    /// Writes `unlock-totp.age` only if `code` is valid for the key being set up; its step is recorded so the same
    /// code cannot unlock later. A wrong code keeps the setup open.
    pub fn confirm_two_step_setup(&self, code: String, now: u64) -> Result<()> {
        let code = Zeroizing::new(code);
        check_code(&code)?;
        let _writer = guard(&self.key_file_lock);
        let mut setup = guard(&self.two_step_setup);
        let Some(pending) = setup.as_mut() else {
            return Err(AppError::new("Conflict", "no two-step setup in progress"));
        };
        if !pending.accept(&code, now) {
            return Err(wrong_code());
        }
        self.with(|u| Ok(pending.save(&self.paths.keys, &u.keys)?))?;
        setup.take();
        Ok(())
    }

    pub fn cancel_two_step_setup(&self) {
        guard(&self.two_step_setup).take();
    }

    /// Removes `unlock-totp.age` after a current code (replay refused) or the passphrase. Unlocked only.
    pub fn turn_off_two_step(&self, proof: TwoStepProof, now: u64) -> Result<()> {
        let _writer = guard(&self.key_file_lock);
        match proof {
            TwoStepProof::Code(code) => {
                let code = Zeroizing::new(code);
                check_code(&code)?;
                self.with(|u| {
                    let mut c = UnlockCode::load(&self.paths.keys, &u.keys)?;
                    if c.accept(&code, now) {
                        Ok(())
                    } else {
                        Err(wrong_code())
                    }
                })?;
            }
            TwoStepProof::Passphrase(p) => {
                let p = SecretString::from(p);
                self.with(|_| Ok(()))?;
                KeyStore::unlock(&self.paths.keys, &p).map_err(|e| match e {
                    CoreError::WrongPassphrase => {
                        AppError::new("WrongPassphrase", "That passphrase is not correct")
                    }
                    e => e.into(),
                })?;
            }
        }
        Ok(UnlockCode::remove(&self.paths.keys)?)
    }
}

fn secs(s: u64) -> u32 {
    u32::try_from(s).unwrap_or(u32::MAX)
}

/// Whole seconds, rounded up, so "0 s" is never shown while still locked.
fn secs_up(d: Duration) -> u32 {
    secs(d.as_secs() + u64::from(d.subsec_nanos() > 0))
}

/// The one-time code after the passphrase (two-step unlock). Only in `NeedsCode`.
#[tauri::command]
#[specta::specta]
pub async fn submit_unlock_code(
    state: State<'_, Arc<AppState>>,
    code: String,
) -> Result<CodeOutcome> {
    let out = blocking(state.inner(), move |s| {
        s.submit_unlock_code(code, unix_now(), Instant::now())
    })
    .await?;
    state.inner().spawn_backfill_accounts();
    Ok(out)
}

#[tauri::command]
#[specta::specta]
pub async fn two_step_status(state: State<'_, Arc<AppState>>) -> Result<TwoStepStatus> {
    blocking(state.inner(), move |s| s.two_step_status()).await
}

/// Starts turning two-step unlock on: a new key, shown only now.
#[tauri::command]
#[specta::specta]
pub async fn begin_two_step_setup(state: State<'_, Arc<AppState>>) -> Result<TwoStepSetup> {
    blocking(state.inner(), move |s| s.begin_two_step_setup(unix_now())).await
}

#[tauri::command]
#[specta::specta]
pub async fn confirm_two_step_setup(state: State<'_, Arc<AppState>>, code: String) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.confirm_two_step_setup(code, unix_now())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_two_step_setup(state: State<'_, Arc<AppState>>) -> Result<()> {
    state.cancel_two_step_setup();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn turn_off_two_step(state: State<'_, Arc<AppState>>, proof: TwoStepProof) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.turn_off_two_step(proof, unix_now())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::vault::AppStatus;
    use crate::state::test_support::unlocked;
    use hopkeel_core::totp::{code_at, parse};

    const NOW: u64 = 1_800_000_000;
    const PASS: &str = "correct horse battery";

    /// Monotonic time `t - NOW` seconds after a fixed start, so lockouts follow the test's clock.
    fn submit(s: &AppState, code: impl Into<String>, t: u64) -> Result<CodeOutcome> {
        static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let base = *BASE.get_or_init(Instant::now);
        s.submit_unlock_code(code.into(), t, base + Duration::from_secs(t - NOW))
    }

    /// Turns two-step on; returns the code an authenticator app shows at `t`.
    fn enable(s: &AppState) -> impl Fn(u64) -> String {
        let setup = s.begin_two_step_setup(NOW).unwrap();
        let p = parse(&setup.key.0).unwrap();
        let code = move |t: u64| code_at(&p.secret, &p.params, t);
        s.confirm_two_step_setup(code(NOW), NOW).unwrap();
        code
    }

    #[tokio::test]
    async fn setup_writes_only_after_a_valid_code_and_cancel_discards() {
        let (_d, s) = unlocked().await;
        assert!(!s.two_step_status().unwrap().on);
        let setup = s.begin_two_step_setup(NOW).unwrap();
        assert_eq!(setup.key.0.len(), 32 + 7, "grouped in fours");
        assert_eq!(
            setup.qr_dark.len(),
            (setup.qr_width * setup.qr_width) as usize
        );
        let p = parse(&setup.key.0).unwrap();
        let e = s.confirm_two_step_setup("000000".into(), NOW).unwrap_err();
        assert_eq!(e.kind, "WrongCode");
        assert!(
            !s.two_step_status().unwrap().on,
            "a wrong code writes nothing"
        );
        assert_eq!(
            s.confirm_two_step_setup("12345".into(), NOW)
                .unwrap_err()
                .kind,
            "InvalidInput"
        );

        s.cancel_two_step_setup();
        let good = code_at(&p.secret, &p.params, NOW);
        assert_eq!(
            s.confirm_two_step_setup(good, NOW).unwrap_err().kind,
            "Conflict",
            "the cancelled key is gone"
        );
        assert!(!s.two_step_status().unwrap().on);

        let _code = enable(&s);
        let st = s.two_step_status().unwrap();
        assert!(st.on);
        assert_eq!(st.set_up_at, Some(NOW as f64));
        assert_eq!(
            s.begin_two_step_setup(NOW).err().unwrap().kind,
            "Conflict",
            "already on"
        );
    }

    #[tokio::test]
    async fn unlock_goes_straight_in_without_the_file_and_to_needs_code_with_it() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        s.lock().await.unwrap();
        assert_eq!(s.unlock(PASS.into()).unwrap(), AppStatus::Unlocked);
        let code = enable(&s);
        s.lock().await.unwrap();
        assert_eq!(s.unlock(PASS.into()).unwrap(), AppStatus::NeedsCode);
        assert_eq!(s.app_status(), AppStatus::NeedsCode);

        // Nothing behind the passphrase is reachable.
        for kind in [
            s.vault_info().err().map(|e| e.kind),
            s.list_hosts().err().map(|e| e.kind),
            s.list_views().err().map(|e| e.kind),
            s.recent_hosts().err().map(|e| e.kind),
            s.list_keys().err().map(|e| e.kind),
            s.list_known_hosts().err().map(|e| e.kind),
            s.passphrase_age_days().err().map(|e| e.kind),
            s.two_step_status().err().map(|e| e.kind),
            s.begin_two_step_setup(NOW).err().map(|e| e.kind),
            s.known_hosts().err().map(|e| e.kind),
            s.totp_code(crate::commands::totp::TotpTarget::Folder {
                vault_id: hopkeel_core::model::EntityId::new().to_string(),
                path: vec![],
            })
            .err()
            .map(|e| e.kind),
        ] {
            assert_eq!(kind.as_deref(), Some("Locked"));
        }
        // Sessions: neither SSH nor the local shell starts.
        let (on_data, on_event): (
            crate::commands::session::Sink<Vec<u8>>,
            crate::commands::session::Sink<crate::commands::session::SessionEvent>,
        ) = (Arc::new(|_| {}), Arc::new(|_| {}));
        let e = s
            .connect(
                Arc::new(crate::state::test_support::RecordingEmitter::default()),
                None,
                Some("me@example.invalid".into()),
                80,
                24,
                true,
                on_data.clone(),
                on_event.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Locked");
        let e = s
            .open_local(80, 24, None, vec![], None, on_data, on_event)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Locked");
        assert!(guard(&s.sessions).is_empty());
        assert!(!guard(&s.prompts).open, "prompts stay closed");

        // A correct code unlocks; the step is persisted so replaying it fails after a re-lock.
        let c = code(NOW + 30);
        assert_eq!(
            submit(&s, c.clone(), NOW + 30).unwrap(),
            CodeOutcome::Unlocked
        );
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        assert!(s.vault_info().is_ok());
        s.lock().await.unwrap();
        assert_eq!(s.unlock(PASS.into()).unwrap(), AppStatus::NeedsCode);
        assert_eq!(submit(&s, c, NOW + 30).unwrap(), CodeOutcome::Wrong);
        assert_eq!(
            submit(&s, code(NOW + 60), NOW + 60).unwrap(),
            CodeOutcome::Unlocked
        );
        // Lock while waiting for a code drops the key store.
        s.lock().await.unwrap();
        s.unlock(PASS.into()).unwrap();
        s.lock().await.unwrap();
        assert_eq!(s.app_status(), AppStatus::Locked);
        assert_eq!(submit(&s, "123456", NOW).unwrap_err().kind, "Locked");
    }

    #[tokio::test]
    async fn wrong_codes_back_off_then_start_over_and_success_resets() {
        let (_d, s) = unlocked().await;
        let code = enable(&s);
        s.lock().await.unwrap();
        s.unlock(PASS.into()).unwrap();
        let mut t = NOW + 1000;
        let wrong = |t: u64| submit(&s, "000000", t).unwrap();
        // shortcut: assumes "000000" is not the code at these times (1 in a million per step).
        for _ in 0..4 {
            assert_eq!(wrong(t), CodeOutcome::Wrong);
        }
        assert_eq!(wrong(t), CodeOutcome::LockedOut(30));
        assert_eq!(wrong(t + 10), CodeOutcome::LockedOut(20), "not counted");
        for want in [60, 120, 240, 300] {
            t += 400;
            assert_eq!(wrong(t), CodeOutcome::LockedOut(want));
        }
        t += 400;
        assert_eq!(wrong(t), CodeOutcome::StartOver, "10 failures");
        assert_eq!(s.app_status(), AppStatus::Locked);

        // The 10th failure also locks out: re-entering the passphrase at once does not get a try, even a correct code.
        s.unlock(PASS.into()).unwrap();
        assert_eq!(submit(&s, code(t), t).unwrap(), CodeOutcome::LockedOut(300));
        // The streak survives the passphrase re-entry: the next wrong code is locked out again.
        t += 300;
        assert_eq!(
            submit(&s, "000000", t).unwrap(),
            CodeOutcome::LockedOut(300)
        );
        t += 300;
        assert_eq!(submit(&s, code(t), t).unwrap(), CodeOutcome::Unlocked);
        s.lock().await.unwrap();
        s.unlock(PASS.into()).unwrap();
        assert_eq!(
            submit(&s, "000000", t + 30).unwrap(),
            CodeOutcome::Wrong,
            "success reset the streak"
        );
    }

    /// M2: unlock runs only while `Locked` or `NeedsCode`; a second passphrase submit keeps the code wait as it is.
    #[tokio::test]
    async fn a_second_unlock_keeps_the_code_wait() {
        let (_d, s) = unlocked().await;
        assert_eq!(s.unlock(PASS.into()).unwrap_err().kind, "Conflict");
        let _code = enable(&s);
        s.lock().await.unwrap();
        assert_eq!(s.unlock(PASS.into()).unwrap(), AppStatus::NeedsCode);
        assert_eq!(
            submit(&s, "000000", NOW + 1000).unwrap(),
            CodeOutcome::Wrong
        );
        assert_eq!(s.unlock(PASS.into()).unwrap(), AppStatus::NeedsCode);
        assert_eq!(
            guard(&s.needs_code).as_ref().map(|n| n.failures),
            Some(1),
            "not reset"
        );
        assert_eq!(
            s.unlock("wrong".into()).unwrap_err().kind,
            "WrongPassphrase"
        );
        assert_eq!(s.app_status(), AppStatus::NeedsCode);
    }

    #[tokio::test]
    async fn a_damaged_file_fails_closed() {
        let (_d, s) = unlocked().await;
        let _code = enable(&s);
        s.lock().await.unwrap();
        std::fs::write(s.paths.keys.join("unlock-totp.age"), b"junk").unwrap();
        let e = s.unlock(PASS.into()).unwrap_err();
        assert_eq!(e.kind, "UnlockCodeDamaged");
        assert_eq!(e.message, "two-step data damaged; use your recovery key");
        assert_eq!(s.app_status(), AppStatus::Locked);
    }

    #[tokio::test]
    async fn recovery_works_without_a_code_and_turns_two_step_off() {
        let (_d, s) = crate::state::test_support::state();
        let rk = s.setup(PASS.into(), "test".into()).unwrap();
        let _code = enable(&s);
        s.lock().await.unwrap();
        assert_eq!(s.unlock(PASS.into()).unwrap(), AppStatus::NeedsCode);
        let r = s
            .recover(
                serde_json::to_value(&rk)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned(),
                "new passphrase!".into(),
                String::new(),
            )
            .unwrap();
        assert!(r.two_step_turned_off);
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        assert!(!s.two_step_status().unwrap().on);
        s.lock().await.unwrap();
        assert_eq!(
            s.unlock("new passphrase!".into()).unwrap(),
            AppStatus::Unlocked
        );
    }

    #[tokio::test]
    async fn turning_off_needs_a_current_code_or_the_passphrase() {
        let (_d, s) = unlocked().await;
        let code = enable(&s);
        let off = |p: TwoStepProof, t: u64| s.turn_off_two_step(p, t);
        assert_eq!(
            off(TwoStepProof::Code("000000".into()), NOW + 30)
                .unwrap_err()
                .kind,
            "WrongCode"
        );
        assert_eq!(
            off(TwoStepProof::Code(code(NOW)), NOW).unwrap_err().kind,
            "WrongCode",
            "the confirm code cannot be replayed"
        );
        assert_eq!(
            off(TwoStepProof::Passphrase("nope".into()), NOW)
                .unwrap_err()
                .kind,
            "WrongPassphrase"
        );
        assert!(s.two_step_status().unwrap().on);
        off(TwoStepProof::Code(code(NOW + 30)), NOW + 30).unwrap();
        assert!(!s.two_step_status().unwrap().on);

        let _code = enable(&s);
        off(TwoStepProof::Passphrase(PASS.into()), NOW).unwrap();
        assert!(!s.two_step_status().unwrap().on);

        s.lock().await.unwrap();
        assert_eq!(
            off(TwoStepProof::Passphrase(PASS.into()), NOW)
                .unwrap_err()
                .kind,
            "Locked"
        );
    }

    /// I1: a recovery whose re-seal fails, started from `NeedsCode`, must not leave the two-step file (sealed to the
    /// replaced device key) or the old key store behind: the new passphrase unlocks and recovering again repairs it.
    #[tokio::test]
    async fn recovery_with_a_failed_reseal_does_not_lock_out() {
        use std::sync::atomic::Ordering::SeqCst;
        let (_d, s) = crate::state::test_support::state();
        let rk = s.setup(PASS.into(), "test".into()).unwrap();
        let rk = serde_json::to_value(&rk)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        let sid = s
            .with(|u| {
                let to = [u.keys.device_recipient(), u.keys.recovery_recipient()];
                Ok(u.vaults
                    .personal_mut()
                    .put_secret("s3cret".to_owned().into(), &to)?
                    .0)
            })
            .unwrap();
        let _code = enable(&s);
        s.lock().await.unwrap();
        assert_eq!(s.unlock(PASS.into()).unwrap(), AppStatus::NeedsCode);
        s.hooks.fail_reseal.store(true, SeqCst);
        assert!(s
            .recover(rk.clone(), "new passphrase!".into(), String::new())
            .is_err());
        assert_eq!(s.app_status(), AppStatus::Locked, "old key store dropped");
        assert_eq!(
            s.unlock("new passphrase!".into()).unwrap(),
            AppStatus::Unlocked,
            "no UnlockCodeDamaged"
        );
        s.lock().await.unwrap();
        s.hooks.fail_reseal.store(false, SeqCst);
        s.recover(rk, "another passphrase".into(), String::new())
            .unwrap();
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        let plain = s
            .with(|u| Ok(u.vaults.personal().get_secret(sid, &u.keys)?))
            .unwrap();
        assert_eq!(plain.expose_secret(), "s3cret");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_symlinked_file_is_refused_at_unlock() {
        let (d, s) = unlocked().await;
        s.lock().await.unwrap();
        let target = d.path().join("elsewhere");
        std::fs::write(&target, b"x").unwrap();
        std::os::unix::fs::symlink(&target, s.paths.keys.join("unlock-totp.age")).unwrap();
        assert!(s.unlock(PASS.into()).is_err());
        assert_eq!(s.app_status(), AppStatus::Locked);
    }

    #[tokio::test]
    async fn recovery_reports_but_survives_a_failed_two_step_cleanup() {
        let (_d, s) = crate::state::test_support::state();
        let rk = s.setup(PASS.into(), "test".into()).unwrap();
        let sid = s
            .with(|u| {
                let to = [u.keys.device_recipient(), u.keys.recovery_recipient()];
                Ok(u.vaults
                    .personal_mut()
                    .put_secret("s3cret".to_owned().into(), &to)?
                    .0)
            })
            .unwrap();
        s.lock().await.unwrap();
        // A directory in its place cannot be removed with remove_file.
        let f = s.paths.keys.join("unlock-totp.age");
        std::fs::create_dir(&f).unwrap();
        std::fs::write(f.join("x"), b"x").unwrap();
        let r = s
            .recover(
                serde_json::to_value(&rk)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned(),
                "new passphrase!".into(),
                String::new(),
            )
            .unwrap();
        assert!(r.two_step_turned_off);
        assert!(r.two_step_cleanup_failed);
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        // The vault was still re-sealed to the new device key.
        let plain = s
            .with(|u| Ok(u.vaults.personal().get_secret(sid, &u.keys)?))
            .unwrap();
        assert_eq!(plain.expose_secret(), "s3cret");
    }

    /// M3: the lock command waits for `needs_code` (held by a code submit) on the blocking pool, so the async runtime
    /// keeps running. On this single-threaded runtime an inline wait would stop the ticker below.
    #[tokio::test]
    async fn lock_waits_off_the_async_runtime() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (held_tx, held) = std::sync::mpsc::channel();
        let holder = {
            let s = s.clone();
            std::thread::spawn(move || {
                let _g = guard(&s.needs_code);
                held_tx.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(300));
            })
        };
        held.recv().unwrap();
        let ticks = Arc::new(AtomicU32::new(0));
        let ticker = {
            let ticks = ticks.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    ticks.fetch_add(1, SeqCst);
                }
            })
        };
        s.lock_app().await.unwrap();
        ticker.abort();
        holder.join().unwrap();
        assert!(ticks.load(SeqCst) >= 5, "ticks: {}", ticks.load(SeqCst));
        assert_eq!(s.app_status(), AppStatus::Locked);
    }

    /// `lock` arriving while a correct code is being accepted ends locked. Forced interleaving: the submit is parked
    /// after it took the key store and before it sets `inner`; `lock` then starts. With `needs_code` cleared first,
    /// `lock` waits for the submit and then locks what it opened. Had `lock` cleared `inner` first, it would get past
    /// its first step while the submit is parked (`lock_steps` = 1) and the submit would then leave it `Unlocked`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn lock_racing_a_correct_code_ends_locked() {
        use std::sync::atomic::Ordering::SeqCst;
        use std::sync::mpsc::channel;
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let code = enable(&s);
        s.lock().await.unwrap();
        s.unlock(PASS.into()).unwrap();
        let (parked_tx, parked) = channel();
        let (resume, resume_rx) = channel();
        *guard(&s.hooks.park_submit) = Some((parked_tx, resume_rx));
        let steps_before = s.hooks.lock_steps.load(SeqCst);

        let sub = {
            let (s, c) = (s.clone(), code(NOW + 30));
            tokio::task::spawn_blocking(move || submit(&s, c, NOW + 30))
        };
        tokio::task::spawn_blocking(move || parked.recv())
            .await
            .unwrap()
            .unwrap();
        let locker = {
            let s = s.clone();
            tokio::spawn(async move { s.lock_app().await })
        };
        // An `inner`-first lock gets past its first step now (the submit does not hold `inner`): wait until it has, so
        // that order deterministically ends `Unlocked`. This order cannot (the submit holds `needs_code`), so the wait
        // runs out after 200 ms with `lock` blocked before its first step.
        let deadline = Instant::now() + Duration::from_millis(200);
        while s.hooks.lock_steps.load(SeqCst) == steps_before && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let lock_got_ahead = s.hooks.lock_steps.load(SeqCst) != steps_before;
        resume.send(()).unwrap();
        assert_eq!(sub.await.unwrap().unwrap(), CodeOutcome::Unlocked);
        locker.await.unwrap().unwrap();
        assert_eq!(
            s.app_status(),
            AppStatus::Locked,
            "lock got past its first step while the submit was parked: {lock_got_ahead}"
        );
        assert!(!lock_got_ahead, "lock must wait for the submit");
        assert!(s.vault_info().is_err());
    }
}
