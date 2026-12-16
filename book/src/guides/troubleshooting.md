# Troubleshooting

Common issues and solutions for Takewhale.

## Push / Upload Issues

### "Direct upload to storage backend unreachable; switching to server-proxy upload"

This warning appears during `takewhale push` when the **presigned URL fast path** is unavailable from your machine. The push still completes via the server-proxy route — it is slower but correct.

**Affected backends:** AWS S3, MinIO, Backblaze B2, DigitalOcean Spaces.  
**Not affected:** local filesystem. GCS fails backend construction (with an actionable error) instead of downgrading when it cannot sign; Azure SAS errors are caught server-side.

The fast path lets the client upload chunk bytes directly to the storage bucket, bypassing the Takewhale server. It requires the client machine to have direct HTTPS access to the bucket endpoint.

**Common causes and fixes:**

| Cause | Fix |
|---|---|
| Bucket has a VPC-only policy (production default) | Expected on prod — proxy path is correct. No action needed. |
| Corporate / ISP firewall blocks outbound S3 HTTPS | Use the proxy path (already the fallback). Or open egress to `*.s3.<region>.amazonaws.com:443`. |
| S3 bucket policy restricts by IP | Add your machine's public IP: `aws s3api put-bucket-policy` with `aws:SourceIp` condition. |
| MinIO behind private network | Ensure the repo's `[storage] endpoint` in `.takewhale/config.toml` points to a host the client can reach, or use the proxy path. (There is no `TAKEWHALE_STORAGE_ENDPOINT` env var — storage settings are config-file only.) |

**To verify connectivity from your machine:**
```bash
# Should return 403 (auth required) — means network is reachable
curl -I https://<your-bucket>.s3.<region>.amazonaws.com/
# "Could not connect" or timeout means network is blocked
```

A 403 response confirms network connectivity is fine; the bucket policy is restricting direct uploads. A connection error means egress is blocked.

**To check your public IP (for IP-allowlist policies):**
```bash
curl ifconfig.me
```

If direct uploads are not needed from your environment, the proxy fallback is fully supported and transparent — no configuration change is required.

---

## Repository Corruption

### `takewhale fsck` reports errors

Run a full verification to identify the issue:

```bash
takewhale fsck
```

If corruption is found, attempt repair:

```bash
takewhale fsck --repair
```

If objects are missing, check if they exist in the remote and fetch them:

```bash
takewhale fetch
takewhale fsck
```

### Repository is inaccessible after system crash

```bash
# Verify integrity first
takewhale fsck

# If OK, run GC to clean up any partial writes
takewhale gc

# If corrupt, attempt repair
takewhale fsck --repair
```

### "Not a takewhale repository" in a valid repo

This usually means the current directory is not inside a Takewhale repository, or the `.takewhale/` directory was deleted.

```bash
# Check where Takewhale expects the repo root
ls .takewhale/

# Use -C to point to the repo explicitly
takewhale -C /path/to/repo status
```

The `TAKEWHALE_REPO` environment variable can also override the repo path:

```bash
export TAKEWHALE_REPO=/path/to/repo
takewhale status
```

---

## Network Errors

### Push / pull fails with connection error

```bash
# Verify the remote URL is correct
takewhale remote -v

# Test connectivity
curl -v http://media-server.example.com/healthz
```

Check the remote URL in `.takewhale/config.toml`:

```toml
[remotes.origin]
url = "http://media-server.example.com/my-project"
```

### S3 upload fails with "Access Denied"

Credentials come from `.takewhale/config.toml` — **not** from the environment (`takewhale-server` also reads `TAKEWHALE_S3_ACCESS_KEY_ID` / `TAKEWHALE_S3_SECRET_ACCESS_KEY`).
Exporting `AWS_ACCESS_KEY_ID` and friends does nothing, so if that is what you
tried, the shell will look correctly configured while the push keeps failing.
Check the file:

```toml
[storage]
backend = "s3"
bucket = "my-media-bucket"
region = "us-east-1"
access_key_id = "AKIA..."
secret_access_key = "..."
```

Common causes, in the order worth checking:

1. `access_key_id` / `secret_access_key` absent from `[storage]` — the backend
   refuses to start with "access key cannot be empty".
2. Keys present but belonging to an identity without `s3:PutObject` on the
   bucket or prefix.
3. `region` not matching the bucket's actual region (SigV4 signs over region,
   so a mismatch reads as an auth failure rather than a routing one).
4. A misspelled key name. Takewhale rejects unknown keys in `[storage]`, so
   `acces_key_id` stops the load with an unknown-field error naming the key.

For MinIO or other S3-compatible services, the `endpoint` key is what
distinguishes them from real AWS — it belongs in the same `[storage]` block,
not in the environment:

```toml
endpoint = "http://localhost:9000"
```

### Azure Blob upload fails

`AZURE_STORAGE_CONNECTION_STRING`, `AZURE_STORAGE_ACCOUNT` and
`AZURE_STORAGE_KEY` are not read. The credential is a tagged `auth` table in
`.takewhale/config.toml`:

```toml
[storage]
backend = "azure"
container = "my-container"
auth = { type = "connection_string", value = "DefaultEndpointsProtocol=https;AccountName=...;AccountKey=...;EndpointSuffix=core.windows.net" }
```

If the error names the "removed flat format", the config still has
`account_name` / `account_key` directly under `[storage]`; move them inside an
`auth` block as above.

### Push times out on large files

Large files can take time to upload. Raise the transfer budgets:

```bash
# Data-plane read timeout: the gap allowed between received bytes (default 300s).
TAKEWHALE_DATA_READ_TIMEOUT_SECS=1800
# Wall-clock budget for retrying a single pack PUT (default 120s).
TAKEWHALE_RETRY_BUDGET_SECS=300
```

