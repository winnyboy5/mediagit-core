# Takewhale CLI Reference

Object IDs (OIDs) throughout Takewhale — commits, blobs, chunks — are **BLAKE3** hashes displayed as 64 lowercase hex characters.

This is an index. **[book/src/cli/](book/src/cli/README.md) is the canonical source** for
per-command flags, examples, exit codes, and environment variables — see the linked page for
each command's full detail. For architecture (transfer protocol, cloud packs, storage backends),
see [book/src/architecture/](book/src/architecture/README.md).

## Core Commands

| Command | Description | Reference |
|---------|-------------|-----------|
| `init` | Initialize a new repository | [book/src/cli/init.md](book/src/cli/init.md) |
| `add` | Stage file contents for commit with smart compression, chunking, and delta encoding | [book/src/cli/add.md](book/src/cli/add.md) |
| `commit` | Record staged changes as a commit | [book/src/cli/commit.md](book/src/cli/commit.md) |
| `status` | Show working tree status | [book/src/cli/status.md](book/src/cli/status.md) |
| `ls-files` | List every working-folder file with its status | [book/src/cli/ls-files.md](book/src/cli/ls-files.md) |
| `log` | Show commit history | [book/src/cli/log.md](book/src/cli/log.md) |
| `diff` | Show changes between commits, the index, and the working tree | [book/src/cli/diff.md](book/src/cli/diff.md) |
| `show` | Show object details | [book/src/cli/show.md](book/src/cli/show.md) |
| `restore` | Put chosen files back to a saved version, after confirmation (`--yes` in scripts) | [book/src/cli/restore.md](book/src/cli/restore.md) |

## Branch Management

| Command | Description | Reference |
|---------|-------------|-----------|
| `branch` | Create, list, switch, protect, and delete branches. `switch` downloads a branch that is only on the server (with progress); `branch_not_found` if neither side has it | [book/src/cli/branch.md](book/src/cli/branch.md) |
| `merge` | Join development histories | [book/src/cli/merge.md](book/src/cli/merge.md) |
| `rebase` | Rebase commits onto another branch | [book/src/cli/rebase.md](book/src/cli/rebase.md) |
| `cherry-pick` | Apply changes from specific commits | [book/src/cli/cherry-pick.md](book/src/cli/cherry-pick.md) |
| `bisect` | Find a bug-introducing commit by binary search | [book/src/cli/bisect.md](book/src/cli/bisect.md) |
| `stash` | Temporarily save uncommitted changes | [book/src/cli/stash.md](book/src/cli/stash.md) |
| `reset` | Reset current HEAD to a specified state | [book/src/cli/reset.md](book/src/cli/reset.md) |
| `revert` | Create new commits that undo changes from existing commits | [book/src/cli/revert.md](book/src/cli/revert.md) |
| `reflog` | Show reference logs — when branch tips and other refs were updated | [book/src/cli/reflog.md](book/src/cli/reflog.md) |
| `tag` | Create and manage tags, including signed annotated tags | [book/src/cli/tag.md](book/src/cli/tag.md) |
| `lock` | Manage server-enforced file locks | [book/src/cli/lock.md](book/src/cli/lock.md) |

## Remote Operations

| Command | Description | Reference |
|---------|-------------|-----------|
| `clone` | Clone a remote repository | [book/src/cli/clone.md](book/src/cli/clone.md) |
| `remote` | Manage remote repositories | [book/src/cli/remote.md](book/src/cli/remote.md) |
| `fetch` | Fetch remote changes without merging. A plain `fetch` also lists branches made on the server since the last fetch (`+ New branch on server: <name>`) as tracking refs; they are not downloaded until used | [book/src/cli/fetch.md](book/src/cli/fetch.md) |
| `push` | Push local commits to a remote. A new branch without an upstream fails with `no_upstream`; use `takewhale push -u <remote> <branch>` | [book/src/cli/push.md](book/src/cli/push.md) |
| `pull` | Fetch and integrate remote changes | [book/src/cli/pull.md](book/src/cli/pull.md) |
| `download` | Download a single file from a remote repository by path | [book/src/cli/download.md](book/src/cli/download.md) |
| `auth` | Manage authentication with a Takewhale server | [book/src/cli/auth.md](book/src/cli/auth.md) |

## Media & Sparse Checkout

