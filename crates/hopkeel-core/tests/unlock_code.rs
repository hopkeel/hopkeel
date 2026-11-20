// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]

use std::fs;

use hopkeel_core::crypto::{qr_matrix, KeyStore, RecoveryKey, UnlockCode, UNLOCK_CODE_FILE};
use hopkeel_core::totp::{code_at, parse};
use hopkeel_core::CoreError;
use secrecy::{ExposeSecret, SecretString};
use tempfile::TempDir;

const WF: u8 = 10;
const NOW: u64 = 1_800_000_000;

fn pass(s: &str) -> SecretString {
    SecretString::from(s.to_owned())
}

fn new_store(d: &TempDir) -> (KeyStore, RecoveryKey) {
    KeyStore::create_with_work_factor(d.path(), &pass("hunter2"), "laptop", WF).unwrap()
}

/// The code an authenticator app would show for `c` at `t`.
fn app_code(c: &UnlockCode, t: u64) -> String {
    let p = parse(c.uri("laptop").expose_secret()).unwrap();
    code_at(&p.secret, &p.params, t)
}

#[test]
fn generated_key_is_160_bits_and_the_uri_round_trips() {
    let c = UnlockCode::generate(NOW);
    assert_eq!(
        c.secret_base32().expose_secret().len(),
        32,
        "20 bytes in base32"
    );
    let uri = c.uri("my laptop/ü");
    let u = uri.expose_secret();
    assert!(u.starts_with("otpauth://totp/Hopkeel:my%20laptop%2F%C3%BC?secret="));
    assert!(u.contains("issuer=Hopkeel"));
    let p = parse(u).unwrap();
    assert_eq!(p.label.as_deref(), Some("Hopkeel:my laptop/ü"));
    assert_eq!(
        (p.params.digits(), p.params.period()),
        (6, 30),
        "the app defaults"
    );
    assert_ne!(
        UnlockCode::generate(NOW).secret_base32().expose_secret(),
        c.secret_base32().expose_secret()
    );
}

#[test]
fn accept_takes_a_current_code_once_and_refuses_replay() {
    let mut c = UnlockCode::generate(NOW);
    let code = app_code(&c, NOW);
    assert!(!c.accept("000000x", NOW));
    assert!(c.accept(&code, NOW));
    assert!(!c.accept(&code, NOW), "the same code twice is a replay");
    assert!(c.accept(&app_code(&c, NOW + 30), NOW + 30));
    // ±1 step window
    assert!(c.accept(&app_code(&c, NOW + 90), NOW + 120));
    assert!(!c.accept(&app_code(&c, NOW + 300), NOW + 360));
}

#[test]
fn off_until_saved_then_persisted_with_the_last_step() {
    let d = tempfile::tempdir().unwrap();
    let (ks, _) = new_store(&d);
    assert!(!UnlockCode::is_on(d.path()).unwrap());

    let mut c = UnlockCode::generate(NOW);
    let code = app_code(&c, NOW);
    assert!(c.accept(&code, NOW));
    c.save(d.path(), &ks).unwrap();
    assert!(UnlockCode::is_on(d.path()).unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(d.path().join(UNLOCK_CODE_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let mut back = UnlockCode::load(d.path(), &ks).unwrap();
    assert_eq!(back.set_up_at(), NOW);
    assert!(
        !back.accept(&code, NOW),
        "last_used_step survived the round trip"
    );
    assert!(back.accept(&app_code(&back, NOW + 30), NOW + 30));
    // Only the live file, no temps.
    let names: Vec<_> = fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.contains("unlock-totp"))
        .collect();
    assert_eq!(names, [UNLOCK_CODE_FILE]);

    UnlockCode::remove(d.path()).unwrap();
    assert!(!UnlockCode::is_on(d.path()).unwrap());
}

#[test]
fn a_damaged_or_foreign_file_fails_closed() {
    let d = tempfile::tempdir().unwrap();
    let (ks, _) = new_store(&d);
    let f = d.path().join(UNLOCK_CODE_FILE);

    fs::write(&f, b"garbage").unwrap();
    assert!(UnlockCode::is_on(d.path()).unwrap(), "present means on");
    assert!(matches!(
        UnlockCode::load(d.path(), &ks),
        Err(CoreError::UnlockCodeDamaged)
    ));

    // Sealed to another device's key.
    let d2 = tempfile::tempdir().unwrap();
    let (other, _) = new_store(&d2);
    UnlockCode::generate(NOW).save(d2.path(), &other).unwrap();
    fs::copy(d2.path().join(UNLOCK_CODE_FILE), &f).unwrap();
    assert!(matches!(
        UnlockCode::load(d.path(), &ks),
        Err(CoreError::UnlockCodeDamaged)
    ));
    assert_eq!(
        CoreError::UnlockCodeDamaged.to_string(),
        "two-step data damaged; use your recovery key"
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_file_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let (ks, _) = new_store(&d);
    let target = d.path().join("elsewhere");
    fs::write(&target, b"x").unwrap();
    std::os::unix::fs::symlink(&target, d.path().join(UNLOCK_CODE_FILE)).unwrap();
    assert!(UnlockCode::is_on(d.path()).is_err());
    assert!(UnlockCode::load(d.path(), &ks).is_err());
    assert!(UnlockCode::generate(NOW).save(d.path(), &ks).is_err());
    assert!(UnlockCode::remove(d.path()).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"x", "the target is untouched");

    // A dangling symlink is not "off".
    let d2 = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(d2.path().join("gone"), d2.path().join(UNLOCK_CODE_FILE)).unwrap();
    assert!(UnlockCode::is_on(d2.path()).is_err());
}

#[test]
fn after_recovery_the_old_two_step_file_fails_closed_until_removed() {
    let d = tempfile::tempdir().unwrap();
    let (ks, rk) = new_store(&d);
    UnlockCode::generate(NOW).save(d.path(), &ks).unwrap();
    let new =
        KeyStore::recover_with_work_factor(d.path(), rk.display(), &pass("new"), None, WF).unwrap();
    // Sealed to the old device key: unreadable with the new one, never "off".
    assert!(UnlockCode::is_on(d.path()).unwrap());
    assert!(matches!(
        UnlockCode::load(d.path(), &new),
        Err(CoreError::UnlockCodeDamaged)
    ));
    UnlockCode::remove(d.path()).unwrap();
    assert!(!UnlockCode::is_on(d.path()).unwrap());
}

#[test]
fn the_setup_link_fits_a_version_6_code() {
    let uri = UnlockCode::generate(NOW).uri("workstation-01");
    let m = qr_matrix(uri.expose_secret().as_bytes()).unwrap();
    assert!(
        m.version <= 6,
        "version {} for {} bytes",
        m.version,
        uri.expose_secret().len()
    );
}

#[test]
fn qr_matrix_for_a_known_uri() {
    let uri =
        "otpauth://totp/Hopkeel:laptop?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Hopkeel";
    let m = qr_matrix(uri.as_bytes()).unwrap();
    assert_eq!(m.version, 5);
    assert_eq!(m.width, 37);
    assert_eq!(m.width, 17 + 4 * usize::from(m.version));
    assert_eq!(m.dark.len(), m.width * m.width);
    // Finder pattern: the top-left 7x7 has a dark border.
    assert!((0..7).all(|i| m.dark[i] && m.dark[i * m.width]));
    assert!(!m.dark[m.width + 1], "the finder's light ring");
}
