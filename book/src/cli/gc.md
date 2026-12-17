# takewhale gc

Clean up repository and optimize storage.

## Synopsis

```bash
takewhale gc [OPTIONS]
```

## Description

Runs garbage collection to reclaim space in the repository:

1. Builds a reachability set from refs + the index
2. Scans the object database and identifies unreachable objects
3. Deletes unreachable objects (prompts for confirmation above 100 objects,
   unless `--yes` or `--auto`)
4. Scans for and deletes orphaned chunks and chunk manifests
5. Scans for and deletes orphaned blob-level and chunk-level deltas
6. Optionally repacks loose objects into pack files (`--repack`). Older
   versions of a file are stored as differences from the next newer version
   (see [What `--repack` does](#what---repack-does))
7. Regenerates/prunes reachability bitmaps, when bitmaps are enabled

By default gc prunes (deletes) everything unreachable it finds; pass
`--no-prune` to only report what's unreachable without deleting it.

Only one gc runs on a repository at a time (`.takewhale/gc.lock`). A second `gc`
waits up to 10 seconds, then fails with the error code `gc_running`; `gc --auto`
skips at once and tries again at the next trigger.

### Prune grace period

Unreachable is not the same as garbage. Reachability is computed at a moment in
time, and a concurrent writer can have uploaded a chunk that no ref points at
*yet* — between the upload and the commit that references it, that chunk is
unreachable and would be collected. The loss is unrecoverable for the other
writer: push deduplicates without re-verifying, so nothing notices until a later
clone hits a 404 that cannot be satisfied.

So gc refuses to delete anything unreachable that was written within the last
`TAKEWHALE_GC_GRACE_SECS` seconds (default `3600`): loose objects, chunks, chunk
manifests, and blob and chunk deltas. A recent manifest also keeps alive every
chunk it names, so a push that reuses an old unreferenced chunk instead of
re-uploading it is safe. In the same way, a recent commit or tree keeps
alive every object it names, even an old one, and a file stored as a delta
keeps every earlier version its delta chain is built on. Set the variable to `0` to restore the previous
behaviour — a deliberate data-loss risk on any repository with concurrent
writers.

Every backend reports object age: the local filesystem mtime, `LastModified`
on S3, MinIO, Backblaze B2 and DigitalOcean Spaces, `create_time` on GCS, and
`Last-Modified` on Azure. If the age cannot be read (for example a failed
metadata request), gc **keeps** the object and warns; it is collected on a
later run.

## Options

| Flag | Description |
|---|---|
| `--no-prune` | Skip pruning unreachable objects (by default, gc prunes) |
| `--auto` | Auto gc threshold (run only if thresholds exceeded) |
| `--dry-run` | Show what would be done without deleting |
| `-y`, `--yes` | Skip confirmation prompts (auto-confirm deletions) |
| `-q`, `--quiet` | Quiet mode (minimal output) |
| `-v`, `--verbose` | Verbose mode (detailed output) |
| `--repack` | Repack loose objects into pack files; store older versions as differences from the next newer one |
| `--max-pack-size <N>` | Maximum objects per pack file (0 = unlimited) [default: 0] |
| `--color <WHEN>` | Colored output: `always`, `auto`, or `never` (default: `auto`) |
| `-C`, `--repository <PATH>` | Repository path |
| `-V`, `--version` | Print version |

## Examples

### Basic garbage collection

```bash
$ takewhale gc
→ Building reachability graph from refs + index...
→ Scanning object database...
→ Identifying unreachable objects...
→ Deleting unreachable objects...
✓ Deleted 247 objects, reclaimed 12.30 MB

→ Scanning for orphaned chunks and manifests...
ℹ Found 3 orphan manifests and 5 orphan chunks (1.80 MB)
✓ Deleted 3 manifests + 5 chunks, reclaimed 1.80 MB

→ Scanning for orphaned blob-level deltas...
→ Scanning for orphaned chunk-level deltas...

=== GC Statistics ===
Objects scanned:         156
Reachable objects:       109
Unreachable objects:     247
Objects deleted:         247
Space reclaimed:         12.30 MB
Manifests deleted:       3
Chunks deleted:          5
Chunk space reclaimed:   1.80 MB
Time taken:              1.24s
```

### Dry run

```bash
$ takewhale gc --dry-run
ℹ Running in dry-run mode (no changes will be made)
→ Building reachability graph from refs + index...
→ Scanning object database...
→ Identifying unreachable objects...

ℹ Would delete 247 objects (12.30 MB total)

→ Scanning for orphaned chunks and manifests...
ℹ Found 3 orphan manifests and 5 orphan chunks (1.80 MB)

=== GC Statistics ===
Objects scanned:         156
Reachable objects:       109
Unreachable objects:     247
Objects deleted:         247
Space reclaimed:         12.30 MB
Time taken:              0.31s
```

### No prune (report only)

`--no-prune` stops after reporting unreachable objects — it does not delete
anything, and it does not run the chunk/manifest/delta scans:

```bash
$ takewhale gc --no-prune
→ Building reachability graph from refs + index...
→ Scanning object database...
→ Identifying unreachable objects...
ℹ Found 247 unreachable objects (12.30 MB) - skipping prune (--no-prune)

=== GC Statistics ===
Objects scanned:         156
Reachable objects:       109
Unreachable objects:     247
Objects deleted:         0
Space reclaimed:         0 bytes
Time taken:              0.18s
```

### Skip the confirmation prompt

Deleting more than 100 unreachable objects normally prompts for confirmation;
`-y`/`--yes` (or `--auto`) skips it:

```bash
$ takewhale gc -y
→ Building reachability graph from refs + index...
→ Scanning object database...
→ Identifying unreachable objects...
→ Deleting unreachable objects...
✓ Deleted 247 objects, reclaimed 12.30 MB
...
```

### Auto mode

`--auto` skips the whole run silently unless the reclaimable garbage exceeds
50 MiB or 100 orphaned objects, and never prompts for confirmation:

```bash
$ takewhale gc --auto -v
ℹ auto-gc: 12 orphans / 3.20 MB below thresholds (>= 50.00 MB or >= 100 objects); skipping
```

```bash
$ takewhale gc --auto
→ auto-gc: reclaiming 247 orphans (12.30 MB)
→ Building reachability graph from refs + index...
...
```

### Auto-gc after a save

`add`, `commit`, `pull` and `clone` count as triggers. A full scan runs once
every 100 triggers. Set `TAKEWHALE_AUTO_GC_INTERVAL` to change the number.

In the terminal, the scan runs inside the command and prints
"Cleaning up unused data..." when stderr is a terminal.

In the desktop app, the save that hit the interval returns at once. The app
then runs `gc --auto` in the background, never inside the save. Your next
change waits until it is done. If the app closes before it runs, that scan
waits for the next interval. Under `--machine`, the reply carries
`"gc_due": true` when a scan is due, and the app uses it. The field is absent
otherwise.

### Repack loose objects into pack files

```bash
$ takewhale gc --repack
→ Building reachability graph from refs + index...
...
→ Repacking loose objects...
✓ Packed 11 objects (2 stored as differences from a newer version)
   Pack size 14.75 KB, saved 450.08 KB
```
The numbers are from a real run on a 3-commit test repository (a 6 MB
model file and a small text file). Your numbers will differ.
A `--dry-run` with `--repack` writes nothing and says so.

With a pack-size limit:

```bash
$ takewhale gc --repack --max-pack-size=500
```

### What `--repack` does
`gc --repack` is the only command that stores objects as differences.
`add`, `commit` and auto-gc never do.

- For each file, an older version is stored as the difference from the next
  newer version. The newest version stays whole, so checking out the latest
  version is as fast as before.
- A chain of differences is at most 10 deep. The version after that is stored
  whole, and a new chain starts from it.
- A difference is kept only when it is smaller than the object stored whole.
- Every read of such a version is checked against its BLAKE3 hash. A mismatch
  is an error. Takewhale never returns unchecked bytes.
- The loose copy is deleted only after the packed copy has been read back and
  matches.
- Each run also rewrites an old pack file that an earlier `--repack` made, but
  only when it can gain: it holds a version that is not yet stored as a
  difference from its newer version, or a newer version that a new difference
  needs. Other old packs are not read. Every object in a rewritten pack is
  kept, reachable or not. An old pack is deleted only after every object in it
  has been read back from the new pack. If that check fails, the old pack is
  kept and `gc` reports "Old pack kept: read-back check failed".
  A version that is already stored as a difference from its newer version is
  copied as it is, so the work of a rewrite does not grow with history. The
  new pack is built in memory, so old packs are taken only while they total
  256 MiB or less; a larger old pack is left as it is.
- "Packed N objects" counts the objects in the new pack. That includes objects
  carried over from rewritten old packs, so N can be larger than the number of
  loose objects.
- Other pack files are never rewritten or deleted. These are packs that `push`
  and `clone` create and packs of file chunks.
- `push` and `clone` send whole objects, not differences. A large file that is
  stored as differences (see below) is sent as chunks.

### Large files stored as differences

`gc --repack` also stores an old version of a large file as a difference from
the next newer version. A large file is one that `add` stored as chunks. The
steps below apply to it only.

- It runs only with `--repack`, and not with `--dry-run` or `--auto`.
- The newest version stays as chunks. An older version is stored as one
  difference from the next newer version. Its chunks that no other version
  uses are then deleted.
- A chain of such differences is at most 4 deep. A version that would make
  a longer chain stays as it is, and `gc` counts it under
  "Large files kept: chain too long".
- A difference is kept only when it is smaller than the chunks only that version
  uses. Otherwise the version stays as it is, and `gc` counts it under
  "Large files kept: no space saved".
- A version larger than 64 MiB stays as it is. So does a version whose chunks
  are not all in the repository (for example after a lazy clone).
- If the repository has remotes, only a version that every configured remote
  already has is converted. `gc` counts the others under
  "Large files kept: not on every remote". Push first, then run `gc --repack`
  again. A repository with no remote converts every old version.
- The difference is read back and checked against the BLAKE3 hash before the
  old manifest is deleted. Every later read is checked the same way.
- `push` sends such a version as chunks again, so a remote never stores
  differences of large files.

The space is not freed in the same run. The chunks that a conversion leaves
unused are young, and `gc` keeps anything written in the last
`TAKEWHALE_GC_GRACE_SECS` seconds (default `3600`, see
[Prune grace period](#prune-grace-period)). They are not packed, so a later
`gc` deletes them once they are old enough and reports the bytes as
"Freed from large files". That run need not use `--repack`.

`gc` prints a count line only when it is not 0. An example of a first run
with the default grace period:

```
Large files stored as differences: 2
Large files kept: not on every remote: 1
Large files kept: no space saved: 1
Freed from large files: 0 bytes
Freed after the grace period.
```

"Freed from large files" is also printed by a later run that frees chunks of an
earlier conversion, even when that run converts nothing.

If writers hold the chunk lock for 30 seconds, the chunk clean-up deletes
nothing in that run: no chunks, no orphan manifests, no chunk deltas. The other
steps still run. `gc` prints "Chunk clean-up skipped: writers are busy. The next clean-up
tries again."

### Measured results

One machine (a Windows desktop, release builds), one local server, 3 samples per
figure (medians), CDC seed `20260716`, grace period set to `0` so the space is
freed in the same run. Each chain is the successive versions of one file, added
and committed in order, pushed to a local server, then `gc --repack`. "Before"
is the build without this feature. Every version was restored from the repository
and from a clone and matched its original byte for byte, and a full `fsck` and
`verify` passed.

| Chain | Versions | Store, before | Store, after | Saved |
|---|---|---|---|---|
| botocore wheels (12 MB each) | 5 | 46.7 MB | 15.0 MB | 68% |
| Debian `Packages.gz` (13 MB each) | 5 | 66.4 MB | 37.1 MB | 44% |
| Figma UI kit (21-26 MB each) | 6 | 102.5 MB | 72.0 MB | 29.8% |

Time and memory, after divided by before:

| Chain | `add` | Newest checkout | Oldest checkout | `gc --repack` | Push of the converted history |
|---|---|---|---|---|---|
| botocore | 1.03 | 1.13 | 1.24 | 2.3 | 3.0 |
| Debian | 1.11 | 0.82 | 1.34 | 2.1 | 1.5 |
| Figma | 0.97 | 0.91 | 0.93 | 2.1 | 3.0 |

The longest chain was 4 differences deep, which is the cap. On the Figma chain
the `gc --repack` peak memory went from 21 MB to 75 MB and the peak of the push
of the converted history from 96 MB to 132 MB. The figures are from one run on
one machine, so treat small ratios as noise.

Files that are not converted were unchanged: a 71 MB PSD (over the 64 MiB limit)
and a 3 MB Blender file stored the same bytes before and after.

With the default grace period, the first `gc --repack` of the botocore chain left
49.1 MB (both forms are kept for an hour) and printed "Freed after the grace
period." A later `gc --repack`, run after the file times in the repository were set two
hours back, left 15.0 MB, the same as the grace-period-`0` run.

### Quiet mode

```bash
$ takewhale gc --quiet
$ echo $?
0
```

## Machine output
With `--machine`, the `gc` report has five more fields, all numbers:
`packed_objects`, `stored_as_differences`, `pack_bytes`, `pack_bytes_saved`
and `loose_objects_removed`. They are 0 unless `--repack` ran, and always 0 on a
`--dry-run`.

It has five more for large files, all numbers:
`large_stored_as_differences` ("Large files stored as differences"),
`large_bytes_freed` ("Freed from large files"), `large_kept_remote`
("Large files kept: not on every remote"), `large_kept_depth`
("Large files kept: chain too long") and `large_kept_gain`
("Large files kept: no space saved"). The boolean `chunk_sweep_skipped` is
true when "Chunk clean-up skipped: writers are busy". The Maintenance view of
the desktop app shows the same words.

## Exit Status

- **0**: GC completed successfully
- non-zero: GC failed (errors during deletion, repack failure, or not a repository)


## Common options

Accepted by this command in addition to the options above.

| Flag | Description |
|---|---|
| `-h`, `--help` | Print help |
## See Also

- [takewhale fsck](./fsck.md) - Verify repository integrity
- [takewhale stats](./stats.md) - Show repository statistics
