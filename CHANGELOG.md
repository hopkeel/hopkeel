# Changelog

All notable changes to Hopkeel are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Betas are tagged `vX.Y.Z-beta.N`.

## [Unreleased]

### Added

- **Personal vault (M1).** Hosts, identities, SSH keys and folders live in a vault where every
  change is saved on its own. Passwords and keys are sealed to this device and a printable
  recovery key. Folder settings are inherited, host keys are checked strictly, jump chains work,
  and the terminal has search, themes and a command palette.
- **Working on servers (M2).** Browse files over SFTP with resumable uploads and downloads, edit
  remote files in your own editor, save tunnels and proxies, reconnect automatically, run
  snippets on several hosts, split panes with broadcast typing, and use the built-in Docker and
  Host Stats extensions.
- **Team vaults and sync (M3).** Give a vault a sync address to send and get changes in the
  background. Invite members (admins add and remove people; every member sees and changes
  everything), and pair or revoke devices. A change from outside the team is refused and said;
  a personal vault lets you review incoming changes before you accept them. Settle a conflict
  field by field, and recover access with your recovery key.
- **Across vaults and sessions (M3).** Copy or move hosts between vaults, split the screen across vaults, put
  session tabs on top or on the left, run login scripts, save session output, highlight keywords
  and get a notice when a long command finishes.
