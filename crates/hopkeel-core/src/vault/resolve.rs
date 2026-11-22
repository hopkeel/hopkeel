use std::collections::BTreeMap;

use std::path::PathBuf;

use super::Vault;
use crate::model::*;
use crate::store::{ChangeId, VaultStore};
use crate::{CoreError, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedHost {
    pub host: Host,
    pub folder: FolderPath,
    pub identity: Option<Identity>,
    pub jump: Vec<EntityId>,
    /// Host, then the nearest folder that sets one; `no_proxy` stops the walk. Dials the route's first hop.
    pub proxy: Option<Proxy>,
    /// Merged per name, root first, the host last; sealed values are still sealed.
    pub env: BTreeMap<String, EnvValue>,
    /// Host, then the nearest folder that sets one; `no_startup_snippet` stops the walk, and wins
    /// over a snippet at the same level.
    pub startup_snippet: Option<EntityId>,
    /// Nearest-wins as a whole; fields are not merged.
    pub terminal: Option<TerminalPrefs>,
    /// Whether to probe the remote OS: host, then the nearest folder that sets it (on its own, not with `terminal`).
    /// `None`: the app setting decides.
    pub detect_os: Option<bool>,
    /// Host, then the nearest folder that sets it; off by default.
    pub agent_forward: bool,
    /// Host, then the resolved identity's own (a code key belongs to an account), then the folders nearest first;
    /// the secret is still sealed.
    pub totp: Option<(TotpSource, TotpConfig)>,
}

/// Where host's Run on connect comes from: the snippet, its file, and the host or folder file
/// whose `startup_snippet` points at it (relative to the vault root).
#[derive(Debug, Clone, PartialEq)]
pub struct StartupSource {
    pub snippet: Snippet,
    pub snippet_file: PathBuf,
    pub setting_file: PathBuf,
}

/// History steps a blame walks at most; past it the change reached is taken as the setter.
const BLAME_MAX: usize = 10_000;

/// The change that last set `field` of `path` to its value at `head`: walking back, a change keeps
/// the blame only when no parent already had the same value (a merge carrying a teammate's edit
/// is not its setter). A file missing at a parent counts as a different value.
pub fn last_set(
    store: &dyn VaultStore,
    head: &ChangeId,
    path: &str,
    field: &str,
) -> Result<ChangeId> {
    let get = |c: &ChangeId| -> Result<Option<toml::Value>> {
        Ok(store
            .read_at(c, path)?
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|t| t.parse::<toml::Table>().ok())
            .and_then(|t| t.get(field).cloned()))
    };
    let want = get(head)?;
    let mut cur = head.clone();
    for _ in 0..BLAME_MAX {
        let mut next = None;
        for p in store.parents(&cur)? {
            if get(&p)? == want {
                next = Some(p);
                break;
            }
        }
        match next {
            Some(p) => cur = p,
            None => break,
        }
    }
    Ok(cur)
}

/// Where a resolved one-time-code config was set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TotpSource {
    Host,
    Folder(FolderPath),
    Identity(EntityId),
}

impl Vault {
    /// Folder settings from the root down to `folder`, root first.
    fn chain(&self, folder: &FolderPath) -> Vec<&FolderSettings> {
        self.chain_paths(folder)
            .into_iter()
            .map(|(_, s)| s)
            .collect()
    }

    fn chain_paths(&self, folder: &FolderPath) -> Vec<(FolderPath, &FolderSettings)> {
        let segs = folder.segments();
        (0..=segs.len())
            .filter_map(|n| {
                let p = FolderPath::new(segs[..n].to_vec()).ok()?;
                let s = self.folders.get(&p)?;
                Some((p, s))
            })
            .collect()
    }

    /// The nearest folder from `folder` up to the root that sets `totp`, and its config.
    pub fn folder_totp(&self, folder: &FolderPath) -> Option<(FolderPath, TotpConfig)> {
        self.chain_paths(folder)
            .into_iter()
            .rev()
            .find_map(|(p, s)| Some((p, s.totp.clone()?)))
    }

