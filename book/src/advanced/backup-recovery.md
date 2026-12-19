# Backup and Recovery

Strategies for backing up Takewhale repositories and recovering from failures.

## What to Back Up

A Takewhale repository consists of:

```
.takewhale/
├── objects/          # Content-addressable object store, namespaced per repo:
│                     #   objects/<namespace>/objects/<h0:2>/<h2:4>/<hash>  (chunks, trees, commits, blobs)
│                     #   objects/<namespace>/manifests/<oid>               (chunk manifests, postcard format)
├── refs/             # Branch and tag references (refs/heads, refs/remotes, refs/tags)
├── logs/             # Reflog (logs/HEAD, logs/refs/heads/<branch>) — needed to recover deleted branches
├── HEAD              # Current branch pointer
├── index             # Staging area
└── config.toml       # Repository configuration
```

There is no top-level `manifests/` or `stats/` directory — manifests live inside
`objects/` as `manifests/<oid>` keys in the same object store, and repository
statistics are computed on demand, not persisted
(`crates/takewhale-cli/src/repo.rs:534-550`, `crates/takewhale-server/src/handlers/chunks.rs:286`).

The `objects/` directory is the most important — it contains all file content. `refs/` and `logs/` are smaller but required for correct operation.

---

## Backup Strategies

### 1. Full Repository Archive (Local)

The simplest backup: archive the entire `.takewhale/` directory.

```bash
# Create timestamped backup
tar czf takewhale-backup-$(date +%Y%m%d-%H%M%S).tar.gz .takewhale/

# Verify backup integrity
tar tzf takewhale-backup-*.tar.gz | head -20
```

Schedule daily backups with cron:

```bash
# /etc/cron.d/takewhale-backup
0 2 * * * /usr/bin/tar czf /backups/takewhale-$(date +%Y%m%d).tar.gz /path/to/repo/.takewhale/
```

### 2. Push to a Remote (Recommended)

The safest backup is a live remote that always has the latest state:

```bash
# Configure a backup remote (different server or cloud account)
# In .takewhale/config.toml:
[remotes.origin]
url = "http://primary-server.example.com/my-project"

[remotes.backup]
url = "http://backup-server.example.com/my-project"

# Push to both
takewhale push origin main
takewhale push backup main
```

For cloud storage backends, the provider handles redundancy. S3 and Azure Blob have 99.999999999% (11 nines) durability by default.

### 3. Sync to Cloud Storage

If you use a local filesystem backend and want to also back up to cloud storage, sync the `.takewhale/objects/` directory:

```bash
# Sync to S3
aws s3 sync .takewhale/objects/ s3://my-backup-bucket/takewhale-objects/

# Sync to Google Cloud Storage
gsutil -m rsync -r .takewhale/objects/ gs://my-backup-bucket/takewhale-objects/
```

### 4. Incremental Backup

Because Takewhale uses content-addressable storage, objects are immutable once written. Incremental backup is straightforward — only new files need to be copied:

```bash
# rsync is efficient: only copies new objects
rsync -av --checksum .takewhale/objects/ backup-host:/backup/takewhale-objects/
```

---

## Before Critical Operations

Always verify repository integrity and create a backup before major operations:

```bash
# Verify integrity
takewhale fsck

# Create safety snapshot
tar czf .takewhale-backup-$(date +%Y%m%d-%H%M%S).tar.gz .takewhale/

# Proceed with operation
takewhale rebase main
```

---

## Recovery Procedures

### Restore from Archive

```bash
# Remove damaged repository
rm -rf .takewhale/

# Restore from backup
tar xzf takewhale-backup-20260101-020000.tar.gz

# Verify restored repo
takewhale fsck
takewhale log --oneline -5
```

### Restore from Remote

If your local repository is damaged but the remote is intact:

```bash
# Re-clone from remote
takewhale clone http://media-server.example.com/my-project my-project-restored
cd my-project-restored
takewhale fsck
```

### Repair Corrupt Objects

Takewhale's fsck can attempt automatic repair:

```bash
# Check what's damaged
takewhale fsck

# Attempt repair
takewhale fsck --repair

# If objects are missing, fetch from remote
takewhale fetch
takewhale fsck
```

If the remote has the correct objects, a fetch followed by fsck will usually restore a damaged local repository.

### Recover Deleted Branch

Deleted branches may still be reachable via the reflog:

```bash
# Show recent ref history
takewhale reflog

# The deleted branch's last commit will appear
# Recreate the branch
takewhale branch create recovered-branch <commit-hash>
```

### Lost-Found Recovery

If objects become dangling (unreferenced) after a failed operation, `fsck
--lost-found` lists them — it does not write anything to disk. There is no
`.takewhale/lost-found/` directory; nothing in the codebase creates one
(confirmed: no `"lost-found"` path anywhere in `crates/`). The dangling
objects are still present in `objects/` (fsck does not delete them); use
`--lost-found` to see their OIDs, then inspect or re-attach them with
`takewhale show <oid>` / `takewhale branch create`:

```bash
# List dangling objects (printed to stdout, not saved anywhere)
takewhale fsck --lost-found
```

---

## Disaster Recovery Plan

For production environments managing large media repositories:

1. **Regular pushes** to a remote on a different server or cloud provider
2. **Daily archives** of `.takewhale/` directory stored offsite
3. **Weekly `takewhale fsck`** to detect corruption early
4. **Monthly restore test** — actually restore from backup to confirm it works
5. **Document recovery procedures** for your team

---

## Estimating Backup Size

The backup size equals the repository's stored object size. Check with:

```bash
du -sh .takewhale/objects/   # includes manifests — they live under objects/, not a separate dir
du -sh .takewhale/   # total
```

For cloud backends, the objects are already stored remotely — only the `.takewhale/refs/`, `.takewhale/HEAD`, and `.takewhale/config.toml` need local backup (these are typically a few KB).

---

## See Also

- [takewhale fsck](../cli/fsck.md) — repository integrity verification
- [takewhale verify](../cli/verify.md) — verify specific objects
- [takewhale gc](../cli/gc.md) — garbage collection before backup
- [Storage Backend Configuration](../guides/storage-config.md)
