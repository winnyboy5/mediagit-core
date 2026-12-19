# takewhale reflog

Show the history of HEAD and branch movements.

## Synopsis

```bash
takewhale reflog [OPTIONS] [REF]
takewhale reflog show [REF] [-n <COUNT>] [--all]
takewhale reflog expire [REF] [--keep <N>] [--yes]
takewhale reflog delete <REFERENCE> [--yes]
```

## Description

The reflog records every time HEAD or a branch pointer moves — including commits,
merges, rebases, resets, checkouts, and cherry-picks. It is the safety net for
recovering from accidental resets and history rewrites.

Reflog entries are local to your repository and not shared when pushing.

## Arguments

#### `[REF]`
Reference to show the reflog for (default: `HEAD`). Examples: `main`,
`feature/vfx`, `HEAD`.

## Options

#### `-n <COUNT>`, `--count <COUNT>`
Limit output to the most recent N entries.

#### `-q`, `--quiet`
Show only OIDs without messages.

## Subcommands

### `show`

The default action. `--all` shows every ref.

### `expire`

Trim a ref's reflog to its newest `--keep` entries (default 90). With no REF it
trims every ref. It asks first; `--yes` is required under `--machine`.

### `delete`

Remove all reflog entries for REFERENCE (required). It asks first; `--yes` is
required under `--machine`.

## Examples

### View HEAD reflog

```bash
$ takewhale reflog
HEAD@{0}  abc1234  reset:      moving to HEAD~1
HEAD@{1}  def5678  commit:     Add hero texture v3
HEAD@{2}  ghi9012  cherry-pick: Pick lighting fix
HEAD@{3}  jkl3456  merge:      Merge branch 'feature/audio'
HEAD@{4}  mno7890  checkout:   switching from main to feature/audio
```

### Limit to recent entries

```bash
$ takewhale reflog --count 5
```

### View reflog for a branch

```bash
$ takewhale reflog main
main@{0}  abc1234  reset:  moving to HEAD~1
main@{1}  def5678  commit: Add hero texture v3
```

### Recover from accidental reset

```bash
# Accidentally reset too far back
$ takewhale reset --hard HEAD~5

# Find the lost commit in the reflog
$ takewhale reflog --count 10
HEAD@{0}  oldoid   reset: moving to HEAD~5
HEAD@{1}  abc1234  commit: Add final render pass (THIS IS WHAT WE WANT)

# Restore
$ takewhale reset --hard HEAD@{1}
HEAD is now at abc1234 Add final render pass
```

### Recover after accidental branch deletion

```bash
# View reflog to find the last commit on the deleted branch
$ takewhale reflog
...
HEAD@{3}  abc1234  checkout: moving from feature/vfx to main

# Recreate the branch at that commit
$ takewhale branch create feature/vfx abc1234
```

## When Reflog Entries Are Created

- `commit` — New commit created
- `reset` — Branch pointer moved with `reset`
- `checkout` — Switched branch with `branch switch`
- `merge` — Branches merged
- `rebase` — Commits rebased
- `cherry-pick` — Commits applied via cherry-pick
- `revert` — Revert commit created

## Exit Status

- **0**: Success
- **1**: Ref not found or reflog is empty


## Subcommand options

`show`:
- `-n`, `--count <COUNT>` — Number of entries to show
- `--all` — Show reflogs for all refs, not just the current one

`expire`:
- `--keep <KEEP>` — Number of entries to keep (default `90`)

## Common options

Accepted by this command in addition to the options above.

| Flag | Description |
|---|---|
| `--color <WHEN>` | Colored output: `always`, `auto`, or `never` (default `auto`) |
| `-C`, `--repository <PATH>` | Run as if invoked in `PATH` |
| `-v`, `--verbose` | Enable verbose output |
| `-h`, `--help` | Print help |
| `-V`, `--version` | Print version |
## See Also

- [takewhale reset](./reset.md) - Reset branch (use reflog to recover)
- [takewhale log](./log.md) - Show commit history
- [takewhale branch](./branch.md) - Manage branches
