# takewhale add

Add file contents to the staging area for the next commit.

## Synopsis

```bash
takewhale add [OPTIONS] <PATH>...
```

## Description

Adds the current content of specified files to the staging area (index), preparing them for inclusion in the next commit. Takewhale automatically handles:

- **Content deduplication**: Identical content stored only once
- **Delta compression**: Efficient storage of file modifications
- **Chunking**: Large files split for optimal storage
- **Hash computation**: BLAKE3 content addressing

## Arguments

### `<PATH>...`
Files or directories to add. Can be:
- Individual files: `video.mp4`, `image.png`
- Directories: `assets/`, `media/videos/`
- Glob patterns: `*.jpg`, `videos/*.mp4`

## Options

### `-A, --all`
Add all modified and new files in the working directory.

### `-u, --update`
Add only modified files that are already tracked (ignore new files).

### `--ignore-removal`
Stage additions and modifications but skip deleted files (do not stage deletions).

A deletion is decided by the exact name stored in the folder, so renaming a file
by letter case only (`Hero.txt` to `hero.txt`) stages the old name as deleted on
Windows and macOS too. A version holding two names that differ only by letter case
cannot be saved; keep one name and run `takewhale add --all`.

### `--dry-run`
Show what would be added without actually adding files.

### `-v, --verbose`
Show detailed information about added files.

### `-f, --force`
Add files even if they match `.takewhaleignore` patterns.

### `--no-chunking`
Disable automatic chunking for large files.

### `--no-delta`
Disable delta compression (delta encoding is enabled by default).

### `--no-parallel`
Process files sequentially (default is parallel using all CPU cores).

### `-j, --jobs <N>`
Number of parallel worker threads (default: CPU count, max 8).

## Examples

### Add single file
```bash
$ takewhale add video.mp4
✓ Added video.mp4 (150.2 MB → 22.5 MB after compression)
```

### Add multiple files
```bash
$ takewhale add image1.jpg image2.jpg video.mp4
✓ Added 3 files
  image1.jpg: 2.5 MB → 1.8 MB
  image2.jpg: 3.1 MB → 2.2 MB
  video.mp4: 150.2 MB → 22.5 MB
  Total: 155.8 MB → 26.5 MB (83% savings)
```

### Add entire directory
```bash
$ takewhale add assets/
✓ Added 24 files from assets/
  Compression: 840.5 MB → 156.2 MB (81.4% savings)
  Deduplication: 3 files already exist
```

### Add with glob pattern
```bash
$ takewhale add "*.psd"
✓ Added 5 PSD files
  total_design.psd: 450.2 MB → 89.1 MB
  header_mockup.psd: 120.5 MB → 28.3 MB
  ...
```

### Add all files
```bash
$ takewhale add --all
✓ Added 42 files, removed 3 deleted files
  New files: 35
  Modified files: 7
  Deleted files: 3
  Total size: 2.1 GB → 384.2 MB (81.7% savings)
```

### Dry run
```bash
$ takewhale add --dry-run *.mp4
Would add:
  video1.mp4 (150.2 MB)
  video2.mp4 (200.5 MB)
  video3.mp4 (180.3 MB)
Total: 531.0 MB (estimated: 95.6 MB after compression)
```

### Verbose output
```bash
$ takewhale add -v large_video.mp4
Processing large_video.mp4...
  Size: 1.2 GB
  Chunks: 307 (4 MB each)
  Compression: zstd level 3
  Deduplication: 12 chunks already exist
  Delta encoding: Not applicable (new file)
✓ Added large_video.mp4: 1.2 GB → 180.5 MB (84.9% savings)
  New unique chunks: 295
  Deduplicated chunks: 12
  Time: 8.3s
```

## Deduplication

Takewhale automatically deduplicates content:

```bash
$ takewhale add copy1.jpg
✓ Added copy1.jpg (5.2 MB → 3.8 MB)

$ takewhale add copy2.jpg
✓ Added copy2.jpg (5.2 MB → 0 bytes)
  ℹ File content identical to copy1.jpg (deduplicated)
```