| Command | Description | Reference |
|---------|-------------|-----------|
| `media` | Inspect media file metadata (image/video/audio/PSD/3D) | [book/src/cli/media.md](book/src/cli/media.md) |
| `sparse-checkout` | Materialize only part of the working tree | [book/src/cli/sparse-checkout.md](book/src/cli/sparse-checkout.md) |

## Maintenance

| Command | Description | Reference |
|---------|-------------|-----------|
| `gc` | Garbage collection and optimization. `--repack` also stores older versions as differences from the next newer one; `--machine` adds `packed_objects`, `stored_as_differences`, `pack_bytes`, `pack_bytes_saved`, `loose_objects_removed`, and for large files `large_stored_as_differences`, `large_bytes_freed`, `large_kept_remote`, `large_kept_depth`, `large_kept_gain`, `chunk_sweep_skipped` | [book/src/cli/gc.md](book/src/cli/gc.md) |
| `fsck` | Check repository integrity | [book/src/cli/fsck.md](book/src/cli/fsck.md) |
| `verify` | Quick integrity verification (BLAKE3 checksums, ref validity) | [book/src/cli/verify.md](book/src/cli/verify.md) |
| `stats` | Show repository statistics | [book/src/cli/stats.md](book/src/cli/stats.md) |
| `config` | Get and set repository configuration | [book/src/cli/config.md](book/src/cli/config.md) |
| `key` | Manage this repository's at-rest encryption key | [book/src/cli/key.md](book/src/cli/key.md) |

## Machine-readable output (`--machine`)

The global `--machine` flag is for programs (the desktop app, scripts): it turns
off colour and human output and replaces them with one JSON envelope on stdout
and NDJSON progress on stderr.

```
takewhale -C <repo> --machine status
```

**Envelope** (one line, contract version `v` = 1; bumped only on incompatible change):

```json
{"v":1,"ok":true,"data":{ }}
{"v":1,"ok":false,"error":{"code":"error","message":"..."}}
{"v":1,"ok":false,"error":{"code":"not_signed_in","message":"...","details":"..."}}
```

`details` appears only when `message` is a rewritten plain sentence; it holds the raw
error chain with URL credentials and query strings removed.

A success envelope has `"gc_due":true` when an auto-gc scan came due during the
command. The scan is not run; the caller runs `takewhale gc --auto` afterwards (the
desktop app does this in the background). The field is absent otherwise. Without
`--machine`, the scan runs inside the command as before.

**Error codes and exit codes**

