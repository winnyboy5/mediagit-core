# Core Concepts

Takewhale-Core is built on several fundamental concepts that enable efficient version control for large media files.

## Content-Addressable Storage (CAS)

### What is CAS?
Content-addressable storage identifies objects by their content (via cryptographic hash) rather than by name or location.

### How Takewhale Uses CAS
```
File Content → BLAKE3 Hash → Object ID (OID)
   content   →   5891b5b522... (illustrative)  →  objects/58/91b5b522...
```

Every object (blob, tree, commit) is stored under its BLAKE3 hash:
- **Blobs**: Raw file content
- **Trees**: Directory listings
- **Commits**: Snapshots with metadata

### Benefits
1. **Automatic Deduplication**: Identical files stored only once
2. **Integrity Verification**: Hash mismatch = corruption detected
3. **Distributed Sync**: Objects identifiable across repositories
4. **Efficient Transfers**: Only send missing objects

## Object Model

Takewhale uses a four-object model (blob, tree, commit, tag) inspired by Git:

```mermaid
graph LR
    Commit[Commit Object] --> Tree[Tree Object]
    Tree --> Blob1[Blob: file1.psd]
    Tree --> Blob2[Blob: file2.mp4]
    Tree --> SubTree[Tree: subfolder/]
    SubTree --> Blob3[Blob: file3.wav]
    Commit --> Parent[Parent Commit]

    style Commit fill:#e1f5ff
    style Tree fill:#fff4e1
    style Blob1 fill:#e8f5e9
    style Blob2 fill:#e8f5e9
    style Blob3 fill:#e8f5e9
```

### Blob Objects
- **Purpose**: Store raw file content
- **Properties**: No filename, no metadata, just bytes
- **Example**: `large-file.psd` → compressed bytes

### Tree Objects
- **Purpose**: Represent directories
- **Contains**: List of blobs and sub-trees with filenames and modes
- **Example**:
  ```
  100644 blob a3c5d... README.md
  100644 blob f7e2a... large-file.psd
  040000 tree b8f3c... assets/
  ```

### Commit Objects
- **Purpose**: Snapshot of repository at a point in time
- **Contains**:
  - Root tree hash
  - Parent commit(s) hash(es)
  - Author signature (name, email, timestamp)
  - Committer signature
  - Commit message
- **Example**:
  ```
  tree f3a5d...
  parent e8c2b...
  author Alice <alice@example.com> 1699564800
  committer Alice <alice@example.com> 1699564800

  Add updated PSD with new layers
  ```

### Tag Objects (annotated tags)
- **Purpose**: Annotated tag: a named pointer to a commit with a message

### References
Refs are plain files, not objects.
- **Purpose**: Human-readable names for commits
- **Types**:
  - `refs/heads/main` → points to latest commit on main branch
  - `refs/tags/v1.0` → points to tagged release commit
  - `HEAD` → symbolic ref to current branch

## Delta Encoding

Takewhale uses zstd dictionary-based delta encoding to store only differences between versions:

### When Deltas Are Used
- **Scenario**: Large file with small changes
- **Strategy**: Store base version + delta to new version
- **Benefit**: Significant storage savings (33–83% reduction depending on format; validated March 2026)

### Delta Chain Example
```
Version 1: project.psd (100 MB) → Stored as full blob
Version 2: project.psd (100 MB) → Stored as delta from v1 (5 MB)
Version 3: project.psd (100 MB) → Stored as delta from v2 (3 MB)
```

**Total storage**: 108 MB instead of 300 MB (64% reduction)

### Delta Chain Limits
- Maximum chain depth: 10 (`MAX_DELTA_DEPTH`)
- After depth exceeded, next version stored as new base

## Compression Strategy

Takewhale employs intelligent compression based on file type:

### Compression Algorithms
1. **zstd** (default): Fastest, good ratio for all file types
2. **brotli**: Better ratio for text/code, slower
3. **delta**: Zstd dictionary compression (chunk-level)

### Automatic Selection
```
.psd, .psb → zstd level 3 (preserve layers)
.mp4, .mov → store (already compressed)
.txt, .md  → brotli level 9 (Default; falls back to zstd above 500 MB)
.blend     → zstd + delta (frequently updated 3D scenes)
```

### Compression Levels
- **Fast**: Quick compression, lower ratio (zstd level 1)
- **Default**: Balanced speed/ratio (zstd level 3)
- **Best**: Maximum compression, slower (zstd level 19)

## Branching Model

Takewhale supports lightweight branches similar to Git:

### Branch Storage
- Branches are just files in `refs/heads/`
- Each file contains a commit hash (64 hex characters for the 32-byte BLAKE3 OID)
- Creating a branch = writing a 65-byte file (64 hex characters and a newline)

### Branch Visualization
```mermaid
gitGraph
    commit id: "Initial commit"
    commit id: "Add base assets"
    branch feature-new-character
    checkout feature-new-character
    commit id: "Character model v1"
    commit id: "Character textures"
    checkout main
    commit id: "Update README"
    checkout feature-new-character
    commit id: "Character animations"
    checkout main
    merge feature-new-character
    commit id: "Release v1.0"
```

### Branch Protection
- Branches can be marked as protected with `takewhale branch protect`
- A protected branch cannot be deleted with `branch delete`, not even with `--force`; unprotect it first

## Merge Strategies

Takewhale provides multiple merge strategies:

### 1. Fast-Forward Merge
- **When**: Target branch is direct ancestor
- **Action**: Just move branch pointer forward
- **Result**: Linear history, no merge commit
- **Use**: Feature branches with no conflicts

