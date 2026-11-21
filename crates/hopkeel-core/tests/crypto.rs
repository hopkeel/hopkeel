// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]

use std::fs;
use std::path::Path;

use hopkeel_core::crypto::{secrets, KeyStore, RecoveryKey};
use hopkeel_core::store::{GitStore, VaultStore};
use hopkeel_core::vault::Vault;
use hopkeel_core::CoreError;
use secrecy::{ExposeSecret, SecretSlice, SecretString};
use tempfile::TempDir;

const WF: u8 = 10; // test-only scrypt work factor

fn pass(s: &str) -> SecretString {
    SecretString::from(s.to_owned())
}

fn new_store(d: &TempDir) -> (KeyStore, RecoveryKey) {
    KeyStore::create_with_work_factor(d.path(), &pass("hunter2"), "laptop", WF).unwrap()
}

fn baks(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().into_owned();
            n.starts_with("device.age.") && n.ends_with(".bak")
        })
        .collect();
    v.sort();
    v
}

fn digest(p: &Path) -> Vec<u8> {
    fs::read(p).unwrap()
}

#[test]
fn create_unlock_roundtrip() {
    let d = TempDir::new().unwrap();
    let (ks, rk) = new_store(&d);
    let ks2 = KeyStore::unlock(d.path(), &pass("hunter2")).unwrap();
    assert_eq!(ks.device_id(), ks2.device_id());
    assert_eq!(
        ks.device_recipient().to_string(),
        ks2.device_recipient().to_string()
    );
    assert_eq!(
        ks.signing_public_key().to_openssh().unwrap(),
        ks2.signing_public_key().to_openssh().unwrap()
    );
    assert_eq!(
        ks2.recovery_recipient().to_string(),
        rk.recipient().to_string()
    );
    assert!(rk.display().expose_secret().starts_with("AGE-SECRET-KEY-1"));
    assert!(fs::read_to_string(d.path().join("device.pub.toml"))
        .unwrap()
        .contains("laptop"));
    assert!(!format!("{ks:?}{rk:?}").contains("AGE-SECRET-KEY"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = |p: &str| fs::metadata(d.path().join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!(m("device.age"), 0o600);
    }
}

#[test]
fn create_makes_private_dir_and_refuses_existing() {
    let d = TempDir::new().unwrap();
    let sub = d.path().join("a/device");
    KeyStore::create_with_work_factor(&sub, &pass("p"), "x", WF).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    let before = digest(&sub.join("device.age"));
    assert!(KeyStore::create_with_work_factor(&sub, &pass("other"), "y", WF).is_err());
    assert_eq!(before, digest(&sub.join("device.age")));
}

#[test]
fn wrong_passphrase_error_and_file_untouched() {
    let d = TempDir::new().unwrap();
    new_store(&d);
    let before = digest(&d.path().join("device.age"));
    let err = KeyStore::unlock(d.path(), &pass("nope")).err().unwrap();
    assert!(matches!(err, CoreError::WrongPassphrase), "{err:?}");
    assert_eq!(before, digest(&d.path().join("device.age")));
}

#[test]
fn truncated_key_file_reports_damaged_and_untouched() {
    let d = TempDir::new().unwrap();
    new_store(&d);
    let f = d.path().join("device.age");
    let full = fs::read(&f).unwrap();
    // header cut, and header intact but payload cut
    for cut in [10, full.len() - 5] {
        fs::write(&f, &full[..cut]).unwrap();
        let err = KeyStore::unlock(d.path(), &pass("hunter2")).err().unwrap();
        assert!(
            matches!(err, CoreError::KeyFileDamaged(_)),
            "{cut}: {err:?}"
        );
        assert_eq!(&full[..cut], &digest(&f)[..]);
    }
    fs::write(&f, b"not an age file at all").unwrap();
    assert!(matches!(
        KeyStore::unlock(d.path(), &pass("hunter2")).err().unwrap(),
        CoreError::KeyFileDamaged(_)
    ));
}

#[test]
fn non_scrypt_key_file_is_damaged() {
    let d = TempDir::new().unwrap();
    new_store(&d);
    let id = age::x25519::Identity::generate();
    let blob = secrets::seal(&SecretSlice::from(b"x".to_vec()), &[id.to_public()]).unwrap();
    fs::write(d.path().join("device.age"), blob).unwrap();
    assert!(matches!(
        KeyStore::unlock(d.path(), &pass("hunter2")).err().unwrap(),
        CoreError::KeyFileDamaged(_)
    ));
}

#[test]
fn secret_sealed_to_device_and_recovery() {
    let d = TempDir::new().unwrap();
    let (ks, rk) = new_store(&d);
    let plain = SecretSlice::from(b"s3cret".to_vec());
    let blob = secrets::seal(&plain, &[ks.device_recipient(), ks.recovery_recipient()]).unwrap();
    for id in [ks.device_identity(), rk.identity()] {
        let out = secrets::open(&blob, id).unwrap();
        assert_eq!(out.expose_secret(), b"s3cret");
    }
    let third = age::x25519::Identity::generate();
    assert!(secrets::open(&blob, &third).is_err());
}

#[test]
fn secret_never_in_plaintext_on_disk() {
    let d = TempDir::new().unwrap();
    let kd = TempDir::new().unwrap();
    let (ks, _rk) = KeyStore::create_with_work_factor(kd.path(), &pass("p"), "n", WF).unwrap();
    let mut v = Vault::create(d.path(), "t", None).unwrap();
    let needle = "PLAINTEXT-NEEDLE-12345";
    let (id, paths) = v
        .put_secret(
            pass(needle),
            &[ks.device_recipient(), ks.recovery_recipient()],
        )
        .unwrap();
    assert_eq!(
        paths,
        vec![std::path::PathBuf::from(format!("secrets/{id}.age"))]
    );
    assert_eq!(v.get_secret(id, &ks).unwrap().expose_secret(), needle);
    // whole vault dir including .git objects
    fn scan(p: &Path, needle: &[u8]) {
        for e in fs::read_dir(p).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                scan(&p, needle);
            } else {
                let b = fs::read(&p).unwrap();
                assert!(!b.windows(needle.len()).any(|w| w == needle), "{p:?}");
            }
        }
    }
    scan(d.path(), needle.as_bytes());
    let r = GitStore::open(d.path()).unwrap();
    // git objects are zlib-compressed on disk: search every committed file's decompressed
    // bytes too, after proving the secret file really is in the HEAD commit.
    let head = r.head().unwrap().unwrap();
    assert!(r
        .list_at(&head)
        .unwrap()
        .contains(&format!("secrets/{id}.age")));
    let mut files = 0;
    for c in r.range(None, &head).unwrap() {
        for p in r.list_at(&c).unwrap() {
            let b = r.read_at(&c, &p).unwrap().unwrap();
            assert!(!b.windows(needle.len()).any(|w| w == needle.as_bytes()));
            files += 1;
        }
    }
    assert!(files >= 3);
    assert_eq!(r.message(&head).unwrap(), format!("secret: add {id}"));
}