| `error.code` | Meaning | Exit |
|--------------|---------|------|
| `json_unsupported` | Only `completions`, which prints shell code and has no machine output | 2 |
| `keychain_unavailable` | `remote add --token` or `--token-stdin` was refused because no OS keychain can be used (none present, or `TAKEWHALE_NO_KEYRING` is set) | 1 |
| `needs_input` | A prompt (passphrase, confirmation) was reached; collect the input and re-run with it supplied | 1 |
| `invalid_args` | Flags combined wrongly, or a secret passed in argv under `--machine` (for example `show --output` without `<rev>:<path>`, `show --tree` with `<rev>:<path>`, `remote add --token`, `config set` of a secret with a value) | 1 |
| `author_missing` | `commit`, `merge`, annotated `tag`, `revert` or `pull`'s merge commit has no author name and email (flag, `TAKEWHALE_AUTHOR_*` env vars, repository config and user config `~/.takewhaleconfig` are all unset); also `lock create` and `unlock` (not `unlock --force`). Fix: `takewhale config set --global author.name ...` and `author.email ...` | 1 |
| `would_overwrite` | A checkout, merge, pull, rebase, cherry-pick, revert or bisect step would overwrite or delete uncommitted work (a different file at the same path as one you added); nothing is written; `message` lists the paths. `reset --hard` discards instead | 1 |
| `staged_changes` | A non-fast-forward merge, pull merge, rebase, cherry-pick or revert was asked to start while the index differs from HEAD; nothing is written; `message` lists the staged paths; commit them or run `takewhale reset <path>` | 1 |
| `would_conflict` | `cherry-pick --onto <branch>` would conflict on that branch; nothing is written; `message` lists the paths. Switch to the branch and cherry-pick there to resolve | 1 |
| `would_delete` | `restore` named files that are not in the source version, without `--delete-new`; nothing is changed; `message` lists them | 1 |
| `empty_commit` | `cherry-pick` (including `--continue`) or `revert` would create a commit whose tree equals HEAD's; nothing is committed (`revert --no-commit` skips the check) | 1 |
| `server_unreachable` | Nothing answered at the server address (refused, unknown host, no route) | 1 |
| `server_timeout` | The server did not answer in time | 1 |
| `not_signed_in` | The server answered 401: no sign-in, or it expired | 1 |
| `no_access` | The server answered 403: this account may not do that | 1 |
| `remote_not_found` | The server answered 404 for the repository or path | 1 |
| `conflict` | The server answered 409; `message` is the server's reason when it gave one | 1 |
| `request_rejected` | The server answered 400 or 422; `message` is the server's reason when it gave one | 1 |
| `server_error` | The server answered 5xx | 1 |
| `request_failed` | Any other HTTP status | 1 |
| `permission_denied` | The operating system refused access to a file or folder | 1 |
| `file_in_use` | Another program holds the file (Windows sharing or lock violation, Unix busy) | 1 |
| `already_exists` | A file or folder with that name exists | 1 |
| `disk_full` | No space left on the disk | 1 |
| `no_upstream` | `push` of a new branch (not `main` or `master`) that has no upstream; `message` ends with `takewhale push -u <remote> <branch>` | 1 |
| `remote_missing` | `push`, `pull` or `fetch` named a remote that is not in the configuration | 1 |
| `gc_running` | another `gc` holds `.takewhale/gc.lock` for more than 10 s (`gc --auto` skips instead) | 1 |
| `branch_not_found` | `branch switch` found the branch neither in the repository nor on the server | 1 |
| `internal` | The program panicked (a bug); always exit 2 | 2 |
| `error` | Any other failure; `message` is the full error chain | 1 |

Success exits 0. A panic exits 2; under `--machine` it prints an `internal` error envelope first.

**Progress** (stderr, one line per bar roughly every 200 ms, final line has `done:true`):

```json
{"type":"progress","id":3,"msg":"Pushing","pos":10,"len":100,"unit":"bytes","done":false}
```

`id` is stable for one run, `len` is `null` while the total is unknown, and
`unit` is `bytes` or `items`. Other stderr text is ordinary log output; ignore
lines that are not `type:"progress"`.

**Supported commands:** every subcommand except `completions` (the history of how this list grew follows; `ls-files` is the newest addition). Originally `status`, `version`, `log`, `show`, `branch`, `tag`,
`add`, `commit`, `init`, `media`, `remote`, `lock`, `fetch`, `pull`, `push`,
`clone`, `merge`, `diff`, `stash`, `reset`, `revert`, `download`. A `merge` or
`revert` that stops on conflicts prints an `ok:true` envelope with
`status:"conflict"` and a `conflicts` list, and exits 1. `show <rev> --tree` lists a commit's files; `show <rev>:<path> --output <file>`
writes a blob to a file. `completions` prints a `json_unsupported`
envelope and exits 2 without running.

W4 completes the set: every subcommand now has machine output (`auth register|passwd|key|admin`,
`branch protect|show`, `commit --dry-run`, `reflog show --all|delete|expire`, `remote rename|show|set-url`,
`tag show|verify`, `verify <commit>|--start|--end`, `bisect replay`). Destructive ones (`reflog delete|expire`,
`auth key revoke`, `auth admin disable-user|revoke-grant`, `remote repos delete`, `fsck --purge-quarantine`) need `--yes` in machine mode, else `needs_input`.