### 2. Three-Way Merge
- **When**: Branches have diverged
- **Action**: Find LCA (Lowest Common Ancestor), apply both changesets
- **Result**: Merge commit with two parents
- **Use**: Concurrent work on different files

### 3. Media-Aware Conflict Detection (not an auto-merge)
- **When**: Merging structured media (PSD, video, audio)
- **Action**: Parse file format, compare layers/tracks/channels to detect whether edits overlap
- **Result**: A conflict is reported; Takewhale checks out one side into the
  working tree so the file stays valid (conflict markers can't be inlined
  into binary content). It cannot **write** a merged file back — PSD writing
  is unsupported by the parser it uses, and video/audio would need
  re-encoding. You resolve by producing the file you want and `takewhale add`
  it.
- **Use**: Detecting whether concurrent media edits actually conflict, before manual resolution

### 4. Rebase
- **When**: Want linear history
- **Action**: Replay commits on top of target branch
- **Result**: No merge commit, clean history
- **Use**: Preparing feature branch for merge

## Conflict Resolution

### Text Conflicts
```
Layer 1: Blue Background
```

### Media Conflicts
Takewhale's `takewhale media info` can report which PSD layers (or video/audio
tracks) changed on each side, but `takewhale merge` itself does not present an
interactive resolution menu. On a conflicting binary file it checks out one
side into the working tree; you resolve by producing the file you want
(e.g. by opening it in Photoshop) and running `takewhale add` on it, which
clears the conflict.

## Storage Abstraction

Takewhale separates storage interface from implementation:

```mermaid
graph TB
    App[Application Code] --> Trait[StorageBackend Trait]
    Trait --> Local[LocalBackend]
    Trait --> Azure[AzureBackend]
    Trait --> GCS[GcsBackend]
    Trait --> MinIO[MinIOBackend<br/>AWS S3 + MinIO]
    Trait --> B2Spaces[B2SpacesBackend<br/>B2 + DO Spaces]
    B2Spaces --> Driver[B2SpacesDriver]

    style Trait fill:#e1f5ff
```

`MinIOBackend` serves **both** real AWS S3 and MinIO — the server builds its
`aws` backend from a `MinIOConfig` pointed at
`https://s3.<region>.amazonaws.com`. `B2SpacesDriver` (`b2_spaces_driver.rs`,
named `S3Backend`, in an S3-named module, until 2026-09-18) is a second, independent
S3-compatible implementation reachable only through `B2SpacesBackend`.

### Backend Trait
```rust
#[async_trait]
pub trait StorageBackend: Send + Sync + Debug {
    async fn get(&self, key: &str) -> Result<Vec<u8>>;
    async fn put(&self, key: &str, data: &[u8]) -> Result<()>;
    async fn exists(&self, key: &str) -> Result<bool>;
    async fn delete(&self, key: &str) -> Result<()>;
    async fn list_objects(&self, prefix: &str) -> Result<Vec<String>>;
    async fn head(&self, key: &str) -> Result<Option<u64>>;
    // + presign_put / presign_get / MPU trio (default Ok(None), overridden per backend)
}
```

### Benefits
- **Testability**: Mock backends for unit tests
- **Flexibility**: Swap backends without code changes
- **Extensibility**: Add new backends by implementing trait

## Garbage Collection

Over time, unreachable objects accumulate (orphaned by branch deletion, rebases, etc.).

### What Gets Collected
- Objects not reachable from any branch or tag
- Dangling blobs from incomplete operations
- Unreachable delta objects

### GC Process
1. **Mark Phase**: Traverse from all refs, mark reachable objects
2. **Sweep Phase**: Delete unmarked objects
3. **Repack Phase** (only with `--repack`): move loose objects into a pack and store older versions as differences from the next newer version

### Safety
- Dry-run mode to preview deletions (`takewhale gc --dry-run`)
- Backup recommended before aggressive GC
- gc aborts, deleting nothing, if a reachable chunk manifest is unreadable or
  vanished, and keeps every base on the delta chain of every reachable chunk.
- Prune grace period: `gc` skips anything written within
  `TAKEWHALE_GC_GRACE_SECS` (default 3600) — objects, chunks, manifests and
  deltas, on every backend — and a recent manifest keeps its chunks alive.
  An object whose age cannot be read is kept.

## Repository Structure

```
.takewhale/
├── config.toml             # Repository configuration
├── HEAD                    # Current branch pointer
├── refs/
│   ├── heads/             # Branch pointers
│   │   ├── main
│   │   └── feature-branch
│   └── tags/              # Tag pointers
│       └── v1.0
├── objects/               # Object database (CAS), two-level hash fanout
│   ├── 5a/91/
│   │   └── b522...        # Blob object
│   └── f3/a5/
│       └── d3c1e8...      # Tree object
└── logs/                  # Reflog (operation history)
    └── HEAD
```

## Performance Considerations

### Object Packing
- Small objects stored individually
- Large objects chunked for streaming
- Frequently accessed objects cached in memory

### Network Optimization
- Object transfer uses HTTP/2 multiplexing
- Parallel object fetch (configurable workers)
- Automatic retry with exponential backoff

### Disk I/O
- Async I/O prevents thread blocking
- Memory-mapped files for large objects
- Sequential writes for optimal SSD performance

## Related Documentation

- [Object Database (ODB)](./odb.md)
- [Content-Addressable Storage](./cas.md)
- [Delta Encoding](./delta-encoding.md)
- [Compression Strategy](./compression.md)
- [Storage Backends](./storage-backends.md)