#[test]
fn recover_with_recovery_key_reseals() {
    let d = TempDir::new().unwrap();
    let kd = TempDir::new().unwrap();
    let (old, rk) = KeyStore::create_with_work_factor(kd.path(), &pass("old"), "n", WF).unwrap();
    let mut v = Vault::create(d.path(), "t", None).unwrap();
    let (a, _) = v
        .put_secret(
            pass("one"),
            &[old.device_recipient(), old.recovery_recipient()],
        )
        .unwrap();
    let (b, _) = v
        .put_secret(
            pass("two"),
            &[old.device_recipient(), old.recovery_recipient()],
        )
        .unwrap();
    let old_age = digest(&kd.path().join("device.age"));

    let rec = KeyStore::recover_with_work_factor(kd.path(), rk.display(), &pass("new"), None, WF)
        .unwrap();
    assert_eq!(
        rec.recovery_recipient().to_string(),
        old.recovery_recipient().to_string()
    );
    assert_ne!(
        rec.device_recipient().to_string(),
        old.device_recipient().to_string()
    );
    let baks = baks(kd.path());
    assert_eq!(baks.len(), 1);
    assert_eq!(old_age, digest(&baks[0]));
    assert!(KeyStore::unlock(kd.path(), &pass("new")).is_ok());
    assert!(matches!(
        KeyStore::unlock(kd.path(), &pass("old")).err().unwrap(),
        CoreError::WrongPassphrase
    ));
    // a wrong recovery key is refused and changes nothing
    let other =
        KeyStore::create_with_work_factor(TempDir::new().unwrap().path(), &pass("p"), "o", WF)
            .unwrap()
            .1;
    let before = digest(&kd.path().join("device.age"));
    assert!(
        KeyStore::recover_with_work_factor(kd.path(), other.display(), &pass("z"), None, WF)
            .is_err()
    );
    assert_eq!(before, digest(&kd.path().join("device.age")));

    assert!(v.get_secret(a, &rec).is_err()); // not yet resealed
    let paths = v
        .reseal_all(
            rk.identity(),
            &[rec.device_recipient(), rec.recovery_recipient()],
        )
        .unwrap();
    assert_eq!(paths.len(), 2);
    assert_eq!(v.get_secret(a, &rec).unwrap().expose_secret(), "one");
    assert_eq!(v.get_secret(b, &rec).unwrap().expose_secret(), "two");
    assert!(v.get_secret(a, &old).is_err());
    let r = GitStore::open(d.path()).unwrap();
    let msg = r.message(&r.head().unwrap().unwrap()).unwrap();
    assert_eq!(msg, "secrets: reseal (2)");
}

