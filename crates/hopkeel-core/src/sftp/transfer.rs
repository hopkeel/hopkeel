//! Resumable transfers (ruling 10): each file goes to `<name>.part`, then is renamed over the
//! target; a later run appends from the `.part`'s size. Cancelling keeps the `.part`.
//!
//! `progress(done, total)` covers the whole file or tree and is called on every chunk (callers
//! throttle). The first call of each file reports where it starts, so a resume shows its offset.
use std::io::SeekFrom;
use std::path::{Component, Path, PathBuf};

use russh_sftp::protocol::OpenFlags;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
pub use tokio_util::sync::CancellationToken;

use super::{join, kind_of, EntryKind, Sftp};
use crate::error::{CoreError, Result};

const CHUNK: usize = 256 * 1024;
/// `name (1).ext` … `name (9999).ext`, then give up.
const MAX_NUMBERED: u32 = 9999;

/// Where a file's bytes go until it is complete.
#[must_use]
pub fn part_name(path: &str) -> String {
    format!("{path}.part")
}

/// `part_name` for a local path: `<path>.part` beside it.
#[must_use]
pub fn local_part(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    s.into()
}

fn cancelled(what: &str) -> CoreError {
    CoreError::Cancelled {
        hop: what.to_owned(),
        what: "transfer",
    }
}

fn invalid(msg: String) -> CoreError {
    CoreError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, msg))
}

/// Running total over the files of one transfer.
struct Tally<'a, F: Fn(u64, u64)> {
    done: u64,
    total: u64,
    f: &'a F,
}

/// Copies until EOF, checking `cancel` before every chunk; returns the bytes copied.
async fn copy<R, W, F>(
    src: &mut R,
    dst: &mut W,
    start: u64,
    tally: &Tally<'_, F>,
    cancel: &CancellationToken,
    what: &str,
) -> Result<u64>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: Fn(u64, u64),
{
    let mut buf = vec![0u8; CHUNK];
    let mut pos = start;
    (tally.f)(tally.done + pos, tally.total);
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled(what));
        }
        let n = src.read(&mut buf).await?;
        if n == 0 {
            return Ok(pos);
        }
        dst.write_all(&buf[..n]).await?;
        pos += n as u64;
        (tally.f)(tally.done + pos, tally.total);
    }
}

/// Uploads a file or a directory tree to `remote` (the target path itself). Local symlinks are
/// never followed: one at the top is refused, one inside a tree is skipped and listed in the
/// result with why.
pub async fn upload(
    sftp: &Sftp,
    local: &Path,
    remote: &str,
    cancel: CancellationToken,
    progress: impl Fn(u64, u64),
) -> Result<Vec<String>> {
    upload_inner(sftp, local, remote, cancel, progress)
        .await
        .map_err(|e| sftp.explain(e))
}

async fn upload_inner(
    sftp: &Sftp,
    local: &Path,
    remote: &str,
    cancel: CancellationToken,
    progress: impl Fn(u64, u64),
) -> Result<Vec<String>> {
    let mut dirs = vec![];
    let mut files = vec![];
    let mut skipped = vec![];
    let mut stack = vec![(local.to_path_buf(), remote.to_owned())];
    while let Some((l, r)) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(cancelled(remote));
        }
        let m = tokio::fs::symlink_metadata(&l).await?;
        if m.is_symlink() {
            let why = format!("{}: a symlink, not uploaded", l.display());
            if l == local {
                return Err(invalid(why));
            }
            skipped.push(why);
        } else if m.is_dir() {
            let mut rd = tokio::fs::read_dir(&l).await?;
            while let Some(e) = rd.next_entry().await? {
                let name = e.file_name();
                match name.to_str() {
                    Some(n) => stack.push((e.path(), join(&r, n))),
                    None => skipped.push(format!("{}: name is not UTF-8", e.path().display())),
                }
            }
            dirs.push(r);
        } else if m.is_file() {
            files.push((l, r, m.len()));
        } else {
            let why = format!("{}: not a regular file", l.display());
            if l == local {
                return Err(invalid(why));
            }
            skipped.push(why);
        }
    }
    // A folder is listed when popped, before any of its children: parents come first.
    for d in &dirs {
        if cancel.is_cancelled() {
            return Err(cancelled(remote));
        }
        remote_dir(sftp, d).await?;
    }
    // Only a single-file transfer adopts its `.part`: inside a folder an old `.part` may be of
    // a file since edited in place, so every unfinished file starts from zero.
    let adopt = dirs.is_empty();
    let mut tally = Tally {
        done: 0,
        total: files.iter().map(|f| f.2).sum(),
        f: &progress,
    };
    for (l, r, _) in &files {
        tally.done += put_file(sftp, l, r, adopt, &tally, &cancel).await?;
    }
    (tally.f)(tally.done, tally.total);
    Ok(skipped)
}

