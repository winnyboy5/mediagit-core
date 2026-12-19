# takewhale cherry-pick

Apply commits from another branch onto the current branch.

## Synopsis

```bash
takewhale cherry-pick [OPTIONS] <COMMITS>...
takewhale cherry-pick --onto <BRANCH> [-x] <COMMITS>...
takewhale cherry-pick --abort
takewhale cherry-pick --skip
```

## Description

Applies the changes introduced by the specified commits to the current branch,
creating new commits. Useful for porting specific fixes or features from one
branch to another without merging the full branch.

Short commit hashes (e.g., from `takewhale log`) are supported.

## Arguments

#### `<COMMITS>`
One or more commits to apply. Applied in order (first to last). Accepts full
64-char OIDs or abbreviated short hashes.

## Options

#### `-n`, `--no-commit`
Apply changes to the working tree and stage them (deletions included) without
committing. Allows editing before the commit is created. Takes one version
at a time: with several versions the command refuses and changes nothing.
Pick them one at a time, or leave out `-n` to save each one.

#### `-x`, `--append-message`
Append the original commit hash to the commit message for traceability:
`(cherry picked from commit abc1234...)`.

#### `--onto <BRANCH>`
Copy the commits onto another branch without switching to it. Each commit is
merged onto that branch's tip in memory and the branch moves once, at the end
(with a reflog entry). Your working folder, the staging area, `HEAD` and the
current branch are not touched, so unsaved work is fine.

If a commit would conflict on that branch, nothing is changed and the command
fails with `would_conflict`, naming the paths: switch to the branch and run a
plain `cherry-pick` there to resolve the conflict file by file. It also refuses
when the branch moved while copying, and cannot be combined with `--no-commit`.
`--onto` the branch you are on is the usual cherry-pick.

```bash
# Copy a fix from main to the release branch, staying on main
$ takewhale cherry-pick --onto release/1.2 a1b2c3d
```

#### `--abort`
Abort the cherry-pick sequence and restore the pre-operation state.

#### `--skip`
Skip the current commit and continue with the rest of the sequence.

If the rest is refused after `--continue` or `--skip` (for example a file you
edited would be overwritten), the versions not yet applied stay listed. Fix
the cause, then run `--continue` again, or `--skip` to drop the next one.

After a conflict, finish with `--continue`; a plain `commit` refuses while the cherry-pick is stopped.

`cherry-pick` refuses to start while any change is staged. Commit it, or unstage it with `takewhale reset <path>`.

#### `-q`, `--quiet`
Suppress output.

#### `-v`, `--verbose`
Enable verbose output.

#### `--color <WHEN>`
Colored output: `always`, `auto`, or `never`. Default: `auto`. Global option, shared by every
`takewhale` subcommand.

#### `-C`, `--repository <PATH>`
Run as if `cherry-pick` was started in `<PATH>` instead of the current directory. Global option,
shared by every `takewhale` subcommand.

#### `-h`, `--help`
Print help for `cherry-pick` and exit.

#### `-V`, `--version`
Print the `takewhale` version and exit.

## Examples

### Cherry-pick a single commit

```bash
# Find the commit to pick
$ takewhale log feature/hotfix
abc1234 Fix audio sync regression

# Apply it to current branch
$ takewhale cherry-pick abc1234
[main ghi9012] Fix audio sync regression
 1 file changed, 2.3 MB modified
```

### Cherry-pick multiple commits

```bash
$ takewhale cherry-pick abc1234 def5678 ghi9012
Applying: Fix audio sync regression
Applying: Update hero texture pack
Applying: Adjust lighting parameters
3 commits cherry-picked.
```

### Cherry-pick with traceability

```bash
$ takewhale cherry-pick --append-message abc1234
[main xyz5678] Fix audio sync regression

(cherry picked from commit abc1234def5678...)
```

### Handle conflicts

```bash
$ takewhale cherry-pick abc1234
CONFLICT: Apply commit abc1234 to current HEAD
Automatic merge failed in: audio/master.wav

# Resolve the conflict, stage it, then resume as instructed
# by the error message above

# Or skip this commit:
$ takewhale cherry-pick --skip

# Or abort:
$ takewhale cherry-pick --abort
```

### Apply without auto-committing

```bash
$ takewhale cherry-pick --no-commit abc1234
Changes applied but not committed. Review and then commit:
  takewhale commit -m "Apply hotfixes from v1.1 branch"
```

## Cherry-Pick vs Merge vs Rebase

| Scenario | Recommended |
|----------|-------------|
| Bring specific fix to another branch | `cherry-pick` |
| Integrate all work from a branch | `merge` |
| Move a series of commits onto new base | `rebase` |
| Undo a specific commit | `revert` |

## Exit Status

- **0**: Success
- **1**: Conflicts detected (manual resolution required), or the commit was not found
- **2**: Invalid options (usage error)

## See Also

- [takewhale revert](./revert.md) - Undo a commit with an inverse commit
- [takewhale rebase](./rebase.md) - Reapply a series of commits
- [takewhale merge](./merge.md) - Merge a full branch
- [takewhale log](./log.md) - Find commits to cherry-pick
