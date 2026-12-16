# takewhale sparse-checkout

Materialize only part of the working tree.

## Synopsis

```bash
takewhale sparse-checkout <SUBCOMMAND>
```

## Description

Sparse checkout lets a large media repository keep only a subset of tracked
files on disk. Patterns are stored in `.takewhale/info/sparse-checkout`. The
file being absent, or having no pattern lines, means sparse checkout is
**disabled** — full checkout, every path included.

Two pattern styles:

- **Cone mode** (default): each pattern is a directory prefix, included
  recursively. Files in the repository root are **not** kept unless a pattern
  names them. This differs from Git's cone mode, which always keeps root files.
- **Pattern mode** (`--patterns`): gitignore-style globs, where a match means
  *include* — the inverse of `.takewhaleignore`, where a match means exclude.

## Semantics

- Excluded files are never written by ordinary checkout operations (branch
  switch, clone, reset, merge, etc.).
- A file that already exists on disk but is sparse-excluded is **never
  deleted** by those operations either — it is simply outside the cone, not
  a deletion target.
- Materializing newly-included files and removing newly-excluded ones is the
  explicit job of `sparse-checkout set` and `sparse-checkout disable` — not
  of ordinary checkout.
- `takewhale status` treats a sparse-excluded path as absent, not as a
  deletion: it never appears in `deleted`/porcelain `D` output.

This is Takewhale's own model, not a port of git's sparse-checkout — there is
no git interop goal.

### What actually changes

Nothing about history or storage. The object database still holds every file
at HEAD; sparse checkout only decides which of them exist as bytes in your
working directory. That is the whole feature, and it is why narrowing the
cone is safe: no commit, no object, and no other clone is affected.

```mermaid
flowchart LR
    subgraph ODB["object database - unchanged by sparse checkout"]
        O1["assets/textures/*"]
        O2["assets/audio/*"]
        O3["assets/video/*"]
        O4["docs/*"]
    end
    subgraph WT["working tree after: set assets/textures assets/audio"]
        W1["assets/textures/* (on disk)"]
        W2["assets/audio/* (on disk)"]
        W3["assets/video/* (absent)"]
        W4["docs/* (absent)"]
    end
    O1 --> W1
    O2 --> W2
    O3 -.->|excluded| W3
    O4 -.->|excluded| W4
```

`status` reports the absent paths as absent, not as deletions — they never
show up as `deleted` or porcelain `D`.

### How `set` decides, file by file

`set` compares the old filter against the new one across every file tracked
at HEAD. Only the two paths that cross the boundary do any work:

```mermaid
flowchart TD
    F["each tracked file at HEAD"] --> Q{"in the OLD cone?"}
    Q -->|yes| A{"in the NEW cone?"}
    Q -->|no| B{"in the NEW cone?"}
    A -->|yes| N1["leave alone"]
    A -->|no| DEL["delete from disk"]
    B -->|yes| MAT["materialize from ODB"]
    B -->|no| N2["leave alone - was never on disk"]
```

**Before any of that runs, and before the patterns are written**, `set`
checks for locally modified files that the new cone would exclude. If it
finds any it refuses outright and changes nothing — the pattern file is left
exactly as it was. Narrowing a cone deletes files, and uncommitted work must
never be what gets deleted. Commit or stash those files, then re-run.

## Subcommands

#### `set <PATTERN>... [--patterns]`
Write the given patterns to `.takewhale/info/sparse-checkout` and apply them
immediately against the current `HEAD` tree: newly-excluded tracked files are
removed from disk, newly-included ones are materialized.

#### `list` (alias `ls`)
Print the active mode (`cone` or `pattern`) and pattern list. Prints "Sparse
checkout is disabled" if there's no active pattern file.

#### `disable`
Remove the pattern file and materialize every tracked file that was excluded
— restores the full working tree, byte-identical to a fresh full checkout.

## Examples

### Cone mode: include two directories

```bash
$ takewhale sparse-checkout set assets/textures assets/audio
✔ Sparse checkout set: 2 pattern(s) (cone mode) — 143 file(s) removed, 0 file(s) added
```

### Pattern mode: gitignore-style globs

```bash
$ takewhale sparse-checkout set --patterns '*.png' '*.wav'
```

### List active patterns

```bash
$ takewhale sparse-checkout list
Mode: cone
assets/textures
assets/audio
```

### Restore the full tree

```bash
$ takewhale sparse-checkout disable
✔ Sparse checkout disabled; 143 file(s) restored.
```

## Exit Status

- **0**: Success
- **1**: Not inside a repository, or an I/O error materializing/removing a file

## See Also

- [takewhale status](./status.md) - Working tree status (sparse-excluded
  paths never show as deleted)
- [takewhale branch](./branch.md) - Branch switch keeps the active sparse
  filter