async fn remote_dir(sftp: &Sftp, path: &str) -> Result<()> {
    match sftp.s.create_dir(path).await {
        Ok(()) => Ok(()),
        Err(e) => match sftp.s.metadata(path).await {
            Ok(a) if kind_of(&a) == EntryKind::Dir => Ok(()),
            _ => Err(e.into()),
        },
    }
}

async fn put_file<F: Fn(u64, u64)>(
    sftp: &Sftp,
    local: &Path,
    remote: &str,
    adopt: bool,
    tally: &Tally<'_, F>,
    cancel: &CancellationToken,
) -> Result<u64> {
    let part = part_name(remote);
    let size = tokio::fs::metadata(local).await?.len();
    // Only a regular `.part` is ours to resume: writing through a planted symlink would change
    // its target, and the rename would then put the link in place of `remote`.
    let mut start = match sftp.s.symlink_metadata(part.as_str()).await {
        Err(_) => 0,
        Ok(a) => match kind_of(&a) {
            EntryKind::File => a.size.unwrap_or(0),
            EntryKind::Symlink { .. } => {
                sftp.s.remove_file(part.as_str()).await?;
                0
            }
            _ => return Err(invalid(format!("{part}: exists and is not a regular file"))),
        },
    };
    // A `.part` longer than the source belongs to another version of it.
    if start > size || !adopt {
        start = 0;
    }
    let mut flags = OpenFlags::CREATE | OpenFlags::WRITE;
    if start == 0 {
        flags |= OpenFlags::TRUNCATE;
    }
    let mut dst = sftp.s.open_with_flags(part.as_str(), flags).await?;
    dst.seek(SeekFrom::Start(start)).await?;
    // shortcut: the walk saw a regular file, then it is opened (a race could swap in a link);
    // upgrade to O_NOFOLLOW if other local processes become part of the threat model.
    let mut src = tokio::fs::File::open(local).await?;
    src.seek(SeekFrom::Start(start)).await?;
    let copied = copy(&mut src, &mut dst, start, tally, cancel, remote).await;
    // Waits for every write to be acknowledged, also when cancelled, so the `.part` size is true.
    let closed = dst.shutdown().await;
    let n = copied?;
    closed?;
    replace(sftp, &part, remote).await?;
    Ok(n)
}

/// Renames the finished `.part` over `target`. SFTPv3 rename never replaces, so when `target`
/// exists it is removed first: between the two calls `target` is briefly missing, but the
/// complete `.part` stays until the rename succeeds.
async fn replace(sftp: &Sftp, part: &str, target: &str) -> Result<()> {
    match sftp.s.rename(part, target).await {
        Ok(()) => Ok(()),
        Err(e) => {
            // Only with our `.part` still there: if another transfer already renamed it, the
            // target is that finished file and must not be removed.
            if sftp.s.symlink_metadata(target).await.is_err()
                || sftp.s.symlink_metadata(part).await.is_err()
            {
                return Err(e.into());
            }
            sftp.s.remove_file(target).await?;
            Ok(sftp.s.rename(part, target).await?)
        }
    }
}

/// A name from the server must be one plain path segment, so it cannot climb out of the
/// download directory.
/// It is also the single gate for names this OS cannot hold faithfully: `:` (a Windows
/// alternate data stream) everywhere, and on Windows a trailing dot or space or a reserved
/// device name (ruling P53).
pub fn safe_name(name: &str) -> Result<&str> {
    let mut c = Path::new(name).components();
    match (c.next(), c.next()) {
        (Some(Component::Normal(_)), None)
            if !(name.is_empty()
                || name.contains(['/', '\\', '\0', ':'])
                || cfg!(windows) && windows_unsafe(name)) =>
        {
            Ok(name)
        }
        _ => Err(CoreError::Ssh(format!(
            "sftp: the server sent an unusable name {name:?}"
        ))),
    }
}

