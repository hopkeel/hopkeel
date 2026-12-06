//! The remote desktop servers this device knows (M3b-R6): `<data>/remote-desktop.toml`, never in
//! a vault. A server's sign-in is per person and its connection list comes from the server, so
//! only the address, a name and this device's choices are kept. Nothing secret is stored here.
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::EntityId;
use crate::{CoreError, Result};

/// One change to the list at a time in this process: each reads, changes and replaces the
/// whole file (review M6).
static FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn file_lock() -> std::sync::MutexGuard<'static, ()> {
    FILE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The file name, in the app's data directory.
pub const FILE: &str = "remote-desktop.toml";

/// One server and this device's choices for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerEntry {
    /// Stable id (a ULID).
    pub id: EntityId,
    /// The name shown in Hosts.
    pub name: String,
    /// The server's address, `https://…`, checked when it was added.
    pub url: String,
    /// Keep the identity provider's cookies between sign-ins ("Stay signed in to <host>").
    /// Off by default: the sign-in window's data is wiped when it closes.
    #[serde(default)]
    pub stay_signed_in: bool,
    /// Which way clipboard text passes between this computer and the remote desktop. Off by
    /// default (M3b-R7). A list written before the directions existed has `share_clipboard =
    /// true | false`, read as [`Clipboard::Both`] or [`Clipboard::Off`].
    #[serde(
        default,
        alias = "share_clipboard",
        deserialize_with = "clipboard_or_bool"
    )]
    pub clipboard: Clipboard,
}

/// Which way clipboard text passes between this computer and a remote desktop (M3b-R7).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clipboard {
    /// Nothing either way.
    #[default]
    Off,
    /// From the remote desktop to this computer only.
    ToThisComputer,
    /// From this computer to the remote desktop only.
    ToRemote,
    /// Both ways.
    Both,
}

impl Clipboard {
    /// Whether text copied on the remote desktop may reach this computer.
    #[must_use]
    pub fn to_this_computer(self) -> bool {
        matches!(self, Clipboard::ToThisComputer | Clipboard::Both)
    }

    /// Whether text copied on this computer may reach the remote desktop.
    #[must_use]
    pub fn to_remote(self) -> bool {
        matches!(self, Clipboard::ToRemote | Clipboard::Both)
    }
}

/// A [`Clipboard`], or the old on/off switch it replaced.
fn clipboard_or_bool<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Clipboard, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Old(bool),
        New(Clipboard),
    }
    Ok(match Either::deserialize(d)? {
        Either::Old(true) => Clipboard::Both,
        Either::Old(false) => Clipboard::Off,
        Either::New(c) => c,
    })
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default, rename = "server")]
    servers: Vec<ServerEntry>,
}

/// The server list, kept in `path`.
pub struct Servers {
    path: PathBuf,
}