    fn jump_of(&self, id: EntityId) -> Result<Vec<EntityId>> {
        let h = self
            .host(id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        let folder = self
            .host_folder(id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        if let Some(j) = &h.jump {
            return Ok(j.clone());
        }
        let mut j = self
            .chain(folder)
            .iter()
            .rev()
            .find_map(|s| s.jump.clone())
            .unwrap_or_default();
        // A bastion inside its own inherited jump folder only hops through the entries before it.
        if let Some(p) = j.iter().position(|x| *x == id) {
            j.truncate(p);
        }
        Ok(j)
    }

    /// Follows each jump host's own resolved jumps transitively.
    fn check_jumps(&self, id: EntityId, stack: &mut Vec<EntityId>) -> Result<()> {
        if let Some(p) = stack.iter().position(|s| *s == id) {
            let mut cycle = stack[p..].to_vec();
            cycle.push(id);
            return Err(CoreError::JumpCycle(cycle));
        }
        stack.push(id);
        for j in self.jump_of(id)? {
            if self.host(j).is_none() {
                return Err(CoreError::DanglingRef { from: id, to: j });
            }
            self.check_jumps(j, stack)?;
        }
        stack.pop();
        Ok(())
    }

    /// The identity id host `id` signs in with, not checked to exist: the first level (host, then
    /// folders nearest first) that sets an identity or `no_identity` decides.
    pub fn identity_of(&self, id: EntityId) -> Option<EntityId> {
        let host = self.host(id)?;
        let chain = self.chain(self.host_folder(id)?);
        std::iter::once((host.identity, host.no_identity))
            .chain(chain.iter().rev().map(|s| (s.identity, s.no_identity)))
            .find(|(i, n)| i.is_some() || *n)
            .and_then(|(i, _)| i)
    }

    /// Where host `id`'s Run on connect comes from, walked as [`Self::resolve_host`] walks it;
    /// None when nothing runs.
    pub fn startup_source(&self, id: EntityId) -> Result<Option<StartupSource>> {
        let host = self
            .host(id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        let folder = self
            .host_folder(id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        let host_file = self
            .host_path(id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        let level = std::iter::once((host.startup_snippet, host.no_startup_snippet, host_file))
            .chain(self.chain_paths(folder).into_iter().rev().map(|(p, s)| {
                (
                    s.startup_snippet,
                    s.no_startup_snippet,
                    super::paths::folder_settings_file(&p),
                )
            }))
            .find(|(s, n, _)| s.is_some() || *n);
        let Some((Some(sid), false, setting_file)) = level else {
            return Ok(None);
        };
        let snippet = self
            .snippet(sid)
            .ok_or(CoreError::DanglingRef { from: id, to: sid })?
            .clone();
        let snippet_file = self
            .snippet_path(sid)
            .ok_or(CoreError::DanglingRef { from: id, to: sid })?;
        Ok(Some(StartupSource {
            snippet,
            snippet_file,
            setting_file,
        }))
    }

    pub fn resolve_host(&self, id: EntityId) -> Result<ResolvedHost> {
        let host = self
            .host(id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?
            .clone();
        let folder = self
            .host_folder(id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?
            .clone();
        let chain = self.chain(&folder);
        let dangling = |to| CoreError::DanglingRef { from: id, to };

        let identity = match self.identity_of(id) {
            Some(i) => Some(self.identity(i).ok_or_else(|| dangling(i))?.clone()),
            None => None,
        };
        // Like identity: the first level that sets either field decides.
        let proxy = std::iter::once((&host.proxy, host.no_proxy))
            .chain(chain.iter().rev().map(|s| (&s.proxy, s.no_proxy)))
            .find(|(p, n)| p.is_some() || *n)
            .and_then(|(p, _)| p.clone());
        let startup_snippet = std::iter::once((host.startup_snippet, host.no_startup_snippet))
            .chain(
                chain
                    .iter()
                    .rev()
                    .map(|s| (s.startup_snippet, s.no_startup_snippet)),
            )
            .find(|(s, n)| s.is_some() || *n)
            // Both set (a clean merge of two members' edits): None wins, so nothing is typed.
            .and_then(|(s, none)| if none { None } else { s });
        if let Some(s) = startup_snippet.filter(|s| self.snippet(*s).is_none()) {
            return Err(dangling(s));
        }
        self.check_jumps(id, &mut vec![])?;
        let mut env = BTreeMap::new();
        for e in chain
            .iter()
            .filter_map(|s| s.env.as_ref())
            .chain(Some(&host.env))
        {
            env.extend(e.clone());
        }
        let totp = host
            .totp
            .clone()
            .map(|t| (TotpSource::Host, t))
            .or_else(|| {
                let i = identity.as_ref()?;
                Some((TotpSource::Identity(i.id), i.totp.clone()?))
            })
            .or_else(|| {
                self.folder_totp(&folder)
                    .map(|(p, t)| (TotpSource::Folder(p), t))
            });
        Ok(ResolvedHost {
            totp,
            detect_os: host
                .detect_os
                .or_else(|| chain.iter().rev().find_map(|s| s.detect_os)),
            agent_forward: host
                .agent_forward
                .or_else(|| chain.iter().rev().find_map(|s| s.agent_forward))
                .unwrap_or(false),
            jump: self.jump_of(id)?,
            proxy,
            terminal: host
                .terminal
                .clone()
                .or_else(|| chain.iter().rev().find_map(|s| s.terminal.clone())),
            identity,
            startup_snippet,
            env,
            folder,
            host,
        })
    }
}
