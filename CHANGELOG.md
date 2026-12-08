# Changelog

All notable changes to Hopkeel are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Betas are tagged `vX.Y.Z-beta.N`.

## [Unreleased]

### Added

- **A first screen with three ways in.** A new computer asks whether you're new to Hopkeel, already
  use it on another device (pair), or want to restore from your repository.
- **A short tour after first setup.** "Your vault is ready" offers a one-minute look around: six
  steps point at the vault menu, adding hosts, Search or connect, the Keychain, Settings and Add
  team vault, then "You're set" leads to Import or to a team vault. Skip it any time; type "tour"
  in Search or connect to see it again.
- **Help when a team vault doesn't list this computer.** Its Overview says what that means and
  offers both ways in: pair with a device that's a member (after resetting this computer), or use
  an invite code. It still shows the server, the admins and the last change.
- **Create new names the vault it found.** When the address already holds a team vault, Add team
  vault says which one, offers the same two ways in, and names its admins to ask for an invite.
- **Restore from my repository.** When none of your devices can approve a new computer, your
  recovery key brings your personal vault back from the repository it backs up to. Hopkeel first
  checks whether a device of yours synced in the last 30 days and offers to pair from it instead;
  it replaces the vault's history only after you type to confirm none of them works. Your old
  devices are cut off and can be paired again. An item the recovery key can't open doesn't stop
  the restore: it's named so you can open it elsewhere or enter it again. Your team vaults are
  added again, read-only until one of their admins approves the restored computer.
- **Save feedback.** While a save runs, its button says Saving… and can't be pressed twice. When it
  lands, a quiet toast at the bottom right says so: Saved web-1, Renamed web-1 to frontend-1, Moved
  web-2 to databases, Deleted web-2, from the editors and from rename, move and delete in the lists.
  A failure keeps the form open with its error and toasts Couldn't save web-1 with the reason. Toasts
  go after a few seconds and never reach the notification bell. Removals, the repository, two-step
  codes, a key's passphrase, Add tag and Copy to… / Move to… toast too. A list names three items,
  then "and 10 more", and a partial failure names only what failed. A name that's taken stays an
  inline error with no toast.
- **Rename a member.** On Members & access, an admin can rename anyone from their ⋯ menu (Rename…). The
  name can't be empty or another member's. It's a signed change like any other, and Activity reads
  "Priya renamed marco to Marco Rossi".
- **A team vault's access token follows you.** Your devices and your recovery key could already
  open a team vault's access token, but only the computer that saved it knew which one it was.
  Now every one of your devices signs in with the same token, and a device that adds the vault
  doesn't ask you to type it again. If two of your computers saved different tokens, Hopkeel asks
  once which one all your devices should use.
- **Revoking a device asks you to replace the access tokens it could open.** When a revoked device
  could open a team vault's access token, the revoke offers "Replace the token…", which opens that
  vault's Change sign-in. The old token stays valid on the server until you revoke it there. Until
  the token is replaced, that vault's sync footer says so on every one of your devices.

- **Team vaults add themselves on a new device.** When you add a team vault, your personal vault
  remembers its admins, and keeps up when they change in ways your devices can check. On a device
  you pair later, a team vault whose admins are still the same is added without a question: the
  setup steps tick through, say it was added because its admins match those on the device it was
  added on, and close. If they have changed, Hopkeel says so, names that device, marks each new
  admin as New and asks you to compare their fingerprint with them before you trust it. Vaults
  added on an earlier version are remembered the next time your personal vault syncs.
- **Reset this computer, with Undo.** Settings › General › Danger zone sets Hopkeel aside on this
  computer, as if newly installed. Before it runs, it lists what only this computer holds: a
  personal vault with no repository, changes never sent, a team vault's last admin device. You type
  "reset" to confirm. Nothing is deleted at once: the old data stays for 7 days, and the first
  screen offers Undo reset until then.
- **Daily backups.** The first time you unlock each day, Hopkeel copies everything it keeps on this
  computer (vaults, keys and settings; keys stay locked by your passphrase), keeping the last 7.
  Settings › Backups lists them, with Back up now. Restore asks you to type "restore", and works
  from Settings or from the lock screen ("Restore a backup…"). What you had before is kept as the
  newest backup, so a restore can be undone. The copies are on this computer's disk only; to keep
  one elsewhere, back up to a repository.
- **A Settings button in the title bar.** A cog beside the bell opens Settings, and on macOS the app
  menu has Settings… ⌘,. The settings icon is a toothed cog everywhere.
- **More in the command palette.** Each team vault's Open, Sync now, Vault settings, Invite and
  Members & access, and Add a device, Devices, Recovery key and Make a new recovery key, under their
  own headings.
- **Which account a vault signs in as.** When a team vault signs in with an access token or
  through git's credential helper, Hopkeel asks the repository's server once which account it is
  (Gitea, Forgejo, GitLab, GitHub and GitHub Enterprise) and keeps the answer on this computer:
  when the vault is added or its sign-in changes, once after unlocking for a vault added before,
  and for the credential helper at the first sync you start. Vault settings shows it under Signs
  in as, and a refused send names it. With an SSH key, Hopkeel names the key and its fingerprint
  and says the server decides which account the key belongs to. The token or password goes only
  to that server (for github.com, its API at api.github.com), in the request's header, and what
  the credential helper gave is never stored.

### Changed

- **Member actions say why they're off.** On Members & access, Invite person, Add from key file and
  each person's actions stay in view when this computer can't use them, greyed, with the reason and
  what to do: only admins can, this computer isn't added yet (and on which device to add it), or the
  vault is read-only here.
- **One name for where vaults sync: repository.** "Remote", "sync address" and "sync server" are now
  "repository" and "repository address" everywhere, in the app and its messages.