These are environment variables, not config keys. `[performance.timeouts]` was
accepted in `config.toml` until v0.4.0 but never read by anything; it was removed
in that release, so raising values there had no effect.

---

## Performance Issues

### `takewhale add` is slow

By default, `takewhale add` uses all CPU cores. If your system is under memory pressure:

```bash
# Limit parallelism
takewhale add --jobs 4 assets/

# Disable parallelism (for debugging)
takewhale add --no-parallel assets/
```

Check if files are being re-compressed unnecessarily. Pre-compressed formats (JPEG, MP4, ZIP, InDesign) should be stored without re-compression — verify with:

```bash
RUST_LOG=takewhale_compression=debug takewhale add file.jpg
```

### `takewhale log` is slow in large repos

Run garbage collection to build the commit graph:

```bash
takewhale gc
```

### Clone or pull is slow

If the remote is on S3, increase upload concurrency:

```bash
TAKEWHALE_UPLOAD_CONCURRENCY=32    # parallel chunk uploads (default 32)
TAKEWHALE_DOWNLOAD_CONCURRENCY=32  # parallel chunk downloads (default 32; 24 on the pack range-GET path)
TAKEWHALE_HTTP_POOL_MAX=64         # idle connections kept per host (default 64)
```

Equivalent `config.toml` keys exist for the first two
(`[performance] upload_concurrency` / `download_concurrency`). There is no
`max_concurrency` key and no `[performance.connection_pool]` section — both were
removed in v0.4.0 because nothing read them.

---

## Common Command Issues

### `takewhale status` crashes on empty repo

This was fixed in the current release. If you see a crash, ensure you are running the latest binary:

```bash
takewhale --version
```

An empty repo correctly shows:

```
On branch: main (no commits yet)
```

### `takewhale add --all` says "no files"

`--all` collects all files recursively from the repo root. Ensure you are inside a Takewhale repository:

```bash
takewhale -C /path/to/repo add --all
```

### `takewhale log -3` not recognized

Use the `-n` flag directly, or upgrade to the latest binary which preprocesses `-N` shorthand:

```bash
takewhale log -n 3    # always works
takewhale log -3      # works in current release
```

### `takewhale commit` uses wrong author name

The priority chain for author identity is:

1. `--author "Name <email>"` CLI flag
2. `TAKEWHALE_AUTHOR_NAME` / `TAKEWHALE_AUTHOR_EMAIL` env vars
3. `[author]` section in `.takewhale/config.toml`
4. `[author]` section in your user-wide `~/.takewhaleconfig`

### "author identity is not configured" (`author_missing`)

`commit`, `merge`, annotated `tag`, `revert` and the merge commit made by `pull` stop with this error when name or email is still missing. Takewhale does not guess from `$USER`. Set both once for every repository:

```bash
takewhale config set author.name "Your Name" --global
takewhale config set author.email you@example.com --global
```

`lock create` and `unlock` raise it too (`unlock --force` needs no identity). In the desktop app, a dialog asks once for save, merge, tag, revert and lock, and stores the identity user-wide.

Set your identity in config:

```toml
[author]
name = "Alice Smith"
email = "alice@example.com"
```

Or via environment:

```bash
export TAKEWHALE_AUTHOR_NAME="Alice Smith"
export TAKEWHALE_AUTHOR_EMAIL="alice@example.com"
```

---

## File Format Issues

### WAV file produces too many chunks

This was a known bug (WAV was routed to the AVI/RIFF chunker) and is fixed in the current release. Verify:

```bash
takewhale --version
```

### STL / USDZ / PLY detected as "Unknown"

These 3D formats are now detected correctly in the current release. If you see "Unknown" for a supported format, check your binary version.

Supported 3D extensions: `stl`, `obj`, `fbx`, `glb`, `gltf`, `ply`, `dae`, `abc`, `3ds`, `usd`, `usda`, `usdc`, `usdz`.

### AI / InDesign files inflate in size after add

AI and InDesign (`.indd`) files are PDF containers with embedded compressed streams. InDesign files are stored as-is; AI files get zstd, and any output larger than the input is stored as-is instead, so neither can grow beyond a few header bytes. A size jump after `add` comes from new content, not compression.

---

## Storage Backend Issues

### MinIO: "bucket does not exist"

Create the bucket first:

```bash
mc mb myminio/media-bucket
```

Or set `create_dirs = true` in config for the filesystem backend.

### GCS: authentication fails

Set the credentials path:

```bash
export GOOGLE_APPLICATION_CREDENTIALS=/path/to/service-account.json
```

For local testing with the fake-gcs-server emulator, Takewhale's own GCS
integration tests set `STORAGE_EMULATOR_HOST` (for the Google SDK's benefit)
rather than reading it as a documented user-facing knob:

```bash
export STORAGE_EMULATOR_HOST=http://localhost:4443
```

`GCS_EMULATOR_HOST` is not read anywhere in the codebase — setting it has no effect.

---

## Debug Logging

Enable detailed logs to investigate any issue:

```bash
# All Takewhale logs
RUST_LOG=takewhale=debug takewhale add file.psd

# Specific crate
RUST_LOG=takewhale_versioning=trace takewhale add file.psd

# Machine-readable logs, for collection rather than reading
TAKEWHALE_LOG=debug takewhale --log-format json status
```

---

## See Also

- [takewhale fsck](../cli/fsck.md) — full repository verification
- [takewhale gc](../cli/gc.md) — garbage collection and repair
- [takewhale verify](../cli/verify.md) — verify specific objects
- [Configuration Reference](../reference/config.md)
- [Environment Variables](../reference/environment.md)