#[cfg(unix)]
#[test]
fn put_secret_refuses_symlinked_secrets_dir() {
    let d = TempDir::new().unwrap();
    let out = TempDir::new().unwrap();
    let kd = TempDir::new().unwrap();
    let (ks, _) = KeyStore::create_with_work_factor(kd.path(), &pass("p"), "n", WF).unwrap();
    let mut v = Vault::create(d.path(), "t", None).unwrap();
    std::os::unix::fs::symlink(out.path(), d.path().join("secrets")).unwrap();
    assert!(v.put_secret(pass("x"), &[ks.device_recipient()]).is_err());
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
}

#[test]
fn corrupted_header_mac_with_correct_passphrase_is_damaged() {
    let d = TempDir::new().unwrap();
    new_store(&d);
    let f = d.path().join("device.age");
    let mut b = fs::read(&f).unwrap();
    let at = b.windows(5).position(|w| w == b"\n--- ").unwrap() + 5;
    b[at] = if b[at] == b'A' { b'B' } else { b'A' };
    fs::write(&f, &b).unwrap();
    let err = KeyStore::unlock(d.path(), &pass("hunter2")).err().unwrap();
    assert!(matches!(err, CoreError::KeyFileDamaged(_)), "{err:?}");
    assert_eq!(b, digest(&f));
}

#[test]
fn create_refuses_if_any_key_file_exists() {
    for name in ["recovery.pub", "device.pub.toml"] {
        let d = TempDir::new().unwrap();
        fs::write(d.path().join(name), b"keep me").unwrap();
        assert!(KeyStore::create_with_work_factor(d.path(), &pass("p"), "n", WF).is_err());
        assert_eq!(digest(&d.path().join(name)), b"keep me");
        assert!(!d.path().join("device.age").exists());
    }
}

#[test]
fn bad_work_factor_is_an_error_not_a_panic() {
    let d = TempDir::new().unwrap();
    assert!(KeyStore::create_with_work_factor(d.path(), &pass("p"), "n", 0).is_err());
    assert!(KeyStore::create_with_work_factor(d.path(), &pass("p"), "n", 31).is_err());
}

