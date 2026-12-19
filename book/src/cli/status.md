# takewhale status

Display the working tree status.

## Synopsis

```bash
takewhale status [OPTIONS]
```

## Description

Shows the state of the working directory and staging area:

- Files staged for commit (in the index)
- Files with modifications not staged
- Deleted files not yet staged for removal
- Untracked files not yet added
- Ignored files (when `--ignored` is set)
- Current branch, and — when the branch has a configured upstream — ahead/behind counts (with `-b`)
- A one-line summary of counts (and, with `-v`, total size)

`status` never performs network I/O. Ahead/behind counts are computed entirely from local refs; if the
upstream's remote-tracking ref has never been fetched, the upstream name is shown without counts rather
than fetching to find out.

To find modified files, `status` compares each tracked file's content hash with the committed one. It keeps
a local stat cache (`.takewhale/stat-cache`) of each file's size, modification time, file id, change time and
hash, and re-reads a file only when one of those changed, so a repeat `status` on a large media tree reads
almost nothing. A file modified less than 2 seconds before it was last cached is always re-read, so a file changed within 2 seconds of a command is hashed again on the next run. Set
`TAKEWHALE_STAT_CACHE=0` to re-hash every file; on Windows, an in-place rewrite that keeps both size and
modification time is the known case the cache cannot see (the same limit as Git).

