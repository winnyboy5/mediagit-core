# takewhale stash

Save and restore uncommitted changes.

## Synopsis

```bash
takewhale stash save [-m <MESSAGE>] [-u] [PATHS...]
takewhale stash push [-m <MESSAGE>] [-u] [PATHS...]
takewhale stash list
takewhale stash show [<STASH>]
takewhale stash apply [<STASH>]
takewhale stash pop [<STASH>]
takewhale stash drop [<STASH>]
takewhale stash clear [--force]
```

## Description

Stash allows you to save uncommitted changes to a stack and restore them later.
Useful when you need to switch branches without committing work-in-progress.

Stash entries are stored in `.takewhale/stash/` as numbered entries.

## Subcommands

### `save` / `push`

Save current changes to the stash. `push` is the git-style form of `save`: both take `-m`, `-u` and `PATHS`; only `save` also accepts the message as a bare argument (`stash save "WIP"`).

```bash
takewhale stash save [-m <MESSAGE>] [-u] [PATHS...]
```

Options:
- `-m`, `--message <MESSAGE>` — Descriptive message for the stash entry
- `-u`, `--include-untracked` — Accepted for compatibility. New files are always stashed, with or without it
- `PATHS` — Stash only specific files/directories (optional)
- `-q`, `--quiet` — Suppress output

### `list`

Show all stash entries.

```bash
takewhale stash list
```

### `show`

Show the diff of a stash entry.

```bash
takewhale stash show [<STASH>]
```

`STASH` defaults to `stash@{0}` (most recent).

### `apply`

Apply a stash entry without removing it from the stack.

```bash
takewhale stash apply [<STASH>]
```

### `pop`

Apply and remove the most recent (or specified) stash entry.

```bash
takewhale stash pop [<STASH>]
```

### `drop`

Remove a stash entry without applying it.

```bash
takewhale stash drop [<STASH>]
```

### `clear`

Remove all stash entries. Prompts for confirmation unless `--force` is specified.

```bash
takewhale stash clear [--force]
```

Options:
- `-f`, `--force` — Skip confirmation prompt (useful in scripts/CI)

## Examples

### Save current changes

```bash
$ takewhale stash save -m "WIP: texture adjustments"
Stashed changes in stash@{0}: WIP: texture adjustments
```

### List stashes

```bash
$ takewhale stash list
stash@{0}: WIP: texture adjustments (3 files, 145 MB)
stash@{1}: Experimental lighting rig
stash@{2}: Audio sync fixes
```

### Apply and remove latest stash

```bash
$ takewhale stash pop
Applying stash@{0}: WIP: texture adjustments
3 files restored
```

### Apply an older stash

```bash
$ takewhale stash apply stash@{2}
```

### Stash including untracked files

```bash
$ takewhale stash save --include-untracked -m "Work in progress"
```

### Clear all stashes in a script

```bash
$ takewhale stash clear --force
All stash entries cleared.
```

## Exit Status

- **0**: Success
- **1**: No stash entries found or stash index out of range


## Subcommand options

`push`:
- `-m`, `--message <MESSAGE>` — Stash message
- `-u`, `--include-untracked` — Accepted for compatibility. New files are always stashed

`show`:
- `-p`, `--patch` — Not supported yet: refused with an error

`pop` and `apply`:
- `--index` — Reinstate index (staged) changes as well as the working tree
- `-f`, `--force` — Overwrite uncommitted changes that differ from the stash.
  Without it these refuse rather than destroying work that exists nowhere else;
  for `pop` in particular, which is apply-then-drop, an unguarded clobber would
  lose both the working edit and the stash entry that could have restored it.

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

- [takewhale status](./status.md) - Show working tree status
- [takewhale branch](./branch.md) - Switch branches
- [takewhale reset](./reset.md) - Reset working tree changes
