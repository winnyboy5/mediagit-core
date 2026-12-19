# takewhale revert

Revert a commit by creating a new inverse commit.

## Synopsis

```bash
takewhale revert [OPTIONS] <COMMITS>...
takewhale revert --continue
takewhale revert --abort
takewhale revert --skip
```

## Description

Creates new commits that undo the changes introduced by the specified commits.
Unlike `takewhale reset`, `revert` **preserves history** — the original commits
remain, and new "revert" commits are added. Safe to use on pushed commits.
The working directory is automatically updated to reflect the reverted state.

Multiple commits are reverted in reverse order (newest first).

## Arguments

#### `<COMMITS>`
One or more commits to revert. Accepts full or short OIDs and branch-relative
refs (e.g., `HEAD~2`).

## Options

#### `-n`, `--no-commit`
Apply the inverse changes to the working tree without creating commits.
Allows inspection and editing before committing. Takes one version at a time:
with several versions the command refuses and changes nothing. Undo them one
at a time, or leave out `-n` to save each one.

#### `-m <MESSAGE>`, `--message <MESSAGE>`
Override the auto-generated revert commit message.

#### `--continue`
Continue reverting after manually resolving conflicts. Not listed in the `Options:` section of
`revert --help` (it's omitted from that listing), but it is fully functional and shown in
`revert --help`'s own `EXAMPLES:` section.

#### `--abort`
Abort a multi-commit revert in progress and restore pre-revert state.

#### `--skip`
Skip the current commit during a multi-commit revert sequence.

If the rest is refused after `--continue` or `--skip` (for example a file you
edited would be overwritten), the versions not yet undone stay listed. Fix
the cause, then run `--continue` again, or `--skip` to drop the next one.

After a conflict, finish with `--continue`; a plain `commit` refuses while the revert is stopped.

`revert` refuses to start while any change is staged. Commit it, or unstage it with `takewhale reset <path>`.

#### `-q`, `--quiet`
Suppress output.

#### `-v`, `--verbose`
Enable verbose output.

#### `--color <WHEN>`
Colored output: `always`, `auto`, or `never`. Default: `auto`. Global option, shared by every
`takewhale` subcommand.

#### `-C`, `--repository <PATH>`
Run as if `revert` was started in `<PATH>` instead of the current directory. Global option, shared
by every `takewhale` subcommand.

#### `-h`, `--help`
Print help for `revert` and exit.

#### `-V`, `--version`
Print the `takewhale` version and exit.

## Examples

### Revert the most recent commit

```bash
$ takewhale revert HEAD
[main abc1234] Revert "Add experimental render pass"
1 file changed, 145 MB removed
```

### Revert a specific commit

```bash
$ takewhale revert def5678
[main ghi9012] Revert "Update hero texture"
```

### Revert multiple commits (listed explicitly)

```bash
$ takewhale revert HEAD HEAD~1 HEAD~2
Reverting: Update audio mix (3/3)
Reverting: Add V2 render assets (2/3)
Reverting: Adjust lighting rig (1/3)
3 revert commits created.
```

### Revert without committing (inspect first)

```bash
$ takewhale revert --no-commit HEAD
Changes staged but not committed. Review and then:
  takewhale commit -m "Revert recent changes"
```

### Handle conflicts during revert

```bash
$ takewhale revert abc1234
CONFLICT (content): Merge conflict in scene.psd
error: could not revert abc1234 -- resolve conflicts manually

# Resolve conflicts, then:
$ takewhale add scene.psd
$ takewhale revert --continue

# Or skip this commit:
$ takewhale revert --skip

# Or abort entirely:
$ takewhale revert --abort
```

## When to Use Revert vs Reset

| Situation | Command |
|-----------|---------|
| Undo commits that haven't been pushed | [`reset`](./reset.md) |
| Undo pushed commits (preserve history) | `revert` |
| Keep the change but remove from branch | [`reset`](./reset.md) |
| Undo a specific old commit in history | `revert <hash>` |

## Exit Status

- **0**: Success
- **1**: Conflicts detected (manual resolution required), or the commit was not found
- **2**: Invalid options (usage error)

## See Also

- [takewhale reset](./reset.md) - Reset branch pointer (rewrites history)
- [takewhale cherry-pick](./cherry-pick.md) - Apply commits from another branch
- [takewhale log](./log.md) - Find commits to revert