- **The recovery key is in Settings › Security**, next to the passphrase, instead of Devices.

- **Notes and warnings in dialogs share one look.** Notes, warnings and failure messages are now a
  soft fill with no outline: a neutral tint for notes, the amber notice tint for warnings, all at
  the same size and spacing.
- **Actions you can't take back now ask you to type a name first.** Before deleting an SSH key,
  removing a vault from this computer, discarding its changes, replacing its history on the server,
  removing refused changes, removing a member or revoking a device, Hopkeel asks you to type the
  key's, vault's, person's or device's name. Making a new recovery key asks for "new key", and
  starting your personal vault again asks for "start again". Hosts, folders, snippets, tunnels and
  known hosts keep the single confirm.
- **Every segmented choice works from the keyboard.** Tab reaches the chosen segment, the arrow
  keys move along (choosing as they go where it is a setting), and Home and End jump to the ends:
  sign-in method, clone or create, key source, tunnel type, clipboard sharing, conflict picks and
  the Keychain's sections now take them too. The Theme switch and the rail's Show filter look like
  the other segmented controls, and a picked segment no longer turns bold.

### Fixed

- **A refused send says why.** When the repository refuses a send (a protected branch, a server
  hook), Hopkeel now shows the server's own reason, such as "not allowed to push to protected
  branch", not only "pre-receive hook declined". For the common refusals (a protected branch, an
  account without write access, history replacement turned off, an email rule, a file that's too
  large) it also says in plain words what happened and what to do, and it no longer promises to
  send again on its own when only the server can let the changes in. Copy the server's message
  says whether it copied.
- Resetting your passphrase with the recovery key now shows the same strength meter as setup and Change passphrase.
- **Removing a team vault from one computer leaves it on your others.** Its line in your list and
  the access token your other devices sign in with now stay; only this computer's copy goes.

- **The picked option is clear in the light theme.** In choices such as "Git credential helper"
  and "Sealed token", the selected one was hard to tell apart on a light background. It now has a
  tint and a line under it.
- **Everything you can click shows the hand cursor.** Many buttons showed the arrow instead.

## [0.1.3] - 2026-12-07

### Security

- **Vault changes no longer carry your name and email.** When git on your computer had a name
  and email set, every change Hopkeel saved recorded them, along with your time zone, and anyone
  who could read the vault's repository could see them. Changes are now recorded as "Hopkeel" in
  UTC. Changes made before 0.1.3 still carry your name and email in existing vault repositories.
  They go away only when 0.2.0 moves each vault to a new repository and you delete the old one on
  the server. Until then, treat existing vault repositories as showing who you are.
- **Updated the JSON library** to a version with fixes for two published problems (RUSTSEC-2026-0649
  and RUSTSEC-2026-0650), which affect reading JSON from a server.

### Fixed

- **A paired device missing from a team vault can be added later.** If approving a new device
  didn't reach a team vault's server, the device stayed out of that vault with no way to add it
  afterwards. Settings › Devices now says "Not in" the vault under the device, with Add. On the
  device itself, it says to add it from another of your devices.

## [0.1.2] - 2026-12-07

### Fixed

- **A restored personal vault links back to its repository.** Linking the personal vault to a
  repository that already held newer changes of that same vault was refused with "That address
  must be empty", for example after restoring a copy made before the repository was added. The
  newer changes are now checked and brought in. A repository holding any other history is still
  refused, and nothing from it is kept.

### Added

- **A warning when the personal vault is only on this computer.** With no repository, the sync
  status says "Only on this computer" and offers Back up…, which adds one.

## [0.1.1] - 2026-12-06

### Fixed

- **New devices can join older team vaults.** A team vault that an early test build of Hopkeel
  had given folder access could not be added on a new device: the new copy refused the change
  that turned folder access on, and every change after it, including the one that made the vault
  standard again. A device that already had the vault was not affected. After updating, the new
  device takes those changes at its next sync.

## [0.1.0] - 2026-12-06

### Added

- **Personal vault.** Hosts, identities, SSH keys and folders live in a vault where every
  change is saved on its own. Passwords and keys are sealed to this device and a printable
  recovery key. Folder settings are inherited, host keys are checked strictly, jump chains work,
  and the terminal has search, themes and a command palette.
- **Working on servers.** Browse files over SFTP with resumable uploads and downloads, edit
  remote files in your own editor, save tunnels and proxies, reconnect automatically, run
  snippets on several hosts, split panes with broadcast typing, and use the built-in Docker and
  Host Stats extensions.
- **Team vaults and sync.** Give a vault a sync address to send and get changes in the
  background. Invite members (admins add and remove people; every member sees and changes
  everything), and pair or revoke devices. A change from outside the team is refused and said;
  a personal vault lets you review incoming changes before you accept them. Settle a conflict
  field by field, and recover access with your recovery key.
- **Across vaults and sessions.** Copy or move hosts between vaults, split the screen across
  vaults, put session tabs on top or on the left, run login scripts, save session output, highlight keywords
  and get a notice when a long command finishes.
- **Remote desktop through Apache Guacamole (Beta).** Add an Apache Guacamole server and open its
  RDP, VNC and SSH connections in tabs, in folders that mirror the server's connection groups. Sign
  in with a username and password, with a one-time code when the server asks, or with single
  sign-on (OpenID or SAML). The clipboard is shared as the server allows: both ways, one way, or
  off. Keyboard capture steps Hopkeel's own shortcuts aside (Esc twice releases it); on Linux it
  also asks the system for keys like the Windows key and Alt+Tab, but some desktops, GNOME among
  them, may still keep them. Full screen. Connection pools and shared views are not supported yet.