W3 adds `auth` (`login|status|whoami|logout`; `whoami`/`status` carry the
account `identity` to compare with lock owners), `key`, `stats`, `gc`, `fsck`,
`verify` (whole repository only), `config`, `sparse-checkout`, `rebase`,
`cherry-pick`, `bisect` (not `replay`) and `reflog` (one ref's entries). `rebase`,
`cherry-pick` and `revert` conflicts use the same `status:"conflict"` shape as
`merge`; `fsck --repair` adds `restored`, `quarantined`, `refs_removed`,
`unrestorable_files` and `repair_errors`, and every `fsck` adds `quarantine_count` and
`quarantine_bytes`; `fsck --purge-quarantine` needs `--yes` and returns
`deleted_count`, `deleted_bytes` and `unrestorable_files`;
`fsck`/`verify`/`gc` that find errors print their report with
`healthy:false` / non-empty `errors` and exit 1. `config get` of an unset key
returns `value:null`. `commit` with no message after `merge --squash` uses `MERGE_MSG` (no editor unless `-e`), and `MERGE_MSG` is removed after any commit when no merge is in progress. `reset` refuses `HEAD^^`, `HEAD^2` and a bare `HEAD~`. `remote remove` keeps the shared sign-in; `auth logout` removes it. `rebase --continue` commits a resolution equal to the new base, unlike `cherry-pick`/`revert`. The app shows sizes in decimal units (GB, MB); the CLI shows GiB and MiB. `rebase` drops a replayed commit that adds nothing unless
`--keep-empty` is given. `key init` returns the one-time `recovery_code` in its
envelope: show it once, it is not stored.

**Secrets (`--secret-stdin`).** Passphrases, passwords and recovery codes are
never accepted in argv or the environment under `--machine`. With
`--machine --secret-stdin` (the flag requires `--machine`) every secret prompt
(`key init|recover`, the encryption passphrase any object-touching command asks
for, `auth login` password) reads exactly one line from stdin, in the order the
prompts occur, into a zeroizing buffer; no confirmation re-type is asked. Without
the flag the prompt fails `needs_input` and stdin is left unread. Empty stdin is
`invalid_args`. `--secret-stdin` on `key init`/`rotate-master`/`clone` selects a
passphrase master even where an OS keychain exists (a key file named by
`TAKEWHALE_ENCRYPTION_KEYFILE` still wins and leaves stdin unread); the envelope's
`source` reports which master was used. A passphrase repository is unwrapped once
per process, so `push`/`fetch`/`pull` read exactly one line. `key recover <CODE>` and `auth login --token/--api-key` are
`invalid_args` in machine mode, because they put the secret in argv.

Later additions: `ls-files` returns `{files:[{path, status, staged, size}]}`;
`config schema` describes every settable key (type, default, docs, secret flag,
limits); `config set` of a secret key reads the value from stdin with
`--secret-stdin` and never prints it back; `remote add --token-stdin` reads a
bearer token from stdin (needs `--machine --secret-stdin`) and `--token` is
`invalid_args` in machine mode; `remote repos list|create|delete` administer
repositories hosted on a server; `add` streams a bytes bar and a files bar.
`add` warns by name and exits 1 for a file it cannot store under a
repo-relative path (a name ending in `.` or a space on Windows, a symlink that
leaves the repository), after staging the rest; `add --all` also repairs an
existing absolute or `..` entry, and `commit`, `merge`, `rebase`, `cherry-pick`,
`revert` and `stash` refuse such a version up front and name the way out
(`add` lists what it repaired in `--machine` data as `repaired_unsafe_paths`);
`fsck` reports an absolute or `..` path inside a stored version as an error.
The hidden `__cli-tree` command prints the clap command tree as JSON; the
desktop test suite checks it against `ui/parity.toml`, so a new flag cannot
miss the GUI silently.

`tag` supports `create`, `list`, `delete`, `show` and `verify`. `remote ls-tree <remote> [path] [--ref <ref>]` lists one remote directory
(`{remote, ref, path, entries:[{name, path, kind: file|dir, size|null, oid}]}`);
human output is `<type>\t<size>\t<path>` per entry. See `book/src/cli/remote.md`.

`remote ping <url>` checks one server (GET `<origin>/healthz`, 3 s, 4 KiB of body at most; http(s) only). Any HTTP answer, 401 and 403 included, is reachable.
`--machine` data: `{reachable, status?, version?, reason?}` with `reason` one of `refused|timeout|dns|tls|other`. Exit 0 either way; a folder path or other scheme is `invalid_args`.

Report types are generated for TypeScript into `ui/src/api/generated/` by
`cargo test -p takewhale-cli`.

## See Also

- [Architecture](ARCHITECTURE.md)
- [Supported Formats](SUPPORTED_FORMATS.md)
- [Development Guide](DEVELOPMENT_GUIDE.md)
- [Cloud Architecture](CLOUD_ARCHITECTURE.md)
- [Future TODOs](FUTURE_TODOS.md)