## Large File Handling

For files >100 MB, Takewhale provides progress indicators:

```bash
$ takewhale add huge_video.mov
Adding huge_video.mov...
[████████████████████] 100% | 4.2 GB / 4.2 GB | 45s
  Chunks processed: 1075/1075
  Compression: 4.2 GB → 620.3 MB (85.2% savings)
✓ Added huge_video.mov
```

## Staging Area Status

View staged changes with `takewhale status`:

```bash
$ takewhale add video.mp4 image.jpg
$ takewhale status
On branch: main

Changes to be committed:
  (use "takewhale reset <file>..." to unstage)
        new file:   video.mp4
        new file:   image.jpg
```

## Exit Status

- **0**: All files added successfully
- **1**: One or more files could not be added
- **2**: Invalid options or arguments

### Files that cannot be tracked

Every file is stored under its path relative to the repository folder, never an
absolute path. If a file cannot be stored that way, `add` prints a warning that
names the file, stages everything else, and exits with status 1. On Windows this
happens to names that the normal file API cannot address: a name ending in a
dot or a space (`shot.v1.`), because Windows drops the last character and
checkout would recreate the file under a different name. The warning says so.
Rename the file and add it again. Such a file still appears in `status` as
untracked, so it is not silently left out. A symbolic link that points outside
the repository is refused the same way, and the warning names the link; add a
rule for it to `.takewhaleignore` to stop the warning.

### Repositories that already hold an unsafe path

Versions made by older releases may hold an absolute path (for example
`//?/D:/work/file.txt`) or one containing `..`. `commit`, `merge`, `rebase`,
`cherry-pick`, `revert` and `stash` refuse to build on such a version before they
change anything, and the message names the path. Run `takewhale add --all`: it
drops the bad entry and, if the file still exists, adds it again under its
repo-relative path; then `commit`. If the bad path is only in the staging area,
`takewhale reset -- PATH` also removes it. `add` names every path it replaced or
removed, even with `--quiet`, and says when the file is no longer in the working
folder (the path is then just removed from the next version). With `--machine`
the list is in `repaired_unsafe_paths`. The exit status stays 0 when the repair
worked. `cherry-pick` and `revert` check every listed commit before applying the
first. The old version stays in history, so `fsck` keeps reporting that one
version.

## Notes

### Performance Tips

- **Batch operations**: Add multiple files in one command for better performance
- **Parallel processing**: Takewhale automatically uses multiple cores
- **Network optimization**: For remote backends, files are chunked and uploaded in parallel

### Storage Optimization

Takewhale optimizes storage through:

1. **Content-addressable storage**: Identical content stored once
2. **Compression**: Zstd or Brotli compression
3. **Delta encoding**: Store differences for similar files
4. **Chunking**: Efficient handling of large files

## `.takewhaleignore`

Create a `.takewhaleignore` file in the repository root to prevent certain files from ever being staged. Uses the same glob syntax as `.gitignore`:

```
# .takewhaleignore

# Ignore temporary files
*.tmp
*.bak
*.swp

# Ignore build output directories
build/
dist/
__pycache__/

# Ignore OS artifacts
.DS_Store
Thumbs.db

# Negation: un-ignore a specific file matching a broader pattern
!important.tmp
```

### Ignoring files example

```bash
$ cat .takewhaleignore
*.tmp
build/

$ takewhale add --all
✓ Staged 5 file(s)
# file.tmp and build/ contents silently skipped

$ takewhale add --all --verbose
✓ Staged 5 file(s)
  ignored (.takewhaleignore): file.tmp
  ignored (.takewhaleignore): build/output.bin
```

### Force-adding an ignored file

```bash
$ takewhale add important.tmp
Warning: 'important.tmp' is ignored by .takewhaleignore — use --force to override

$ takewhale add --force important.tmp
✓ Staged 1 file(s)
```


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

- [takewhale status](./status.md) - Show the working tree status
- [takewhale commit](./commit.md) - Record changes to the repository
- [takewhale diff](./diff.md) - Show changes between commits