Limits of the cache: FAT and exFAT drives keep no change time, so the cache has one less check there. On a network drive whose server clock is 2 seconds or more behind yours, the cache may trust an out-of-date entry (Git's "racy" rule has the same gap). Set `TAKEWHALE_STAT_CACHE=0` if you work on such a drive.

## Options

### `--tracked`
Show only tracked-file sections (staged / modified / deleted). Passing neither `--tracked` nor
`--untracked` shows both; passing one alone hides the other.

### `--untracked`
Show only the untracked-files section. See `--tracked` above for the combination rule.

### `--ignored`
Show files excluded by `.takewhaleignore` in an "Ignored files:" section. Ignored files are always
hidden from the "Untracked files:" list; this flag makes them visible instead.

### `-s, --short`
Use the short one-line-per-file status codes (`A `, ` M`, ` D`) instead of the long
`new file:`/`modified:`/`deleted:` labels.

### `--porcelain`
Machine-readable output: no headers, no colors, one `XY path` line per changed file, `?? path` for
untracked, `!! path` for ignored (with `--ignored`). This format is a stable contract — new status
codes may be added in future releases, but existing lines never change meaning. See
[Porcelain Format](#porcelain-format) below for the exact codes.

### `-b, --branch`
Show a branch header line (`On branch: <name>`), including upstream tracking and ahead/behind counts
when configured. See [Branch Tracking](#branch-tracking) below.

### `-q, --quiet`
Suppress all output except porcelain lines (porcelain output is unaffected by `--quiet`).

### `-v, --verbose`
Add a total size (staged + modified + untracked, `HumanBytes`-formatted) to the summary line.

### `--json`
Print a single JSON document to stdout instead of human-readable text, and suppress all colors,
headers, and progress output. See [JSON Output](#json-output) below for the schema.

### `--color <WHEN>`
Colored output: `always`, `auto`, or `never`. Default: `auto`. Global option, shared by every
`takewhale` subcommand.

### `-C, --repository <PATH>`
Run as if `status` was started in `<PATH>` instead of the current directory. Global option, shared
by every `takewhale` subcommand.

### `-h, --help`
Print help for `status` and exit.

### `-V, --version`
Print the `takewhale` version and exit.

## Long Format Output

```
Changes to be committed:
  (use "takewhale reset <file>..." to unstage)
  new file:   project_video.mp4

Changes not staged for commit:
  (use "takewhale add <file>..." to update what will be committed)
  modified:   README.md
  deleted:    old_notes.txt

Untracked files:
  (use "takewhale add <file>..." to include in what will be committed)
  draft_design.psd

1 staged, 1 modified, 1 deleted, 1 untracked

Nothing to commit, working tree clean
```

The summary line only appears when there is at least one staged, modified, deleted, or untracked file.
With `-v`, it gains a total-size suffix: `1 staged, 1 modified, 1 deleted, 1 untracked (total size: 4.2 MiB)`.

## Porcelain Format

```
M  path    staged, and the path already existed in HEAD (modified)
A  path    staged, and the path is new (not in HEAD)
 M path    modified in the working tree, not staged
 D path    deleted in the working tree, not staged
?? path    untracked
!! path    ignored (only emitted with --ignored)
```

Porcelain output has no header, no colors, and respects `--tracked`/`--untracked` the same way the
human format does. Within each group, paths are sorted.

## Branch Tracking

With `-b`, the branch line reflects upstream state when the current branch has one configured
(written by `clone` for the default branch, or by setting up a tracking branch via `branch switch`):

```bash
# No upstream configured — header unchanged
$ takewhale status -b
On branch: main

# Upstream configured, tracking ref never fetched locally — name only, no counts
$ takewhale status -b
On branch: main — origin/main

# Ahead only
$ takewhale status -b
On branch: main — origin/main: ahead 2

# Behind only
$ takewhale status -b
On branch: main — origin/main: behind 1

# Diverged
$ takewhale status -b
On branch: main — origin/main: ahead 2, behind 1

# Detached HEAD
$ takewhale status -b
HEAD detached at a3c8f9d1...
```

Ahead/behind counts are the sizes of the symmetric difference between the local branch's commit
ancestry and the remote-tracking ref's commit ancestry (`refs/remotes/<remote>/<branch>`). They
require the relevant commits to already be present in the local object database (i.e. `fetch` has
run); `status` itself never fetches.

## JSON Output

`--json` serializes the exact same data the human and porcelain formats are built from, as one JSON
document:

```json
{
  "format_version": 1,
  "branch": {
    "name": "main",
    "detached": false,
    "detached_oid": null,
    "has_commits": true,
    "upstream": {
      "name": "origin/main",
      "ahead": 2,
      "behind": 0
    }
  },
  "staged": [
    { "path": "project_video.mp4", "kind": "added" }
  ],
  "modified": ["README.md"],
  "deleted": ["old_notes.txt"],
  "untracked": ["draft_design.psd"],
  "ignored": [],
  "operation": null,
  "unresolved": [],
  "summary": {
    "staged": 1,
    "modified": 1,
    "deleted": 1,
    "untracked": 1,
    "total_size": null
  }
}
```

Notes:

- `format_version` only changes on an incompatible schema change.
- `branch.upstream` is `null` when the branch has no configured upstream.
- `upstream.ahead`/`upstream.behind` are `null` (not `0`) when the remote-tracking ref has never been
  fetched locally — distinguish this from a real 0/0 (in sync).
- `operation` is `null` unless a merge, rebase, cherry-pick or revert stopped part-way. Then it is `{ "kind": "merge" | "rebase" | "cherry_pick" | "revert", "ours": branch or null, "theirs": commit or null }` (for a revert, `theirs` is the parent of the commit being undone) and `unresolved` lists the paths still waiting for `takewhale add <path>`. `--machine` carries the same fields and prints no hint lines.
- `staged[].kind` is `"added"` or `"modified"`.
- `summary.total_size` is `null` unless `-v/--verbose` was also passed.
- `ignored` is always populated (regardless of `--ignored`); `--ignored` only affects whether the
  human/porcelain formats print it.

## Examples

### Basic status

```bash
$ takewhale status
Changes to be committed:
  (use "takewhale reset <file>..." to unstage)
  new file:   project_video.mp4

Changes not staged for commit:
  (use "takewhale add <file>..." to update what will be committed)
  modified:   README.md

Untracked files:
  (use "takewhale add <file>..." to include in what will be committed)
  draft_design.psd

1 staged, 1 modified, 0 deleted, 1 untracked
```

### Short format

```bash
$ takewhale status --short
A  project_video.mp4
 M README.md
?? draft_design.psd
```

### Branch header with ahead/behind

```bash
$ takewhale status -b
On branch: main — origin/main: ahead 2
```

### JSON

```bash
$ takewhale status --json
{"format_version":1,"branch":{"name":"main", ...}, ...}
```

### Show ignored files

```bash
$ takewhale status --ignored
Untracked files:
  (use "takewhale add <file>..." to include in what will be committed)
  new_asset.mp4

Ignored files:
  (add .takewhaleignore negation '!<pattern>' to un-ignore)
  cache.tmp
```

### Machine-readable output

```bash
$ takewhale status --porcelain
A  project_video.mp4
 M README.md
?? draft_design.psd
```

### Clean working tree

```bash
$ takewhale status
Nothing to commit, working tree clean
```

### Detached HEAD

```bash
$ takewhale status -b
HEAD detached at a3c8f9d1e2f4b6c8d0a1b2c3d4e5f6a7b8c9d0e1
Nothing to commit, working tree clean
```

## See Also

- [takewhale add](./add.md) - Add files to the staging area
- [takewhale commit](./commit.md) - Record changes to the repository
- [takewhale diff](./diff.md) - Show changes between commits
- [takewhale branch](./branch.md) - List, create, or delete branches
- [takewhale fetch](./remote-operations.md) - Update remote-tracking refs (required before ahead/behind reflects the remote's latest state)
