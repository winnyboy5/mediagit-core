# Changelog

All notable changes to Takewhale will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
### Added
- **User-wide author identity (#128).** `takewhale config set|get|list|unset --global`
  stores `author.name` and `author.email` in `~/.takewhaleconfig` (a single TOML file; home is `HOME`,
  then `USERPROFILE`); other keys are refused. Precedence: `--author` flag >
  `TAKEWHALE_AUTHOR_NAME`/`TAKEWHALE_AUTHOR_EMAIL` > repository config > user config.
  The desktop app asks once when an identity is missing during save, merge or tag,
  stores it user-wide, and retries. Settings shows the user-wide identity.
- **`takewhale` on your PATH after installing the desktop app (#127).** The Windows NSIS
  and MSI installers prepend the install folder to the user PATH (uninstall removes only
  that entry). The `.deb` installs `/usr/bin/takewhale`. For the dmg and AppImage, Settings
  has **Add takewhale to PATH** (macOS needs the app in `/Applications` first, then links `/usr/local/bin/takewhale` after an admin
  prompt; the AppImage copies the CLI to `~/.local/share/takewhale/bin` and links
  `~/.local/bin/takewhale`, with **Update** when the version drifts).
- **Several local servers in the desktop app (up to 5).** Server list has
  **New local server…**, **Add server folder…**, **Find servers on this computer**
  (127.0.0.1, ports 3000-3099 and 8080-8099) and **Remove server…**. "Remove from
  list" keeps the files. "Remove and delete its data" needs the name typed, needs
  the server stopped, and deletes only the server's own files in its folder, never
  cloud bucket data or data outside the folder.
- **Error buttons in the desktop app:** **Set name and email**, **Publish branch**
  and **Add remote**. The top bar shows bytes, speed and time left for push, pull
  and fetch.
- `--machine` error codes `no_upstream`, `remote_missing` and `branch_not_found`.
- `--machine` envelope field `gc_due` (present only when true).

### Changed
- **MediaGit is now Takewhale.** Everything that carried the old name was renamed, with no
  fallback: the `takewhale` command (and `takewhale-server`, `takewhale-desktop`), the
  `.takewhale/` repository folder, `.takewhaleignore`, `~/.takewhaleconfig`, `TAKEWHALE_*`
  environment variables, `X-Takewhale-*` headers, the `takewhale_*` crates, the desktop app id
  `com.takewhale.desktop` and the takewhale.com domain. Repositories, settings and saved logins
  made by MediaGit are not read. Entries for v0.8.0-rc.1 and earlier keep the old name.
- **`commit -e` uses `$VISUAL` first, then `$EDITOR`** (#141); before, `$EDITOR` came first. The value
  may carry arguments and quotes. On Windows a backslash is a literal path character. CI now
  also runs clippy on macOS and Windows.
- **One `gc` per repository** (#134). `gc` takes `.takewhale/gc.lock`. A manual `gc` waits
  about 10 s for another one, then fails with the `--machine` error code `gc_running`.
  `gc --auto` skips quietly.
- **`HOME` / `USERPROFILE` count only when absolute** (#157): signing key, desktop app and
  the GCS `~` credentials path. The MSI and NSIS installers refuse an install folder
  whose name contains `;`.
- **Content-addressed uploads are write-once** (#138): chunks, packs, chunk deltas and loose
  objects on S3-compatible storage, Azure and GCS. An object that already exists answers 412 or
  AlreadyThere, and that counts as success.
- **Control calls retry** (#131): idempotent calls retry transport errors, and a 503 that
  carries `Retry-After`, within `TAKEWHALE_RETRY_BUDGET_SECS`. Ref updates, locks and
  multipart start, complete and abort stay single-shot. The server sends `Retry-After: 5`
  on transient storage 503s.
- **`TAKEWHALE_PACK_PUT_RETRY_BUDGET_SECS` is now `TAKEWHALE_RETRY_BUDGET_SECS`** (#131); the
  old name is no longer read.
- **`fetch` lists branches made on the server after the clone** as tracking refs
  (`+ New branch on server: <name>`), without downloading them. `branch switch`
  downloads a server-only branch (upstream remote, else `origin`) and shows
  progress.
- **Desktop auto-gc runs after the save, not inside it.** Under `--machine` the
  scan is left to the caller (`gc_due`); the app then runs `gc --auto` in the
  background. If the app closes first, the scan waits for the next interval
  (default 100). The human CLI is unchanged and prints "Cleaning up unused data...".
- **`status` is faster with many images:** the media summary reads only the image
  header.
- **`gc --repack` stores older versions as differences from the next newer
  version.** The newest version stays whole. Chains are at most 10 deep, a
  difference is kept only if it is smaller than the object stored whole, and
  every read is checked against the BLAKE3 hash. Nothing changes on `add` or
  auto-gc, and `push` and `clone` send whole objects. This adds a new entry
  kind in packs (`DELTA` entry whose payload starts with `ZP`), so the compat
  fixture was regenerated. No backward compatibility is promised for older
  builds reading such packs.
- **`gc --repack` also stores old versions of large chunked files as
  differences.** An old version becomes one difference from the next newer
  version (`deltas/<oid>` with a `.meta` that has a `size` field), and its
  manifest is deleted last. Chains are at most 4 deep, a difference is kept
  only if it is smaller than the chunks only that version uses, and with
  remotes configured only a version that every remote has is converted. The
  freed chunks wait out `TAKEWHALE_GC_GRACE_SECS` (default 3600) and a later
  `gc` deletes them. `push` sends a converted version as chunks, so a remote
  never stores differences. `gc` prints "Large files stored as differences",
  "Freed from large files" and the "Large files kept: ..." lines, and
  `--machine` adds `large_stored_as_differences`, `large_bytes_freed`,
  `large_kept_remote`, `large_kept_depth`, `large_kept_gain` and
  `chunk_sweep_skipped`. The compat fixture was regenerated.
- `gc --dry-run --repack` now writes nothing.
- `gc --machine` reports `packed_objects`, `stored_as_differences`,
  `pack_bytes`, `pack_bytes_saved` and `loose_objects_removed`. The desktop Maintenance view shows them.

## [v0.8.0-rc.1] - 2026-12-01

Validated by two consecutive SCALE QA campaigns on the same binaries
(`20261201-ga-080rc1-12` and `-13`: 330 gates each, 329 pass, 0 failures, 1 skip)
and the live desktop campaign `qalive-080rc1-2` (85 cases, all pass). A later
security patch bump (`url` 2.5.9, `cookie` 0.18.3) was re-checked on rebuilt
binaries: the workspace tests, GA phases 01, 06 and 07 on every backend
(`reclear-080rc1-1`: 119 gates, 118 pass, 0 failures, 1 skip), the remote and
robustness live cases (`reclear-qalive-1`: 13 of 13) and the real-app e2e suite.

The headline is the **MediaGit desktop app** (preview). It drives the same
`mediagit` program as the command line, so nothing it does is different from the
CLI. Release candidates are not code-signed; see
[the Desktop App guide](book/src/guides/desktop-app.md) for the first-run warnings
on each OS. The CLI and the server changed along the way, and a few of those
changes fix real bugs.

### Security

- **The server reads S3 credentials from the environment.** Set
  `MEDIAGIT_S3_ACCESS_KEY_ID` and `MEDIAGIT_S3_SECRET_ACCESS_KEY` to keep the
  secret out of the config file; they win over the file. Missing credentials now
  fail with a message naming both options instead of an "access key cannot be
  empty" error. `mediagit-server init` makes its config owner-only on Unix.

### Added

#### Desktop app

- **Four areas plus Settings.** Files, History, Branches and Team, with Settings
  for the rest, replace a 15-item sidebar. Every old page address still works and
  opens its new place. The look is "Grey Card + Marigold": grey chrome, a marigold
  accent, eight lanes in the history graph with the current branch always in ink.
- **File explorer.** Files, All files lists every file in the working folder with
  its status and stays fast with 100,000 files. A file watcher refreshes it when
  files change outside the app (idle cost is effectively zero).
- **Include checkboxes.** One Changes list with an Include checkbox on each row
  replaces separate staged and not-staged lists. While files are added the app
  shows files done, bytes, transfer rate and time left.
- **History with thumbnails**, compare with a before/after media slider, tags,
  merge with per-file conflict choices, stash (all or chosen files), undo menu,
  rebase, cherry-pick, bisect and reflog, remote file browser and file locks.
- **More options everywhere.** Each operation has a "More options" disclosure
  that exposes the rest of the CLI flags in plain words, with the flag name as
  small text and risky options behind a confirmation. A contract test
  (`ui/parity.toml`) fails the build if a CLI command or flag is neither shown in
  the app, marked as planned, nor excluded with a reason.
- **Server panel.** Team, Server sets up, starts and stops a MediaGit server on
  the same computer, on this computer only unless you opt in to your network.
  Pick the server folder (empty or already a server, never inside a project, only
  while stopped), create the first admin, and choose where repositories are
  stored: the computer's folder, Amazon S3 or MinIO, Google Cloud, or Azure
  (preview). **Test connection** writes, reads and deletes a probe object to prove
  the credentials. Tabs for people, access, API keys and repositories; deleting a
  repository needs its name typed and says up front when bucket data is kept.
  The same panel can administer a server someone else runs.
- **Single instance, window state and logs.** A second launch focuses the first
  window; the window remembers its size and place; a log file (including crashes)
  is written to the app's log folder.
- **Keychain remote token.** A token for a remote is kept in the OS keychain, not
  in the repository (see the CLI note below).
- **Installers for three systems.** Windows NSIS, macOS dmg, Linux deb and
  AppImage, built by the `desktop-v*` release workflow and CI on all three
  systems. The app uses only the bundled `mediagit` and never searches `PATH`; a
  missing one fails with `cli_not_found` and an explanation.
- **Developer overrides.** `MEDIAGIT_DESKTOP_CLI`, `MEDIAGIT_DESKTOP_SERVER` and
  `MEDIAGIT_DESKTOP_SERVER_DIR` (see `env-knobs.md`).
- **Cancel pull.** Pull can be cancelled like clone, fetch and push.

#### CLI

- **`--machine` on every command.** Every subcommand except `completions` answers
  with one JSON result on stdout and progress on stderr (previously several,
  including `branch protect`, `remote rename`, `tag show`, `reflog` and most of
  `auth`, replied `json_unsupported`). Destructive actions need `--yes` in this
  mode. `--secret-stdin` (requires `--machine`) reads passphrases and passwords
  from stdin, never from arguments or the environment.
- **`mediagit ls-files`** lists every working-folder file with its status
  (`unchanged`, `modified`, `new`, `deleted`, `ignored`) and whether it is staged,
  using the same walk and ignore rules as `status`. `--ignored` includes ignored
  files.
- **`mediagit config schema`, `set`, `unset`.** The command now edits any of 18
  documented keys (author, performance, storage, remotes), checks the value
  against the real configuration, keeps comments and unknown keys, and replaces
  the file atomically. `config schema` lists every key with its type, default and
  limits. Secret keys are set with `--secret-stdin` (or a prompt) and never
  printed.
- **`mediagit remote repos list|create|delete`** administers repositories on a
  server (admin only), with `--remote` or `--server` to choose it. `delete` asks
  for confirmation or `--yes`, `--force` allows a non-empty repository, and the
  command warns when the data stays in a cloud bucket.
- **`remote add --token-stdin`** reads a token from stdin
  (`--machine --secret-stdin`). `remote ls-tree` lists a remote directory without
  cloning; `tag create` and `tag delete` support `--machine`.
- **`auth admin disable-user|enable-user|list-grants|repo-access`.**

#### Server

- **Admin routes for hosted repositories.** `GET`, `POST` and `DELETE` on
  `/admin/repos` list, create and delete repositories (admin only; names are
  validated before any file is touched; delete needs `?confirm=<name>`, refuses a
  non-empty repository without `force`, and reports `storage_retained`).
  `GET /auth/users/:id/grants` and `GET /admin/repos/:name/grants` show who can
  reach what, and `GET /auth/users` reports disabled accounts.
- **`default_storage`.** A new server config setting: repositories created through
  the admin API use it (filesystem, S3/MinIO, GCS or Azure) unless the request names
  its own storage.
- **`mediagit-server init --storage ...`.** `--storage`, `--storage-bucket`,
  `--storage-region`, `--storage-endpoint`, `--storage-prefix`,
  `--storage-container`, `--storage-account`, `--storage-project` and
  `--storage-secret-stdin` write `default_storage`. Credentials are read from
  stdin only, as `name=value` lines. `--admin-password-stdin` (with
  `--non-interactive`) takes the first admin's password from stdin instead of
  `MEDIAGIT_ADMIN_PASSWORD`.
- **`mediagit-server storage-test`** checks storage credentials by writing,
  reading back and deleting a probe object, and prints `{"ok":true}` or
  `{"ok":false,"error":...}`.
- **`--exit-on-stdin-eof`** lets a parent program stop the server gracefully by
  closing its stdin, on every OS.

### Changed

- **Behavior change: no more guessed author (#129).** `merge`, annotated `tag`, `revert`
  and the merge commit made by `pull` no longer fall back to `$USER` or
  `Unknown <unknown@localhost>`. Like `commit`, they refuse with `author_missing` until
  an identity is set. `lock create` and `unlock` refuse
  without an identity too (`unlock --force` needs none). `stash` keeps its fixed
  internal signature. The desktop app offers the identity dialog for save, merge, tag,
  revert and lock.
- **Warnings in human output (#130):** WARN lines no longer show the source file and line,
  and use colour only when the output is a terminal.
- **Desktop app wording and labels** (IMP-009 to 105): sizes use decimal units (1 GB =
  1,000,000,000 bytes; the command line keeps GiB); rate and time left appear only after
  2 seconds and 1% of the bytes; New repository on a folder that already is one opens it;
  toasts sit under the header; Ctrl+F finds files and `*.png` works; ignored files carry an
  "Ignored" label; the Save button says Preview in preview mode; Discard speaks of the
  latest version, not HEAD; merge results say what to do next; Reflog offers "Put files
  back"; a cancelled send says so; the Files list says when a project is a partial copy.

- **`remote add --token` now stores the token in the OS keychain**, keyed by the
  server address, and `config.toml` keeps no copy. If no keychain can be used
  (none available, or `MEDIAGIT_NO_KEYRING` is set) the command is refused with
  `keychain_unavailable` instead of writing the token in plain text; use
  `MEDIAGIT_TOKEN` there. `config set remotes.<name>.token` still writes plain
  text and says so.
- **`auth logout` honours `MEDIAGIT_NO_KEYRING`.**
- **Removed flags that were accepted but did nothing, or always failed.** clap now
  rejects them with exit code 2: `pull --abort` (use `merge --abort`) and
  `--no-commit`; `rebase --autosquash` and `--rebase-merges`; `gc --aggressive`;
  `diff --word-diff` and `--unified`; `log --patch`; `show --stat`, `--patch`,
  `--pretty` and `--unified`; `verify --file-integrity` (a duplicate of
  `--checksums`); `branch list --sort`; `branch switch --no-guess`;
  `merge -X`; `cherry-pick --edit`. `init --bare` stays as a documented alias.
- **`diff PATHS` is a real path filter** in every mode.
- **`stash push` takes paths, as in git;** put the message in `-m`.
  `stash save MSG PATHS` is unchanged.
- **The desktop app shows errors in plain words.** One map turns every engine error
  code into a sentence with a next step; raw codes and HTTP status lines never show,
  and the engine's own text sits under a collapsed "Details". A wrong password at
  sign-in keeps the server's reason and now says to sign in again. New repository,
  person and password names are checked in the form (BUG-031), and "Test connection"
  asks for a missing bucket before calling the server (BUG-044).
- **Small command-line clean-ups (IMP-001 to IMP-099).** `status` always names the
  branch. `init` inside a repository warns about the nested one, and a refused
  `init` prints no "Initializing" line first. An empty `.mediagit` folder is
  reported as damaged instead of passing as a new repository. `--help` shows one
  line for `--log-format`. `mediagit-server --version` and
  `mediagit-desktop --version` print the version. `fsck --path` and
  `verify --path` are hidden (use `-C`). `gc` counts "kept" objects out of the
  ones it scanned, `stats` no longer calls a size increase "compression", the app
  marks leftover-object lines in a check as "Note" instead of "Error", and
  `bisect replay` accepts the output of `bisect log`.

### Fixed

- **Desktop: saving without your name and email set now says so.** The app showed "Something went wrong" because the core's refusal carried no specific code and its text was terminal instructions. It now says to add your name and email in Settings, with an Open Settings button; the CLI reports it as `author_missing` in `--machine` mode. Any other core error that leads with a plain sentence now shows that sentence instead of the generic line, with the full text under Details.
- **Desktop: unlocking an encrypted repository opened through a subfolder or a short (8.3) path now unlocks the repository.** The app kept the passphrase under the folder you opened, not the repository, so the sidebar never showed "Encrypted, unlocked" with its Lock button, a repository opened through a subfolder asked for the passphrase again on the next action, and Lock did not forget a passphrase given through a subfolder. The passphrase is now kept per repository root, found the same way the CLI finds it.
- **A fresh push no longer fails with "the server is missing the base chunk".** When a chunk delta's base chunk had just landed in a cloud pack (the default push path), the server only looked for the base as a loose chunk and answered "not stored yet" forever, so the push stopped. The server now finds the base in the pack, checks that its bytes match its id, and stores the delta; a pack entry whose bytes do not match is removed and the upload fails instead of storing a delta that could never be read. Whether a push hit this depended on which chunks were packed, so the same push could pass one day and fail the next.
- **Confirmations without a terminal name the flag to use.** `restore`, `fsck --purge-quarantine`, `remote repos delete`, `gc` (over 100 unreachable objects) and `stash clear` failed with a bare "IO error: not a terminal" when the output was redirected but the input was a console; they now refuse before showing anything and say to pass `--yes` (`--force` for `stash clear`). `restore` no longer prints "Your edits to these files are lost" before refusing.
- **Staged new files are carried, not deleted or overwritten, by every checkout.** Branch switch, a fast-forward merge or pull, and bisect keep a file you added but did not commit, also when the target version lacks it. A merge, pull merge, rebase, cherry-pick or revert that can stop part-way refuses to start while any change is staged (see the next entry). The only refusal is when the target has a *different* file at that path: the command then stops with the error code `would_overwrite`, names the files and writes nothing. The app shows plain words with no Retry button. `reset --hard` stays destructive and discards such a file. A refused branch switch also leaves HEAD where it was.
- **`commit` no longer builds on the wrong parent during a stopped operation.** While a merge, rebase, cherry-pick or revert waits on a conflict, or a bisect is running, `commit` refuses and names the next command (`--continue` / `--abort`, or `bisect reset`). After `merge --no-commit`, finish with `merge --continue`. The app disables Save while a step is stopped.
- **`bisect` no longer overwrites your edits, and `bisect reset` puts the folder back.** `start`, `good`, `bad`, `skip` and `reset` refuse, and name the files, when you edited a tracked file or the next version would replace a staged file. `bisect reset` removes files that only existed in a version it tested and keeps your untracked files. To leave, undo the edits (restore the files) or copy them elsewhere, then `bisect reset`.
- **A merge, rebase, cherry-pick or revert refuses to start while changes are staged.** Abort, skip and continue rebuild the index, so a file you had staged before the operation could be deleted or committed into it. The command now stops first, names the staged files and asks you to commit them or unstage them (`mediagit reset <path>`); error code `staged_changes`. A fast-forward merge or pull still carries them. An uncommitted edit that equals the other side's bytes is no longer treated as safe for merge, revert, rebase or cherry-pick, because they write a merged tree; and a staged copy that differs from the target now blocks a switch even when the working file equals the target.
- **`reset --soft` keeps what you had staged.** It used to replace the staging area with the old tip, so a staged edit, a staged new file or a staged delete was dropped and the staged copy was left unreferenced. Now those stay staged and the undone commits' changes fill in the rest.
- **`config.toml` stays owner-only.** Every save keeps it private: mode 0600 on Unix, an owner-only ACL on Windows.
- **`add` no longer skips a changed file on size and mtime alone.** A same-size edit with a restored modification time within the same second used to be missed; the stat cache now decides.

- **`reset` and revisions.** `reset` refuses `HEAD^^`, `HEAD^2` and a bare
  `HEAD~`; the old `reset` silently took the first parent.
- **Small leftovers.** `revert HEAD^` works like `reset` and `show`. A stopped
  `revert`, `cherry-pick` or `rebase` saves its own message in `MERGE_MSG`, not
  "Merge branch 'theirs'". `commit` with no message after `merge --squash` uses
  the saved message, then removes it. `add -u` and `commit -a` skip tracked
  files outside the sparse selection. Names like `CON ` (trailing space) are
  refused as Windows device names. When a rebase fails and its state cannot be
  put back, the first error is shown first.
- **`merge` of a branch with nothing new made an empty merge version.** It now
  says "Already up to date." and changes nothing, also with `--ff-only`. `--machine`
  reports status `up_to_date`.
- **`merge --no-commit` did nothing.** It now writes and stages the merged files and
  leaves the merge waiting, so `merge --continue` saves it and `merge --abort`
  drops it.
- **Merge versions were named "into HEAD" or "Merge branch 'theirs'", with a
  placeholder author.** They now read "Merge branch 'x' into main" and carry your
  author name and email, also after `merge --continue` and after a clean `pull`.
  A staged `merge --squash --no-commit` says to save it with `commit`.
- **Sparse checkout: `add --all` / `add -u` deleted the excluded files from the
  next version.** Files outside the sparse set are absent by design, but the add
  scan staged them as deleted, so the following commit dropped them from history.
  They are now skipped, and `diff` no longer lists them as deleted either.
- **`stash push PATHS` stashed everything.** The paths were accepted and ignored,
  so stashing one file stashed the whole working copy. It now stashes only tracked,
  staged and untracked changes under the given paths and leaves the rest alone.
- **Applying a stash overwrote later edits.** `stash apply` and `pop` rewrote every
  unchanged file from the stash, destroying edits made since and blocking the pop.
  They now touch only files that differ from the stash's parent.
- **A tag could be read as an empty tree, hiding what it points to (about one tag
  in 256).** Objects are found by trying commit, then tree, then tag, and the
  decoder accepted trailing bytes, so a tag whose target started with a zero byte
  looked like an empty tree. `gc` could then delete a commit reachable only through
  that tag and `push` could leave it out. Each object type now rejects leftover
  bytes, so only its own type decodes.
- **Credentials from `MEDIAGIT_TOKEN` or `MEDIAGIT_API_KEY` were copied into the OS
  keychain.** A script or CI job using an API key silently replaced your own saved
  sign-in for that server, and once the key was revoked you were locked out. Values
  taken from the environment are never cached now.
- **`add --machine` showed no progress.** The progress tracker was dropped as soon
  as its bar was built. It now streams a bytes bar and a files bar.
- **`config` could not hold large numbers.** Values above the signed 64-bit range,
  such as `cdc_seed`, which about half of all repositories have, are carried
  through the editor unchanged.
- **The server logged its JWT secret at startup.** The startup config line now goes
  through the redaction that hides secrets, including the JWT secret and any
  `default_storage` credentials.
- **A multi-commit cherry-pick that hit an empty commit mid-way** now saves its
  state so `--skip` can continue.
- **`reset` now takes every revision `log` and `checkout` take**, such as
  `origin/main`, a tag, or `HEAD^`. `reset --hard origin/main` no longer says
  "Unknown revision".
- **`log <revision> <paths>` filtered only with `--machine`.** The plain, `--oneline`,
  `--stat`, `--graph` and `--format` outputs now show only versions that changed
  those paths.
- **`add <missing path>` exited 0.** It now exits non-zero and names the path; the
  other paths you named are still added. A tracked file you deleted is still staged
  as a deletion.
- **`commit --all` always failed.** It now stages every changed or deleted tracked
  file (new files are not added; files outside a sparse checkout are left alone),
  then commits.
- **`status --ignored` and `ls-files --ignored` showed nothing for an ignored folder.**
  They now list it once, with a trailing slash, like `Temp/`.
- **`media info` reported MP4 and MOV width and height 65,536 times too large.**
- **Branch, tag and remote names that Windows reserves (`CON`, `PRN`, `AUX`, `NUL`,
  `COM1-9`, `LPT1-9`, any case, with or without an extension) are refused**, in the
  CLI and in the app.
- **`clone` into an existing empty folder works.** A folder with files in it is still
  refused. A failed clone removes what it made and keeps the folder.
- **`download` showed no progress.** It now streams a bytes bar sized from the
  server's Content-Length (`--machine` emits it on stderr), so the app shows real
  bytes, speed and time left.
- **`remote remove` keeps the saved sign-in for that server.** It is kept in the
  system keychain by server, so other projects and `auth login` share it. Use
  `auth logout` (or the app's sign-out) to remove it. The Add remote hint and the
  remove dialog now say so.
- **`stash -u` is accepted but does nothing: new files are always stashed.** The
  help text and the book now say so, and the app no longer offers a checkbox for it.
- **Desktop app.** Create and Clone from the repository switcher open in place, and
  Cancel returns to the open repository. A failed Open says why. Error toasts no
  longer vanish at once. Author, date, sign-off, message file and the other
  one-time save options clear after each real save. "Discard all unsaved changes"
  lists the files and names the new files it deletes. "Turn on encryption" is
  replaced by one sentence once a version exists. Staging can be cancelled. A
  sound-only `.ogv` shows the "cannot display" note instead of an empty player. An
  ignored folder is a folder row in Changes.

### Fixed — `fsck`, `verify`, `gc` and `tag` no longer invent a repository (BUG-003)

- They find the repository from a subfolder, like `status` does. In a folder that is
  not a repository they now fail with "Not a mediagit repository" and write nothing.
  Before, they said "PERFECT" and left a hidden `.mediagit` folder behind.

### Fixed — a typo in the bucket name no longer creates a new bucket (BUG-043)

- Opening S3, S3-compatible and Azure storage never creates the bucket or container.
  A missing one is refused ("That bucket does not exist"), and "Test connection" in the
  server set-up changes nothing in your storage account. Create the bucket first.
  Scripts that relied on the old auto-create must create their bucket themselves.

### Fixed — "Get latest" failed when both sides changed the same file (BUG-033)

- `pull` now stops with the same conflict as `merge`: markers in the file,
  `MERGE_HEAD` written, the file listed by `status`. Finish with
  `merge --continue`. Before, it ended with "Merge failed: no tree result" and
  left nothing to resolve.
- `merge --continue` refuses while a conflicted file is not yet added, and names
  the files.
- `merge --abort` and `merge --continue` refuse during a rebase, cherry-pick or
  revert, and name the command to use instead.

### Fixed — `merge --ff-only` made a merge commit on diverged branches (BUG-024)

- `merge --ff-only` now stops with "Not possible to fast-forward" when the branches
  have diverged, and changes nothing. Before, it made a merge commit anyway.

### Fixed — a file with a very long path made the whole version impossible to check out (BUG-008, BUG-009)

On Windows a path over 260 characters, a reserved name such as `aux.txt`, or a
name ending in a dot was stored in the version as an absolute `//?/D:/...` path.
`add` and `commit` said nothing, but `reset --hard`, checkout and clone of that
version then failed for every file in it, and the version carried the user's
local folder name. These files are now stored under their repo-relative path and
come back on checkout. The index and trees refuse any absolute or `..` path when
they are written. A file `add` still cannot store (a name ending in a dot on
Windows, or a symlink that leaves the repository) is named in a warning, with the
reason, and `add` exits 1 after staging the rest; `status` lists it as untracked
instead of hiding it. `fsck` now reports an absolute or `..` path inside an
existing version as an error. Versions already holding such a path are not
rewritten, but there is a way out: `commit`, `merge`, `rebase`, `cherry-pick`,
`revert` and `stash` refuse to build on them before changing anything and name
the path, and `mediagit add --all` removes the bad entry and re-adds the file
under its repo-relative path. `add` names what it
repaired even with `--quiet`. A linked folder that leaves the repository is
reported once. A name like `v:take1.psd` stays trackable on Linux and macOS.

### Fixed — renaming a file by letter case only saved a version that could not be checked out (BUG-011)

Renaming `art/Hero.txt` to `art/hero.txt` (or a folder `art` to `Art`) on
Windows or macOS left both names in the next version, because `add --all` asked
the filesystem whether the old name still existed and it said yes. `reset --hard`
and checkout of that version then failed, and `fsck` said PERFECT. `add` now
decides "deleted" by the exact name stored in the folder, so the old name is
staged for deletion. A version holding two names that differ only by letter case
is refused at save time, naming both paths and saying to rename one. Only a pair
the new version adds is refused: a repository that already holds such a pair (for
example `Makefile` and `makefile` made on Linux) keeps working, and `fsck` lists
the pair as a warning instead of an error. A repository that already holds both
names on Windows or macOS has a way out: `mediagit add --all` stages the deletion
of the name that is not on disk, then save again. Switching branches, `reset
--hard`, merge and rebase between two spellings used to delete the file just
written; the old spelling is now renamed to the new one before the files are
written, and a checkout that is refused or fails part-way no longer leaves tracked
files deleted. `add` now stops with an error naming a folder it cannot read,
instead of staging every file in it as deleted.

### Fixed — a fresh clone of a repository with several branches failed `fsck` (BUG-006)

A clone downloads the main branch only but wrote a tracking ref for every
branch, so `fsck` (and the checks built on it) reported those branches as
broken and `branch switch` could not open them. The clone now records the
branches it left on the server in `.mediagit/lazy-refs`. `fsck` prints a
"not downloaded yet" note for a listed branch and passes; a missing commit that
is not listed, or whose value differs, is still an error. `branch switch
<name>` downloads the branch, creates it with its upstream set and switches. Without a connection it
stops with "This branch is not downloaded yet. Connect to the server and try
again." and changes nothing. If the branch was deleted on the server, or the
server refuses the request, it says that instead. A switch refused because of
unsaved changes creates no branch and changes no setting. Whenever a branch's
commit arrives (`clone` with a tag, `fetch`, `pull`, `switch`, or an `fsck` run)
it is removed from the list, so a commit lost later is an error again; `branch
delete -r` removes its entry too. The new file is optional; repositories without it behave as before.

### Fixed — cancelling a rebase left conflict text in your files (BUG-026)

`rebase --abort` put the branch back but left the clashing file full of
conflict markers, kept the conflict flagged, and blocked a new rebase. It now
puts every tracked file back to how it was before the rebase and clears the
conflict. Files that are not tracked are left alone. While a rebase is stopped,
your files now show the new base with the clashing commit on top; before, files
changed only on the new base still showed your branch's old copy.

### Fixed — `cherry-pick` copied every earlier version of the source branch too (BUG-028)

`cherry-pick` compared against where the two branches split, so picking the
second version of a branch also brought the first, and could report false
conflicts. It now copies only the change the picked version made, also when
the pick stops on a conflict: the files that did not clash get the same result
a clean pick would, so earlier versions are not copied and changes made on
your branch are kept. With `--no-commit` the result is staged, deletions
included. `--no-commit` (for `cherry-pick` and `revert`) now takes one version
at a time and refuses several, changing nothing: a stop on a later version
used to save all of them as one version on `--continue`, or throw the earlier
ones away on `--skip`. A pick that is refused for another reason (a file not tracked is in the
way, or the version is the first one) now changes nothing and leaves no
"cherry-pick in progress". `cherry-pick --continue` also works now when the
pick was given as a branch name or a short id.

### Fixed — keeping HEAD's file in a stopped rebase, pick or undo did not count as a decision (BUG-029)

When a rebase, cherry-pick or undo stopped on a clash and you kept the version
that is already in HEAD, `add` saw "nothing changed" and left the file marked
unresolved, so `--continue` refused. Naming a clashing file in `add` now always
settles it. Adding a folder or `.` does not: it never decides a clash you did
not name. Deleting a clashing file and staging the deletion (`add -A`) also
settles it. During a rebase, `add` now compares your files with the commit the
rebase builds on, not HEAD, so an edit back to your branch's version is no
longer skipped and lost. `status --machine` also reports `operation.ours_commit`, the commit
that holds your side (during a rebase that is the branch being built on, not
HEAD), and the app uses it to take your side. In the app, the keep buttons now name the
branches ("Keep main"), and the "in progress" banner on Changes uses app words
and links to where the files are decided.

### Fixed — undoing, cherry-picking or rebasing through a conflict left a phantom "merge in progress", and the app could not open the repository (BUG-020, BUG-021)

After `revert`, `cherry-pick` or `rebase` stopped on a conflict, leaving it
with `--abort`, `--continue` or `--skip` kept the merge files, so `status`
kept saying "Merge in progress" on a clean folder. Every way out of a conflict
now removes them, and `merge --continue` also removes `ORIG_HEAD`.
`cherry-pick --continue` now refuses while a path still needs a decision, like
`rebase` and `revert` do. `rebase --skip` now drops the skipped commit's
conflict. `revert --skip`, `cherry-pick --skip` and `cherry-pick --abort` do the
same: the files go back to the last version and nothing stays flagged. A skip
only puts back the files the skipped step touched; other edits you made are
kept. `revert --skip` and `revert --continue` now go on with the rest of the
versions you asked to undo. If the rest is refused (for example a file you
edited is in the way), `cherry-pick` and `revert` keep the versions not yet
applied listed: fix the cause and run `--continue` again. `--continue` always saves the last version with
your resolution on top, and refuses to save a version with no files. `status`
now lists unresolved paths even when no operation is in progress. Separately, `status --machine` printed hint lines before its JSON
during a conflict, which the app rejected ("more than one line on stdout"), so
the repository would not open. It now prints one JSON line only, and the data
has two new fields: `operation` (`kind`, `ours`, `theirs`) and `unresolved`.
The Changes view shows a banner while an operation is stopped.

### Fixed — `push --force-with-lease` overwrote work pushed by someone else (BUG-032)

The lease was the server's own fresh answer, so it always matched and the push
behaved like `--force`. It is now this clone's remote-tracking ref
(`refs/remotes/<remote>/<branch>`). If someone pushed since your last fetch the
push is refused and the server is unchanged; with no tracking ref it asks you to
fetch first. The server now enforces the lease atomically (one lock per
repository over the compare and the write) and also refuses a lease that
expects a branch to be absent when it exists, or present when it was deleted.
Leases apply to branches only. A push of several branches is now all or
nothing on the server: every check (stale lease, fast-forward, file locks,
protected current branch, missing branch on delete) runs before the first
write, and if any ref is rejected nothing is written and the reason is shown.
Only a disk error during the write itself can leave a push partly applied; the
response then lists which refs were applied and `push` updates their tracking refs.

### Fixed — `fsck` could not detect a missing object

`mediagit fsck` is documented as detecting "corruption or missing objects", and
every QA campaign uses "fsck reports PERFECT" as its pass criterion. Deleting
the only blob in a repository produced no issues at all.

Two checks were involved and neither could see it. `check_objects` enumerates
what is present in storage and verifies each object's BLAKE3 — enumeration is
structurally unable to notice something that is *gone*. `check_connectivity`
walked commits to their parents and confirmed that `commit.tree` *existed*, but
never opened the tree, so no blob and no subtree was checked at all. The walk
stopped exactly one level above the data.

`traverse_commit` now walks the tree's entries and reports any that are absent.
Existence is tested with `ObjectDatabase::exists` (loose | manifest | pack) and
deliberately never with `read`: reading a chunked blob reassembles the whole
file, which would turn a default-on connectivity check into a full-repo
download on the multi-GB media repositories this VCS exists for. Whether the
bytes are *correct* remains `check_objects`' job.

### Fixed — `fsck --full --repair` deleted staged, stashed and mid-rebase work

`gc` roots reachability from eight places: HEAD, branches, tags, the reflog,
remote-tracking refs, stashes, in-progress operation state and the staging
index. Each was added in response to a separate data-loss report.
`check_dangling` rooted from refs alone, and `FsckChecker` held no repository
root, so it could not read the index or `STASH_LIST` even in principle.

Anything staged but not yet committed was therefore "not referenced by any
commit" — true, and precisely the wrong conclusion, because dangling objects
are marked repairable and `--repair` deletes them. A `mediagit add` followed by
`mediagit fsck --full --repair` destroyed the staged content, and the same
applied to stashes and to commits held by an interrupted rebase, cherry-pick,
revert, merge or bisect.

`fsck` now protects the same roots, and is deliberately more conservative than
`gc` on the reflog: it honours no expiry horizon, because protecting something
`gc` would collect merely leaves it for the next `gc`, while condemning
something `gc` protects destroys work the user can still reach. A checker
constructed without a repository root still reports dangling objects but never
marks them repairable, so `--repair` cannot act on a root set known to be
narrower than the collector's.

The hex-OID scanner both walkers use to read operation state now lives in one
place (`mediagit_versioning::scan_hex_oids`) rather than in a private copy
each. The two having drifted apart on which objects count as rooted is what
caused this.

### Changed — errors say what went wrong, with a code (BUG-031, BUG-044)

Every failed request now becomes a typed error, and the CLI turns the common ones
into a short plain sentence with one next action and a stable code. Before, people
saw lines like `POST /admin/repos failed with status: 400 Bad Request` or
`request failed with status 409`.

- **New `--machine` error codes:** `server_unreachable`, `server_timeout`,
  `not_signed_in`, `no_access`, `remote_not_found`, `conflict`, `request_rejected`,
  `server_error`, `request_failed`, `permission_denied`, `file_in_use`,
  `already_exists`, `disk_full`. The envelope keeps `{code, message}` and adds an
  optional `details` with the raw error chain (URL credentials and query strings
  removed). Errors that already had a code keep it.
- **The server says why it refused.** Creating a repository or person, changing a
  password or role, and deleting a repository answer 400 and 409 with
  `{"code","message"}` (for example `repo_name_invalid`, `repo_exists`,
  `repo_not_empty`, `registration_invalid`, `user_exists`, `last_admin`).
- **"Test connection" names the cause.** A wrong address, nothing listening, a host
  that does not answer within 3 seconds, and refused keys each get their own
  sentence, and a dead endpoint no longer takes 38 seconds. The test also stops
  leaving a `LAYOUT` object in the bucket (IMP-101).
- **A pull no longer blames the server for a local problem.** A full disk, a
  permission error, or a chunk whose base this download never included is reported
  as that, not as "the server sent a bad delta".

### Fixed — an S3 refusal was reported as a missing file

On S3 and S3-compatible storage, `get`, `exists` and `head` read any server error
as "the object is not there". A refused or failing request (403, 500, 503) could
therefore make a stored file look deleted. Now only a real "not found" answer
(404, `NoSuchKey`, `NotFound`) means missing; every other error is reported as
what it is, with its status and code. S3 answers 403 instead of 404 for a missing
key when the credentials lack `s3:ListBucket`, so give the credentials that
permission (see [CONFIGURATION.md](CONFIGURATION.md)); the error text now says so.

### Fixed — `fsck --repair` deleted damaged objects and could not remove a broken ref

`--repair` removed a damaged object (a loose blob, a chunk, a delta sidecar).
With missing-object detection absent, `fsck` and `verify` then reported the
repository clean while the saved version was gone for good, even when an intact
copy sat in the working folder. A broken reference was "repaired" through the
object store, but references are files managed by `RefDatabase`, so nothing
happened and the output still said "Successfully repaired 1 issue(s)".

- A damaged object is now restored from the working file when that file still
  hashes to the id in the tree (a chunk is cut from the file at its manifest
  offset and checked against its own id). The result is read back before it
  counts.
- Otherwise the damaged bytes are **moved** to `.mediagit/quarantine/<kind>/<id>`
  (kind is `loose`, `chunk`, `chunk-delta-meta` or `chunk-delta`). Nothing is
  deleted. `fsck` then reports the object as missing and exits non-zero, and the
  output lists the files that can no longer be restored.
- Broken references are removed through `RefDatabase`. `HEAD` is never removed.
- After a repair `fsck` checks again and reports only what that check confirms.
  The exit code and the issue list describe the repository as it is afterwards.
- Dangling objects are no longer a repair action; `gc` owns them. They are still
  reported.
- `fsck --repair --machine` adds `restored`, `quarantined`, `refs_removed` and
  `unrestorable_files`; existing fields are unchanged.
- `--dry-run` prints the same plan and changes nothing on disk.
- Repair order: the working file, then an intact copy in a pack, then the
  remote (`origin`, or the only remote), then quarantine. If the remote cannot
  help, one plain line says why (no remote, server not reachable, login
  refused, object not on the server). Missing files are repaired the same way.
- **Repair never deletes.** The quarantine folder `.mediagit/quarantine` holds
  every damaged copy that could not be replaced. `gc` never touches it.
- Every `fsck` run deletes a quarantined copy once its object is healthy again,
  and prints the number and size of the copies it holds
  (`quarantine_count`, `quarantine_bytes` with `--machine`).
- New `fsck --purge-quarantine` deletes every quarantined copy. It asks first,
  needs `--yes` without a terminal and with `--machine`, runs no repair, and
  repeats which files can no longer be restored.
- A new repository (`HEAD` names a branch with no commit yet) is no longer
  reported as having a broken reference.
- Repair is careful with references. A read error is never read as "missing":
  an unreadable commit is reported and not repairable. Repair checks again
  before it removes a reference, saves the reference's value under
  `.mediagit/quarantine/refs/`, and never removes `refs/remotes/*` (a lazy
  clone has tracking references for branches it has not downloaded).
- Repair checks an object again right before it moves it, and reports a failed
  move to quarantine in `repair_errors` instead of dropping it from the result.
- The list of files names saved versions that cannot be restored; the working
  copy may be fine. With a bucket as the object store, quarantined bytes are
  kept on the local disk.
- `fsck` no longer reads a delta-stored blob in full just to see that it exists.
- The remote is tried for every object repair could not restore locally,
  including commits and trees. A removed reference comes back when the remote
  delivers its commit. `--purge-quarantine --dry-run` only lists. Purge deletes
  only the files it listed. A saved reference is dropped only when the live
  reference holds the same commit and that commit reads. A failed read is no
  longer taken for damage: that object stays where it is and shows up in
  `repair_errors`. A `HEAD` with no branch is healthy only in a repository with
  no references and no commit in the object store (staged files alone do not count). If saved versions exist but no branch points to them, `fsck` reports an error. Reading an object no longer costs an extra existence probe when it is simply not stored loose, and an unreadable loose file with an intact pack copy still reads.

## [v0.7.0-rc.1] - 2026-11-03

### Security

- **Cleared the six `cargo audit` advisories blocking the release (#92).**
  `zstd` 0.13 to 0.14.3 (with zstd-safe 8.2.0 and zstd-sys 2.1.2) fixes
  RUSTSEC-2026-0391, -0398, -0403 and -0410; `ctutils` 0.4.2 to 0.4.6 fixes
  RUSTSEC-2026-0385. The zstd frame format is unchanged, so existing objects
  still decode. RUSTSEC-2026-0387 (`crypto-bigint` 0.5, timing) is ignored
  until 2026-12-01: no `jsonwebtoken` release moves off it yet, and we only
  use HS256, so the affected p256/p384 code never runs.
- **A forged delta can no longer make the client reserve gigabytes of
  memory.** A delta's stated output size (and the zstd frame's own size
  field) came straight from disk or the server and set the decode buffer up
  front, so a few bytes claiming 16 GiB could exhaust memory. Deltas up to
  64 MiB (every chunk delta) decode exactly as before; larger ones now grow
  the buffer only as real bytes are decoded. The output is still checked
  against the stated size.
- **Key files were not restricted to their owner on Windows.**
  The encryption key file got owner-only permissions on Unix (0600) but
  only inherited folder permissions on Windows, and a failure to restrict
  it was silently ignored. The CLI and the server now restrict key files to
  the owner on both platforms (an owner-only ACL on Windows) and warn if
  that fails.

### Fixed

- **`fsck` and `verify` checked the wrong storage prefix on cloud-backed
  repositories.** Run without `--path` (from inside the repository, or with
  `-C`), they looked under a `repo/` prefix instead of the repository's own
  name, so a healthy repository on S3/GCS/Azure was reported as missing its
  commits. The storage namespace now comes from the resolved directory name
  for every command. Repositories that store `repo_namespace` in their config
  were not affected.
- **A passphrase-encrypted repo asked for the passphrase twice on `push`,
  `fetch` and `pull`.** The repo key was unwrapped once for the remote
  compatibility check and again when arming it. It is now unwrapped at most
  once per process (#96).
- **`cherry-pick` and `revert` recorded an empty commit and reported
  success** when the change was already on the branch. Both now refuse with
  "nothing to commit" and a non-zero exit. `rebase` drops a replayed commit
  that became empty, as git does, unless `--keep-empty` (#97).
- **`status` listed unchanged files as staged after `reset --soft` or
  `merge --continue`.** Both leave the whole tree in the index; `status` now
  reports an index entry as staged only when it differs from HEAD.
- **gc could delete data a concurrent push or `add` was still writing.** The
  prune grace period (`MEDIAGIT_GC_GRACE_SECS`, default 3600 s) covered only
  loose objects, and only on the local backend. Orphan chunks, chunk
  manifests and blob/chunk deltas were deleted the moment they looked
  unreachable on every backend, and on S3, MinIO, B2/Spaces, GCS and Azure
  objects of unknown age were deleted too. A push writes chunks before the
  commit that reaches them, so gc running at that moment could leave the
  commit pointing at missing chunks. Now every delete list honours the grace
  period, a recent manifest keeps alive every chunk it names (a push may
  reuse an old unreferenced chunk instead of uploading it), unknown age keeps
  the object, and every cloud backend reports object age.
- **gc could delete an old object that a new commit or tree reused.** A writer
  that dedups against an existing unreachable object (a new tree naming an old
  blob, a new commit naming an old tree) only writes the new object. gc kept
  the new one under the grace period but deleted the old one it named, so the
  commit could not be checked out. Objects kept by the grace period now act as
  roots: everything they name is kept, including chunked files' manifests and
  chunks.
- **gc could delete the base of a file stored as a delta.** `add` stores a new
  version of a file as a delta against an earlier version, and that earlier
  version is named only by the delta's metadata. Once the earlier version was
  no longer reachable (it was replaced before commit, or history was
  rewritten) and older than the grace period, gc deleted it, and the newer
  version could no longer be read. gc now keeps every base on the delta chain
  of every live file, and of every delta written within the grace period (an
  `add` still in progress), and aborts without deleting anything if a delta's
  metadata cannot be read.
- **A temporary read error during gc could delete files.** While walking
  history, gc treated any commit or tree it failed to read as absent and went
  on, so everything under it looked unreachable. On a cloud backend one
  network blip during gc was enough. gc now tells a missing object (skipped,
  as before) from one that is present but unreadable, and aborts without
  deleting anything in the second case.
- **Two `gc --repack` runs in the same second could lose objects.** Packs of
  loose objects were named by a unix-second timestamp, so the second repack
  overwrote the first pack after the first had already deleted its loose
  copies. Packs are now named by their content hash.
- **An interrupted `pull` left a ref to a missing commit** (#93). `pull`
  wrote `refs/remotes/<remote>/<branch>` before downloading the commit it
  named, so a crash, power loss or cancel in between left `fsck` reporting a
  ref to a missing commit until the next successful pull. The tracking ref of
  the branch being pulled is now written only after its objects are stored.
- **An interrupted `pull` could make every later pull fail** (#95). A pull
  stopped after the commit and tree were stored but before a large file's
  manifest was written left the repository unable to pull: on retry the
  client told the server it already had that commit, the server sent no
  large files, and checkout failed with "object not found" every time. The
  tracking ref is no longer written early on retry either, so the next pull
  downloads what is missing.
- **On a server without auth, nobody could release their own lock.** `lock
  create` recorded the owner name the client sent, but `lock unlock` had no
  identity to compare, so every unlock without `--force` was refused (403),
  including the desktop app's Unlock button. `unlock` now sends the same
  identity `create` uses, and a no-auth server compares it with the lock's
  owner. Servers with auth still use the authenticated user and ignore the
  supplied name, so a writer cannot release someone else's lock by naming
  them.
- **`status` printed modified, deleted and untracked paths in a random order**
  on every run. All lists are now sorted by path, so `--porcelain` output is
  stable for scripts.
- **A copied or moved repository kept using the original's objects.**
  `init` stored the object directory as an absolute path, so a copy of a
  repository read and wrote the original repository's objects: deleting the
  original broke the copy, and work in the copy changed the original. `init`
  and local `clone` now store `.mediagit/objects`, relative to the
  repository. Repositories created by an earlier `init` still hold the
  absolute path; a local `clone` of one gets the relative path.
- **`status` on Windows missed a file replaced by delete-then-rename**
  (PowerShell `Move-Item -Force` and many application save paths). NTFS
  gives the new file the old file's creation time, so size, modification
  time and change time could all match. The stat cache now also compares
  the NTFS file index.
- **The server did not shut down cleanly on Windows** when its console was
  closed, the user logged off, or the system shut down; only Ctrl+C was
  handled. In-flight requests now finish in all four cases.
- **`install.ps1` failed on ARM64 Windows.** It asked for an aarch64 Windows
  build that is not published; it now installs the x86_64 build, which runs
  under emulation.

### Changed

- **Dependency updates** (lockfile only, within existing version ranges):
  aws-config 1.12.0, aws-sdk-s3 1.146.1, aws-smithy-http-client 1.5.1,
  google-cloud-storage 1.20.0 (with opentelemetry 0.33), keyring 4.2.0,
  sha2 0.11.1, proptest 1.12.0. Verified against live MinIO, AWS S3, GCS
  and Azure, and the Windows keychain.
- **`status` no longer re-reads unchanged files** (#94). It used to hash every
  committed file on every run, so its cost grew with the size of the working
  tree (a 500 GB repository re-read 500 GB per `status`). A stat cache
  (`.mediagit/stat-cache`, local only, never transferred) remembers each
  tracked file's size, modification time, file id, change time and content
  hash, and `status` re-hashes a file only when one of those changed or the
  entry is too recent to trust. Measured on a release build: a second
  `status` over 4 x 1 GB files takes 25 ms instead of 706 ms; building the
  cache costs under 3% on the first run. Only `status` uses the cache; the
  checks that stop switch, merge, rebase, reset and pull from overwriting
  local edits still hash every file. Known limit, as in Git: on Windows an
  in-place rewrite that keeps both size and modification time is not seen.
  `MEDIAGIT_STAT_CACHE=0` turns the cache off.

### Desktop app (preview, targets v0.8.0)

- **New `mediagit-desktop` crate and `ui/` frontend.** A Tauri 2 + Vue 3 app
  that drives the bundled `mediagit` CLI as a child process (one process per
  operation, `-C <repo> --machine <cmd>`). No second implementation of
  repository logic. Views in W1:
  - **Welcome**: open a folder, create a repository (`init`), or clone a URL
    with progress and cancel.
  - **Changes**: working-tree status, stage files (`add`), save a version
    (`commit`).
  - **History**: commit list with a commit graph and ref pills; selecting a
    version lists its changed files and, with `show --tree`, every file at
    that commit.
  - **Inspector previews**: image, video and audio preview of a selected
    file or a file from any version (extracted to a per-session temp
    folder), media metadata (`media info`), and per-file lock state.
  - **Branches**: list with ahead/behind, create, switch, rename, delete,
    plus tags.
  - **Locks**: list, lock, and release (`--force` for someone else's lock).
  - **Sync**: remotes (list, add, remove) and fetch, pull ("Get latest") and
    push ("Send") with live progress and cancel.
  - **Activity bar and drawer**: running and finished operations with their
    progress bars.
- **W2 views.**
  - **Merge & conflicts**: merge a branch (strategy `recursive`, `ours` or
    `theirs`, optional always-create-merge-version), resolve each conflicted
    file with our or their side, then finish or cancel the merge.
  - **Compare**: changed files and media property differences between two
    versions, or the working folder against the latest version, with a
    before/after preview.
  - **Tags & Stash**: create and delete tags; stash save, apply, pop, drop and
    remove-all.
  - **Undo menu** (History): revert a version (with continue, abort, skip when
    it conflicts), move the branch back with `reset` soft, mixed or hard, and
    restore one file from a version.
  - **Remote Browser**: browse a remote's folders at a ref, preview a remote
    file, or download one file without cloning (cancellable).
- **`--machine` now also covers** `merge`, `diff`, `stash`, `reset`, `revert`,
  `download` and `tag create`/`tag delete`, plus the new
  `mediagit remote ls-tree <remote> [path] [--ref <ref>]` (one remote
  directory level).
- **CLI `--machine` contract (version 1).** A global `--machine` flag makes a
  command print exactly one JSON envelope on stdout
  (`{"v":1,"ok":true,"data":...}` or `{"v":1,"ok":false,"error":{"code","message"}}`)
  and stream progress as NDJSON lines on stderr. Supported commands: `status`,
  `version`, `log`, `show`, `branch`, `tag`, `add`, `commit`, `init`, `media`,
  `remote`, `lock`, `fetch`, `pull`, `push`, `clone`. Any other command exits
  2 with error code `json_unsupported`; a prompt reached in machine mode
  fails with `needs_input` instead of blocking. Report types are exported to
  TypeScript (`ui/src/api/generated`) by `cargo test -p mediagit-cli`.
- **W3 views.**
  - **Storage** (stats), **Maintenance** (garbage collection behind a
    confirmation, integrity check, verify, each with a report and progress),
    **Security** (sign in and out, encryption keys, unlock), **Advanced**
    (rebase and cherry-pick with per-file conflict resolution, a bisect
    wizard, and reflog with "restore to here") and **Settings** (theme,
    density, author identity, config, sparse patterns).
  - **Session unlock for encrypted repositories.** When a command fails with
    `needs_input` on an encrypted repository, the app asks for the passphrase
    once and retries; concurrent failures share one dialog. The passphrase is
    kept in memory for that repository for the session and sent on the
    child's stdin only to commands that read objects (never to key, auth,
    config, version, init or clone). **Lock** in the sidebar or Security view
    forgets it; closing or switching the repository does too.
  - Locks are marked "mine" by matching the signed-in account or author name.
  - **Windows installer.** `desktop-v*` tags build an NSIS installer with the
    `mediagit` CLI bundled as a sidecar (`.github/workflows/desktop-release.yml`).
    It is not code-signed yet. CI gains a Windows desktop job.
- **`--machine` now also covers** `stats`, `gc`, `fsck`, `verify`, `auth`,
  `key`, `config`, `sparse-checkout`, `rebase`, `cherry-pick`, `bisect` and
  `reflog`. New global **`--secret-stdin`** (requires `--machine`) reads each
  secret prompt (key passphrase, recovery, login password) as one line from
  stdin; secrets are never accepted from argv or the environment in machine
  mode. See [CLI_REFERENCE.md](CLI_REFERENCE.md#machine-readable-output---machine).
- **`show <rev> --tree`** lists every file in a commit's tree (size and path,
  sorted by path), and **`show <rev>:<path> --output <file>`** writes a blob
  to a file; both have `--machine` reports.
- **Tests and QA.** Vitest unit tests, mocked Playwright, real-app Playwright
  over WebView2 (`pnpm --dir ui e2e:real`), and opt-in QA phases
  `17_desktop` (contract, engine, UI, spawn and status latency gates) and
  `17_desktop_killsafety` (kills push, fetch, pull and clone mid-run and
  checks the repository).

### Security

- **Cleared the six `cargo audit` advisories blocking the release (#92).**
  `zstd` 0.13 to 0.14.3 (with zstd-safe 8.2.0 and zstd-sys 2.1.2) fixes
  RUSTSEC-2026-0391, -0398, -0403 and -0410; `ctutils` 0.4.2 to 0.4.6 fixes
  RUSTSEC-2026-0385. The zstd frame format is unchanged, so existing objects
  still decode. RUSTSEC-2026-0387 (`crypto-bigint` 0.5, timing) is ignored
  until 2026-12-01: no `jsonwebtoken` release moves off it yet, and we only
  use HS256, so the affected p256/p384 code never runs.

### Fixed

- **`cherry-pick` and `revert` no longer create empty commits.** When the
  result matches HEAD's tree they stop with error code `empty_commit`, a
  non-zero exit and no new commit (`revert --no-commit` is exempt). `rebase`
  drops a replayed commit that adds nothing, as git does, unless
  `--keep-empty` is given.
- **A passphrase-protected repository asked for the passphrase twice per
  process**, so `push`, `fetch` and `pull` failed with a single
  `--secret-stdin` line. The unwrapped key is now read once per process.
  `cherry-pick --continue`, `--abort` and `--skip` also no longer demand the
  commits argument.
- **`status` listed unchanged files as staged after `reset --soft` or
  `merge --continue`.** Both leave the whole tree in the index; `status` now
  reports an index entry as staged only when it differs from HEAD.
- **gc could delete data a concurrent push or `add` was still writing.** The
  prune grace period (`MEDIAGIT_GC_GRACE_SECS`, default 3600 s) covered only
  loose objects, and only on the local backend. Orphan chunks, chunk
  manifests and blob/chunk deltas were deleted the moment they looked
  unreachable on every backend, and on S3, MinIO, B2/Spaces, GCS and Azure
  objects of unknown age were deleted too. A push writes chunks before the
  commit that reaches them, so gc running at that moment could leave the
  commit pointing at missing chunks. Now every delete list honours the grace
  period, a recent manifest keeps alive every chunk it names (a push may
  reuse an old unreferenced chunk instead of uploading it), unknown age keeps
  the object, and every cloud backend reports object age.
- **gc could delete an old object that a new commit or tree reused.** A writer
  that dedups against an existing unreachable object (a new tree naming an old
  blob, a new commit naming an old tree) only writes the new object. gc kept
  the new one under the grace period but deleted the old one it named, so the
  commit could not be checked out. Objects kept by the grace period now act as
  roots: everything they name is kept, including chunked files' manifests and
  chunks.
- **gc could delete the base of a file stored as a delta.** `add` stores a new
  version of a file as a delta against an earlier version, and that earlier
  version is named only by the delta's metadata. Once the earlier version was
  no longer reachable (it was replaced before commit, or history was
  rewritten) and older than the grace period, gc deleted it, and the newer
  version could no longer be read. gc now keeps every base on the delta chain
  of every live file, and of every delta written within the grace period (an
  `add` still in progress), and aborts without deleting anything if a delta's
  metadata cannot be read.
- **A temporary read error during gc could delete files.** While walking
  history, gc treated any commit or tree it failed to read as absent and went
  on, so everything under it looked unreachable. On a cloud backend one
  network blip during gc was enough. gc now tells a missing object (skipped,
  as before) from one that is present but unreadable, and aborts without
  deleting anything in the second case.
- **Two `gc --repack` runs in the same second could lose objects.** Packs of
  loose objects were named by a unix-second timestamp, so the second repack
  overwrote the first pack after the first had already deleted its loose
  copies. Packs are now named by their content hash.
- **An interrupted `pull` left a ref to a missing commit** (#93). `pull`
  wrote `refs/remotes/<remote>/<branch>` before downloading the commit it
  named, so a crash, power loss or cancel in between left `fsck` reporting a
  ref to a missing commit until the next successful pull. The tracking ref of
  the branch being pulled is now written only after its objects are stored.
- **An interrupted `pull` could make every later pull fail** (#95). A pull
  stopped after the commit and tree were stored but before a large file's
  manifest was written left the repository unable to pull: on retry the
  client told the server it already had that commit, the server sent no
  large files, and checkout failed with "object not found" every time. The
  tracking ref is no longer written early on retry either, so the next pull
  downloads what is missing.
- **On a server without auth, nobody could release their own lock.** `lock
  create` recorded the owner name the client sent, but `lock unlock` had no
  identity to compare, so every unlock without `--force` was refused (403),
  including the desktop app's Unlock button. `unlock` now sends the same
  identity `create` uses, and a no-auth server compares it with the lock's
  owner. Servers with auth still use the authenticated user and ignore the
  supplied name, so a writer cannot release someone else's lock by naming
  them.
- **`status` printed modified, deleted and untracked paths in a random order**
  on every run. All lists are now sorted by path, so `--porcelain` output is
  stable for scripts.

### Changed

- **`status` no longer re-reads unchanged files** (#94). It used to hash every
  committed file on every run, so its cost grew with the size of the working
  tree (a 500 GB repository re-read 500 GB per `status`). A stat cache
  (`.mediagit/stat-cache`, local only, never transferred) remembers each
  tracked file's size, modification time, file id, change time and content
  hash, and `status` re-hashes a file only when one of those changed or the
  entry is too recent to trust. Measured on a release build: a second
  `status` over 4 x 1 GB files takes 25 ms instead of 706 ms; building the
  cache costs under 3% on the first run. Only `status` uses the cache; the
  checks that stop switch, merge, rebase, reset and pull from overwriting
  local edits still hash every file. Known limit, as in Git: on Windows an
  in-place rewrite that keeps both size and modification time is not seen.
  `MEDIAGIT_STAT_CACHE=0` turns the cache off.

## [v0.6.0-rc.1] - 2026-10-23

GA clearance at `ebe61e4`, SCALE tier, all backends (local, MinIO, AWS S3,
Azure Blob, GCS): campaign `20261022-ga-060rc1-1` 278 pass / 0 fail / 1 skip
(`A8-disk-full`, needs an elevated shell); campaign `20261022-ga-060rc1-2`
269 pass / 3 fail, where the only failures are one GCS server startup probe
that timed out (transient; the same build's GCS probe passed in 5 s three
minutes earlier) and the report gate counting it; phase `06_remote` then
rerun twice on all backends, 36 / 36 pass each, every GCS gate included.

Container and model-weight savings cycle (2026-10-20/22, branch
`feat/container-savings`). These changes postdate the 0.5.0-rc.1 GA
clearance and ship as their own release: they add an on-disk delta
format older binaries cannot read (opt-in) and change default chunking
for PDF/Illustrator/Figma, so v0.5.0-rc.1 is tagged as cleared and this
release needs its own QA campaign before it ships. Repositories made
with v0.6.0-rc.1 and `MEDIAGIT_TENSOR_DELTA=1` cannot be read by older
binaries; re-create pre-release test repositories after upgrading.
All numbers below are from real repositories (`add` + `commit` + `branch
switch`, release build, two interleaved rounds, every checkout byte-exact).

### Added

- **Stream-boundary chunking for PDF, Illustrator, Figma, Sketch, XD and
  IDML, on by default.** Chunk cuts land on embedded-stream boundaries (PDF
  `stream`/`endstream`, ZIP entries), so an edited stream no longer shifts
  its neighbours' chunks. Measured: a 6-version Figma chain stores 102.9 MB
  instead of 127.6 MB (−19%), a 30 MB Adobe PDF pair −4%, `add` ~10% faster,
  checkout unchanged; Photoshop, large Illustrator files and PDFs under
  5 MiB are unchanged. `MEDIAGIT_STREAM_CUTS=0` restores the previous
  chunking. Files without the format's magic bytes, and files above
  `MEDIAGIT_CONTAINER_CHUNK_CAP_MB`, use the previous path.
- **Model-weight deltas for `.safetensors` (opt-in, `MEDIAGIT_TENSOR_DELTA=1`).**
  Each chunk is stored as an XOR of its float byte-planes against the
  previous version's chunk at the same offset, falling back to the existing
  dictionary delta and then to a full chunk. Measured on the final build:
  Pythia-70M checkpoints −15% stored with `add` ~6.5x faster, SmolLM2
  base→instruct −12% with `add` ~4x faster, a 12-version training chain −49%
  with `add` 5–10x faster; peak `add` memory drops ~35% (551 → ~365 MB).
  Checkout of the newest version costs up to ~1 s more (each delta hop is one
  more decode pass); off by default for that reason. Repository format note:
  binaries older than v0.6.0-rc.1 cannot read XP deltas (they stop with
  "missing ZD magic", they never misread data).

### Fixed

- **`gc` could delete chunks of a file it could not read.** A reachable
  manifest that failed to parse was skipped with a debug log, so its chunks
  and chunk-deltas looked unreachable and were removed. `gc` now aborts
  without deleting anything.
- **Server browse download did not check the whole file.** A manifest
  listing valid chunks in the wrong order downloaded as a complete, wrong
  file. The last chunk is now held until the file's BLAKE3 matches, so a
  bad file ends short of `Content-Length` and the client sees a failed
  download.
- **`gc` could delete the base of a chunk delta.** A reachable chunk stored as
  a delta keeps its base chunk alive only through the delta chain; `gc` did
  not walk that chain, so a base reachable from nothing else was swept and the
  file could no longer be checked out. `gc` now keeps every base on the chain
  of every reachable chunk (cycle-guarded).
- **`gc` now aborts when a reachable manifest has vanished** instead of
  treating the file as having no chunks.
- **Browse download rejects a manifest with no chunks for a non-empty file**
  instead of returning an empty 200.
- **A delta base is hash-checked before it is used for encoding,** so a
  corrupt base can no longer be baked into a new delta.

### Changed

- **Checkout of delta-stored chunks runs in parallel.** Delta decode and the
  per-chunk hash checks moved off the async reader onto the blocking pool,
  as full chunks already did; every integrity check is unchanged. Measured
  checkout 23–31% faster on a mixed PDF/Illustrator/Photoshop/Figma repository
  (0.65 → 0.45 s older versions, 0.71 → 0.55 s newest; see BENCHMARKS),
  1.6–2.2x faster on delta-only chunk reads, for ~11 MB more checkout peak memory.
- **Illustrator files are compressed with zstd** instead of stored as-is:
  small `.ai` files shrink 13–35%, large ones ~0.3% (existing expansion
  guard still stores incompressible data raw).

- **Dependencies:** `aes` 0.9 and `aes-gcm` 0.11 (at-rest ciphertext is
  byte-identical; pinned golden vectors and the XAES spec vectors pass
  unchanged), AWS SDK group and `google-cloud-auth` 1.17.

### Investigated and not shipped

Each was measured and parked because it did not improve the product; the
evidence is in `.serena/memories/preflate-container-transform-parked-2026-10-20.md`
and the project memory.

- Reversible deflate recompression (preflate): large savings on gzip,
  `.npz`, gzip `.blend` and some PDFs, but checkout 12–336x slower, also in
  per-stream and "newest version raw" variants.
- Bit-exact zstd re-encode of Figma and Blender payloads: works with pinned
  libzstd versions, but needs a second vendored libzstd and gains less than
  stream-boundary chunking.
- A smaller creative chunk size: −30% on Figma but +34% on large Illustrator
  files in a real repository.
- A delta-depth cap and a folded multi-hop decoder for tensor deltas: the
  cap cost storage and the fold did not help a real checkout; the parallel
  reader above fixed the actual bottleneck.

## [v0.5.0-rc.1] - 2026-10-19

### Licence

- **Free production use is now limited to Small Organisations**: fewer than 10
  people (employees plus full-time contractors), less than USD 250,000 annual
  revenue and less than USD 1M of lifetime equity funding, counted together
  with affiliates. Educational institutions, registered non-profits and
  open-source projects count as Small Organisations regardless of size. Larger
  organisations need a Team or Enterprise licence for production use.
  Non-production use (evaluation, pilots, testing) stays free for everyone. See [LICENSE](LICENSE) and
  [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md).
- Applies from `v0.5.0-rc.1` onward. Earlier releases keep the grant they were
  published under.

### Added

- **Frame-aligned chunking for MOV/MP4/M4V/M4A/3GP at any file size.** The
  sample tables are read and chunks are cut on frame boundaries, so trims,
  inserts and re-exports of the same frames store only the changed frames.
  Measured on DaVinci Resolve ProRes 422 HQ exports: an insert stores 1.4 MB
  instead of 53.9 MB, a trim 0 MB instead of 4.4 MB. Colour grades and full
  re-encodes still store a full new copy. Any parse or validation failure
  falls back to the previous chunker. `MEDIAGIT_VIDEO_CHUNKER=cdc` selects the
  old path.
- **Whole-file BLAKE3 check at checkout**, on top of the per-chunk check.

### Fixed

- **Files over 16 GiB**: `fsck`, `show`, `merge`, `diff`, `stash`, `download`
  and the server's repair endpoint read whole objects into memory and failed
  above 16 GiB. They now stream (tested at 17.9 and 19.3 GiB).
- **Restore from packed chunks** was quadratic (hours for a 5 GB file); packed
  reads now use an in-memory locator and ranged reads. A truncated pack delta
  entry that made some packed chunks unreadable is also fixed.
- **`add` memory**: hashing a large file no longer maps the whole file (working
  set 7.8 GB to 361 MB on a 19 GB file), and in-flight chunk data is capped
  (`MEDIAGIT_ADD_INFLIGHT_MB`, default 128).
- **`add` of several files at once** could peak at 5–7 GB (five 42 MB WAV
  versions): every file compressed on its own unbounded set of threads, and
  zstd was not told the input size. Compression now passes the size (same
  output size, ~40% less memory per context) and large-chunk compressions
  share one process-wide cap (`MEDIAGIT_ADD_COMPRESS_CONCURRENCY`, default one
  per core, max 16).
- **Concurrent writes could build an over-deep delta chain** (depth 11–13
  against a cap of 10, leaving a repository unpushable) when two writers
  stored the same chunk against different bases. A chunk already committed
  as a delta now refuses a second base.
- **Legacy MP4 parser** overflow and hang on crafted box sizes.
- **Azure**: a disabled account or auth failure was reported as
  "container could not be created (411)"; the real cause is now shown.

### Changed

- Intra-only video (ProRes, DNxHR) chunks are stored, not zstd-compressed
  (measured ratio 1.0000).
- The `add` delta-base cache default is 128 MiB, down from 256 MiB
  (`MEDIAGIT_CHUNK_CACHE_BYTES`). Measured: across commits the cache never
  changed what is stored; within one `add` it is what lets a chunk delta
  against a base still in flight, and 64 MiB already kept every delta.
- `rustls` 0.23.46 and patch releases of `event-listener` and `chacha20`
  (security advisories).
- The server verifies pushed packs with one ranged read per span of adjacent
  entries instead of one per entry (`MEDIAGIT_PACK_VERIFY_SPAN_BYTES`), and the
  chunk proxy checks the pack index before the loose path. A batch proxy
  download reads a whole pack only when at least 90% of it is wanted (was
  50%). Fewer billed storage requests; every entry is still hash-checked.

### Validation

- Two consecutive SCALE QA campaigns on the final build (`ga-050rc1-3`,
  `ga-050rc1-4`, 2026-10-20): 262 gates each, 261 pass, 0 failures, 1 skip
  (`A8-disk-full`, needs an elevated shell), all 17 phases, across MinIO, AWS S3,
  Azure Blob, GCS and local. An earlier clearance (`ga-050rc1-1`/`-2`,
  2026-10-19) was voided by the security and memory fixes that followed it.
  Campaigns now empty the cloud test stores after each run.
- `A8-disk-full`, the one skipped gate, was run separately under elevation on
  the same build (2026-10-20) and passes: `add` onto a full 100 MB volume fails
  cleanly without a panic, the repository stays fsck-clean, and a retry after
  freeing space succeeds.
- New campaign phase `16_video` (video dedup chain, a file over
  16 GiB through every command, memory ceiling, round-trip hash).

## [v0.4.0-rc.1] - 2026-09-19

### Upgrading — every breaking change in one place

Read this before upgrading a server or a shared repository. Four changes need a
decision or an action; everything else migrates itself.

| Change | What happens if you do nothing | Action |
|---|---|---|
| **`allow_open_registration` now defaults to `false`** | A server with `enable_auth = true` and no explicit setting stops accepting anonymous `POST /auth/register`. | Bootstrap with `mediagit-server admin create`, or set `allow_open_registration = true` to keep open signup. |
| **Config keys removed (`config_version` 4)** | Nothing. Older configs migrate on first load; the original is kept at `config.toml.bak`. | None. Remove the keys from any config you generate, or they will be dropped for you. |
| **Unknown config keys are now rejected** | A typo, or a key from a document that never matched the schema, fails the command instead of being ignored. | Put keys MediaGit should not interpret under `[custom]`. The error names the offending key. |
| **`remote set-url --push` now takes effect** | Pushes start going to the push URL. If one was set and you were relying on it being ignored, the destination changes. | Check `mediagit remote show <name>`; it has always displayed the push URL, it just was not used. |

The removed config keys are `[app]`, `[observability]`,
`[observability.metrics]`, `[security]`, `[security.rate_limiting]`,
`[performance.cache]`, `performance.buffer_size` and
`[remotes.<name>].default_fetch`. All were parsed and validated and read by
nothing. Where the settings that sound load-bearing actually live is documented
in `CONFIGURATION.md`.

### Fixed — a heap allocation for every log line

Wiring the server to `mediagit-observability` (see "JSON logs reachable from
both binaries" below) kept the log OUTPUT byte-for-byte identical and quietly
changed its cost: `get_writer` returned `fn() -> Box<dyn io::Write + Send>`, so
every event heap-allocated a box and wrote through a vtable. The bare
`fmt::layer()` it replaced used `io::stdout` directly with neither. The server
logs at `tower_http=debug` — one span per HTTP request — so a push issuing
thousands of chunk requests paid thousands of allocations that did not exist
the day before.

Replaced with a `MakeWriter` over `EitherWriter<Stdout, Stderr>`, which keeps
the stdout/stderr choice without erasing the type. Output is unchanged; the
allocation is gone.

Worth stating because the gate could not have caught it: a refactor that
preserves observable output can still change cost, and a test that diffs log
lines will pass throughout.

### Added — the accept-to-router gap is now instrumented

The server heartbeat gained `read_from` and `bytes_read` alongside `accepted`
and `routed`. Between "the kernel accepted a connection" and "a request reached
the router" there was no instrumentation at all, and five stalls across two
weeks died in that gap without any of them being able to name a component.

The two counters split it: `accepted` climbing while `read_from` stays frozen
means no bytes arrived; both climbing while `routed` stays frozen means bytes
arrived and did not become a request. On its first campaign the split produced a
decisive reading — `accepted=48 routed=0 read_from=0` over 120 s — and the
per-attempt rate identified the stalled client as the health poller rather than
anything in MediaGit.

Diagnostic only; no behaviour change. It does cost two relaxed atomic increments
on a connection's first read and one on each read after, which is stated in the
source rather than described as free.

### Fixed — `remote set-url --push` set a push URL that nothing pushed to

`mediagit remote set-url --push <url>` stored the value, printed "Changed push
URL for 'origin'", and `mediagit remote show` displayed it — while `push`
resolved the destination through the fetch-side lookup and went to `url`
regardless. An operator redirecting pushes at a new server got a success
message, a config that agreed with them, and pushes that kept going to the old
one.

`Config::resolve_push_url` now exists and `push` uses it. A remote without a
push URL still falls back to `url`, and setting one does not redirect fetches.

### Removed — `[remotes.<name>].default_fetch`

Written by `RemoteConfig::new` into every config that has ever had a remote, and
read by nothing. Existing configs keep loading and the key is dropped the next
time the file is written.


### Added — JSON and compact logging, reachable at last

`mediagit-observability` has shipped a working, tested JSON log renderer for as
long as it has existed, and **neither binary could select it**. The server had
no dependency on the crate at all and built a bare `tracing_subscriber`
`fmt::layer()`; the CLI depended on it and hardcoded `LogFormat::Pretty`.

- **Server**: `log_format` in `mediagit-server.toml` — `"full"` (default),
  `"pretty"`, `"compact"` or `"json"`.
- **CLI**: `mediagit --log-format json ...` — `pretty` remains the default.
- **Either**: `MEDIAGIT_LOG_FORMAT`. The CLI flag wins over it.

An unrecognised value is an error, not a silent fallback: a script that asked
for JSON and quietly got pretty produces a log nothing can parse, and finds out
somewhere else entirely.

**Default output is unchanged on both binaries.** The server's default is
`full` — tracing's default single-line format, which is what `fmt::layer()`
produced — and *not* `pretty`, which is the multi-line renderer. A
`LogFormat::Full` variant was added for exactly this reason, so that making
JSON reachable could not silently reformat every line the QA harness parses.

`RUST_LOG` (server) and `MEDIAGIT_LOG` (CLI) still control the *filter* and are
unaffected. `RUST_LOG_FORMAT`, documented in three places, was read by no code
at any point and is gone from the docs.

### Removed — `mediagit-observability::macros`

`log_info!`, `log_debug!`, `log_warn!` and `log_error!` had zero callers in the
workspace and each was an exact alias of the `tracing::` macro of the same name,
including the "structured fields" arm that expanded to syntax `tracing` already
provides.

### Changed — BREAKING: `config_version` 4 removes the dead-config family, and unknown keys are now rejected

Twenty-four keys in `.mediagit/config.toml` were parsed, validated, and read by
nothing. They are gone: `[app]`, `[observability]`, `[observability.metrics]`,
`[security]`, `[security.rate_limiting]`, `[performance.cache]` and
`performance.buffer_size`.

**No action is required.** An older config migrates on first load: the original
is copied to `config.toml.bak` and the dead sections are dropped from the
rewritten file.

**Unknown keys are now an error.** Previously a typo such as `cors_orgins`
parsed, validated, reported success and did nothing — indistinguishable from a
key that had been removed and from one that never existed. Put keys MediaGit
should not interpret under `[custom]`; anything there is preserved untouched.

Where the removed settings actually live: CORS, rate limiting, TLS and auth are
`cors_allowed_origins`, `enable_rate_limiting`, `rate_limit_rps`,
`rate_limit_burst`, `tls_cert_path`, `tls_key_path` and `enable_auth` in
`mediagit-server.toml`; client credentials are `[remotes.<name>].token` /
`.api_key`; metrics are `MEDIAGIT_METRICS_ADDR`. `[performance.cache]` has no
replacement — no cache was ever implemented.

This is the fourth instance of the same pattern, after `encryption_at_rest`,
`allow_open_registration` (below) and the `[performance.connection_pool]` /
`[performance.timeouts]` sections that had never existed on the schema at all.
A symbol grep found none of them, because two of the dead types were named
`RateLimitConfig` and `MetricsConfig` — which are also the names of the
genuinely live types in `mediagit-server` and `mediagit-metrics`.

### Fixed — a broken `config.toml` silently reset the repository

`create_storage_backend` did `Config::load(..).unwrap_or_default()`. Since
`Config::load` already returns the default for an *absent* file, that could only
ever swallow a real error — and `resolve_repo_id` then persisted the resulting
default over the real config. One command against an unreadable config and the
repository lost `cdc_seed` (moving every future chunk boundary and destroying
dedup against its own history), `repo_namespace` (writes landing under a
different key prefix), `layout_version` and `storage.base_path`, then reported a
namespace collision against itself. `add` had the same shape on `cdc_seed`.
Both now fail the command and leave the file alone.

### Fixed — `allow_open_registration` was wired to nothing (AU-3)

Every `AuthService` constructor hardcoded `true`, and no code in
`mediagit-server` assigned the parsed config value onto the service, so
`allow_open_registration = false` in `mediagit-server.toml` — which the `init`
wizard writes for every new install — had no effect. On a fresh authenticated
server an anonymous caller could register, receive `Role::Read`, and read every
repository through the no-grants fallback. Write was never exposed.

**BREAKING:** the default is now `false`. A server that wants open signup must
say so explicitly. The startup warning has also been corrected — it claimed
self-registered users received write permissions, which stopped being true
some time ago — and split, so the flat-authorization condition is reported
whether or not registration is open.

### Added — provider upload attestation

The server no longer re-reads a pushed pack out of the bucket when the storage
provider has already validated a checksum of the assembled object at upload. On a
16 GB push that read-back was 10.03 GB pulled back out of the bucket, on the same
link the push had just used.

- **AWS S3** — full-object CRC64NVME, validated by S3 at `CompleteMultipartUpload`.
- **GCS** — crc32c, **compared** against the client's folded per-part digests rather
  than merely observed. GCS stores a crc32c for every object, so a presence check
  would report "attested" for every upload ever made, including corrupt ones.
- **Azure** — no validated whole-blob digest exists, so Azure keeps the read-back.
  A 16 GB Azure push therefore does ~10 GB of reads that S3 and GCS do not. See
  `CLOUD_ARCHITECTURE.md` → Upload Attestation.

Attestation proves the bucket holds the bytes we sent. It does **not** prove a
pack's contents match its manifest — that is enforced on the read path
(`slice_verifies`, `put_compressed_chunk`), unchanged and always on. Fail-closed
throughout: an unknown backend, a missing digest, a HEAD error or a permission gap
all read as "not attested" and the read-back runs.
`MEDIAGIT_PACK_ATTEST_SKIP_READBACK=0` restores the old behaviour.

A low-rate background scrub (`MEDIAGIT_PACK_SCRUB_INTERVAL_SECS`, default 300s,
`0` disables) content-verifies attested packs, so a pack nobody reads is still
checked. It yields to live transfers rather than competing with them.

This preserves the integrity guarantee 0.3 already had. The pre-0.4.0 read-back
spent the same ~10 GB of reads for a 16 GB repository — at push time, on the
critical path. The scrub moves those reads off the push instead of adding them,
which is why the net of this release is a faster push (34.5 → 24.7 min measured)
and lower server memory (80.8 → 33.4 MB) at the same verification and the same
egress. Setting `0` is a supported trade — cheaper bytes for later detection —
but it does mean an attested pack nobody reads is never content-checked.

### Fixed — transfer resilience

- **A single failing pack no longer drops the whole clone to the per-chunk path.**
  One pack's fetch error short-circuited the entire pack-mode pull, and the caller
  then discarded every pack that had succeeded. On a degraded link this turned a
  22-minute clone into 1,568 per-chunk requests with single chunks re-requested up
  to 16 times. A failed pack now keeps the chunks it did fetch (they are written
  and verified as each range arrives) and only its missing chunks fall back.
  Present since 2026-06-02; latent until a link is bad enough to trigger it.
- **Multipart commit lists are now sorted by part number on GCS and S3.** Both
  providers reject an unordered list (`InvalidPartOrder`) and neither backend
  sorted. This worked only because the client happens to upload parts
  sequentially — parallelising part upload would have failed every commit *after*
  all parts were uploaded and paid for.
- **A verification that could not finish is no longer reported as corruption.**
  The scrub treated "wall-clock budget exhausted" and "found bad entries" as the
  same result, logging a false quarantine claim and dropping the pack's marker, so
  the one pack whose content had never been checked became the one pack that never
  would be.
- **The scrub yields the link.** It now skips a tick while the data plane is busy
  or another verification holds the verify permit, instead of reading packs out of
  the bucket while a push saturates the same connection.


### Removed (configuration)

Config keys that were parsed and round-tripped but never read by any consumer
have been deleted from `schema.rs`. Each was verified to have zero read sites
outside `mediagit-config` before removal:

- the whole `[compression]` section (`enabled`, `algorithm`, `level`,
  `min_size`, and the `algorithms` override map). Compression is, and always
  was, chosen per file type by `SmartCompressor`; these keys never influenced it.
- `[performance] max_concurrency`
- `[performance] chunk_write_concurrency` — **the TOML key only.** The
  `MEDIAGIT_CHUNK_WRITE_CONCURRENCY` environment variable is read directly by
  the chunked-write worker pool and remains live.
- `[performance.connection_pool]` — `min_connections`, `max_connections`,
  `timeout`, `idle_timeout`
- `[performance.timeouts]` — `request`, `read`, `write`, `connection`

Also removed: `ConfigLoader::apply_env_overrides` and `load_with_overrides`, the
only readers of 14 inert `MEDIAGIT_*` variables. `Config::load()` never called
them, so those variables had no effect. `MEDIAGIT_API_KEY` and
`MEDIAGIT_CHUNK_WRITE_CONCURRENCY` were also read there but have independent
real read sites and are unaffected.

**Impact: none in practice.** The crate does not set `deny_unknown_fields`, so
an existing `config.toml` containing any of these keys still loads; they are now
unknown keys and are ignored with a warning. Nothing read them before either, so
no behaviour changes either way — which is why this is recorded as a plain
removal rather than a breaking change. Documentation that told users to tune compression
levels or raise `[performance.timeouts]` was describing controls that did not
exist; it has been corrected to point at the environment knobs that do work
(`MEDIAGIT_DATA_READ_TIMEOUT_SECS`, `MEDIAGIT_UPLOAD_CONCURRENCY`,
`MEDIAGIT_HTTP_POOL_MAX`, and others).

### Performance

- **Pack uploads no longer hold the whole pack in RAM (X2).** A 64 MiB cloud
  pack was read into memory in full before multipart upload even started, and
  each part was copied again per attempt — a ~512 MiB floor at the default
  concurrency of 8, which is why that knob is capped there against a limit of
  64. MPU parts are natural range reads, so the pack is now streamed one part at
  a time and peak residency is one part rather than the whole object. The
  single-PUT and proxy fallbacks still read it whole, deliberately: neither has
  part granularity.

  **Measured, against a real bucket, with a measured counterfactual.** 768 MB
  over MinIO, 12 packs of 64 MiB, 16 MiB parts. The control arm raises
  `MEDIAGIT_MPU_THRESHOLD_BYTES` above the pack size, which sends the shipping
  binary down the single-PUT fallback — the pre-X2 memory shape, reproduced
  without a revert or a rebuild:

  | arm | client peak working set |
  |---|---|
  | MPU, concurrency 1 | 39.8 MB |
  | MPU, concurrency 8 | 149.8 MB |
  | whole-pack path, concurrency 8 | 539.0 MB |

  That is **389 MB saved, 3.6x**, and **15.7 MB per extra in-flight pack** — one
  16 MiB part, which is exactly the claim. It was not, at first: the initial
  implementation still copied each part a second time, because the send clones
  its body on every attempt including the first and the part was a `Vec<u8>`.
  That read as 31.5 MB per pack, almost exactly two parts, and was only visible
  because the number was taken. It is a `Bytes` now, so the clone is a refcount
  bump — the same fix `pack_builder.rs` already applies on the single-PUT side.

  The new standalone phase `15_packmem` is that measurement, so the claim can be
  re-run rather than believed. It gates on the per-pack slope, refuses to score
  a payload too small to saturate the concurrency it is testing, and asserts the
  MPU path was actually taken — a backend without presigned MPU answers 501 and
  degrades silently to single PUT, so a successful push proves nothing about
  which path ran. It is not in the default campaign: peak-RSS sampling is
  process-wide, so it has to run alone.

  `MEDIAGIT_PACK_UPLOAD_CONCURRENCY` is still deliberately NOT raised. The
  ceiling is now measured and it is real, but raising the default is a
  throughput change and this release times no push end to end.

- **Large-buffer hashing uses BLAKE3 tree hashing above 256 KiB (B1).**
  Measured on a 20-core machine: rayon is 1.67x at 256 KiB rising to 8.48x at
  16 MiB, but **4x slower at 64 KiB**, so a blanket enable would have penalised
  the common small-hash case. Those are single-shot figures on an idle machine;
  the download and add paths already hash concurrently and contend for one rayon
  pool, so the aggregate gain under real load is smaller and is not claimed.
  Output is byte-identical either side of the threshold, asserted rather than
  assumed.

### The cloud ceiling is the link, and here is this month's number (T1)

Nothing in this release claims to make anything faster, and the one throughput
measurement taken says why that would be the wrong goal. 768 MB pushed to S3 in
`ap-south-1`, twice, same payload shape, CDC seed pinned, differing only in
`MEDIAGIT_PACK_UPLOAD_CONCURRENCY`:

| concurrency | wall | throughput |
|---|---|---|
| 1 | 262.0 s | 2.93 MB/s |
| 8 | 157.2 s | 4.89 MB/s |

**8x the concurrency bought 1.67x.** That is the signature of a path limited by
bandwidth rather than by software, and it reproduces a measurement taken 15
months earlier on different hardware, where 32x bought 1.63x. The absolute
numbers are lower now — the link is slower than it was — but the shape is
identical, which is the part that matters: there is no concurrency setting that
reaches the 14.22 MB/s figure over this link, because the link does not carry it.

Two things follow, and both are worth stating plainly rather than leaving for
someone to rediscover:

- **The 14.22 MB/s push SLO is a fast-backend SLO.** Local measures ~285 MB/s,
  about 20x that floor. Holding a WAN-bound cloud push to the same number
  compares a link to a disk.
- **Raising upload concurrency is not the lever here.** The memory ceiling that
  capped it is gone (see X2 above), but removing a cap does not create
  bandwidth. On a fat link it may matter; on this one it buys 1.67x and then
  stops.

Both arms completed with exit 0 and neither showed a stall. The
`MEDIAGIT_PACK_UPLOAD_CONCURRENCY` knob is independently proven live rather than
assumed so — a null result from a dead knob is a measurement of nothing, and
this project has had one before (`MEDIAGIT_GCS_UPLOAD_CONCURRENCY`, inert on the
presigned path). The same two values move peak working set 39.8 MB → 149.8 MB in
`15_packmem`, so the knob demonstrably reaches its fan-out.

No clone was timed, and no backend other than S3 was measured.

### Testing

- **`A8-disk-full` executed for the first time, and passed.** The drill was
  the one standing unexpected-skip in every campaign to date: it needs an
  elevated shell for `diskpart attach vdisk`, and there is no non-elevated way
  to cap a volume's size on Windows. Run under elevation, `mediagit add` of a
  55 MB incompressible fixture into a repo on a 100 MB NTFS volume fails with
  `Store chunk: There is not enough space on the disk. (os error 112)` — exit
  1, no panic, cause named — and `fsck` immediately afterwards reports PERFECT
  with the pre-existing commit intact, so the partial chunk writes leave
  nothing behind. A subsequent add and commit succeed and fsck stays PERFECT.
  Disk exhaustion, on a product whose failure mode under a full disk would be
  data loss, is now tested rather than assumed.

  Two harness faults had to be cleared first, both of which had been invisible
  precisely because the drill had never run. It passed an absolute path to a
  helper that resolves names under `work/`, so `Join-Path` threw before
  diskpart's volume was ever used; and it asserted a clean `fsck` on a repo
  with no commits, where `mediagit init` leaves HEAD pointing at a
  `refs/heads/main` that does not exist yet and fsck says so in a warning that
  the harness substring-matched as a failure. The drill now seeds a commit
  first, which also makes the assertion the one worth making — that the failed
  add damaged neither the new object nor existing history.

### Fixed

- **gc could collect objects it had only just seen written (VC-2).** Rooting is
  racy against a concurrent writer: a chunk uploaded but not yet referenced by
  any ref is unreachable, and the victim cannot recover — push dedups without
  re-verifying, so the loss surfaces later as a terminal 404 on clone. `gc` now
  refuses to delete objects written inside `MEDIAGIT_GC_GRACE_SECS`
  (default 3600). Needs an object age, so `StorageBackend::modified_at` was
  added; it defaults to `Ok(None)` meaning **unknown**, never "old".
  `LocalBackend` implements it and `NamespacedBackend` forwards it — the latter
  matters because every local repo is wrapped in one, so inheriting the default
  would have left the guard present and blind. Cloud backends still report
  unknown and keep the previous behaviour; those objects are counted and
  reported with a warning naming the cause rather than silently skipped.

- **A chunk body that died mid-stream killed the whole transfer (R-HARD).**
  `get_chunk_with_retry` retried `send()`, whose future resolves when the
  response *headers* arrive; the bytes were read outside every retry. ga47
  logged 44 such aborts, all of which recovered by luck. A clone has no luck to
  spare — `buffer_unordered` + `result?` is fail-fast, so one abort discarded
  every byte already downloaded. Both the in-memory and stream-to-disk paths now
  re-issue the GET on a mid-body failure; re-fetching is safe because chunks are
  content-addressed. The streamed path recreates its temp file per attempt
  rather than resuming, since a range-resume against a server that ignores
  ranges yields a wrong-but-plausible chunk that only surfaces later as
  corruption.


- `remote add` / `remote set-url` accepted `file://`, `ssh://` and `git://`,
  none of which any transport implements. A remote configured with one would be
  written successfully and then fail on first push. Both scheme gates are now
  HTTP(S)-only: `validate_url` (`commands/remote.rs`) and, more importantly,
  `Config::resolve_remote_url` (`mediagit-config/src/schema.rs`) — the latter is
  what `push`, `pull`, `fetch`, `clone`, `lock`, `auth` and `download` route
  through, and it previously passed a bare `ssh://` URL straight to the
  transport. Unit tests covering both were verified to fail before the fix.

## [v0.3.0-rc.5] - 2026-09-09

Cleared for release by two QA campaigns — **239 gates each: 238 pass, 0
failures, 1 skip, all 14 phases, across all five backends** — on byte-identical
binaries, plus a green workspace suite (**2,238 passed, 0 failed**).

The skip is `A8-disk-full`, the same gate in both runs. It needs an elevated
shell to attach a size-capped volume, and the campaign runs unelevated, so the
disk-full path has never actually been exercised — stated here rather than
rounded up into a clean sweep. (These numbers previously read "243 gates each,
0 failures" and described the runs as clean; `reports/20260909-ga50` and
`-ga52` both record `pass=238 fail=0 skip=1` and a verdict of
`PASS-WITH-SKIPS`.)

A third campaign, run between the two, failed and is described under *Known
issues* rather than omitted: its one failure was a harness defect (the suite
waited 60 s for a server whose own startup probe is allowed 90 s), not product
code. An earlier pair of campaigns cleared an earlier subset of this same
release at 237 gates each; the transfer fixes below landed after that pair and
were validated by the 239-gate pair. Both pairs ran through a degraded network
and neither lost a gate; see the pack-upload section below.

### Fixed — a clone died because a retry budget was sized for the wrong failure

A clone against AWS failed after 65 client-side `send()` failures, every one of
them over **loopback to a server that was idle at the time**. Twelve exhausted
the retry budget, and the first to exhaust aborted the whole transfer.

The budget was three, and deliberately so — but that three was chosen for a
**503**, which means the server has already exhausted its own storage retries,
so asking again mostly delays a real error. A transport failure is the opposite
situation: nothing was ever established, the peer may be perfectly healthy, and
the condition is usually brief. Both were drawing on the same three attempts,
which with the backoff floor is under seven seconds of patience against a
condition that lasted minutes. Recovery was plainly available — 19 chunks
returned after one retry and 5 more after two. The transfer did not fail because
retrying was wrong; it failed because it stopped asking.

Transport failures now have their own, larger budget
(`MEDIAGIT_CHUNK_GET_SEND_RETRIES`, default 8) with the backoff floor capped so
a bigger budget cannot become an unbounded wait.

### Fixed — a stalled control request gave up too early, and then waited forever

A push hung for 720 seconds and reported `operation timed out`. A short
control-plane request gets two bounded attempts on fresh connections and then
one deliberately unbounded attempt, so that a genuinely *slow* server is never
broken by the bound. The stall outlived both bounded attempts, and the unbounded
fallback then inherited a third stalled connection and waited on it until the
read timeout — a safety net for a slow server, spent on a stalled one.

Bounded attempts raised from 2 to 6 (`MEDIAGIT_SHORT_REQUEST_ATTEMPTS`), giving
a stall roughly three minutes of fresh-connection chances instead of one. The
unbounded fallback is unchanged, so slow backends still succeed.

### Fixed — errors that threw away the one line naming the cause

Client transport errors were formatted with their outermost layer only — the
`error sending request for url (…)` that says nothing. The layer that actually
names the fault (connection refused, reset, `os error 10055`) lives in the
error's `source()` chain and was discarded at every site. One failing clone was
undiagnosable for an entire session because of it. Errors and retry warnings on
the chunk-GET path now walk and print the full chain.

### Changed — relicensed from AGPL-3.0 to BSL 1.1 (2026-08-27)

**MediaGit is now source available, not open source.** Offering it to third
parties as a hosted, managed or software-as-a-service offering is reserved to
the copyright holder. That is a field-of-use restriction, which the Open Source Definition does
not permit, so the "open source" label no longer applies and every doc claiming
it has been corrected.

- **Licence: [BUSL-1.1](LICENSE)** (Business Source License 1.1).
- **Free for production use at any scale**, by any organisation. No seat cap, no
  company-size cap. Read, modify, fork and self-host freely.
- **Reserved:** offering MediaGit, or a service whose primary value derives from
  it, to third parties as a hosted, managed or software-as-a-service offering.
  See [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md).
- **Change Licence: AGPL-3.0-or-later**, four years after each release is
  published. Deliberately AGPL rather than Apache/MPL: even after conversion,
  anyone hosting MediaGit must publish their entire modified stack, so no version
  ever becomes a free closed-source SaaS.
- **Copyright is now Aswin Krishnamoorthy**, replacing "MediaGit Contributors" —
  a collective that does not legally exist and therefore could not grant a
  commercial licence.

**Not retroactive.** `v0.1.0` through `v0.2.8-beta.1` were published under
AGPL-3.0-or-later and remain so, permanently, for anyone who obtained them.

### Fixed — licensing defects found during the relicense

- **`LICENSE` was a stub** — the AGPL preamble (61 lines) plus a link to gnu.org
  rather than the licence text. AGPL-3.0 requires conveying the full text, so the
  project was arguably out of compliance with its own licence.
- **Headers contradicted the manifest** — the prose said "or any later version"
  while `Cargo.toml` said bare `AGPL-3.0`, a deprecated SPDX identifier. The
  header had also drifted into two variants across 309 and 4 files. All 313 now
  carry an identical two-line SPDX header.
- **The two header gates scanned different file sets** — CI took
  `crates/**/*.rs`, the pre-commit hook took all staged `*.rs`, so a file outside
  `crates/` could pass one and fail the other. Both now use `*.rs`.
- **`deny.toml` allowed `AGPL-3.0` in the third-party allowlist** purely to stop
  cargo-deny failing on our own crates, which made the list misstate what we
  accept from dependencies. Replaced with `private.ignore`.

### Added

- **[`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)** — 648 dependency
  packages. Required regardless of our own licence: 17 MPL-2.0 crates
  (`symphonia`, `mp4parse`) ship inside the binary, and ~470 Apache-2.0 crates
  carry notice-preservation obligations.
- **[`LICENSE-COMMERCIAL.md`](LICENSE-COMMERCIAL.md)** — plain-language summary of
  what is free and what is reserved. Not a contract.
- **`CLA.md`** and a pull-request template. Required before accepting outside
  contributions: without an agreement, each contributor retains copyright in
  their patch and the commercial licence becomes unsellable for that code.


### Changed — clone is faster, and no longer restarts from zero (2026-08-27)

Six commits, each independently revertible. The target is **clone**, not push:
push already beat clone on every backend and is already pipelined, so the
buffered path was outrunning the streaming one. No persisted or wire format
changes.

- **Clone writes your working tree while media is still downloading.** It used
  to wait for the last byte of the last file before writing anything. Small
  files are complete as soon as the initial transfer finishes, so they are
  written immediately; only chunk-backed files wait for their own chunks.
  `MEDIAGIT_CLONE_OVERLAP=0` restores the serial path — it is the revert switch
  and the parity oracle, and both produce an identical tree.

  Measured 2026-08-27 (240 MB media + 400 small files, local backend, 3 reps
  alternating order): checkout wall **0.37 s → 0.22 s (−40.5%)**, total clone
  wall 4.04 s → 3.87 s (−4.2%). **Read the second number as "no change":** −4.2%
  is inside this project's ~4.3% run-to-run noise, and on a loopback backend the
  download is too fast to hide much behind. The overlap wins where the transfer
  is slow relative to the working-tree write, which is not this bench. Parity
  held: all six clones produced one identical tree hash.

- **An interrupted clone now resumes.** Clone used to delete the target
  directory on *any* error, which deleted the very object database a retry
  would have skipped work against — an 11 GB clone dying at 90% re-downloaded
  11 GB. Now: a failure after data has landed keeps the directory, and re-running
  the same command skips what already arrived. Ctrl-C is covered by the same
  mechanism. A failure during *setup* (bad URL, bad credentials, no such
  repository) still cleans up, since there is nothing to resume. Resume is at
  chunk granularity; a chunk interrupted mid-download is re-fetched whole.

- **Media is decompressed once per clone instead of twice.** Verification on
  arrival and the working-tree write were two separate full decompression
  passes over every media byte.

- **The server no longer buffers a whole chunk in RAM per download request.**
  This also makes `MEDIAGIT_STORAGE_STREAMING` mean something: between B7 and
  now it was implemented, overridden by the S3 and MinIO backends, and called
  by nothing — the server buffered regardless of the setting. Streamed chunk
  responses use chunked transfer-encoding and so carry no `Content-Length`.

- **Client push memory cut ~76%, and a small-file push got ~4× faster.** The
  *metadata* pack (commits, trees, small blobs) had no size cap at all, unlike
  the 64 MiB cloud chunk pack — it grew in RAM with history, then was copied
  twice more on the way to the socket. It is now written to a temp file and
  streamed from there. One pack, no protocol change.

  Measured 2026-08-27, pushing 8000 × 8 KB files (62.5 MB) to a local backend,
  same fixture and same server binary on both arms, 2 reps alternating order:

  | | client private bytes | × payload | push wall |
  |---|---:|---:|---:|
  | before | 315.2 MB | 5.04× | 34.2 s |
  | after | 77.0 MB | 1.23× | 8.4 s |

  The 4× speedup was not predicted and is a consequence of the same defect:
  growing a 315 MB `Vec` by reallocation and then copying it twice is expensive,
  not just memory-hungry.

  **Not "bounded".** Memory still scales with payload, at ~1.23×. What went away
  is the ~5× multiple, not the proportionality. A single 512 MB file shows none
  of this — that is chunked media and never enters the metadata pack.

- **New `[bench] op=checkout` line** (bench schema v4 → v5) with an explicit
  `overlap=on|off` field. Working-tree write time was previously folded into the
  caller's total with no record of its own, so the cost of the old barrier could
  not be measured at all. Anything parsing `[bench]` lines needs updating.

**Not done, deliberately:** sub-chunk resume offsets (would need protocol work);
streaming the cloud chunk pack upload (already capped at 64 MiB); HTTP/3
(addresses none of the above, and AWS S3 does not support it).

**Numbers:** the two A/Bs above were measured on a release build at `7b632c3`
against a local backend, and are recorded in `BENCHMARKS.md`. The **cloud**
throughput table in that file has NOT been re-measured and is flagged as
pre-cycle; cloud MB/s is WAN-bound and is not expected to move.

### Fixed — large pack uploads to cloud backends (2026-09-05 → 2026-09-07)

Three defects on the cloud pack path, found in this order because **each one
hid the next**. They are layers, not regressions. Symptom throughout: a push
offering 32 packs completed only some of them, three consecutive campaigns
recorded 32, 16 and 0 packs landed, and it read as flakiness. It was never
flaky.

- **A pack upload is now bounded by the bytes it must move, not by a flat read
  timeout.** `read_timeout` bounds the gap between bytes *received*. On a
  download that is a stall detector; on an upload the client is writing and the
  bucket correctly sends nothing until the body completes, so nothing ever
  resets it and the flat 300 s became a hard deadline on the transfer itself. A
  64 MiB pack at concurrency 8 costs about 233 s on a 2.2 MB/s link — a 10%
  margin against a cost that moves with the link, which is a cliff, not a guard.

  Proven by A/B on real backends, 2 GB as 32 packs, one knob and nothing else:

  | `MEDIAGIT_DATA_READ_TIMEOUT_SECS` | azure | gcs |
  |---|---|---|
  | 300 | 6/32, 918.66 s | 5/32, 1276.34 s |
  | 1800 | 32/32, 368.27 s | 32/32, 366.40 s |

  The 300 s run was on a 2 ms link with zero jitter, so "the network was bad"
  does not explain it; four packs died at *exactly* 300.0 s within one second of
  each other, which is a deadline measured from request start, not four
  independent stalls. **AWS was immune throughout, and that is what hid it** —
  presigned MPU exists only in `s3.rs`/`minio.rs`, so AWS sends ~8 MiB parts
  that finish far inside 300 s, while azure and gcs get a `501` on
  `/packs/mpu/start` (the designed capability signal) and push 64 MiB in one
  request.

- **The pack retry budget could never permit even one retry.** `elapsed` is
  measured from the start of attempt 0, so when a slow attempt fails it already
  contains the duration of the upload that just failed. The budget then asks
  `elapsed + backoff > budget` — for a 64 MiB cloud pack that is
  `158.5s + 2s > 120s`, true the first time it is ever asked. The knob was inert
  on the exact path it guards. One ordinary WAN reset after 158.5 s of healthy
  transfer therefore took zero retries and demoted an entire push to the
  per-chunk path over a single pack.

- **A failed multipart commit no longer re-sends the whole body.** By the time
  `mpu/complete` is called every part is already in the bucket and only the
  commit is outstanding. Giving up there threw the successful upload away and
  re-sent the entire 64 MiB down the single-PUT path — degrading to the *less*
  resilient route at exactly the moment the link is misbehaving. The retry is
  bounded by attempt count rather than the wall-clock budget the pack PUT uses,
  because the request carries only the part list: one small round trip, not
  64 MiB.

- **S3 errors now name the endpoint they actually talked to.** `minio.rs` is the
  shared S3-compatible driver and is built for both MinIO and AWS, but all five
  error strings hardcoded `minio:`, so a genuine AWS failure was reported as
  `err=complete_multipart_upload minio: dispatch failure`. That is not cosmetic —
  it pointed an investigation at the wrong backend for an hour.

**Verified under real fault conditions, not only on a clean link.** In the first
of the two clearance campaigns the multipart commit failed **8 times** against
`s3.ap-south-1` — and every pack still landed (`packsOffered=170
packsCompleted=170`, and `32/32` on the scale drill). The same failure before
these fixes produced `packsCompleted=30` and was the only failing gate in that
run. The endpoint label is confirmed in the same logs, reading
`complete_multipart_upload https://s3.ap-south-1.amazonaws.com:`.

**Validation:** two consecutive campaigns, **237 gates each: 236 pass, 0
failures, 1 skip** (`A8-disk-full`, which needs an elevated shell), all 14
phases, on identical binaries. Both ran through a degraded link — all
three cloud arms dropping simultaneously for multi-minute stretches inside the
11 GB scale phase, with no Wi-Fi disconnect and no power event to explain it —
and no gate failed in either. A degraded link can only manufacture false
*failures*, never a false pass, so these results are not discounted for it.

**Not fixed, deliberately:** the per-chunk fallback path still exists and is
still coarser than the pack path it backs up. Nothing here changes wire or
persisted formats.


### Known issues

- **Intermittent stalls on loopback, cause unidentified.** Three occurrences
  were observed on one machine in one day: a client `send()` against an idle
  server, a request that a server accepted but never routed, and a server
  startup probe stalling against a live storage backend. The fixes above make
  such a stall **survivable and diagnosable — they do not explain it.** Neither
  was exercised in the two clean campaigns, so both are proven not to regress
  anything rather than proven to work. Finding the mechanism is the first item
  of the next release.
- **`A8-disk-full` has never executed** in any campaign. It needs an elevated
  shell to attach a size-capped volume; every other check runs unelevated.

## [v0.3.0-rc.4] - 2026-08-26

**The first tagged release since `v0.2.8-beta.1` (2026-06-02) — 214 commits.**
`v0.3.0-rc.1`, `rc.2` and `rc.3` were each prepared and written up but never
tagged, so everything they described ships for the first time here. Their notes
are preserved below, unedited, under dated cycle headings; read them as part of
these release notes, not as history. What changed since rc.3's notes were last
extended (2026-08-19) is the 60 commits in *This cycle*, immediately following.

**Compat.** Relative to `v0.2.8-beta.1` the on-disk format did change — the GA
format freeze and the `docs/FORMATS.md` §11 promise both begin at rc.1, and the
rc.1 cycle notes below carry the details. From rc.1 onward the promise holds
unbroken: rc.2 changed no persisted or wire format at all; rc.3 added two
things that are new rather than changed (the `MGEN` object envelope, written
only by a repository that opted in, and the key-escrow wire endpoints); and
this cycle changes not one persisted byte. The frozen-fixture gate (`02_compat`)
has not been regenerated since rc.1.

**Release status — read this.** The GA campaign cleared at commit `8332c5c`
with two consecutive clean runs, reported at the time as 237/237 gates across
25/25 phases and all five backends. That figure is unverified as of this
truth-up: the run's own `summary.json` no longer exists on disk, and the
nearest surviving SCALE-tier artifacts from the same window do not reproduce
it, so it can be neither confirmed nor disproven from what remains.

This release is tagged one commit later, at `bf8aa0e`, which that
campaign did not cover: it makes three hidden `pull` flags refuse instead of
lying, and changes a QA stall verdict. Its CLI change carries four unit tests
and was verified end-to-end on a release binary. A third campaign was started
and voided — seven Wi-Fi drops on the host, no product failure — so it is not
evidence in either direction. **One server-wedge family remains open and
unexplained**; see *Added — diagnosability* below, which exists specifically to
make the next occurrence answerable rather than to fix it.

### This cycle — 2026-08-19 → 2026-08-26

Sixty commits of transfer reliability, timeout hygiene and documentation
truth-up. No new capability: the two `feat` commits both exist to make a
failure legible.

#### Fixed — the cloud pack fast path, where large pushes were quietly collapsing

This is the headline. On slow links, pushes were falling off the pack fast path
onto the per-chunk proxy relay and finishing at roughly a tenth of the
throughput — or not finishing at all. Four separate defects stacked, and the
first three each hid the next.

Measured on a 2 GB S5 push against all five backends (`20260821-s5check`),
before the fixes: `local` and `minio` clean, and **all three cloud backends
degraded** — AWS 32 packs offered / 1 completed / 65 proxy PUTs / 1.30 MB/s and
a non-zero exit; Azure 32/2/724 at 0.99 MB/s; GCS 32/18/0 at 3.58 MB/s.

- **A total 300 s timeout was killing pack uploads that were still
  progressing.** A pack's *body* is bounded; the *time* to upload it is not —
  it is size over share-of-link, and packs upload concurrently, so each one's
  share shrinks as fan-out grows. Azure moved 2048 MB in 2072 s (~1 MB/s
  aggregate) and a 64 MB pack blew past 300 s while still transferring. Only
  the two that got through early survived. The whole-operation timeout is gone.
- **A per-socket read timeout replaces it, and the four data-plane clients are
  now one.** Each call site rolled its own `reqwest` client and they had
  drifted: pack PUT had a 300 s bound and *no* TCP keepalive; the two chunk PUT
  passes had both; the presigned GET on the pull path **had no bound at all**.
  So three uploads were bounded and the download was not — one bucket that
  accepted a connection and went quiet could hold an entire clone for up to the
  3600 s `MEDIAGIT_PULL_DEADLINE_SECS` ceiling, and the resulting error named
  the phase, not the socket. `tcp_keepalive` does not close that gap: it proves
  a peer is *alive*, not that it is *answering*. All four now build from one
  `data_plane_client_builder()`, which returns a builder rather than a client
  precisely so the per-site timeout stays a per-site decision.
- **A transient status on one pack abandoned the fast path for the entire
  push.** The presigned pack PUT was a bare `send()` with no retry and no error
  classification, and bailed on any non-success status. Its own comment claimed
  a 429 "is handled by the caller's own retry loop" — there was no such loop;
  the caller only caught the error and fell back. Between two campaign runs
  this showed as 96 upload-URLs → 97 `packs/complete` and 8.69 MB/s, versus 96
  → **0** completes, 2,284 per-chunk PUTs and 0.98 MB/s. GCS's four transients
  arrived inside a single second — the shape of throttling, and precisely what
  a retry is for. Now reuses `error_class::classify_auto` and the same
  5-attempt budget the per-chunk MPU path already used, so pack and part
  uploads behave alike. `Permanent*` still bails immediately: re-sending a
  whole pack five times against a 403 is pure waste.
- **One failed pack no longer abandons the packs still queued.** Even with
  per-pack retry working, `packs.rs` did `o.result.context(...)?` — so the
  first exhausted pack propagated out of the pack phase and **27 packs were
  never attempted**. A failure is now recorded (first error kept, closest to
  the root cause) and the remaining packs keep uploading. The phase still
  reports `Err`, deliberately: `push.rs` runs its per-chunk fallback only when
  the pack path did not fully succeed, and swallowing the error there would
  skip the fallback for chunks that never landed.

Net effect on the same drill: all five backends complete the S5 push on the
fast path, and a new gate asserts the fast path was actually taken rather than
inferring it from throughput.

#### Fixed — nothing waits forever any more

Seven unbounded waits, found by four separate campaign hangs. Each is a call
that could block indefinitely while looking, from outside, exactly like a
crash.

- **The control plane had no request bound at all.** Its stated safety net was
  "`tcp_keepalive` (30 s) already detects truly dead peers" — but a peer that
  holds the connection open and stops replying keeps keepalive satisfied
  forever. Captured live: a clone that normally takes 0.55 s sat for 102 s with
  CPU flat across a 10 s sample, all six threads in Wait, one Established
  connection, having completed `encryption-key` and `info/refs` and issued
  nothing since. Same shape at 416 s and at 1800 s (harness-killed).
  `MEDIAGIT_PUSH_DEADLINE_SECS` bounded only the bulk phases, so none of it
  applied.
- **`mediagit download` could hang silently forever.** The response body was
  streamed with no deadline, so a backend that accepted the connection, began a
  response and then stopped sending left it awaiting indefinitely. This is the
  CI/scripting entry point, run unattended, so the symptom is a command that
  produces no output and never exits.
- **A misconfigured `Retry-After` could idle a client for 13 hours.**
  `rate_limit_backoff` honoured the server's header with no upper bound while
  the retry budget defaults to 10 attempts. Measured on the code before the
  fix: one `Retry-After: 900` waited 965,668 ms, and the worst case across the
  budget was 47,098,138 ms — **13.08 hours** of silence while the server
  answered `/health` in 3 ms. The function's own doc comment already promised
  the 16 s ceiling that the next line then bypassed.
- **GCS had no timeout of any kind** — the only backend without one. It was
  built with a retry policy and nothing else, and a retry policy cannot rescue
  a hang: retries fire on *errors*, and a stalled response is not an error.
  `google-cloud-gax`'s `attempt_timeout` defaults to `None`, so there was no
  SDK default underneath either. Grepping `timeout` gave s3 = 15 hits,
  azure = 20, gcs = 1 — and that one was a comment. Data-plane reads get a
  120 s per-IO deadline; the control plane (`get_object` behind `exists` and
  `size`, `delete_object`, `list_objects`) gets 60 s, because those are
  metadata round-trips where waiting two minutes to learn one is stuck is dead
  time. Not tighter than 60 s: gcs.rs already records ~20–25 s transport times
  when concurrent uploads exhaust GCS TCP connections, and a 30 s bound would
  fire during congested-but-recoverable operation.
- **A dropped GCS connection failed an entire push.** 56 seconds and 2,800
  objects into a pack POST, one connection closed and the push died. The call
  is `exists()`, on `StorageControl` — the one client deliberately denied
  `AlwaysRetry`, because `AlwaysRetry` retries `NOT_FOUND` and `NOT_FOUND` is
  precisely how `exists()` answers "absent", so every missing chunk paid a full
  exponential back-off. Removing it dropped the client onto the SDK default,
  `Aip194Strict`, which treats `Cancelled` as permanent. This is the second
  half of that earlier fix: a policy that retries transport cancellation
  without retrying `NOT_FOUND`.
- **Fourteen `auth` HTTP calls had no timeout — not connect, not read.** They
  now route through one bounded client. This closes out the `auth key revoke`
  hang that once blocked ~60 s with the DELETE never reaching the server. A
  timeout was considered and rejected at the time as "a guess dressed as a
  fix", because the block might have been in the keychain lookup instead. That
  objection is now retired by measurement rather than by argument: keychain
  reads under 24 concurrent readers across 6 processes max at **1.01 ms**, and
  `reqwest::Client::new()` at **245 µs** — five orders of magnitude off, which
  leaves `.send()` as the only unbounded step on the path.
- **One slow pack could hold the global verify permit for a whole clone.** A
  single GCS pack held it for 2628 s — 87% of a failing clone — while every
  other clone queued behind it. The 120 s no-progress deadline could not catch
  it because the read never stopped; it trickled.
  `MEDIAGIT_PACK_VERIFY_BUDGET_SECS` (default 300 s) now parks a pack that
  blows its wall-clock budget: nothing quarantined, no URL minted, retried
  later. Give up the lane rather than widen it — raising verify concurrency
  from 1 to 16 was measured at 131 s → 2042 s, **15.5× worse**, so the
  single-permit default is deliberate. The old knob also drove two axes at two
  defaults and is now split: `MEDIAGIT_PACK_VERIFY_PACK_CONCURRENCY` for
  packs-at-once, with the old name keeping the range-reads-within-a-pack axis
  and warning once.

#### Fixed — two ways to lose data that were still open

- **`push --repair` could durably delete a healthy chunk.**
  `verify_chunk_content` returned a bare `false` for two very different things:
  "read it, hashed it, the bytes are wrong" and "the check did not complete". A
  `JoinError` fires when the blocking task panics *or when the tokio runtime is
  shutting down*, so an in-flight verification during a server shutdown
  reported perfectly healthy data as corrupt. Traced through all five callers,
  the worst path reaches `evict_pack_entries`, reachable only with
  `evict_invalid=true`, whose sole caller is `push --repair` — and eviction
  rewrites the pack manifest with an atomic write plus fsync. So a transient
  panic durably dropped a healthy chunk's manifest entry, and repair then
  reported it "unrepairable" with no way to distinguish it from real
  corruption: the repair command doing the damage. A three-state
  `ChunkVerification { Verified, Corrupt, Unverifiable }` replaces the bool,
  making the collapse unrepresentable rather than merely guarded against — the
  same rule `EntryVerification` already spells out for pack entries: *"I could
  not verify this" must never be collapsed into "this is corrupt".*
- **A failed sidecar delete could admit a delta chain past the depth cap.**
  `delta_written_pairs` is a memo that must remain a superset of the on-disk
  edges — the depth guard reads it to decide how deep a chain already is. Four
  rollback paths broke that: after the meta sidecar was committed and the delta
  binary write then failed, they did a best-effort
  `let _ = storage.delete(&meta_key)` and dropped the in-memory edge regardless
  of the result. If that delete failed, the sidecar survived on disk while the
  edge vanished from memory, so the guard undercounted and could admit a chain
  past `MAX_DELTA_DEPTH` — producing exactly the unpushable, unclonable repo
  the cap exists to prevent. The edge is now dropped only once the sidecar is
  confirmed gone.

#### Fixed — CLI flags that accepted input and ignored it

Three commands took a flag, reported success, and did something other than what
the flag said. On conflict-resolution flags specifically this is the worst
failure mode: the user believes they chose which side wins, and finds out
otherwise from the merged content.

- **`merge -X/--strategy-option` was declared, parsed, and read nowhere.**
  Visible in `--help`, sitting directly beside `-s/--strategy`, which *is*
  honoured — so the pair looked symmetric and was not. It now refuses, naming
  `-s ours|theirs|recursive` as the thing that works, following the pattern
  `commit -a` already set.
- **`pull --continue`, `-s` and `-X` did the same, and were hidden.** All three
  are `hide = true`, so they appear in no `--help` anyone reads, which is why
  the earlier `pull --abort` / `--no-commit` sweep missed them. `--continue` is
  the damaging one: after a conflicted pull it ran an ordinary *new* pull and
  reported success, so the user believes they resumed the operation they were
  mid-way through, and the resulting state is silently wrong. All three now
  refuse, naming `merge --continue`.
- **`MEDIAGIT_LOG` / `RUST_LOG` could not raise the log level.** The fallback
  existed but was unreachable, because the CLI call site always passed an
  explicit level. Every `debug!` in `mediagit-protocol` was therefore
  unreachable, so a client that hung mid-operation could not be asked what it
  was waiting on — the pre-bulk hang had to be diagnosed across four campaigns
  from TCP tables and thread wait-states instead. `MEDIAGIT_LOG` takes
  precedence over `RUST_LOG`, so MediaGit diagnostics can be turned on without
  inheriting another tool's setting.
- **A recommended log filter silenced everything else.** The guidance shipped
  with the clone phase markers said to arm them with
  `MEDIAGIT_LOG=mediagit::commands::clone=debug`. An `EnvFilter` built only
  from target directives *disables* every target that does not match, so that
  suppressed the rest of the tree — including the protocol layer's "rate
  limited (429); backing off before retry" warning. A campaign armed exactly
  that filter and failed a rate-limit drill on the missing line.

#### Added — diagnosability, so the open wedge is answerable next time

One server-wedge family has been captured repeatedly and remains unexplained.
Every capture produced the same ambiguous evidence: process alive, port bound,
not one request served. Nothing here fixes the wedge; all of it makes the next
occurrence decide between hypotheses that currently demand opposite
investigations.

- **A runtime heartbeat on the server.** The only proof of life available was
  the rate-limiter cleanup line — which runs on a `std::thread`, not on tokio,
  and so says nothing about whether the async runtime is scheduling. The
  heartbeat runs *on* the runtime. If it keeps ticking through a stall, the
  runtime is healthy and the block is client-side; if it stops, the runtime is
  wedged.
- **Clone phase markers.** The four captures of the client-side hang do not
  agree on where it stops — two show the server receiving zero requests, two
  show it receiving `encryption-key` and `info/refs` and nothing after. The
  markers name the step.
- **The server binds before announcing readiness.** "MediaGit server listening
  on {addr}" was logged *before* `TcpListener::bind`, making it a promise
  rather than an observation. Reproduced by holding a port: the server printed
  the listening line and "Press Ctrl+C to stop", then died with
  `os error 10048`. This destroyed the evidence needed for five campaign wedge
  post-mortems, all of which show a startup log byte-identical to a healthy
  start followed by nothing — with the line emitted either way, no post-mortem
  could distinguish "never bound" from "bound but never accepted", which is
  exactly where every previous investigation stalled. Both branches now log
  `listener.local_addr()`, the address the kernel actually gave us, which
  differs from the requested one whenever the port is 0.
- **The startup probe no longer gives up on a call the SDK is still making.**
  It capped storage validation at 30 s while configuring that same client with
  `read_timeout(120s)`, `max_attempts=2` and no operation timeout — so it
  reported a bare timeout with no cause on calls that were still legitimately
  in flight. Seen on two different backends with an identical signature; one
  was originally misattributed to a Wi-Fi outage.

#### Changed

- **The download-concurrency default is measured and kept.** 384 MB / 302
  chunks over loopback: `conc=1` → 4.42 s / 87 MB/s, default → 3.67 s /
  105 MB/s, `conc=32` → 3.57 s / 107 MB/s. The default is within 2% of 32, so
  `MEDIAGIT_DOWNLOAD_CONCURRENCY` stays where it is; the earlier note that
  changing it "needs measurement" is closed.
- **The dev/test Docker stack runs Silo instead of MinIO, on pinned tags.**
  Upstream discontinued MinIO's open-source edition; Silo is the Pigsty
  community fork, keeping the S3 API and on-disk format with the admin console
  and security patches restored. Drop-in — the entrypoint translates a legacy
  `minio` argv, so every `command:` is unchanged. Verified running rather than
  merely configured: SHA-256 against the published checksums, `Server: Silo` in
  the response headers, container healthy, both buckets created, full
  PUT/GET/DELETE round-trip. **Tags are now pinned** — the MinIO images floated
  on `:latest`, so the backend under test could change between two campaign
  runs with nothing in the repo changing.

#### Documentation — a truth-up sweep, measured to zero

Nine commits cross-checking every claim in the 121 tracked markdown files
against a source of truth — clap derives, `env::var` call sites, `schema.rs` —
rather than against recollection. Two counters, both driven to their floor:

- **Invented CLI flags: 108 → 4** (the four remaining are documented false
  positives). Among the fabrications: an entire `delta-compression` guide
  documenting a `[compression.delta.thresholds]` operating model that does not
  exist; `diff --word-diff` with an options row and a worked example;
  `show --stat` with its own section, prose reference and sample output block.
- **Undocumented real flags: 166 → 0.** Roughly 78 of the final 89 were
  universal options every command accepts (`--color`, `-C/--repository`,
  `-q/--quiet`, `-v/--verbose`, `-h/--help`, `-V/--version`).
- **21 fabricated environment variables removed.** The costly ones were the
  storage credentials: README, `CONFIGURATION.md`, the `mediagit-config` README
  and the CI/CD workflow example all told readers to export credentials to the
  environment. Nothing reads them — `create_storage_backend` passes
  `config.toml`'s `access_key_id`/`secret_access_key` straight through, and
  `MinIOBackend::new_with_prefix` rejects an empty key outright, so anyone
  following the CI/CD example got "access key cannot be empty" from a workflow
  copied verbatim out of the docs. GCS is the one genuine environment path
  (ADC resolves `GOOGLE_APPLICATION_CREDENTIALS`) and is now the only one
  documented as such.
- **A security setting that did nothing is retracted.** `[storage] encryption`
  and `encryption_algorithm` were documented with a defaults table. There is no
  such field on `S3Storage` and no SSE code on any S3 path, and because the
  client config is not `deny_unknown_fields`, those keys parsed silently and
  were discarded. The docs now point at at-rest encryption, which is real.
- **Credential precedence was documented backwards.** `CLI_REFERENCE.md` and
  `env-knobs.md` both stated that `MEDIAGIT_TOKEN` has the *lowest* precedence,
  "below per-remote token in config.toml". It is the highest —
  `resolve_credentials_tiered` returns on `MEDIAGIT_TOKEN` before it looks at
  config or the keychain, and says so in its own doc comment.
- **A stale authorization claim removed.** `authentication.md` and
  `security.md` both documented the pre-AU-4 behaviour, where recording one
  grant flipped *every* other repo to grant-based authz and locked out anyone
  without an explicit grant there. That was fixed in code long ago, but the
  docs still described the bug as the design, and
  `MEDIAGIT_GRANTS_ENFORCE=strict` was documented nowhere.
- **Two missing CLI pages added** (`auth`, `config`), **13 env vars that
  existed only in source documented**, and **8 diagrams added** — lock
  lifecycle and push-time enforcement including its fail-open branch;
  sparse-checkout as ODB-versus-working-tree; the full CAS key space and where
  a chunk actually lives when `chunks/` does not have it; the three
  configuration surfaces that are not layers; the authorization decision from
  request to 403; and the presigned-versus-proxy decision.

#### Fixed (QA harness — these gate the release, so their defects hide product bugs)

- **The docs gate recursed one level and could not see sub-subcommands at
  all.** `auth key create --name`, `auth admin create-user --role` and
  `--permissions` all read as INVENTED because the walk stopped at
  `auth key --help`. `auth` is the only two-level command tree in this CLI,
  which makes the blind spot exactly coextensive with the security-relevant
  surface — the gate could not detect a fabricated flag there at all.
- **`12_safety` could report PASS having verified nothing.** It was the only
  phase script in the suite that hand-rolled its exit instead of calling
  `Exit-QaPhase`, which silently dropped the "no gates recorded means
  NOTHING-VERIFIED" protection every sibling gets: its `$AllPass` flag only
  flips on an actual FAIL, so it stayed `$true` when nothing ran. This is the
  phase whose entire purpose is catching silent data loss.
- **`08_perf` gated a 500 MB `add` below its own noise floor.** Two campaigns
  failed the same row at +18% and +15.7%. Sixteen consecutive runs of the same
  release binary on the same fixture, machine idle, established that the
  threshold sat inside run-to-run variance. Re-derived, and a minimum absolute
  delta added so a 0.02 s wall cannot fail on one 10 ms tick.
- **A stall is now captured while the client is alive.** The `possible stall`
  verdict fired only once the process had exited, by which point its threads,
  sockets and CPU counters were gone — so every capture of the client-hang
  family was reconstructed from logs after the fact, and the one question that
  decides the investigation (did the request ever leave the box) was never
  answerable.
- Also: `A7` no longer stops the backend after the push has already finished,
  and a cyclable backend it was not told how to cycle is now a FAIL rather than
  a silent skip; a bounded pipe drain replaces the one that hung `A7` for 28
  minutes; `A13` no longer fails when a commit hash happens to start with
  `429`; `S2b` requires a prompt refusal rather than merely a non-zero exit; a
  filtered `07_abuse` run is announced rather than silently shortened; the
  watchdog post-mortem no longer names Docker on a native-Silo host; and the
  scale floors were re-derived natively so fast backends gate on half their
  worst observed throughput rather than on a distant SLO.

### The rc.3 cycle — 2026-08-04 → 2026-08-19

At-rest encryption, plus a correctness and transfer-reliability cycle.

**Compat.** rc.3 adds two things that are new rather than changed: the `MGEN`
object envelope (persisted, additive, and written only by a repository that
opted in) and the key-escrow endpoints (a new wire API). The
`docs/FORMATS.md` §11 promise, in effect since v0.3.0-rc.1, still holds —
nothing changes how an existing format reads, and with no key configured the
bytes written are byte-for-byte what they were before, which is asserted by
test and by the frozen-fixture gate.

#### Fixed — rate limiting made usable, and actually tested

**If you generated a config with `mediagit-server init`, ordinary pushes were
being rejected with HTTP 429.** That path enabled rate limiting and left the
budget at the serde defaults of 10 requests/second, burst 20 — while a push
costs roughly one request per chunk. Anyone who started from
`mediagit-server-production.example.toml` was unaffected.

The budget is now **1000 rps / 2000 burst**, which is the number
`RateLimitConfig::default()` has documented since the `psds` incident and which
had simply never been reachable: `config.rs` and `security.rs` each carried
their own defaults, and the serde pair won.

- **The limiter is keyed per credential again.** `IdentityOrIpKeyExtractor`
  existed, was documented as the key, and had no callers — the router hand-
  inlined a second builder keyed by client IP, so every user behind one NAT, VPN
  or CI runner pool drew on a single shared budget. The duplicate builder is
  gone; both listeners now go through one.
- **HTTPS plus rate limiting returned 500 on every request.** The TLS listener
  was served without `ConnectInfo`, which the IP extractor requires, on the port
  most likely to face the internet. Invisible until now because rate limiting is
  off by default and no test had ever switched it on.
- **Client retry now covers the whole API.** 429 retry was wired into three
  call sites, all on one upload path; presign, pack, complete, refs, locks,
  escrow and the pull path had none. All server-bound calls now route through
  the same chokepoint. Presigned storage requests deliberately do not — those
  are handled by the storage-error classifier.
- **Backoff is jittered.** It was `250ms * 2^n` with no spread, so clients that
  were limited together retried together. Now Full Jitter, and `Retry-After` is
  honoured on the pull path too, which previously ignored it.

Rate limiting is still **off by default**; this changes what you get when you
turn it on.

#### Fixed — encryption state is checked on every transfer

Two gaps, neither of them the deferred re-seal work:

- **An unencrypted repository could push plaintext into an encrypted one.**
  `push` checked the remote's key only when the *local* repository had one, so a
  clone without a key uploaded unsealed objects into a repository the server
  considered encrypted — silently, because reads pass unsealed bytes through.
- **`fetch` and `pull` had no encryption handling at all**, so sealed objects
  failed deep in the compressor with a message about MGEN envelopes that named
  nothing actionable.

All four transfer commands now share one check, so they cannot drift apart
again. `mediagit init` and `mediagit key status` also now state that encryption
is an empty-repository decision, at the point where it can still be acted on.

#### Fixed — the QA suite was measuring a rate limiter that was not running

No harness path ever set `enable_rate_limiting`, so roughly 200 gates per
campaign ran against a disabled limiter. `07_abuse`'s A13 — whose entire
assertion is that a per-chunk push must *not* trip 429 — could not fail. Rate
limiting is now on for every QA server, and a new `07_ratelimit` phase proves
enforcement, the `Retry-After` and `x-ratelimit-*` headers, that the shipped
defaults carry real pushes and clones, and that the tighter public profile is
survivable. New `06_encrypted` drills cover both encryption fixes above.

Also fixed: the `Stream was not readable` harness fault that voided the
`S2-churn` and `S3-conflicts` scale drills across three campaigns. It was
`Add-Content` losing a race on a log file and raising `ArgumentException`, which
the retry helper written for exactly that race did not catch — it caught only
`IOException`.

#### Added — at-rest encryption (DC-7)

Opt-in per repository, at creation time: `mediagit key init` on a fresh repo,
then commit as usual. Objects, chunk manifests and reachability bitmaps are
sealed under a per-repository key; that key is wrapped under a master taken
from a keyfile/env var, the OS keychain, or a passphrase (Argon2id, m=64 MiB
t=3 p=4). A one-time recovery code is a second, independent way in.

- **`MGEN` v2 envelope, XAES-256-GCM.** Per-message subkey via the SP 800-108r1
  KDF and a 192-bit nonce, which lifts NIST SP 800-38D's 2³² messages-per-key
  cap to roughly 2⁸⁰ — the repository key is permanent and never rotates, so
  the original cap was reachable. Magic and version are bound as AAD, nonces
  come from `getrandom`, and a BLAKE3 fingerprint in the key file gives the
  key commitment AES-GCM does not. Implemented inline against the `aes` crate
  already present and checked against the published C2SP test vectors: no new
  dependency, and none of it is a pre-release AEAD.
- **Push and clone work, via key escrow.** On the first push the client hands
  its repository key to `PUT /{repo}/encryption-key` (`repo:write`); the
  server wraps it under its own master key (`[encryption] master_key_path` in
  `mediagit-server.toml`) and keeps it in
  `<repo>/.mediagit/key.json`. It needs the key because presigned uploads go
  client→bucket directly, leaving the server holding objects it must still
  verify, register and walk. A clone fetches it back with `repo:read` — key
  access *is* read access — and re-wraps it under a local master without
  prompting. Escrow never overwrites: a different key is `409 Conflict`,
  because replacing it would orphan everything already sealed under the first.
- **`mediagit key rotate-master`** re-wraps the same repository key under a new
  master, for the stolen-laptop case. The repository key itself does not
  change, so nothing needs re-sealing and escrow is untouched.
- **The threat model is a compromised object store**, not a compromised server.

Known limits, deliberate for this release: encryption can only be enabled on an
**empty** repository (`key init` refuses otherwise — encrypting an existing one
needs a full re-seal pass, which is not built); there is no full repository-key
rotation; and `chunk-deltas/*.meta` sidecars stay plaintext, leaking which
chunk deltas against which base — shape, not content.

#### Fixed — the rest of the cycle

The headline is a cloud-upload defect that had been costing roughly 200
permanently-failed chunk uploads per large push while remaining invisible: the
client fell back to a slower path and the affected gate had a floor low enough
to pass anyway. Fixing it took MinIO's 10 GB push from a failure to comfortably
inside its SLO, and made an 11 GB clone that had been attributed to MinIO's own
limits complete with byte parity. All four backends — MinIO, AWS S3, Azure and
GCS — now push *and* clone with verified byte parity.

#### Fixed
- **Presigned PUT sent two `Content-Length` headers, so the signature could not
  verify** (transfer reliability, cloud): the per-chunk upload path set
  `CONTENT_LENGTH` explicitly *and* replayed the server's signed
  `required_headers`, which already carry one whenever the server presigns a
  concrete length. `reqwest::RequestBuilder::header` **appends** rather than
  inserts, so both reached the wire, and SigV4 signs `content-length` — a
  duplicated signed header does not canonicalize back to what was signed, and
  S3/MinIO answer `SignatureDoesNotMatch`. Two QA campaigns logged 976 and 748
  of them, with a permanent-failure counter reaching 198. It stayed hidden
  because the failure classifies as permanent, so each chunk silently fell back
  to the authenticated server-proxy relay and the push still completed. **No
  data was ever at risk** — `verify_chunk_uploads` re-checks every chunk — but
  the cost was a wasted direct PUT plus a slower relayed round-trip, roughly 200
  times per large push. Measured effect on a 10,990 MB MinIO push: **9.87 MB/s
  and a failed push → 55.14 MB/s and a clean one**, with the 11 GB clone
  completing at 67 MB/s with byte parity for the first time. The pack upload
  path never had the defect, because it only ever replays `required_headers`.
- **Azure transfers timed out on slow links** (transfer reliability): the
  OpenDAL `TimeoutLayer` was constructed with its default **10 s `io_timeout`**,
  which is a *per-IO* deadline rather than a whole-operation one. That is
  reasonable on a LAN and wrong over a WAN — a 2 GB push at ~1.8 MB/s with
  concurrent block writes exceeded it, the server returned 500, the client's
  retry hit the same wall, and the push failed outright. Raised to 120 s and
  made configurable via `MEDIAGIT_AZURE_IO_TIMEOUT_SECS`; `0` falls back to the
  default rather than being honoured, since OpenDAL reads it as an
  already-expired deadline. The non-IO timeout keeps OpenDAL's default, because
  stat/delete/list are small round-trips where a long hang is a real fault worth
  surfacing quickly.
- **A single transient chunk download aborted an entire clone** (transfer
  reliability): the parallel download path had no retry at all, so one `503`
  discarded a multi-GB clone along with every byte already transferred. Adds a
  bounded retry (3 attempts, 500 ms doubling) for 5xx, 429 and transport errors.
  Deliberately does not retry verdicts: `404`/`403` are answers, and `409` is
  load-bearing — the server returns it when a chunk is delta-only and the client
  re-routes accordingly. The existing pull deadline still bounds the whole
  download.
- **Storage retry exhaustion reported no cause** (diagnosability): the storage
  layer attaches the underlying error via `.context()` and its message ends
  "last error follows" — but the chunk handlers rendered it with plain
  `Display`, which prints only the outermost context. Every exhausted retry
  therefore ended at "follows" with nothing following it: 4,092 undiagnosable
  errors across two campaigns, including the one failure that sank a throughput
  gate. All three sites now render the full chain.
- **Actionable `503` guidance was unreachable** (diagnosability): the message
  naming the operator action ("server storage backend unreachable — verify the
  storage service is running") existed only on the sequential chunk-download
  path, while clone uses the parallel one. Both now share a single error
  constructor, so they cannot drift apart again.

#### Fixed (QA harness — these gate the release, so their defects hide product bugs)
- **A drill that failed to run was indistinguishable from one that measured a
  failure.** Three scale drills died mid-campaign and reported `FAIL` exactly as
  a real product defect would, so churn-cost, conflict-data-loss and peak-RSS
  silently had no result for that build while appearing to be three bugs. Adds a
  distinct `ERROR` verdict carried through the phase runner, gate table and
  report, plus a `campaign-no-harness-errors` gate — because separating errors
  out of the failure count would otherwise have let a campaign that voided three
  drills report "no gate failures".
- **The performance gate counted what it *could* have compared, not what it
  did.** Its coverage number counted size-eligible records rather than records
  actually held against a baseline; while the baseline lacked `commit` rows,
  every campaign reported healthy-looking coverage while comparing half as much,
  and the "measured nothing" guard could not fire. Now counts actual
  comparisons, fails when none occur, and names any measurement that had no
  baseline row.
- **Unquoted phase numbers ran the wrong phases.** PowerShell strips a leading
  zero from an unquoted numeric argument and phase tokens glob, so `00` became
  `0` and matched nineteen scripts including the report aggregator, while `1`
  matched the memory profiler — which must run alone. Single digits are now
  normalized, and the correction is logged rather than applied silently.

#### Changed
- The S3 range-read resume path added in the previous cycle is now documented as
  never having executed: the failures it was introduced for are dispatch
  failures, which by definition occur before any response exists and therefore
  cannot reach a loop that runs only after one succeeds. The code is retained —
  it remains correct for genuine mid-body interruptions — but its original
  justification was a misattribution and is corrected in place, and a successful
  resume is now logged at a level the default filter does not discard.

#### Fixed (GA correctness program, earlier in this cycle)
- **Clone could silently omit objects and still report success** (data integrity,
  P0): the want-side walk (`collect_objects_bfs`) read each object with
  `odb.read(..).ok()` and, on `None`, logged a warning and continued — dropping
  that object from the pack *and* abandoning its entire subtree, then answering
  `200`. The client streams to the object count declared in the pack header, so a
  short pack is indistinguishable from a complete one; the damage surfaced much
  later as `Object <oid> not found: no loose object and no pack files` in a
  repository whose clone had reported success. The server now refuses to serve an
  incomplete closure and names the offending object, and the client surfaces that
  message instead of a bare `500`. Leniency remains correct on the *have* side
  (`walk_reachable`), where a client may legitimately name objects that do not
  exist; that asymmetry is now documented at both sites. This was the root cause
  of the intermittent `tag_object_push_clone_round_trips_*` failure.
- **Checkout silently overwrote files whose paths differ only by case** (data
  loss): `Tree` keys entries case-sensitively, so a commit made on Linux can hold
  both `Logo.psd` and `logo.psd`; checking that out on Windows or default macOS
  wrote one over the other and reported both written. Checkout now refuses, with
  case-insensitivity probed from the filesystem rather than inferred from the
  platform.
- **`fsck` reported healthy delta chains as too deep**: depth was compared and
  printed as visited *nodes* rather than hops, so a chain at exactly
  `MAX_DELTA_DEPTH` — the deepest the writer can build — was flagged
  "11 hops deep (max 10)". Warnings no repair could ever clear.
- **`fsck --repair` could not repair a corrupt chunk, and claimed success anyway**:
  corruption inside a chunked blob was reported under the *manifest's* oid, so
  repair probed the loose path for an object that lives at `manifests/<oid>`,
  found nothing and blamed "likely packed". Chunks are now identified from the
  manifest and repaired directly. Separately, `Successfully repaired 0 issue(s)`
  no longer prints a green check for work that did not happen.
- **Transfer byte counts were wrong or absent**: `bytes_uploaded` was assigned the
  metadata pack's size and the chunk upload's own count was discarded, so a
  15.53 GiB push summarised as `up 2.71 KiB`; `bytes_downloaded` was never assigned
  anywhere, so pull/clone/fetch reported no transfer at all.
- **Progress rate and ETA were fabricated when unknown**: `eta 0s` at 0% and
  `33 B/s` mid-transfer were an absent measurement rendered as fact, and resetting
  the ETA on every pack seal produced readings like `747 MiB/s`. Unknown values now
  render `--`.
- **HTTPS listener had no rate limiting**: enabling TLS silently disabled it on the
  port most likely to face the internet, while startup still logged
  "Rate limiting ENABLED". Both listeners now share one limiter — sharing rather
  than rebuilding, so splitting traffic across ports cannot double the budget.
- **`logout` did nothing server-side.** It returned 204 while the token kept
  authenticating for the rest of its life, so a token captured beforehand still
  worked. Tokens now carry an id and are revoked on logout — the presented
  token only, so logging out of one machine does not sign the user out
  everywhere.
- **Deleting a user left their file locks held forever** by an account that no
  longer existed: nobody else could take the lock and the only party entitled
  to release it was gone. Deletion now releases them.
- **Grants were accepted for users and repositories that do not exist.** A
  mistyped id read as "access granted" in every listing while the real user
  still had none.
- **The bootstrap admin password is no longer a command-line flag.**
  `--admin-password` put the credential in `ps` output and shell history; it is
  now read from `MEDIAGIT_ADMIN_PASSWORD`.
- **Access and refresh tokens were interchangeable**: an access token could refresh
  itself indefinitely (so a session never needed re-authentication) and a 30-day
  refresh token could authenticate requests directly. They now carry a type.
- **Pack objects at or above 4 GiB silently truncated the pack**: the 4-byte size
  field was written with an unchecked cast, so the header understated the length
  and every following object in the pack was read from the wrong offset.
- **Operator-supplied pack caps were unclamped**: `MEDIAGIT_PACK_BYTES=0` sealed one
  pack per chunk — back to one cloud object per chunk, the problem cloud packs
  exist to solve — and an over-large value is an OOM, since peak push memory is
  `PACK_BYTES x PACK_UPLOAD_CONCURRENCY`. Both knobs, and the concurrency
  multiplier, are now bounded and correct loudly.

#### Added
- **`mediagit config`** — `get`/`set`/`unset`/`list` for repository settings.
  Previously `init` and `commit` help referenced a `mediagit-config(1)` that did
  not exist, and with `commit` now requiring a configured author the only
  remedy on offer was hand-editing TOML.
- **Accounts can be suspended without being deleted** (`PATCH
  /auth/users/{id}/disabled`). Deletion was the only way to stop someone signing
  in, forcing a choice between leaving access open and destroying the record of
  what they did. Takes effect on the account's next request.
- **API keys record `last_used`**, so a leaked key is distinguishable from an
  unused one and stale keys can be found. Recorded at coarse granularity
  (`MEDIAGIT_APIKEY_LAST_USED_RESOLUTION`, default 300s) to keep a disk write
  off the authentication hot path.
- **`log --since` / `--until` now filter.** They were declared, demonstrated in
  `log --help`, and never read, so a date-bounded log returned the entire
  history. Accepts `YYYY-MM-DD` and RFC 3339; `--until <date>` includes that
  whole day.
- **`push --force-with-lease` now does something.** Previously declared and
  never read, so asking for the safe option performed an ordinary push.

#### Changed
- **Media-aware merge strategies no longer claim auto-merges they cannot
  perform** (data integrity). `MergeResult::AutoMerged(Vec<u8>)` means "these
  bytes are the merged file", and a caller writes them straight to the working
  tree. The PSD, video, audio and image strategies returned serialized
  *metadata* there — a successful PSD "auto-merge" produced a JSON document —
  while logging "auto-merge successful". They were never wired into `merge`, so
  no user was affected, but wiring them (as was planned) would have replaced a
  designer's `.psd` with JSON. They now report an informative conflict instead.
  MediaGit can analyse whether edits overlap; it cannot yet write a merged file
  back in these formats.
- **Dead flags now refuse instead of silently doing nothing**: `diff
  --word-diff`, `show --stat` (use `diff --stat`), `pull --abort` (use `merge
  --abort`), `pull --no-commit`, `gc --aggressive`. Each is hidden from help and
  errors when used, following the existing `rebase --rebase-merges` pattern.
- **`commit` refuses an unconfigured author** rather than recording
  `Unknown <unknown@localhost>`. Authorship cannot be changed afterwards, and
  the previous `$USER` fallback was unset on Windows, so most unconfigured
  commits on that platform were attributed to nobody.
- **Documentation now matches the code.** The README claimed AES-256-GCM
  encryption at rest as shipped; the module exists and is tested but has no CLI or
  server call sites (the real `[storage] encryption` setting is S3 server-side
  encryption, a different thing — the two are no longer conflated). The book
  documented PSD layer merge and video timeline merge with worked "Auto-merge"
  examples; `mediagit_media::MergeStrategy` has no callers, and the section now
  describes what merge actually does with a binary conflict. Windows ARM64 was
  listed "Supported" while no such binary is built.

#### Fixed (earlier in this cycle)
- **Stored objects whose content began with a codec magic were unreadable** (data
  integrity, P0): `SmartCompressor` writes incompressible data as `0x00 + raw`, but
  `decompress_typed` stripped that prefix only when the remaining bytes did not look
  compressed. An object starting `78 F9`/`78 DA` (valid zlib headers), `28 B5 2F FD`
  (zstd) or `BRT\x01` (brotli) was returned one byte too long, failed its oid check, and
  could never be read again — `add` and `commit` succeeded, then the repo refused to
  push. Roughly 1 object in 8000. The prefix is now stripped unconditionally, since no
  codec we emit can begin with `0x00`. **Existing repositories self-heal on upgrade**:
  the bytes on disk were always correct, only the read framing was wrong, so no repair,
  migration, or format change is involved.

#### Removed
- **`MEDIAGIT_PACK_MIN_CHUNKS`**: removed along with the dead `PackBuilder::flush_at_boundary` it only backed (zero callers, and unguarded `=0` could panic in `seal()`). `finish()` remains the only flush path.
- **`mediagit branch merge`**: the subcommand was never implemented — it only ever
  errored, telling the user to run `mediagit merge`, which already performs the merge.
  Removed rather than shipped as a documented command that cannot succeed. Deferred as
  future work should branch-scoped merge semantics ever diverge from `mediagit merge`.

### The rc.2 cycle — 2026-07-22

Toolchain and edition modernization — no wire/persisted-format changes, so the
`docs/FORMATS.md` §11 compat promise (in effect since v0.3.0-rc.1) is preserved
(verified byte-for-byte by the frozen-fixture fsck).

#### Added
- **Azure backend migrated to OpenDAL**: `mediagit-storage`'s Azure Blob
  backend now runs on `opendal`'s `services-azblob`, replacing the EOL
  `azure_storage`/`azure_storage_blobs` crates.
- **Pack-mode `[bench]` instrumentation**: `throughput_mbs`, presign, and
  coalesced-range counters — previously always zero on the default pack
  path — are now populated.
- **Range-GET hardening**: reject `200`-status responses to a nonzero-offset
  range request that would otherwise mis-slice the body; short/truncated
  bodies fall back to per-chunk GET instead of silently serving bad bytes.
- **Chunk-delta directory resolution helpers** for locating a chunk's delta
  directory consistently across callers.
- **Phase 10 (SCALE) QA tier**: concurrency/churn/conflict/RSS/throughput
  drills added to `dev-tests/qa-suite`.

#### Changed
- **Rust toolchain → 1.97.1** (from 1.92.0). Pinned via a new
  `rust-toolchain.toml`; CI `RUST_VERSION` and the MSRV gate track it. MSRV
  (`rust-version`) raised `1.92.0` → `1.97`.
- **Edition 2021 → 2024** across all 14 crates (`cargo fix --edition`), plus
  `rustfmt` `style_edition = "2024"`. Migration is semantics-preserving:
  `env::set_var`/`remove_var` (now `unsafe` under edition 2024) are almost all
  test-only; `expr` macro fragments pinned to `expr_2021`; and `if let … else`
  scrutinees rewritten to `match` to preserve 2021 temporary-drop order.
- **GCS backend hardening:** `GcsBackend::new`/`with_config` no longer mutate the
  process-global `GOOGLE_APPLICATION_CREDENTIALS` env var to load a service
  account — credentials are now passed explicitly to the storage/control clients
  and signer. Removes a latent `set_var` data race in the multi-threaded server.
- **Dependencies:** `Cargo.lock` refreshed within existing semver ranges
  (`cargo update`; no direct-dependency major bumps); `cargo audit` clean.
- **`unsafe_code` lint `forbid` → `deny`** (workspace lint table, inherited by
  `mediagit-security`/`-config`/`-compression`) so audited, test-only
  `env::set_var` sites can carry a scoped `#[allow(unsafe_code)]`. One production
  site remains — `mediagit-cli` startup sets `MEDIAGIT_REPO` on its dedicated
  single-threaded runtime thread (no concurrent env access; audited safe).

### The rc.1 cycle — 2026-07-18

Collaboration primitives, auth persistence, and a GA format freeze. Version
bumped from `0.2.8-beta.1` — a compat promise is now in effect (see
`docs/FORMATS.md` §11): breaking a frozen wire/persisted format requires a
version bump and a hard-error reader, never a silent misparse. Verified by
the 2026-07-16 release-build QA campaign (`reports/20260716-172951`):
STANDARD suite green on all 4 backends (MinIO/AWS/Azure/GCS), zero findings.

#### Added
- **Server-enforced file locking**: new `mediagit lock create|unlock|list`
  command. Locks are stored server-side (`.mediagit/locks.jsonl`) with three
  HTTP endpoints; `push` enforces locks by tree-diffing the pushed commit
  range against active locks (`MEDIAGIT_LOCKS_ENFORCE`, default on;
  `MEDIAGIT_LOCKS_MAX_COMMITS`, default 1000, fails open on oversized ranges).
  `lock unlock --force` releases someone else's lock (requires `repo:admin`).
- **Auth persistence**: users, API keys, and per-repo grants now persist to
  `users.jsonl` / `api_keys.jsonl` / `grants.jsonl` (versioned `{"v":1}`
  envelopes, atomic tmp+rename writes) instead of living only in memory.
  `MEDIAGIT_AUTH_PERSIST` (default on).
- **Per-repo authorization grants**: `GrantsStore` with a `Read ⊂ Write ⊂
  Admin` hierarchy, checked per `{repo}` instead of globally
  (`MEDIAGIT_GRANTS_ENFORCE`). Previously a `Write`-role user could push to
  any repo name on the server.
- **Admin endpoints**: `GET`/`DELETE /auth/users` (+ `/{id}/grants`),
  `GET`/`DELETE /auth/keys` — gated on the `user:manage` permission,
  metadata-only responses.
- **OS-keychain credential storage** for CLI remote credentials (`keyring`
  crate; Windows Credential Manager). Lookup order: env → keychain (service
  `mediagit`, account = remote URL) → `config.toml`. Written through only
  after a verified server response; `MEDIAGIT_NO_KEYRING` opts out; keychain
  failures degrade silently to the existing config-file path.
- **`gc --repack` chunk consolidation**: loose chunks are now folded into
  Track-F cloud packs during repack (64 MiB / 1024-chunk caps, per-pack JSONL
  index), not just loose objects. Abort-safe write order (pack → index →
  memory → delete-loose). `MEDIAGIT_REPACK_CHUNKS=0` restores the previous
  (loose-objects-only) behavior.
- **Object-level and pack-aware repair**: `push --repair` and the server's
  chunk verify-integrity endpoint (`/{repo}/chunks/verify-integrity`) now
  detect and evict corrupted entries from Track-F cloud packs, not just loose
  `chunks/` objects; `ObjectDatabase::delete_object` supports targeted
  object-level repair.
- **Startup backend connectivity probe** (`MEDIAGIT_STARTUP_PROBE`, default
  on): storage backends are probed at boot instead of surfacing bad
  credentials as a 500 on the first client request.
- **`/metrics` endpoint** wired into the server binary behind
  `MEDIAGIT_METRICS_ADDR` (off by default) — the `mediagit-metrics` crate was
  previously built but never linked into `mediagit-server`.
- **Graceful shutdown** on all serve paths (HTTP, HTTPS, HTTP+HTTPS
  concurrent) — `ctrl_c`/SIGTERM now drains in-flight requests instead of
  hard-stopping mid-upload.
- **Client-side push deadline** (`MEDIAGIT_PUSH_DEADLINE_SECS`, default
  3600s) — bounds `upload_pack`/`upload_chunked_objects`/`update_refs` so a
  mid-push backend outage fails fast with a clear error instead of hanging.
- **Format freeze + compat promise** (`docs/FORMATS.md`): all 10
  persisted/wire formats inventoried and frozen — pack v3 header, chunk
  manifest (`MGCM` envelope), chunk-delta `.meta`, `LAYOUT` v2 marker,
  auth/locks JSONL, JWT claims, HTTP DTOs, BLAKE3 OID. Every versioned format
  now hard-errors on an unknown or higher version instead of silently
  misparsing.
- New docs: `docs/OPERATIONS.md` (backup/restore), `docs/DEPLOYMENT.md` (TLS
  direct + reverse proxy), `BENCHMARKS.md`, `docs/PRODUCTION_ROADMAP.md`.
- **Server setup wizard** (`mediagit-server init`): interactive/flag-driven
  bootstrap that creates the first admin account
  (`--admin-username`/`--admin-email`/`--admin-password`), generates a random
  JWT secret, closes open registration, and enables rate limiting in one flow.
  Refuses to write a config that binds a non-loopback host with auth off.
  Offline `mediagit-server admin create-user` provisions users without a
  running server (for closed-registration deployments).
- **CLI auth commands** (`mediagit auth …`): `login`, `logout`, `register`,
  `whoami`, `status`, and `key create|list|revoke`. `login` accepts
  `--token`/`--api-key`/`--username`+password, stores the credential (env →
  keychain → config order), and prints the resolved identity, role, and grants.
- **`auth login` records the commit author**: a successful login writes the
  authenticated identity into the repo's `[author]` config, so commits are
  attributed to the logged-in user without a separate `git config`-style step.

#### Changed
- `enable_auth`/insecure-bind guard: the server now refuses to bind to a
  non-loopback host with auth disabled (`MEDIAGIT_ALLOW_INSECURE_BIND=1`
  overrides), instead of silently serving an open port.
- JWT secret can now be supplied via `MEDIAGIT_JWT_SECRET` (wins over
  `config.toml`), not TOML-only.
- Per-route body limits: `/refs/update` and lock routes now cap at 1 MiB
  (data-plane chunk/pack routes keep the 2 GiB cap).
- Optional CORS support via `[server] cors_allowed_origins`; absent behaves
  as before (no layer).
- TLS: building with `enable_tls=true` on a non-`tls` cargo feature build is
  now a hard startup error instead of a silent fallback to plain HTTP.

#### Fixed
- **Path traversal (cross-tenant storage escape)**: layout-v2's
  `LocalBackend::object_path` dropped the v1 `/`→`::` key encoding, and
  user-supplied chunk/pack/manifest/OID ids reached storage joins
  unvalidated — an authenticated write on one repo could read/write into
  another repo's storage, bypassing `GrantsStore`. Fixed with key validation
  (rejects `..`, absolute paths, drive prefixes) at both `NamespacedBackend`
  and `LocalBackend`, plus hex-format guards on the affected handlers.
- **Self-registration privilege escalation**: `POST /auth/register` accepted
  a client-supplied `role` field with no restriction, letting an
  unauthenticated caller mint an Admin account. `role` removed from
  `RegisterRequest`; self-registration now always creates `Role::Write`.
- **Clone manifest deserialization**: the parallel per-manifest fetch path in
  `clone` used raw format-deserialize instead of `ChunkManifest::from_bytes`,
  so the new `MGCM` envelope broke every clone of a chunked repo. Fixed; all
  other manifest read sites were already correct.
- **`create_router_with_rate_limit` never mounted `/auth/*`** — admin and
  auth endpoints were unreachable whenever rate limiting was enabled. Fixed.
- **Unbounded retry chains under backend outage**: a mid-push S3/MinIO
  outage caused ~1.9k independent per-chunk retry chains to exhaust sockets
  and stop the server from accepting new connections. Bounded by a semaphore
  (`MEDIAGIT_MINIO_OP_CONCURRENCY`, default 64) held across each retry
  lifetime.
- fsck chunk-delta cycle-detection test coverage confirmed (the guard itself
  was already correct; this closes a stale backlog entry).

#### Security
- J6 security review: 1 HIGH finding (the path-traversal issue above), fixed
  and verified. All other new surface (grants ordering, admin gating, JWT
  default, keychain, API-key hashing) reviewed clean. Zero open P0/P1 at GA
  go/no-go.

## [v0.2.8-beta.1] - 2026-06-02

Cloud-pack hardening, the god-file refactor, and a full documentation accuracy
pass. Verified by the 2026-06-02 deep-test run: **614/614 PASS** across
MinIO/AWS/Azure/GCS (151/150/154/159), fsck + F8 compressed-hash integrity clean,
26.3–26.5% cloud storage savings, cross-backend delta parity (35 delta objects).

### Added
- **Cloud packs (Phase-3 Track F, F1–F11)**: client-side chunk bundling into pack
  objects (≤64 MiB / ≤1024 chunks) with an embedded index; clone via pack-locate +
  Range-GET. Cuts cloud object count from thousands to hundreds. Per-slice
  compressed-hash integrity (F8).
- **Presigned-URL transfer**: server mints presigned PUT/GET URLs; client transfers
  directly to/from S3/Azure/GCS/MinIO with automatic server-proxy fallback when a
  backend cannot sign (e.g. GCS ADC) or a URL 404s. Presigned MPU for large chunks
  on S3/MinIO.
- New mdBook chapters: **BLAKE3 Hashing** and **Cloud Packs**.

### Changed
- **God-file refactor**: `odb.rs`, `chunking.rs`, `smart_compressor.rs`, the protocol
  client, and the server handlers split into submodule directories. No behavior change.
- Documentation refreshed for accuracy across README, ARCHITECTURE, CLOUD_ARCHITECTURE,
  CLI_REFERENCE, SUPPORTED_FORMATS, DEVELOPMENT_GUIDE, FUTURE_TODOS, comparison, and the
  mdBook — including new/updated diagrams, the corrected server endpoint inventory, and
  SHA-256 → BLAKE3 corrections throughout.

### Fixed
- Push/pull ETA reset on object transitions and upload jumps; live progress in pack-mode
  pull/clone.

## [v0.2.7-beta.1] - 2026-05-25

This release covers all Phase-2 work completed between 2026-04-03 and 2026-05-25,
including the BLAKE3 migration, presigned-URL resilience, push/pull pipelining,
throughput improvements, pack negotiation fixes, and several cloud-backend bug fixes.

### Breaking Changes (beta — no backward-compat obligation)
- **Chunk IDs now use BLAKE3** instead of SHA-256. Existing `.mediagit` repos created with
  v0.2.6-beta.1 or earlier will need to be re-initialized or migrated. Pointer files now
  carry the `blake3:` prefix. The `sha2` crate is retained in `mediagit-security` (KDF +
  API key derivation) but removed from all storage/versioning/protocol crates.

### Added

#### BLAKE3 Migration (Track A — Phase-2)
- **`crates/mediagit-versioning/src/hash.rs`** (NEW) — `hash::Hasher` shim over
  `blake3::Hasher`; single call-site for all chunk-ID computation.
- **BLAKE3 throughout versioning layer** — `oid.rs`, `pack.rs`, `streaming_pack.rs`,
  `pointer.rs` (`blake3:` prefix), `filter.rs` (LFS clean-filter), `migration/verify.rs`.
- **Tree-parallel hashing** — BLAKE3 hashes 1 KB leaf nodes in parallel across CPU cores;
  10–20× faster than SHA-256 on non-SHA-NI hardware (ARM, older x86); 2–4× faster on
  SHA-NI hosts. Enable with `MEDIAGIT_HASH_PARALLEL=1`.
- **`sha2` removed** from `mediagit-versioning`, `mediagit-protocol`, `mediagit-git`,
  `mediagit-migration`; kept in `mediagit-security` for KDF and API-key derivation.
- **Bench schema** bumped to `BENCH_SCHEMA_VERSION=2`; `manifest_to_first_byte_ns` metric
  added to bench output (`MEDIAGIT_BENCH=1`).

#### Presigned URL Resilience
- **`crates/mediagit-protocol/src/error_class.rs`** (NEW) — cross-cloud `UploadOutcome`
  enum with `classify_auto()` / `classify_s3()` / `classify_azure()` / `classify_gcs()`.
  Parses `<Code>` XML (S3/Azure) and `"reason"` JSON (GCS). 19 unit tests.
- **Per-chunk 5-attempt retry with exponential backoff** — 1 s → 2 s → 4 s → 8 s, cap
  30 s, with jitter. Replaces the former global `AtomicBool` that poisoned all remaining
  chunks on one transient error.
- **Dedicated `direct_client`** built with `pool_idle_timeout(15 s)` + `tcp_keepalive(45 s)`
  + explicit `Content-Length` header on all direct PUTs. Defeats stale keep-alive 400s on
  long WAN pushes.
- **Configurable presigned URL TTL** — `presigned_url_ttl_seconds` in server config
  (default 43 200 = 12 h). Propagated through `AppState` via `with_presigned_ttl()`.
- **Multipart Upload (MPU) for S3/MinIO** (`MEDIAGIT_STAGED_UPLOAD=1`) — `upload_chunk_mpu()`
  uploads parts with the same per-part 5-attempt retry loop. Adaptive part size
  (`mpu_part_size_s3()` / `MEDIAGIT_MPU_PART_SIZE`): default floor 16 MiB, target ~96
  parts, scales up to 64 MiB parts for large chunks. Falls through to single-PUT on failure.
  Gated on `MEDIAGIT_MPU_THRESHOLD_BYTES` (default 16 MiB).

#### Throughput Improvements (W1–W5 — 2026-05-15)
- **W1 — Bench module** (`mediagit-protocol/src/bench.rs`) — `MEDIAGIT_BENCH=1` emits
  `[bench]` summary with `throughput_mbs` and `util_pct`; decision gate: ≥80% util =
  WAN-limited, ≥80% cpu = CPU-limited.
- **W4 — HTTP client split** — control-plane keeps HTTP/2; upload/download `direct_client`
  forced `http1_only()` + `tcp_nodelay(true)` + `pool_idle_timeout(60 s)`.
  `MEDIAGIT_HTTP_POOL_MAX` (default 64) now has a single source of truth.
- **W2 — Adaptive MPU part size** — `mpu_part_size_s3()` in `s3.rs` / `minio.rs`.
  Override via `MEDIAGIT_MPU_PART_SIZE`.
- **W5 — Range-parallel GET** — `download_chunk_ranged()`: chunks ≥ 64 MiB
  (`MEDIAGIT_RANGE_PARALLEL_THRESHOLD`) download in `MEDIAGIT_RANGE_PARALLEL=4` parallel
  byte-range GETs; falls back to single-stream on any failure.

#### Push/Pull Pipeline — Track B (default ON as of 2026-05-22)
- **B1 — Pull pipeline** `MEDIAGIT_PULL_PIPELINE=1` (ON) +
  `MEDIAGIT_PULL_MANIFEST_CONCURRENCY=8` — `buffer_unordered` manifest processing.
- **B2 — Push pipeline** `MEDIAGIT_PUSH_PIPELINE=1` (ON) — parallel object upload with
  per-object semaphore; gated knob flipped ON after MinIO/AWS/Azure sign-off.
- **B3 — Fetch branch concurrency** `MEDIAGIT_FETCH_BRANCH_CONCURRENCY=4` (ON).
- **B4 — Stream-to-disk** `MEDIAGIT_STREAM_CHUNK_TO_DISK=1` (ON) — chunks streamed to a
  temp file on download instead of buffering in heap; prevents RSS spike during large clones.
- **B5 — `bytes::Bytes` refcount** in push hot loop — O(1) clone instead of memcpy
  for chunk data shared across concurrent upload tasks.
- **B6 — Decompress-blocking** `MEDIAGIT_DECOMPRESS_BLOCKING=1` (ON) +
  `MEDIAGIT_DECOMPRESS_BLOCKING_THRESHOLD=262144`.
- **B7 — Storage streaming** `MEDIAGIT_STORAGE_STREAMING=1` (ON) — `get_streaming` trait
  with native impl in `minio.rs` and `s3.rs`; AWS clone 15.8% faster (159.8 s → 134.5 s).
- **B8 — `MEDIAGIT_HTTP_POOL_MAX`** single source of truth at `client.rs`.
- **B9 — `manifest_to_first_byte_ns`** metric added; `BENCH_SCHEMA_VERSION=2`.

#### New Environment Knobs
- **`MEDIAGIT_PUSH_CHUNK_CONCURRENCY`** — per-object chunk upload concurrency override
  (default: `(64 / push_object_concurrency).max(4).min(concurrent_uploads)`; targets 64
  total in-flight PUTs).
- **`MEDIAGIT_FETCH_DOWNLOAD_CONCURRENCY`** — per-branch download concurrency cap during
  `fetch --all` (default: `max(MEDIAGIT_DOWNLOAD_CONCURRENCY / branch_concurrency, 8)`).
- **`MEDIAGIT_GCS_UPLOAD_CONCURRENCY`** — concurrent `write_object` slots for GCS backend
  (default 4); prevents TCP transport timeouts under B2 pipeline load.

### Fixed

#### Pack Negotiation
- **StreamingPack header offset** — `StreamingPackWriter` initialized `current_offset: 12`
  but `PackHeader::to_bytes()` produces 13 bytes (signature 4 + version 4 + count 4 +
  kind 1). Fixed to 13, resolving "Index data too short for entry count" on all
  server-served packs after BLAKE3 migration. (`streaming_pack.rs`)

#### Clone / Fetch
- **MinIO `get()` retries "service error" indefinitely** — MinIO returns "service error"
  (not "nosuchkey") for missing keys. Mapped to `NoSuchKey` so `with_retry` treats it as
  a permanent failure immediately, not after 5 timeouts. (`minio.rs`)
- **Server `download_chunk` returns 503 for missing chunks** — changed to 404 for missing
  objects, allowing proper client error reporting. (`handlers.rs`)
- **GCS B4 hash mismatch** — `MEDIAGIT_STREAM_CHUNK_TO_DISK` path incorrectly verified
  `BLAKE3(compressed_bytes)` against `chunk_id = BLAKE3(uncompressed)`; removed the
  broken check. GCS has no presigned URLs so all chunks hit this path. (`client.rs`)
- **GCS concurrent upload 500s** — B2 pipeline's 8-concurrent uploads exhausted TCP
  connections on the GCS proxy path; fixed with `upload_semaphore` (default 4,
  `MEDIAGIT_GCS_UPLOAD_CONCURRENCY`) in `GcsBackend::put()`. (`gcs.rs`)

#### Push Progress Display
- **Progress bar overshoot** — `bytes_total_progress: Arc<AtomicU64>` added as a separate
  denominator atomic published immediately after the chunk-existence check (not after
  object completion). Retry pass no longer double-counts bytes. All increments unified to
  manifest chunk sizes. Bar stays ≤ 100% at all times.
- **Push throughput regression** — replaced per-object concurrency formula with
  `TOTAL_IN_FLIGHT_TARGET = 64`, restoring ~2.1 MB/s to AWS ap-south-1 (was 32 in-flight
  after the original B2 semaphore capped it).
- **Fetch over-concurrency on `--all`** — per-branch cap: `max(download_concurrency /
  branch_concurrency, 8)`; peak in-flight ≤ 128 (was 512). (`fetch.rs`)

#### Tests & Scripts
- **MinIO test: bucket not purged between runs** — added `aws s3 rm` purge at test
  startup to prevent false dedup from prior runs. (`deep_test_minio.ps1`)
- **Presigned tests read stdout instead of stderr** — test log reads changed to
  `server_err.log` (tracing writes to stderr). (`deep_test_minio.ps1`)
- **Scripts cleanup** — deleted `scripts/init-aws.sh` (LocalStack not used); updated
  `scripts/start-test-services.sh`; overhauled `scripts/run_comprehensive_tests.sh`
  (fixed ANSI color codes, corrected stale test names, added 8 new test suites).

### Test Coverage
- 459/459 deep tests pass across AWS S3 (ap-south-1), Azure Blob Storage (South India),
  and GCS (us-central1 proxy). All 23 supported file types validated on all 3 backends.
  +6 new concurrency-knob correctness tests.

---

## [v0.2.6-beta.1] - 2026-04-03


### Changed
- **`STREAMING_THRESHOLD` lowered 100MB → 5MB** (S4, phase 4 of item #4) — `add` and
  `status` now route all files ≥ 5MB through `write_chunked_from_file()`, which uses
  mmap + `chunk_media_aware()` for structure-aware deduplication. Previously only files
  ≥ 100MB got format-aware chunking; the 5-100MB range received generic CDC with no
  structural parsing. Both constants updated together to prevent OID mismatches between
  the two commands. (`crates/mediagit-cli/src/commands/add.rs:507`,
  `crates/mediagit-cli/src/commands/status.rs:199`)
- **GLB BIN large-payload CDC sub-chunking** (S5, phase 5 of item #4) — `chunk_glb()`
  now emits each GLB section header (8 bytes) as a stable `Metadata` chunk, then
  CDC-subdivides BIN payloads \> 4MB using FastCDC (1MB avg / 512KB min / 4MB max),
  matching the MKV large-Cluster pattern. Small BIN chunks (≤ 4MB) and all JSON chunks
  remain as single chunks. Common for scanned meshes, photogrammetry, and terrain models
  where the binary buffer is 20-200MB. (`crates/mediagit-versioning/src/chunking.rs`)
- **mmap-based format-aware chunking for all file sizes** — `collect_file_chunks_blocking()`
  now memory-maps files of any size and routes them through `chunk_media_aware()`, eliminating
  the previous StreamCDC fallback that made files ≥100 MB get generic CDC chunking with no
  format awareness. mmap fails gracefully to StreamCDC on network/FUSE filesystems and 32-bit
  targets. (`crates/mediagit-versioning/src/chunking.rs`)
- **MP4 mdat CDC sub-chunking** — `chunk_mp4()` emits the `mdat` atom header as a stable
  `Metadata` chunk, then CDC-subdivides the payload using FastCDC (2MB avg / 1MB min / 8MB max)
  to produce byte-exact `VideoStream` chunks. Fragmented MP4 (DASH/fMP4, detected by `moof`
  atoms) follows the same path. (`crates/mediagit-versioning/src/chunking.rs`)
- **MKV Cluster CDC sub-chunking** — `chunk_matroska()` emits each Cluster header as a stable
  `Metadata` chunk, then CDC-subdivides the cluster payload using FastCDC (2MB avg / 1MB min /
  8MB max) for byte-exact `VideoStream` chunks. Removes the earlier per-stream block-walking
  approach which violated the reconstruction invariant for interleaved A/V data.
  (`crates/mediagit-versioning/src/chunking.rs`)
- **Adaptive CDC params for video content** — FastCDC subdivision within `mdat` and Cluster
  now uses video-optimized parameters (2 MB avg / 1 MB min / 8 MB max) instead of the generic
  1 MB / 512 KB / 4 MB, improving delta dictionary matching for large video sub-elements.
  (`crates/mediagit-versioning/src/chunking.rs`)
- **Lower parallel processing threshold** — `write_chunked_parallel()` activates parallel
  chunk I/O at 2 chunks instead of 4; even 2-chunk files now benefit from concurrent storage
  writes. (`crates/mediagit-versioning/src/odb.rs`)
- **Delta encoding skip for pre-compressed VideoStream chunks** — streaming workers skip the
  delta-encode attempt for `ChunkType::VideoStream` chunks when the file type uses
  `CompressionStrategy::Store` (MP4, MOV, AVI, MKV, WebM, FLV, WMV, MPEG). Saves CPU on
  futile delta attempts against already-compressed H.264/H.265 frames; audio and metadata
  chunks are unaffected. (`crates/mediagit-versioning/src/odb.rs`)
- **Matroska EBML chunking: per-element metadata splitting** — each top-level metadata
  element (Info, Tracks, SeekHead, Cues, Chapters, Tags) now gets its own chunk instead
  of being grouped into one monolithic metadata blob. Re-tagging a video only invalidates
  the Tags chunk, not the entire metadata block. Consistent with MP4's per-atom approach.
  (`crates/mediagit-versioning/src/chunking.rs`)
- **Matroska large Cluster CDC subdivision** — Clusters > 4MB are now sub-chunked using
  FastCDC (1MB avg / 512KB min / 4MB max), matching the MP4 `mdat` subdivision strategy.
  Cluster header emitted separately for stable dedup across re-muxes.
  (`crates/mediagit-versioning/src/chunking.rs`)
- **AVI/RIFF chunking rewrite: movi CDC descent + OpenDML AVIX support** — rewrote
  `chunk_avi()` to walk at the RIFF-block level, handling both AVI 1.0 (`RIFF/AVI `) and
  AVI 2.0 OpenDML (`RIFF/AVIX`) extension blocks. Descends into `LIST/movi` and CDC-subdivides
  its payload using FastCDC (2MB avg / 1MB min / 8MB max) for byte-exact `VideoStream` chunks.
  Structural chunks (`LIST/hdrl`, `LIST/INFO`, `idx1`, `JUNK`) emitted as `Metadata`.
  (`crates/mediagit-versioning/src/chunking.rs`)

### Added
- **GLB unit tests** (6 tests) — `test_glb_small_bin_single_chunk`,
  `test_glb_large_bin_is_subdivided`, `test_glb_json_chunk_always_single_metadata`,
  `test_glb_large_bin_different_data_different_chunk_ids`, `test_glb_no_bin_sections_ok`,
  `test_glb_invalid_data_falls_back`. (`crates/mediagit-versioning/src/chunking.rs`)
- **Matroska chunking tests** — `test_chunk_matroska_metadata_splitting` verifies each
  metadata element (Info, Tracks, Tags) is emitted as its own chunk with distinct hashes.
  `test_chunk_matroska_large_cluster_subdivision` verifies 5MB Clusters get CDC-subdivided
  into multiple chunks. (`crates/mediagit-versioning/src/chunking.rs`)
- **AVI chunking tests** — `test_chunk_avi_movi_descends_into_subchunks` verifies movi
  payload is CDC-subdivided into `VideoStream` chunks and reconstruction is byte-exact.
  (`crates/mediagit-versioning/src/chunking.rs`)

### Fixed
- **Branch switch reconstruction size mismatch** — `branch switch` produced
  `Reconstructed size mismatch` errors (extra or missing bytes) for AVI, MP4, and MKV files.
  Root cause: per-stream batching helpers (`chunk_mdat_by_tracks`, `chunk_cluster_by_tracks`,
  `parse_avi_movi_subchunks`) accumulated non-contiguous interleaved bytes but stored
  `(offset, size)` as if contiguous; `fill_coverage_gaps` then re-read those byte ranges
  from the file, duplicating them (+22MB for a 228MB AVI). Fixed by replacing all
  per-stream batching with CDC (`chunk_fastcdc`, 2MB/1MB/8MB) which guarantees
  `chunk.data == file[offset..offset+size]`. Added `fill_coverage_gaps` as a free function
  called at the end of all three container parsers to patch EBML Void/CRC-32 and other
  structural gaps that format parsers intentionally skip. Covers all video/audio containers:
  AVI, MP4/MOV/M4V/M4A/3GP, MKV/WebM/MKA/MK3D. (`crates/mediagit-versioning/src/chunking.rs`)
- **`mka`/`mk3d` missing from ObjectType** — Matroska Audio (`.mka`) and Matroska 3D
  (`.mk3d`) extensions now map to `ObjectType::Mkv` in the smart compressor, ensuring
  they receive `CompressionStrategy::Store` instead of wastefully compressing
  pre-compressed media data. (`crates/mediagit-compression/src/smart_compressor.rs`)
- **AVI LIST chunk type detection was dead code** — the old `chunk_avi()` matched on
  `b"movi"` and `b"hdrl"` as FourCC values, but RIFF LIST chunks always have FourCC
  `b"LIST"` with the list type at offset +8. The match arms never fired, causing the
  entire `movi` LIST (all interleaved A/V data) to be stored as one opaque chunk with
  zero dedup potential. Now correctly reads the list type field.
  (`crates/mediagit-versioning/src/chunking.rs`)
- **AVI chunk size overflow on 32-bit targets** — `block_end` / `data_end` calculations
  used plain addition that could wrap on 32-bit `usize` with crafted RIFF headers.
  Switched to `saturating_add()` in all three AVI parsing functions.
  (`crates/mediagit-versioning/src/chunking.rs`)
- **`revert` did not update working directory after creating revert commit** — `revert_single_commit`
  performed a 3-way merge and updated refs but never called `CheckoutManager::checkout_commit()`,
  leaving the working tree out-of-sync with HEAD. Every other tree-modifying command (merge,
  cherry-pick, branch switch, reset --hard, stash save) correctly updates the working directory.
  Fixed by adding `checkout_commit()` in both the commit and no-commit paths, matching the
  pattern used by merge and cherry-pick. This also resolves the cascading clone verification
  failure (BUG-CLONE-01) where clone file counts appeared incorrect due to revert desync.
  (`crates/mediagit-cli/src/commands/revert.rs`)
- **`log -N` shorthand not active in release binary** — the `preprocess_args` fix that converts
  `log -5` → `log -n 5` was present in source but the release binary had not been rebuilt.
  Binary is now compiled with the fix active. (`crates/mediagit-cli/src/main.rs`)


---

## [v0.2.5-beta.1] - 2026-03-26

### Added
- **`.mediagitignore` support** in `add` and `status` commands — `.gitignore`-compatible
  pattern matching using the `ignore` crate (`v0.4.25` / `globset v0.4.18`).
  - `add`: files and directories matching `.mediagitignore` are silently skipped during
    file discovery. Entire ignored directories are pruned (no recursion), preventing
    unnecessary I/O. Explicit named paths that are ignored print a warning; `--force`
    bypasses all ignore rules entirely. `--verbose` logs each skipped path.
  - `status`: ignored files are hidden from the "Untracked files:" section by default.
    `--ignored` flag activates a new "Ignored files:" section listing all excluded files.
    `--porcelain --ignored` uses the `!! path` prefix, matching Git convention.
  - Graceful fallback: missing `.mediagitignore` is a no-op; malformed file logs a warning
    and continues without rules.
  - Pattern syntax: full `.gitignore` semantics — globs (`*.tmp`), directory markers
    (`build/`), negation (`!important.log`), comments (`#`), anchored paths (`/src`).
  - New module: `crates/mediagit-cli/src/ignore_rules.rs` — `IgnoreMatcher` struct wrapping
    the `ignore` crate for consistent use across commands.
  - `crates/mediagit-cli/Cargo.toml` — added `ignore = "0.4"` dependency.
  - (`crates/mediagit-cli/src/commands/add.rs`, `crates/mediagit-cli/src/commands/status.rs`)

- **Integration test suite for `.mediagitignore`** (`crates/mediagit-cli/tests/ignore_integration_test.rs`):
  8 tests covering basic glob ignore, `--force` override, directory pruning, negation (`!`
  pattern), `--ignored` flag display, porcelain `!!` prefix, and no-file fallback.
  All 8 tests pass.

### Changed
- `book/src/cli/add.md` — Options section corrected (removed non-existent `--chunk-size`;
  added `--no-chunking`, `--no-delta`, `--no-parallel`, `-j`). New `.mediagitignore` section
  with full syntax reference, ignore example, and `--force` override example.
- `book/src/cli/status.md` — `--ignored` option corrected from mode-based description to
  simple boolean flag matching the implementation. Updated example shows real output format
  with "Ignored files:" section. Added `--porcelain --ignored` example with `!! path` prefix.
  Notes section updated to reference `.mediagitignore` properly.

## [v0.2.4-beta.1] - 2026-03-26


### Changed
- Delta encoder replaced: suffix-array (divsufsort/sacabase) sliding-window approach replaced
  with **zstd dictionary compression**. Base chunk is used as a raw zstd dictionary at level 19
  to compress target chunks. Wire format v2: `[0x5A, 0x44]` magic + varint sizes + zstd bytes.
  Results: +1.3-2.1pp better savings on AI files, 1.4-2.4× faster throughput, 73% less code.
  (`crates/mediagit-versioning/src/delta.rs`)

### Added
- `/health` route alias added alongside `/healthz` in both `create_router` and
  `create_router_with_rate_limit`. Kubernetes liveness probes, load balancers, and uptime
  monitors that probe `/health` (without the `z`) now get a 200 response.
  (`crates/mediagit-server/src/lib.rs`)
- `bisect replay` now executes scripted bisect sessions: parses the log file format
  (`YYYY-MM-DD HH:MM:SS: command: args`), strips the timestamp prefix, and dispatches
  `good`/`bad`/`skip`/`start` entries to the existing async bisect handlers. Previously
  the command printed log lines without acting on them.
  (`crates/mediagit-cli/src/commands/bisect.rs`)
- `log <REVISION>` now resolves branch names, tags, and abbreviated OIDs via `resolve_revision`,
  so `mediagit log main` or `mediagit log feat/my-branch` shows that branch's history.
  (`crates/mediagit-cli/src/commands/log.rs`)
- Standalone test suite passes 173/173 tests (release build, Windows/WSL2). Covers all
  active CLI commands, MinIO S3 backend, and push/pull/clone over local HTTP server.
- HTTP/2 adaptive window tuning (`http2_adaptive_window`, 2 MB stream window, 8 MB connection
  window) in the protocol client for 2-4× throughput improvement on WAN connections.
  (`crates/mediagit-protocol/src/client.rs`)
- Server TLS config now advertises HTTP/2 via ALPN (`h2`, `http/1.1`), enabling HTTP/2
  negotiation over TLS. Plaintext HTTP/1.1 connections (local dev, CI) are unaffected.
  (`crates/mediagit-server/src/main.rs`)
- Raw file serving endpoints on the HTTP server: `GET /{repo}/files/{*path}` streams a file
  at a given path from any commit ref, and `GET /{repo}/tree[/{*path}]` lists tree entries
  as JSON. (`crates/mediagit-server/src/handlers.rs`, `crates/mediagit-server/src/lib.rs`)
- Abbreviated OID resolution: `show`, `revert`, `verify`, and all other revision-accepting
  commands now accept shortened commit hashes (≥4 hex chars), matching `git log --oneline`
  output. Prefix-scans the object store; errors on ambiguous matches.
  (`crates/mediagit-versioning/src/odb.rs`, `crates/mediagit-versioning/src/revision.rs`)
- `stash push` subcommand as a git-compatible alias for `stash save`. Accepts `-m/--message`
  flag and positional paths, identical to `stash save`. (`crates/mediagit-cli/src/commands/stash.rs`)
- `verify [COMMIT]` optional positional argument: pass a commit OID, abbreviated hash,
  branch name, or `HEAD` to verify a specific commit and its reachable objects rather than
  the full repository. (`crates/mediagit-cli/src/commands/verify.rs`)

### Fixed
- `show <short-hash>` now resolves abbreviated OIDs instead of failing with "OID hex string
  must be 64 characters". (shared fix: abbreviated OID resolution in `revision.rs`)
- `revert <short-hash>` now resolves abbreviated OIDs instead of failing with the same error.
- `verify HEAD` and `verify <short-hash>` no longer fail with "unexpected argument". The
  `verify` command now accepts an optional `[COMMIT]` positional argument.
- `stash push -m "msg"` now works — previously rejected as an unrecognised subcommand.
- `verify` `resolve_commit` now uses `refdb.resolve()` (which follows symbolic refs like HEAD)
  instead of `refdb.read()`, so `verify HEAD` correctly resolves to the HEAD commit.

### Removed
- Removed `filter`, `install`, `track`, and `untrack` commands — git migration tooling is a
  future milestone. The `mediagit-git` crate remains in the workspace and compiles
  independently for when the migration milestone arrives.
- Removed `mediagit-git` dependency from the CLI binary.

## [0.2.3-beta.1] - 2026-03-13

### Fixed
- `add` command: ETA showed wildly incorrect values (e.g. "eta 2d") when most files were
  unchanged. Skipped (stat-cache / HEAD-match) files now advance the byte progress counter
  so `indicatif`'s ETA calculation is based on total work, not just newly staged bytes.
  (`crates/mediagit-cli/src/commands/add.rs`)
- `add` command: Speed dropped to "0 B/s" and ETA reached astronomical values (e.g.
  "eta 11710991569y") while staging large files (≥100 MB). Added a per-chunk `on_progress`
  callback to `ObjectDatabase::write_chunked_from_file` that fires after every chunk
  (deduped, delta, or full), giving continuous byte-level progress updates during multi-GB
  file ingestion. (`crates/mediagit-versioning/src/odb.rs`,
  `crates/mediagit-cli/src/commands/add.rs`)

### Changed
- `ObjectDatabase::write_chunked_from_file` now accepts an optional
  `on_progress: Option<Arc<dyn Fn(u64) + Send + Sync>>` callback for incremental byte
  reporting. Pass `None` to retain previous behaviour.


### Security
- Upgraded `quinn-proto` from 0.11.13 → 0.11.14 (RUSTSEC-2026-0037, CVSS 8.7 — DoS in
  Quinn QUIC endpoints). Transitive dependency via `reqwest → quinn → quinn-proto`.
  Only `Cargo.lock` updated; no `Cargo.toml` changes required.

### Code Quality
- `crates/mediagit-cli/src/commands/log.rs`: Changed `walk_tree` parameter from
  `&'a PathBuf` to `&'a Path` (clippy `ptr_arg` warning).
- `crates/mediagit-cli/src/commands/show.rs`: Same `&PathBuf` → `&Path` fix.
- `crates/mediagit-security/src/auth/jwt.rs`: Marked `JwtAuth::new` doctest as `no_run`
  to prevent Avast false-positive (`rust_out.exe` blocked on Windows) from failing CI.
- `crates/mediagit-versioning/src/odb.rs`: Updated `write_chunked_from_file` doctest to
  pass the new `None` argument.

## [0.2.1-beta.2]

### Fixed
- PowerShell install warning: added `-UseBasicParsing` to `iwr` in `install.ps1` usage comment,
  `install.sh` (Windows fallback message), `RELEASING.md`, and `.github/workflows/release.yml`
  release notes body — prevents IE-engine security prompt on Windows PowerShell
- Install scripts (`install.ps1`, `install.sh`) now fall back to the `/releases` list API when
  `/releases/latest` returns 404 — this occurs when only pre-release versions exist (e.g. before
  the first stable release); scripts pick the most recent release including pre-releases

### Changed
- `README.md`: Added complete 32-command CLI reference section, grouped by workflow with flag docs
- `README.md`: Replaced compression efficiency table with accurate per-type data (conservative
  numbers — ~30% average across mixed media projects; pre-compressed formats explicitly shown
  as Store / 0% additional reduction)
- `README.md`: Added scenario-based deduplication table (replaces single "66% identical files" row)
- `README.md`: Updated roadmap to match actual CHANGELOG history (v0.1.0 → v0.2.0 → v0.2.1
  → v0.3.0 planned → v1.0.0 stable); removed fictional v0.1.1 entry
- `README.md`: Fixed Statistics section — staging throughput corrected to 80–240 MB/s (release
  build); removed misleading 3-35 MB/s figure
- `README.md`: Added "Could not fetch latest version" troubleshooting entry with install workaround

## [0.2.1-beta.1] - 2026-03-06

### Changed
- Automated version extraction from Cargo.toml in release workflow dry-run mode
- Updated all documentation to reflect correct version, URLs, and archive names
- Added `scripts/bump-version.sh` for automated version bumping across the project

## [0.2.0] - 2026-03-05

### Added
- Dual-layer delta encoding (bsdiff + sliding-window)
- AES-256-GCM client-side encryption with Argon2id key derivation
- TLS 1.3 for all network operations
- JWT + API key authentication for server mode
- Video and audio track-based merging (fully implemented)
- Multi-platform distribution (Linux, macOS, Windows, Docker, crates.io)
- Automated release pipeline with cross-compilation

### Changed
- Delta max chain depth reduced from 50 to 10 for faster reads
- Chunk sizes now adaptive (1-8 MB) instead of fixed 64 MB
- Similarity thresholds tuned per file type for better delta compression
- macOS Intel CI runner updated to macos-15-intel

### Fixed
- macOS Intel (x86_64-apple-darwin) build failure due to retired macos-13 runner
- Docker push to GHCR (added packages:write permission)
- Comprehensive documentation sync with codebase (book, architecture docs, CLI reference)

## [0.1.0] - 2026-02-27

### Added
- Core MediaGit CLI implementation
- Object database with SHA-256 content addressing
- Intelligent compression (Zstd, Brotli)
- Branch management system
- 3-way merge algorithm
- Media-aware merge intelligence (PSD layer-aware)
- Git integration layer
- Multi-cloud storage backends:
  - Local filesystem
  - AWS S3
  - Azure Blob Storage
  - Google Cloud Storage
  - MinIO (S3-compatible)
  - Backblaze B2
  - DigitalOcean Spaces
- Security: AES-256-GCM encryption at rest
- Observability: Structured logging with Tracing
- Metrics: Prometheus metrics endpoint
- Operations: Garbage collection, FSCK, storage migration
- Comprehensive test suite (960 tests, 80%+ coverage)
- Documentation and user guide
- Multi-platform binaries (Linux, macOS, Windows on x86_64 and ARM64)


### Security
- AGPL-3.0 license enforcement
- Dependency security audits in CI
- Encryption at rest with Argon2 key derivation

[Unreleased]: https://github.com/winnyboy5/mediagit-core/compare/v0.8.0-rc.1...HEAD
[v0.8.0-rc.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.7.0-rc.1...v0.8.0-rc.1
[v0.7.0-rc.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.6.0-rc.1...v0.7.0-rc.1
[v0.6.0-rc.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.5.0-rc.1...v0.6.0-rc.1
[v0.5.0-rc.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.4.0-rc.1...v0.5.0-rc.1
[v0.4.0-rc.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.3.0-rc.5...v0.4.0-rc.1
[v0.3.0-rc.5]: https://github.com/winnyboy5/mediagit-core/compare/v0.3.0-rc.4...v0.3.0-rc.5
[v0.3.0-rc.4]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.8-beta.1...v0.3.0-rc.4
[v0.2.8-beta.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.7-beta.1...v0.2.8-beta.1
[v0.2.6-beta.3]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.6-beta.2...v0.2.6-beta.3
[v0.2.6-beta.2]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.6-beta.1...v0.2.6-beta.2
[v0.2.6-beta.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.5-beta.1...v0.2.6-beta.1
[v0.2.5-beta.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.4-beta.1...v0.2.5-beta.1
[v0.2.4-beta.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.3-beta.1...v0.2.4-beta.1
[v0.2.3-beta.1]:https://github.com/winnyboy5/mediagit-core/compare/v0.2.1-beta.2...v0.2.3-beta.1
[v0.2.1-beta.2]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.1-beta.1...v0.2.1-beta.2
[0.2.1-beta.1]: https://github.com/winnyboy5/mediagit-core/compare/v0.2.0...v0.2.1-beta.1
[0.2.0]: https://github.com/winnyboy5/mediagit-core/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/winnyboy5/mediagit-core/releases/tag/v0.1.0