/// Windows strips a trailing dot or space, and `CON`, `NUL.txt`, `com1` … name devices.
fn windows_unsafe(name: &str) -> bool {
    const DEVICES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let numbered = |p: &str| {
        stem.len() == 4
            && stem.get(..3).is_some_and(|s| s.eq_ignore_ascii_case(p))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0'
    };
    name.ends_with(['.', ' '])
        || DEVICES.iter().any(|d| stem.eq_ignore_ascii_case(d))
        || numbered("COM")
        || numbered("LPT")
}

/// Downloads a file or directory tree to `local` (the target path itself). A symlink is copied
/// as the file it points to; inside a tree, a dangling symlink, a symlink to a directory (not
/// descended: cycles) and anything not a file or directory are skipped and returned with why.
/// Never writes through an existing local symlink.
pub async fn download(
    sftp: &Sftp,
    remote: &str,
    local: &Path,
    cancel: CancellationToken,
    progress: impl Fn(u64, u64),
) -> Result<Vec<String>> {
    download_inner(sftp, remote, local, cancel, progress)
        .await
        .map_err(|e| sftp.explain(e))
}

async fn download_inner(
    sftp: &Sftp,
    remote: &str,
    local: &Path,
    cancel: CancellationToken,
    progress: impl Fn(u64, u64),
) -> Result<Vec<String>> {
    let mut dirs = vec![];
    let mut files = vec![];
    let mut skipped = vec![];
    let top = sftp.s.metadata(remote).await?;
    let mut stack = vec![(remote.to_owned(), local.to_path_buf(), top)];
    while let Some((r, l, a)) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(cancelled(remote));
        }
        match kind_of(&a) {
            EntryKind::Dir => {
                for e in sftp.s.read_dir(r.as_str()).await? {
                    let name = e.file_name();
                    // One child this OS cannot name (`a:b`) is skipped, not the whole tree.
                    if safe_name(&name).is_err() {
                        skipped.push(format!(
                            "{}: a name this computer cannot use",
                            join(&r, &name)
                        ));
                        continue;
                    }
                    let child = join(&r, &name);
                    let lchild = l.join(&name);
                    let mut a = e.metadata();
                    if matches!(kind_of(&a), EntryKind::Symlink { .. }) {
                        match sftp.s.metadata(child.as_str()).await {
                            Ok(t) if kind_of(&t) == EntryKind::File => a = t,
                            Ok(t) if kind_of(&t) == EntryKind::Dir => {
                                skipped
                                    .push(format!("{child}: a symlink to a folder, not followed"));
                                continue;
                            }
                            _ => {
                                skipped.push(format!("{child}: a symlink to nothing readable"));
                                continue;
                            }
                        }
                    }
                    if matches!(kind_of(&a), EntryKind::Dir | EntryKind::File) {
                        stack.push((child, lchild, a));
                    } else {
                        skipped.push(format!("{child}: not a regular file"));
                    }
                }
                dirs.push(l);
            }
            EntryKind::File => files.push((r, l, a.size.unwrap_or(0))),
            _ => {
                return Err(invalid(format!("{r}: not a file or directory")));
            }
        }
    }
    for d in &dirs {
        if cancel.is_cancelled() {
            return Err(cancelled(remote));
        }
        local_dir(d).await?;
    }
    // As for uploads: only a single-file transfer adopts its `.part`.
    let adopt = dirs.is_empty();
    let mut tally = Tally {
        done: 0,
        total: files.iter().map(|f| f.2).sum(),
        f: &progress,
    };
    for (r, l, size) in &files {
        tally.done += get_file(sftp, r, l, *size, adopt, &tally, &cancel).await?;
    }
    (tally.f)(tally.done, tally.total);
    Ok(skipped)
}

fn no_link(p: &Path, m: &std::fs::Metadata) -> Result<()> {
    if m.is_symlink() {
        return Err(invalid(format!(
            "{}: a symlink, not written through",
            p.display()
        )));
    }
    Ok(())
}

