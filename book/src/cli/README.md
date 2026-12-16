# CLI Reference

Takewhale command-line interface reference documentation.

## Command Taxonomy

```mermaid
graph LR
    subgraph Setup
        init
        clone
        remote
    end
    subgraph "File Ops"
        add
        commit
        status
        diff
        show
        ls-files
    end
    subgraph "Branch & History"
        branch
        merge
        rebase
        cherry-pick
        log
        reset
        revert
        reflog
        stash
        bisect
        tag
    end
    subgraph Remote
        push
        pull
        fetch
        auth
    end
    subgraph "Media & Sparse"
        media
        sparse-checkout
    end
    subgraph Utility
        gc
        fsck
        verify
        stats
        config
        key
        lock
        version
        completions
    end
```

## Command Categories

### Core Commands
Essential commands for daily workflows:
- [init](./init.md) - Initialize repository
- [add](./add.md) - Stage files
- [commit](./commit.md) - Create commits
- [status](./status.md) - Show working tree status
- [log](./log.md) - Show commit history
- [diff](./diff.md) - Show differences
- [show](./show.md) - Show object details
- [ls-files](./ls-files.md) - List working-folder files with their status

### Branch Management
Working with branches:
- [branch](./branch.md) - Create, list, delete branches
- [merge](./merge.md) - Merge branches
- [rebase](./rebase.md) - Rebase branches
- [cherry-pick](./cherry-pick.md) - Apply commits from another branch
- [bisect](./bisect.md) - Binary search through commit history
- [stash](./stash.md) - Stash uncommitted changes
- [reset](./reset.md) - Reset current branch to a commit
- [revert](./revert.md) - Revert a commit by creating an inverse commit
- [tag](./tag.md) - Create and manage tags
- [lock](./lock.md) - Manage server-enforced file locks

### Remote Operations
Collaborating with remotes:
- [clone](./clone.md) - Clone a remote repository
- [remote](./remote.md) - Manage remote repositories
- [fetch](./fetch.md) - Fetch from remote without merging
- [push](./push.md) - Push changes to remote
- [pull](./pull.md) - Fetch and merge from remote
- [download](./download.md) - Download a single file from a remote repository by path

### Media and Working Tree
- [media](./media.md) - Inspect media file metadata (image/video/audio/PSD/3D)
- [sparse-checkout](./sparse-checkout.md) - Manage sparse checkout (partial working tree)

### History and Diagnostics
Inspecting repository state:
- [reflog](./reflog.md) - Show reference log (history of HEAD and branch movements)

### Maintenance
Repository maintenance:
- [gc](./gc.md) - Garbage collection
- [fsck](./fsck.md) - File system check
- [verify](./verify.md) - Verify object integrity
- [stats](./stats.md) - Repository statistics
- [config](./config.md) - Read and change configuration
- [key](./key.md) - Manage the repository encryption key

### Other
- `version` - Show version information
- `completions` - Generate shell completions

## Git-Compatibility Shims

Takewhale preprocesses arguments before parsing to provide familiar git muscle-memory
(`preprocess_args` in `crates/takewhale-cli/src/main.rs`):

| You type | Becomes |
|----------|---------|
| `takewhale checkout <ref>` | `takewhale branch switch <ref>` |
| `takewhale checkout -b <ref>` | `takewhale branch switch -c <ref>` |
| `takewhale co <ref>` | `takewhale branch switch <ref>` |
| `takewhale log -5` | `takewhale log -n 5` |
| `takewhale reflog -5` | `takewhale reflog -n 5` |
| `takewhale branch` (no args) | `takewhale branch list` |
| `takewhale tag` (no args) | `takewhale tag list` |
| `takewhale tag <name>` (unrecognized word) | `takewhale tag create <name>` |
| `takewhale remote` (no args) | `takewhale remote list` |
| `takewhale lock` (no args) | `takewhale lock list` |
| `takewhale lock <path>` (unrecognized word) | `takewhale lock create <path>` |

Note: `takewhale branch <name>` does **not** shim to `branch create <name>` — an
unrecognized word after `branch` is left untouched and clap rejects it as an
unrecognized subcommand (fixed as BUG-CLI-B2; `branch <name>` used to silently
create a branch named after any typo).

## Global Options

Available for all commands:
- `-C <path>` - Run as if started in this directory
- `--help` - Show command help
- `--version` - Show Takewhale version
- `--verbose`, `-v` - Verbose output
- `--quiet`, `-q` - Suppress output
- `--color <when>` - Colorize output (auto/always/never)
- `--log-format <pretty|full|compact|json>` - Log output format (env `TAKEWHALE_LOG_FORMAT`)
- `--machine` - One JSON envelope on stdout, NDJSON progress on stderr (see CLI_REFERENCE.md)
- `--secret-stdin` - With `--machine`, read secrets from stdin

## Environment Variables

- `TAKEWHALE_REPO` - Repository root path (set automatically by `-C`)
- `TAKEWHALE_AUTHOR_NAME` - Author name override
- `TAKEWHALE_AUTHOR_EMAIL` - Author email override

See [Environment Variables](../reference/environment.md) for complete list.