#[test]
fn two_recovers_keep_both_backups() {
    let d = TempDir::new().unwrap();
    let (_ks, rk) = new_store(&d);
    let first = digest(&d.path().join("device.age"));
    KeyStore::recover_with_work_factor(d.path(), rk.display(), &pass("a"), None, WF).unwrap();
    let second = digest(&d.path().join("device.age"));
    KeyStore::recover_with_work_factor(d.path(), rk.display(), &pass("b"), None, WF).unwrap();
    let mut got: Vec<_> = baks(d.path()).iter().map(|p| digest(p)).collect();
    let mut want = vec![first, second];
    got.sort();
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn mismatched_pub_file_is_damaged() {
    let d = TempDir::new().unwrap();
    let other = TempDir::new().unwrap();
    new_store(&d);
    KeyStore::create_with_work_factor(other.path(), &pass("p"), "o", WF).unwrap();
    fs::copy(
        other.path().join("device.pub.toml"),
        d.path().join("device.pub.toml"),
    )
    .unwrap();
    let err = KeyStore::unlock(d.path(), &pass("hunter2")).err().unwrap();
    assert!(matches!(err, CoreError::KeyFileDamaged(_)), "{err:?}");
}

#[cfg(unix)]
#[test]
fn unlock_refuses_symlinked_key_file() {
    let d = TempDir::new().unwrap();
    new_store(&d);
    let real = d.path().join("real.age");
    fs::rename(d.path().join("device.age"), &real).unwrap();
    std::os::unix::fs::symlink(&real, d.path().join("device.age")).unwrap();
    assert!(KeyStore::unlock(d.path(), &pass("hunter2")).is_err());
}

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn change(dir: &Path, cur: &str, new: &str) -> hopkeel_core::Result<()> {
    KeyStore::change_passphrase_with_work_factor(dir, &pass(cur), &pass(new), WF)
}

#[test]
fn change_passphrase_reseals_the_same_keys() {
    let d = TempDir::new().unwrap();
    let (ks, _) = new_store(&d);
    let (pub_toml, rec) = (
        digest(&d.path().join("device.pub.toml")),
        digest(&d.path().join("recovery.pub")),
    );
    let names = listing(d.path());
    change(d.path(), "hunter2", "correct horse battery").unwrap();

    let after = KeyStore::unlock(d.path(), &pass("correct horse battery")).unwrap();
    assert!(matches!(
        KeyStore::unlock(d.path(), &pass("hunter2")).err().unwrap(),
        CoreError::WrongPassphrase
    ));
    assert_eq!(
        after.device_recipient().to_string(),
        ks.device_recipient().to_string()
    );
    assert_eq!(after.signing_public_key(), ks.signing_public_key());
    assert_eq!(after.device_id(), ks.device_id());
    assert_eq!(digest(&d.path().join("device.pub.toml")), pub_toml);
    assert_eq!(digest(&d.path().join("recovery.pub")), rec);
    assert_eq!(listing(d.path()), names, "no temp or backup left behind");
    let set = KeyStore::passphrase_set_at(d.path()).unwrap();
    assert!(set.elapsed().unwrap_or_default() < std::time::Duration::from_secs(60));
}

#[test]
fn change_passphrase_with_wrong_current_changes_nothing() {
    let d = TempDir::new().unwrap();
    new_store(&d);
    let before = digest(&d.path().join("device.age"));
    let names = listing(d.path());
    assert!(matches!(
        change(d.path(), "nope", "correct horse battery").unwrap_err(),
        CoreError::WrongPassphrase
    ));
    assert_eq!(digest(&d.path().join("device.age")), before);
    assert_eq!(listing(d.path()), names);
}

#[test]
fn change_passphrase_refuses_the_same_passphrase() {
    let d = TempDir::new().unwrap();
    new_store(&d);
    let before = digest(&d.path().join("device.age"));
    assert!(change(d.path(), "hunter2", "hunter2").is_err());
    assert_eq!(digest(&d.path().join("device.age")), before);
}

#[cfg(unix)]
#[test]
fn change_passphrase_refuses_a_symlinked_key_file() {
    let d = TempDir::new().unwrap();
    let real = TempDir::new().unwrap();
    new_store(&real);
    for n in ["device.pub.toml", "recovery.pub"] {
        fs::copy(real.path().join(n), d.path().join(n)).unwrap();
    }
    std::os::unix::fs::symlink(real.path().join("device.age"), d.path().join("device.age"))
        .unwrap();
    let before = digest(&real.path().join("device.age"));
    assert!(matches!(
        change(d.path(), "hunter2", "correct horse battery").unwrap_err(),
        CoreError::Conflict(_)
    ));
    assert_eq!(digest(&real.path().join("device.age")), before);
    assert!(d
        .path()
        .join("device.age")
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
}

#[test]
fn change_passphrase_keeps_recover_backup_and_removes_stale_temps() {
    let kd = TempDir::new().unwrap();
    let (_, rk) = KeyStore::create_with_work_factor(kd.path(), &pass("old"), "n", WF).unwrap();
    KeyStore::recover_with_work_factor(kd.path(), rk.display(), &pass("mid"), None, WF).unwrap();
    let bak = baks(kd.path());
    assert_eq!(bak.len(), 1, "recover keeps the old key file");
    let bak_bytes = digest(&bak[0]);
    fs::write(kd.path().join(".device.age.01JUNK.tmp"), b"half").unwrap();
    change(kd.path(), "mid", "correct horse battery").unwrap();
    assert_eq!(baks(kd.path()), bak, "recover's backup is kept");
    assert_eq!(digest(&bak[0]), bak_bytes);
    assert!(!kd.path().join(".device.age.01JUNK.tmp").exists());
    assert_eq!(
        listing(kd.path()).len(),
        5,
        "the three key files, the backup and the recovered marker"
    );
    assert!(kd.path().join("recovered.toml").exists());
}

/// The person id an old key store (no `person_id` in `device.pub.toml`) falls back to.
fn derived_person(recovery: &age::x25519::Recipient) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::new()
        .chain_update(b"hopkeel-person\0")
        .chain_update(recovery.to_string())
        .finalize();
    ulid::Ulid::from_bytes(h[..16].try_into().unwrap()).to_string()
}

#[test]
fn person_id_is_stored_and_survives_a_new_recovery_recipient_and_recovery() {
    use hopkeel_core::change::Signer;
    let d = TempDir::new().unwrap();
    let (ks, rk) = new_store(&d);
    let p = ks.person();
    let pub_toml = fs::read_to_string(d.path().join("device.pub.toml")).unwrap();
    assert!(
        pub_toml.contains(&format!("person_id = \"{p}\"")),
        "{pub_toml}"
    );
    // Recovery-key rotation (simulated: a new recovery recipient) keeps the person.
    let rotated = age::x25519::Identity::generate();
    fs::write(
        d.path().join("recovery.pub"),
        rotated.to_public().to_string(),
    )
    .unwrap();
    assert_eq!(
        KeyStore::unlock(d.path(), &pass("hunter2"))
            .unwrap()
            .person(),
        p
    );
    // Device recovery keeps it too, and still writes it.
    let d2 = TempDir::new().unwrap();
    let (ks2, rk2) = new_store(&d2);
    let rec =
        KeyStore::recover_with_work_factor(d2.path(), rk2.display(), &pass("n"), None, WF).unwrap();
    assert_eq!(rec.person(), ks2.person());
    assert_ne!(rec.device(), ks2.device());
    let unlocked = KeyStore::unlock(d2.path(), &pass("n")).unwrap();
    assert_eq!(unlocked.person(), ks2.person());
    drop(rk);
}

#[test]
fn old_key_store_without_person_id_derives_it_and_recover_persists_it() {
    use hopkeel_core::change::Signer;
    let d = TempDir::new().unwrap();
    let (ks, rk) = new_store(&d);
    let path = d.path().join("device.pub.toml");
    let old: String = fs::read_to_string(&path)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("person_id"))
        .map(|l| format!("{l}\n"))
        .collect();
    fs::write(&path, &old).unwrap();
    let want = derived_person(&ks.recovery_recipient());
    let u = KeyStore::unlock(d.path(), &pass("hunter2")).unwrap();
    assert_eq!(u.person().to_string(), want);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        old,
        "unlock never writes"
    );
    let rec =
        KeyStore::recover_with_work_factor(d.path(), rk.display(), &pass("n"), None, WF).unwrap();
    assert_eq!(rec.person().to_string(), want);
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains(&format!("person_id = \"{want}\"")));
}