impl Servers {
    /// The list in `dir`/[`FILE`].
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Servers {
            path: dir.join(FILE),
        }
    }

    /// Every server, in the order they were added. A missing file is an empty list.
    ///
    /// Errors: `Io` reading, `Parse` for a file that isn't a server list.
    pub fn list(&self) -> Result<Vec<ServerEntry>> {
        Ok(self.load()?.servers)
    }

    /// One server.
    ///
    /// Errors: `NotFound` for an unknown id.
    pub fn get(&self, id: EntityId) -> Result<ServerEntry> {
        self.list()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(not_found)
    }

    /// Adds a server named `name` at `url` and returns it. A server already listed at the same
    /// address (as normalised, a trailing `/` aside) is returned as it is, not added twice.
    ///
    /// Errors: `InvalidInput` for an empty or overlong name, or an address that isn't
    /// `https://host[:port][/path]` without a user name or password.
    pub fn add(&self, name: &str, url: &str) -> Result<ServerEntry> {
        self.add_new(name, url).map(|(e, _)| e)
    }

    /// As [`Servers::add`], and whether this call added it: false for a server already listed at
    /// that address, which a caller undoing its own add must leave alone.
    ///
    /// Errors: as [`Servers::add`].
    pub fn add_new(&self, name: &str, url: &str) -> Result<(ServerEntry, bool)> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
            return Err(CoreError::InvalidInput(
                "a server name is 1 to 100 characters".into(),
            ));
        }
        let url = check_url(url)?;
        let entry = ServerEntry {
            id: EntityId::new(),
            name: name.to_string(),
            url,
            stay_signed_in: false,
            clipboard: Clipboard::Off,
        };
        let _held = file_lock();
        let mut f = self.load()?;
        let key = |u: &str| u.trim_end_matches('/').to_string();
        if let Some(had) = f.servers.iter().find(|s| key(&s.url) == key(&entry.url)) {
            return Ok((had.clone(), false));
        }
        f.servers.push(entry.clone());
        self.save(&f)?;
        Ok((entry, true))
    }

    /// Removes a server. Removing one that isn't there is not an error.
    ///
    /// Errors: `Io` writing.
    pub fn remove(&self, id: EntityId) -> Result<()> {
        let _held = file_lock();
        let mut f = self.load()?;
        let before = f.servers.len();
        f.servers.retain(|s| s.id != id);
        if f.servers.len() == before {
            return Ok(());
        }
        self.save(&f)
    }

    /// Changes one server's choices with `change`.
    ///
    /// Errors: `NotFound` for an unknown id.
    pub fn update(&self, id: EntityId, change: impl FnOnce(&mut ServerEntry)) -> Result<()> {
        let _held = file_lock();
        let mut f = self.load()?;
        let s = f
            .servers
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(not_found)?;
        let url = s.url.clone();
        change(s);
        // The id and address stay what was checked.
        s.id = id;
        s.url = url;
        self.save(&f)
    }

    fn load(&self) -> Result<File> {
        match std::fs::read_to_string(&self.path) {
            Ok(t) => toml::from_str(&t)
                .map_err(|e| CoreError::Parse(format!("{FILE} can't be read ({})", e.message()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Written to a fresh 0600 temp file, synced, then renamed over the list.
    fn save(&self, f: &File) -> Result<()> {
        let body = toml::to_string(f).map_err(|e| CoreError::Internal(e.to_string()))?;
        let dir = self
            .path
            .parent()
            .ok_or_else(|| CoreError::Internal("the server list has no folder".into()))?;
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".{FILE}.{}.tmp", ulid::Ulid::generate()));
        let write = || -> std::io::Result<()> {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let mut file = o.open(&tmp)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&tmp, &self.path)
        };
        write().map_err(|e| {
            // Best effort: a failed write leaves no temp file behind.
            let _ = std::fs::remove_file(&tmp);
            e.into()
        })
    }
}

fn not_found() -> CoreError {
    CoreError::NotFound("that remote desktop server isn't in the list".into())
}

/// The address as kept: `https://host[:port][/path]`, normalised by the URL parser, with no
/// user name or password, query or fragment.
fn check_url(url: &str) -> Result<String> {
    let bad = || {
        CoreError::InvalidInput(
            "a remote desktop server address looks like https://desktops.example.com/".into(),
        )
    };
    let u = url::Url::parse(url.trim()).map_err(|_| bad())?;
    let ok = u.scheme() == "https"
        && u.host_str().is_some_and(|h| !h.is_empty())
        && u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none();
    if !ok {
        return Err(bad());
    }
    Ok(u.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> (tempfile::TempDir, Servers) {
        let d = tempfile::tempdir().unwrap();
        let s = Servers::in_dir(d.path());
        (d, s)
    }

    #[test]
    fn the_same_address_again_returns_the_server_already_listed() {
        let (_d, s) = list();
        let a = s.add("desk", "https://Desk.example.org/guacamole").unwrap();
        let b = s
            .add("other", " https://desk.example.org/guacamole/ ")
            .unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(b.name, "desk");
        // Only the first call added it: undoing the second must not remove it (review R2-1).
        let (c, added) = s
            .add_new("again", "https://desk.example.org/guacamole/")
            .unwrap();
        assert!(!added && c.id == a.id);
        assert!(s.add_new("new", "https://other.example/").unwrap().1);
        s.remove(s.list().unwrap()[1].id).unwrap();
        assert_eq!(s.list().unwrap().len(), 1);
        // Another path on the same host is another server.
        s.add("lab", "https://desk.example.org/lab/").unwrap();
        assert_eq!(s.list().unwrap().len(), 2);
    }

    #[test]
    fn a_missing_file_is_an_empty_list() {
        let (_d, s) = list();
        assert!(s.list().unwrap().is_empty());
    }

    #[test]
    fn servers_are_added_with_everything_off() {
        let (_d, s) = list();
        let a = s
            .add("  Work desktops ", "https://desktops.example.com")
            .unwrap();
        assert_eq!(a.name, "Work desktops");
        assert_eq!(a.url, "https://desktops.example.com/");
        assert!(!a.stay_signed_in && a.clipboard == Clipboard::Off);
        let b = s.add("Lab", "https://LAB.example.com:8443/guac/").unwrap();
        assert_eq!(b.url, "https://lab.example.com:8443/guac/");
        assert_eq!(s.list().unwrap(), vec![a.clone(), b]);
        assert_eq!(s.get(a.id).unwrap(), a);
    }

    #[test]
    fn only_plain_https_addresses_are_kept() {
        let (_d, s) = list();
        for bad in [
            "http://desktops.example.com/",
            "desktops.example.com",
            "https://user:pw@desktops.example.com/",
            "https://user@desktops.example.com/",
            "https://desktops.example.com/?x=1",
            "https://desktops.example.com/#x",
            "https://",
            "javascript:alert(1)",
            "",
        ] {
            let e = s.add("x", bad).unwrap_err();
            assert!(matches!(e, CoreError::InvalidInput(_)), "{bad}: {e}");
        }
        for bad in ["", "   ", "a\u{7}b", &"n".repeat(101)] {
            assert!(s.add(bad, "https://h.example/").is_err(), "{bad:?}");
        }
        assert!(s.list().unwrap().is_empty());
    }

    #[test]
    fn choices_change_and_servers_go() {
        let (_d, s) = list();
        let a = s.add("A", "https://a.example/").unwrap();
        s.update(a.id, |e| {
            e.stay_signed_in = true;
            e.clipboard = Clipboard::ToRemote;
        })
        .unwrap();
        let got = s.get(a.id).unwrap();
        assert!(got.stay_signed_in && got.clipboard == Clipboard::ToRemote);
        s.remove(a.id).unwrap();
        s.remove(a.id).unwrap();
        assert!(matches!(s.get(a.id), Err(CoreError::NotFound(_))));
        assert!(matches!(
            s.update(a.id, |_| {}),
            Err(CoreError::NotFound(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private_and_written_whole() {
        use std::os::unix::fs::PermissionsExt;
        let (d, s) = list();
        s.add("A", "https://a.example/").unwrap();
        let p = d.path().join(FILE);
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // No temp file is left beside it.
        let names: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec![FILE.to_string()]);
    }

    #[test]
    fn changes_at_the_same_time_are_all_kept() {
        // Review M6: each change reads, changes and renames the whole file; two at once
        // must not lose one.
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().to_path_buf();
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for i in 0..15 {
                        Servers::in_dir(&dir)
                            .add(&format!("s{t}-{i}"), &format!("https://a.example/{t}/{i}/"))
                            .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(Servers::in_dir(&dir).list().unwrap().len(), 8 * 15);
    }

    #[test]
    fn an_update_keeps_the_checked_id_and_address() {
        let (_d, s) = list();
        let a = s.add("A", "https://a.example/").unwrap();
        s.update(a.id, |e| {
            e.id = EntityId::new();
            e.url = "http://evil.example/".into();
            e.name = "B".into();
        })
        .unwrap();
        let got = s.get(a.id).unwrap();
        assert_eq!(
            (got.url.as_str(), got.name.as_str()),
            ("https://a.example/", "B")
        );
    }

    #[test]
    fn a_broken_file_is_a_parse_error_not_an_empty_list() {
        let (d, s) = list();
        std::fs::write(d.path().join(FILE), "server = 3").unwrap();
        assert!(matches!(s.list(), Err(CoreError::Parse(_))));
        // And it is not overwritten by an add.
        assert!(s.add("A", "https://a.example/").is_err());
        assert_eq!(
            std::fs::read_to_string(d.path().join(FILE)).unwrap(),
            "server = 3"
        );
    }

    #[test]
    fn the_old_clipboard_switch_reads_as_both_ways_or_off() {
        let (d, s) = list();
        let a = EntityId::new();
        let b = EntityId::new();
        let c = EntityId::new();
        std::fs::write(
            d.path().join(FILE),
            format!(
                "[[server]]\nid = \"{a}\"\nname = \"On\"\nurl = \"https://a.example/\"\nshare_clipboard = true\n\n\
                 [[server]]\nid = \"{b}\"\nname = \"Off\"\nurl = \"https://b.example/\"\nshare_clipboard = false\n\n\
                 [[server]]\nid = \"{c}\"\nname = \"Unset\"\nurl = \"https://c.example/\"\n"
            ),
        )
        .unwrap();
        let modes: Vec<_> = s.list().unwrap().iter().map(|e| e.clipboard).collect();
        assert_eq!(modes, [Clipboard::Both, Clipboard::Off, Clipboard::Off]);
        // Saved again, it is written in the new form and reads back the same.
        s.update(b, |e| e.clipboard = Clipboard::ToThisComputer)
            .unwrap();
        let text = std::fs::read_to_string(d.path().join(FILE)).unwrap();
        assert!(!text.contains("share_clipboard"), "{text}");
        assert!(text.contains("clipboard = \"to_this_computer\""), "{text}");
        let modes: Vec<_> = s.list().unwrap().iter().map(|e| e.clipboard).collect();
        assert_eq!(
            modes,
            [Clipboard::Both, Clipboard::ToThisComputer, Clipboard::Off]
        );
    }

    #[test]
    fn each_mode_says_which_ways_text_passes() {
        let ways = |c: Clipboard| (c.to_this_computer(), c.to_remote());
        assert_eq!(ways(Clipboard::Off), (false, false));
        assert_eq!(ways(Clipboard::ToThisComputer), (true, false));
        assert_eq!(ways(Clipboard::ToRemote), (false, true));
        assert_eq!(ways(Clipboard::Both), (true, true));
    }
}