async fn local_dir(d: &Path) -> Result<()> {
    match tokio::fs::symlink_metadata(d).await {
        Ok(m) => {
            no_link(d, &m)?;
            if m.is_dir() {
                Ok(())
            } else {
                Err(invalid(format!(
                    "{}: exists and is not a folder",
                    d.display()
                )))
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(tokio::fs::create_dir(d).await?),
        Err(e) => Err(e.into()),
    }
}

async fn get_file<F: Fn(u64, u64)>(
    sftp: &Sftp,
    remote: &str,
    local: &Path,
    size: u64,
    adopt: bool,
    tally: &Tally<'_, F>,
    cancel: &CancellationToken,
) -> Result<u64> {
    let part = local_part(local);
    // shortcut: checked, then opened (a race could swap in a link); upgrade to O_NOFOLLOW if
    // other local processes become part of the threat model.
    let mut start = match tokio::fs::symlink_metadata(&part).await {
        Ok(m) => {
            no_link(&part, &m)?;
            m.len()
        }
        Err(_) => 0,
    };
    if start > size || !adopt {
        start = 0;
    }
    let mut dst = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(start == 0)
        .open(&part)
        .await?;
    dst.seek(SeekFrom::Start(start)).await?;
    let mut src = sftp.s.open(remote).await?;
    src.seek(SeekFrom::Start(start)).await?;
    let copied = copy(&mut src, &mut dst, start, tally, cancel, remote).await;
    // tokio's file finishes its last write only on flush, also when cancelled.
    let flushed = dst.flush().await;
    drop(dst);
    let n = copied?;
    flushed?;
    tokio::fs::rename(&part, local).await?;
    Ok(n)
}

/// `name (n).ext`; a leading dot is part of the name, not an extension.
#[must_use]
pub fn numbered(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({n}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

/// `name` if nothing in `dir` has it and `taken` does not claim it, else the first such
/// `name (n).ext` (Keep both). `taken` holds names other transfers are about to write.
pub async fn free_remote_name(
    sftp: &Sftp,
    dir: &str,
    name: &str,
    taken: impl Fn(&str) -> bool,
) -> Result<String> {
    for c in candidates(name) {
        if !taken(&c) && sftp.stat(&join(dir, &c)).await?.is_none() {
            return Ok(c);
        }
    }
    Err(CoreError::Conflict(format!("no free name for {name}")))
}

/// `free_remote_name` for a local folder.
pub async fn free_local_name(
    dir: &Path,
    name: &str,
    taken: impl Fn(&str) -> bool,
) -> Result<String> {
    for c in candidates(name) {
        if !taken(&c) && tokio::fs::symlink_metadata(dir.join(&c)).await.is_err() {
            return Ok(c);
        }
    }
    Err(CoreError::Conflict(format!("no free name for {name}")))
}

/// `name`, then `name (1).ext` … `name (9999).ext`.
fn candidates(name: &str) -> impl Iterator<Item = String> + '_ {
    std::iter::once(name.to_owned()).chain((1..=MAX_NUMBERED).map(move |n| numbered(name, n)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_keeps_the_extension() {
        assert_eq!(numbered("r.txt", 1), "r (1).txt");
        assert_eq!(numbered("a.tar.gz", 2), "a.tar (2).gz");
        assert_eq!(numbered(".bashrc", 1), ".bashrc (1)");
        assert_eq!(numbered("dir", 3), "dir (3)");
    }

    #[test]
    fn server_names_are_one_plain_segment() {
        for ok in ["a b", "ü", "x\ny", "..x", "a.b"] {
            assert!(safe_name(ok).is_ok(), "{ok:?}");
        }
        for bad in ["", ".", "..", "a/b", "/abs", "a\\b", "a\0b", "f.txt:s", ":"] {
            assert!(safe_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn windows_reserved_names_are_caught() {
        for bad in [
            "CON",
            "nul.txt",
            "Com1",
            "lpt9.log",
            "aux ",
            "a.",
            "a ",
            "PRN.tar.gz",
        ] {
            assert!(windows_unsafe(bad), "{bad:?}");
        }
        for ok in ["CONSOLE", "com0", "com10", "a.b", ".bashrc", "nulx.txt"] {
            assert!(!windows_unsafe(ok), "{ok:?}");
        }
    }

    #[tokio::test]
    async fn free_local_name_counts_up() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            free_local_name(d.path(), "f.txt", |_| false).await.unwrap(),
            "f.txt"
        );
        std::fs::write(d.path().join("f.txt"), b"").unwrap();
        std::fs::write(d.path().join("f (1).txt"), b"").unwrap();
        assert_eq!(
            free_local_name(d.path(), "f.txt", |_| false).await.unwrap(),
            "f (2).txt"
        );
    }
}
