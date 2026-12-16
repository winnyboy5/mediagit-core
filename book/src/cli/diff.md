# takewhale diff

Show changes between commits, working tree, and staging area.

## Synopsis

```bash
takewhale diff [OPTIONS] [<revision1>] [<revision2>] [--] [<path>...]
```

## Description

Shows differences between various states in Takewhale:

- Working tree vs staging area (default, no arguments)
- Staging area vs last commit (`--cached`)
- Working tree vs a specific commit (`takewhale diff <revision>`)
- Between two commits (`takewhale diff <revision1> <revision2>`)

For media/binary files, the diff reports content-level change (changed
chunks and sizes) rather than attempting a textual diff.

## Options

| Option | Description |
|--------|-------------|
| `--cached` | Compare the staging area with the last commit instead of the working tree |
| `--stat` | Show a diffstat summary (files changed, insertions/deletions/sizes) |
| `--summary` | Show a condensed summary of changes |
| `-p`, `--patch` | Also show line-by-line changes for text files. Only files that are not chunked, at most 8 MiB on each side, contain no NUL byte and are valid UTF-8 qualify; binary and large files are listed as such, with no lines. Without `-p` nothing is read beyond the usual check. With `--machine`, each file gets `text.kind` (`text`, `binary`, `too_large`) and `text.hunks` |
| `-q`, `--quiet` | Suppress output. Exit status is 0 whether or not there are differences |
| `-- <path>...` | Limit the diff to the given paths |

## Examples

### Working tree vs staging area

```bash
$ takewhale diff
```

### Staged changes

```bash
$ takewhale diff --cached
```

### Working tree vs a commit

```bash
$ takewhale diff HEAD
$ takewhale diff HEAD~2
```

### Compare two commits

```bash
$ takewhale diff HEAD~1 HEAD
$ takewhale diff main feature/optimize
```

### Stat summary

```bash
$ takewhale diff --stat
```

### Limit to specific paths

```bash
$ takewhale diff -- video.mp4
$ takewhale diff HEAD -- assets/
```

## Comparing Specific States

| Command | Compares |
|---------|----------|
| `takewhale diff` | Working tree vs staging area |
| `takewhale diff --cached` | Staging area vs HEAD |
| `takewhale diff HEAD` | Working tree + staging vs HEAD |
| `takewhale diff <rev1> <rev2>` | Two committed states |

## Exit Status

- `0` — no differences (or diff printed successfully)
- non-zero — error resolving revisions or reading objects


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

- [takewhale status](./status.md)
- [takewhale log](./log.md)
- [takewhale show](./show.md)
