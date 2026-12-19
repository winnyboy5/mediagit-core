# takewhale tag

Create and manage tags.

## Synopsis

```bash
takewhale tag create <NAME> [<COMMIT>] [-m <MESSAGE>]
takewhale tag list
takewhale tag delete <NAME>
takewhale tag show <NAME>
```

## Description

Tags mark specific commits with meaningful names (e.g., release versions,
approved milestone snapshots). Takewhale stores tags as refs under
`.takewhale/refs/tags/`.

There are two kinds of tag:

- **Lightweight** (`tag create <NAME>`) — the ref points directly at a commit.
- **Annotated** (`tag create -a -m <MSG>` or any of `-m`/`--tagger`/`--email`)
  — the ref points at a real `Tag` object in the object database: a target
  OID, tagger, message, and (optionally) a signature. This replaces the old
  `{tag_ref}.meta` sidecar file — annotated tags are now first-class objects
  that push/clone/fsck/gc all understand, not a ref plus a side file.

## Signing (`TAKEWHALE_SIGN`)

Annotated tags can be signed with your **existing OpenSSH ed25519 key**
(`~/.ssh/id_ed25519` — override with `TAKEWHALE_SIGN_KEY`). This is opt-in
(off by default) and reuses the SSH key you already manage for familiar
key-handling UX — but the signature itself is **Takewhale-native**: an
OpenSSH-armored `SshSig` blob stored inside the Tag object. It is not git's
tag-signing format, and git interoperability is not a design goal —
Takewhale is a standalone VCS.

```bash
TAKEWHALE_SIGN=1 takewhale tag create v1.0 -m "Q3 release"
takewhale tag verify v1.0
```

`tag verify` reports one of: `valid signature, signed by <fingerprint>`,
`INVALID signature — contents do not match signature` (exits non-zero), or
`unsigned`. Verification checks the signature against the signer's public
key **embedded in the signature itself**, so it works on any clone with no
local key configured. This is a trust-on-first-use model: "valid" proves
the tag contents are exactly what the reported key signed — whether you
trust the person holding that key is your call (Takewhale keeps no trust
store; compare the fingerprint out of band). Passphrase-protected keys are
detected and rejected with a clear error message; passphrase prompting is
not implemented yet — use an unencrypted key or point `TAKEWHALE_SIGN_KEY`
at one. Takewhale does not warn about lax key-file permissions the way ssh
does — protect your key with filesystem permissions.

## Subcommands

### `create`

Create a new tag pointing to a commit.

```bash
takewhale tag create <NAME> [<COMMIT>] [-m <MESSAGE>]
```

Arguments:
- `NAME` — Tag name (e.g., `v1.0`, `release/2025-q1`)
- `COMMIT` — Commit to tag (default: `HEAD`)

Options:
- `-a`, `--annotated` — Create an annotated tag
- `-m`, `--message <MESSAGE>` — Create an annotated tag with this message
- `--tagger <NAME>` — Tagger name (annotated tags only)
- `--email <EMAIL>` — Tagger email (annotated tags only)
- `-f`, `--force` — Overwrite an existing tag of the same name

### `list`

List all tags.

```bash
takewhale tag list
```

Options:
- `-n`, `--info` — Show commit info for each tag (git-style `-n`)
- `--sort <KEY>` — Sort tags (default `refname`)
- `--reverse` — Reverse the sort order
- `-v`, `--verbose` — Show tag messages and commit info

### `delete`

Delete a tag.

```bash
takewhale tag delete <NAME>
```

Options:
- `-f`, `--force` — Delete without confirmation

### `show`

Show tag details.

```bash
takewhale tag show <NAME>
```

Options:
- `--full` — Show full commit details

### `verify`

Verify a tag reference, and — for annotated tags — its signature against
the signer key embedded in the signature (no local key needed; see the
trust-model note above). An INVALID signature exits non-zero.

```bash
takewhale tag verify <NAME>
```

## Examples

### Create a lightweight tag at HEAD

```bash
$ takewhale tag create v1.0
Created lightweight tag 'v1.0' at <64-hex oid>
```

### Create an annotated tag with a message

```bash
$ takewhale tag create v2.0 -m "Q2 2025 approved asset set"
Created annotated tag 'v2.0' at <64-hex oid>
```

### Tag a specific commit

```bash
$ takewhale tag create approved-2025-06 def5678
```

### List all tags

```bash
$ takewhale tag list
v1.0
v1.1
v2.0
approved-2025-06
```

### Show tag details

```bash
$ takewhale tag show v2.0
Tag:     v2.0
Commit:  def5678...
Type:    annotated

Message:
Q2 2025 approved asset set

Tagger:  Alice Smith <alice@example.com>
Date:    2025-06-09 14:30:00 UTC
Signature: none (unsigned)
```

### Verify a signed tag

```bash
$ takewhale tag verify v2.0
Tag 'v2.0': valid signature, signed by SHA256:mVXBazcXfPRnLnDLNXkycrLLLQtu6efGZzMg9C6JAZI (contents intact; key ownership not verified)
```

### Delete a tag

```bash
$ takewhale tag delete v1.0
Deleted tag 'v1.0'
```

## Tag Naming Conventions

Recommended patterns:
- Version releases: `v1.0`, `v1.2.3`
- Quarterly approvals: `approved/2025-q2`
- Milestones: `milestone/alpha`, `milestone/beta`

Tag names may not contain spaces. Use `/` for namespacing.

## Exit Status

- **0**: Success
- **1**: Tag already exists (create) or tag not found (delete/show)


## Common options

Accepted by this command in addition to the options above.

| Flag | Description |
|---|---|
| `--color <WHEN>` | Colored output: `always`, `auto`, or `never` (default `auto`) |
| `-C`, `--repository <PATH>` | Run as if invoked in `PATH` |
| `-q`, `--quiet` | Suppress output |
| `-h`, `--help` | Print help |
| `-V`, `--version` | Print version |
## See Also

- [takewhale log](./log.md) - View commit history with tag decorations
- [takewhale show](./show.md) - Show tag or commit details
- [takewhale branch](./branch.md) - Manage branches
