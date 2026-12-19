# Environment Variables

All environment variables recognized by Takewhale. Environment variables take precedence over `config.toml` values where both are supported.

## Core Variables

| Variable | Description | Default |
|----------|-------------|---------|
| `TAKEWHALE_REPO` | Override repository root path. Used internally by `-C <path>`. | — |
| `TAKEWHALE_TOKEN` | Bearer token attached to requests against a matching configured remote. | — |
| `TAKEWHALE_API_KEY` | API key (`X-Api-Key` header) attached to requests against a matching configured remote. Mutually exclusive with `TAKEWHALE_TOKEN` (token wins if both set). | — |
| `TAKEWHALE_REPO_NAMESPACE` | Per-repo namespace prefix for object-store layout v2. No "off" value — always resolves to a namespace (falls back to `config.toml` `repo_namespace`, then the sanitized repo-dir basename). | — |
| `TAKEWHALE_NO_KEYRING` | Any value disables OS keychain credential storage/lookup. | unset (keyring used) |

## Author Identity

These override the `[author]` section of `.takewhale/config.toml`. Priority (highest first): `--author` CLI flag → `TAKEWHALE_AUTHOR_NAME`/`TAKEWHALE_AUTHOR_EMAIL` → `config.toml [author]`. `commit` stops with an error if name or email is still missing; set both with `takewhale config set author.name ...` and `author.email ...`.

| Variable | Description |
|----------|-------------|
| `TAKEWHALE_AUTHOR_NAME` | Commit author name (e.g., `"Alice Smith"`) |
| `TAKEWHALE_AUTHOR_EMAIL` | Commit author email (e.g., `"alice@example.com"`) |

## Storage credentials

**Storage credentials come from `.takewhale/config.toml`, not from the
environment — with two exceptions: GCS, and the server's S3 variables.** This section previously listed the
standard `AWS_*` and `AZURE_STORAGE_*` variables as if Takewhale read them. It
does not, and exporting them has no effect: a push will still fail with
"access key cannot be empty" while the shell looks correctly configured.

| Backend | Where credentials come from |
|---------|------------------------------|
| `s3` — including real AWS, MinIO, and other S3-compatible services | **Config file, or on `takewhale-server` the `TAKEWHALE_S3_ACCESS_KEY_ID` / `TAKEWHALE_S3_SECRET_ACCESS_KEY` variables (they win).** `access_key_id` / `secret_access_key` under `[storage]` (backend = "s3"). No IAM-role or instance-profile path. |
| `azure` | **Config file only.** An `auth = { type = ... }` table under `[storage]` — `type` of `account_key`, `connection_string`, `sas`, or `emulator`. |
| `gcs` | `credentials_path` under `[storage]` if set; **otherwise Application Default Credentials**, which do honour `GOOGLE_APPLICATION_CREDENTIALS` and a `gcloud auth application-default login` session. |

Why: both the CLI and the server build every S3-family backend through
`MinIOBackend`, and the AWS path fills its key and secret straight from the
config file, or on the server from the two `TAKEWHALE_S3_*` variables
(`resolve_s3_credentials` in `takewhale-server`, `create_storage_backend` in
`takewhale-cli/src/repo.rs`). The AWS SDK credential chain does exist in
`takewhale-storage/src/b2_spaces_driver.rs`, but `B2SpacesDriver` is only ever
constructed by the Backblaze/Spaces wrapper, so nothing on the AWS path goes
through it. (That module carried an S3 name until 2026-09-18; the name was
the whole reason this kept needing explaining.)

Only GCS (and the server's S3 variables) resolve credentials outside the
config file.

See [Configuration](./config.md) for the full `[storage]` schema.

| Variable | Description |
|----------|-------------|
| `GOOGLE_APPLICATION_CREDENTIALS` | Path to a service-account JSON key. Honoured via ADC when `[storage.gcs].credentials_path` is unset. |

`GCS_EMULATOR_HOST` was previously listed here and is **not read by anything** —
no such name appears in the codebase. The GCS emulator tests use
`STORAGE_EMULATOR_HOST`, which they set themselves, and it is not a supported
user-facing knob.

## Performance Tuning

Takewhale exposes a large set of `TAKEWHALE_*` knobs for tuning push/pull concurrency, chunking, cloud-pack bundling, and storage-backend behavior. The table below is a summary grouped by area; **[`env-knobs.md`](https://github.com/winnyboy5/takewhale-core/blob/main/env-knobs.md) in the repository root is the canonical, exhaustive reference** with per-knob stability status and the release each knob was introduced in.

### Push / Pull / Fetch Concurrency

| Variable | Description | Default |
|----------|-------------|---------|
| `TAKEWHALE_UPLOAD_CONCURRENCY` | Max concurrent chunk PUT requests. | `32` |
| `TAKEWHALE_DOWNLOAD_CONCURRENCY` | Max concurrent chunk GET requests. Two internal defaults, deliberately: `32` on the per-chunk path, `24` on the pack range-GET path. Setting the variable makes both agree. | `32` / `24` |
| `TAKEWHALE_CLONE_OVERLAP` | Write the working tree while chunked media is still downloading, instead of waiting for the last byte. `0` restores the serial path. | `1` (ON) |
| `TAKEWHALE_PUSH_PIPELINE` | Cross-object push pipeline. `0` reverts to the sequential path. | `1` (ON) |
| `TAKEWHALE_PUSH_OBJECT_CONCURRENCY` | Max concurrent object uploads when `PUSH_PIPELINE=1`. | `8` |
| `TAKEWHALE_PUSH_CHUNK_CONCURRENCY` | Per-object chunk upload concurrency; targets ~64 total in-flight PUTs. | computed |
| `TAKEWHALE_PUSH_DEADLINE_SECS` | Overall wall-clock deadline for a single push. | `3600` |
| `TAKEWHALE_PULL_DEADLINE_SECS` | Overall wall-clock deadline for a single pull, fetch or clone, applied to the pack phase and the chunk phase separately. | `3600` |
| `TAKEWHALE_CHUNK_GET_SEND_RETRIES` | Max retries for a chunk GET whose request never completed - connection refused, reset, or reused after the peer closed it. Separate from, and larger than, the retries a 5xx gets: a 503 means the server already exhausted its own storage retries, while a transport failure means nothing was ever established. | `8` |
| `TAKEWHALE_RATE_LIMIT_RETRIES` | Max HTTP 429 retries for a single control-plane request. Relevant when a large push outruns a server-side rate limiter. | `10` |
| `TAKEWHALE_RATE_LIMIT_MAX_WAIT_SECS` | Hard ceiling on a single 429 backoff, however large the server's `Retry-After` is. Bounds the worst case to retries x this value; without it an unbounded `Retry-After` could park a client for hours against a healthy server. | `60` |
| `TAKEWHALE_CONTROL_READ_TIMEOUT_SECS` | Max seconds with no bytes received on a control-plane request before it fails. A READ (inter-byte) timeout, not a total one, so slow-but-progressing transfers are unaffected. Catches a peer that is alive but has stopped answering, which `tcp_keepalive` cannot. `0` disables. | `300` |
| `TAKEWHALE_SHORT_REQUEST_DEADLINE_SECS` | Seconds a short, bodyless control-plane request (e.g. `GET /info/refs`) gets to produce response headers before that attempt is abandoned and retried on a fresh connection. `TAKEWHALE_SHORT_REQUEST_ATTEMPTS` bounded attempts, then one unbounded attempt, so a genuinely slow server still succeeds. `0` disables. | `30` |
| `TAKEWHALE_SHORT_REQUEST_ATTEMPTS` | How many bounded, fresh-connection attempts a short control-plane request gets before falling through to the final unbounded one. Raised from 2 after a campaign measured a stall outliving both attempts, leaving the unbounded one to inherit a third stalled connection and wait out `TAKEWHALE_CONTROL_READ_TIMEOUT_SECS`. `0` is clamped to `1`. | `6` |
| `TAKEWHALE_RETRY_BUDGET_SECS` | Wall-clock budget for retrying one presigned pack PUT or idempotent control request through transport/transient failures, with backoff growing to a 30s ceiling. Replaces a 5-attempt bound that tolerated under four seconds of link trouble. Re-sending is idempotent (content-addressed key). `0` restores the old behaviour. | `120` |
| `TAKEWHALE_CONNECT_TIMEOUT_SECS` | TCP+TLS connect timeout for the control-plane and data-plane clients. Without it a connect to an unreachable peer falls back to the OS default (~21s on Windows), which spends a retry budget on a handful of slow attempts instead of many fast ones. Bounds the connect only; transfers are governed by the read timeouts. `0` restores the OS default. | `10` |
| `TAKEWHALE_LOG` | Tracing filter for the CLI (e.g. `debug`). Unset = silent; logs go to stderr. Takes precedence over `RUST_LOG`. Set this first when a client appears to hang. | unset |
| `TAKEWHALE_STRONG_VERIFY` | `1` runs a full BLAKE3 re-hash verification of pushed chunks after transfer. | `0` (OFF) |
| `TAKEWHALE_PULL_PIPELINE` | Overlap manifest fetches and chunk downloads. | `1` (ON) |
| `TAKEWHALE_PULL_MANIFEST_CONCURRENCY` | Max concurrent manifest fetches when `PULL_PIPELINE=1`. | `8` |
| `TAKEWHALE_RANGE_PARALLEL` | Parallel ranged-GET fan-out for large single-chunk downloads. | `4` |
| `TAKEWHALE_RANGE_PARALLEL_THRESHOLD` | Chunk size above which `RANGE_PARALLEL` kicks in. | `4194304` (4 MiB) |
| `TAKEWHALE_DOWNLOAD_DIRECT_DISABLE` | `1` disables direct presigned-URL downloads, forcing the server proxy. | `0` (OFF) |
| `TAKEWHALE_FETCH_BRANCH_CONCURRENCY` | Max branches fetched in parallel for `fetch --all`. | `4` |
| `TAKEWHALE_FETCH_DOWNLOAD_CONCURRENCY` | Per-branch chunk download concurrency when fetching multiple branches. | computed |
| `TAKEWHALE_STREAM_CHUNK_TO_DISK` | Stream chunk bodies directly to the ODB file instead of buffering in RAM. | `1` (ON) |
| `TAKEWHALE_STORAGE_STREAMING` | Use streaming GET on S3/MinIO instead of a `Vec<u8>` round-trip. Applies to the server's chunk-download handler as well as the client. | `1` (ON) |
| `TAKEWHALE_HTTP_POOL_MAX` | Max idle HTTP connections per host. Keep ≤128 on Windows. | `64` |
| `TAKEWHALE_DECOMPRESS_BLOCKING` | Offload decompression to `spawn_blocking` for chunks ≥ threshold. | `1` (ON) |
| `TAKEWHALE_DECOMPRESS_BLOCKING_THRESHOLD` | Byte size above which decompression is offloaded. | `262144` (256 KiB) |

### Status

| Variable | Description | Default |
|----------|-------------|---------|
| `TAKEWHALE_STAT_CACHE` | `0` turns off the `status` stat cache (`.takewhale/stat-cache`), so every tracked file is re-hashed on each run. Use it if a file edit is ever not reported: on Windows an in-place rewrite that keeps both size and modification time is the known limit. | `1` (ON) |

### Add / Chunking / Delta

| Variable | Description | Default |
|----------|-------------|---------|
| `TAKEWHALE_HASH_PARALLEL` | Parallel mmap-based hashing for files ≥ the streaming threshold. `0` forces sequential. | `1` (ON) |
| `TAKEWHALE_ADD_MAX_INFLIGHT_BYTES` | Global in-flight byte budget for parallel file processing during `add`. | `536870912` (512 MiB) |
| `TAKEWHALE_ADD_COMPRESS_BLOCKING` | Offload add-time chunk compression to `spawn_blocking`. | `1` (ON) |
| `TAKEWHALE_ADD_COMPRESS_BLOCKING_THRESHOLD` | Byte size above which add-time compression is offloaded. | `262144` (256 KiB) |
| `TAKEWHALE_ADD_INFLIGHT_MB` | Byte budget (MiB) for chunk data in flight between the chunk producer and the write workers of one file. | `128` |
| `TAKEWHALE_ADD_COMPRESS_CONCURRENCY` | Process-wide cap on concurrent large-chunk compressions during `add`, shared by every file's workers; bounds zstd level-19 memory on multi-file adds. | CPU cores, clamped 2–16 |
| `TAKEWHALE_CDC_SEED` | Per-repo CDC chunk-boundary seed. Overrides `config.toml` `cdc_seed`. | repo config (`0` legacy) |
| `TAKEWHALE_CODEC_DETECT` | Container-aware codec detection for compression routing. `0` forces `CodecHint::Unknown`. | `1` (ON) |
| `TAKEWHALE_CHUNK_FBX` | Opt-in structure-aware FBX chunking walker (measured net-negative vs. generic CDC; off by design). | unset/`0` (OFF) |
| `TAKEWHALE_CHUNK_BLEND` / `TAKEWHALE_CHUNK_STL` / `TAKEWHALE_CHUNK_PLY` | Structure-aware chunking walkers for `.blend`/STL/PLY. `0` disables each. | `1` (ON) |
| `TAKEWHALE_AUDIO_TIER` | Audio-format chunk tier. `0` disables. | `1` (ON) |
| `TAKEWHALE_CONTAINER_CHUNK_CAP_MB` | Ceiling (MiB) above which container-format chunking is skipped for plain `StreamCDC`. `0` disables the cap. Does not apply to MP4/MOV/M4V/M4A/3GP. | `100` |
| `TAKEWHALE_TENSOR_DELTA` | (0.6.0-rc.1) `1` enables the `.safetensors` fixed-chunk walker and positional XOR-planes (XP) delta against the previous version's chunk at the same offset; falls back to the dictionary delta (ZD) when XP is not accepted, then to a full chunk. | unset/`0` (OFF) |
| `TAKEWHALE_STREAM_CUTS` | (0.6.0-rc.1) On by default; `0` turns it off. Forces chunk cuts at embedded-stream boundaries (PDF `stream`/`endstream`; ZIP local headers) for pdf, ai, fig, sketch, xd, idml, then runs FastCDC inside each segment (segments < 64 KiB merged, up to 256 KiB). Needs `%PDF-` / `PK` magic at offset 0, otherwise declines. Applies to the in-memory and streaming paths; files above `TAKEWHALE_CONTAINER_CHUNK_CAP_MB` (default 100) decline to the usual path. No format change. Measured on a real repo: Figma chain -19% stored, 30 MB PDF -4%, AI/PSD/small PDFs unchanged, add ~10% faster, checkout unchanged. Changing it re-chunks these files once (the first new version after the switch dedups less). | `1` (ON) |
| `TAKEWHALE_VIDEO_CHUNKER` | Frame-aligned chunker for MP4/MOV/M4V/M4A/3GP. `cdc` (or `0`) restores plain content-defined chunking. | frame-aligned (ON) |
| `TAKEWHALE_PHASH` | Perceptual image hashing for delta candidacy. `0` disables hashing and image delta. | `1` (ON) |
| `TAKEWHALE_PHASH_MAX_MB` | Max image size (MiB) perceptual-hashed for delta candidacy. | `64` |
| `TAKEWHALE_SIMILARITY_SEED_MAX_CHUNKS` | Max chunks scanned when seeding delta-candidate similarity search. | `256` |
| `TAKEWHALE_CHUNK_CACHE_BYTES` | Delta-base cache used by `add`: chunks kept decompressed so a similar chunk can be delta-encoded against them. Its real job is reachability: a base still in flight within the same `add` is not in storage yet, so a miss silently stores the chunk in full. With it off, one `add` of 12 similar files stored 29% more (10 deltas lost) — correctness is never affected, storage savings are. Sized to `TAKEWHALE_ADD_INFLIGHT_MB` by default; lowering it below that trades savings on multi-file adds for memory. | `134217728` (128 MiB) |
| `TAKEWHALE_CHUNK_WRITE_CONCURRENCY` | Worker threads for parallel chunk writes during `add`. | `num_cpus` (clamped 2–16) |
| `TAKEWHALE_MEDIA_META` | Show `media: ...` summary lines in `status`. `0` disables. | `1` (ON) |
| `TAKEWHALE_CHECKOUT_PARALLELISM` | Worker threads for parallel checkout. `1` forces the sequential loop. | `num_cpus` (capped at 8) |

### Cloud Packs & Transfer

| Variable | Description | Default |
|----------|-------------|---------|
| `TAKEWHALE_CLOUD_PACKS` | Bundle chunks into cloud packs for push/pull instead of per-chunk transfer. | `1` (ON) |
| `TAKEWHALE_PACK_BYTES` / `TAKEWHALE_PACK_CHUNKS` | Byte and chunk-count caps for cloud pack building. | `64 MiB` / `1024` |
| `TAKEWHALE_PACK_BUILDER_CONCURRENCY` | Concurrent pack-build workers. | `2` |
| `TAKEWHALE_PACK_WORKERS` | Concurrent ODB writes while unpacking an incoming push pack on the server. | `8` |
| `TAKEWHALE_PACK_UPLOAD_CONCURRENCY` | Concurrent pack uploads from the client pack builder. | `8` |
| `TAKEWHALE_PACK_PROXY_BATCH` | Batch small chunk fetches through the server proxy. `0` disables. | `1` (ON) |
| `TAKEWHALE_PACK_RANGE_COALESCE_MAX_GAP` / `TAKEWHALE_PACK_RANGE_COALESCE_MAX_BYTES` | Coalescing thresholds for ranged pack GETs. | `1 MiB` / `8 MiB` |
| `TAKEWHALE_PACK_VERIFY_SPAN_BYTES` | Max bytes one ranged GET covers when the server verifies a pack's contents; adjacent entries share a request but each is still hash-checked individually. | `16 MiB` |
| `TAKEWHALE_REPACK_CHUNKS` | Whether `gc --repack` bundles loose chunks into cloud packs. | `1` (ON) |
| `TAKEWHALE_BATCH_GET_CONCURRENCY` | Server-side semaphore capacity for batched chunk GET requests. | `4` |
| `TAKEWHALE_DISABLE_BATCH_GET` | `1` disables the batch-GET endpoint, forcing per-chunk fallback. | `0` (OFF) |
| `TAKEWHALE_BFS_PARALLELISM` | Parallel BFS width for reachability walks. | `16` |
| `TAKEWHALE_PRESIGN_BATCH` / `TAKEWHALE_PRESIGN_CONCURRENCY` | Batch size and concurrency for presigned-URL requests. | `512` / `64` |
| `TAKEWHALE_REPAIR_EVICT_PACK_ENTRIES` | During `push --repair`, evict stale pack-index entries for repaired objects. | `1` (ON) |
| `TAKEWHALE_BITMAP` | Roaring-bitmap reachability index for `gc`/pack negotiation. `0`/`false`/`off` disables it. | `1` (ON) |

### Cloud Storage Backends

| Variable | Description | Default |
|----------|-------------|---------|
| `TAKEWHALE_MPU_THRESHOLD_BYTES` | Minimum chunk size to use multipart upload. | `16777216` (16 MiB) |
| `TAKEWHALE_MPU_PART_SIZE` | Override the MPU part size for S3/MinIO (must be within [5 MiB, 5 GiB]). | auto-computed |
| `TAKEWHALE_STAGED_UPLOAD` | Use multipart upload for chunks ≥ the threshold. `0` forces single-PUT uploads. | `1` (ON) |
| `TAKEWHALE_AWS_CONNECT_TIMEOUT_SECS` / `TAKEWHALE_AWS_MAX_ATTEMPTS` / `TAKEWHALE_AWS_POOL_IDLE_SECS` / `TAKEWHALE_AWS_POOL_WARM` | AWS SDK connect timeout, retry attempts, pool idle timeout, and startup pool warm count. | `10` / `5` / `90` / `16` |
| `TAKEWHALE_MINIO_MPU_CONCURRENCY` / `TAKEWHALE_MINIO_OP_CONCURRENCY` | Concurrent MinIO MPU creations, and concurrent in-flight `with_retry` operations. | `16` / `64` |
| `TAKEWHALE_AZURE_PUT_BLOCK_CONCURRENCY` | Concurrent block uploads per blob for Azure. | `8` |
| `TAKEWHALE_GCS_UPLOAD_CONCURRENCY` | Upload semaphore capacity for the GCS proxy-path uploader. | `4` |
| `TAKEWHALE_GCS_DISABLE_PRESIGN` | Any value forces GCS transfers through the server proxy, skipping presigned URLs. Required to run the proxy path at all: credentials that cannot sign V4 URLs otherwise fail backend construction rather than downgrading silently. | unset |

### Server (takewhale-server)

| Variable | Description | Default |
|----------|-------------|---------|
| `TAKEWHALE_METRICS_ADDR` | `host:port` to bind the Prometheus metrics endpoint. | unset (metrics server not started) |
| `TAKEWHALE_ALLOW_INSECURE_BIND` | Bypasses the startup refusal to bind a non-loopback host when auth is disabled. | `0` (OFF) |
| `TAKEWHALE_JWT_SECRET` | JWT signing secret. Env wins over config file `jwt_secret` if both set. | none |
| `TAKEWHALE_S3_ACCESS_KEY_ID`, `TAKEWHALE_S3_SECRET_ACCESS_KEY` | Server: S3 credentials. Env wins over `access_key_id` / `secret_access_key` in the repo config, each independently. Missing from both is an error naming both options. | none |
| `TAKEWHALE_STARTUP_PROBE` | Server scans `repos_dir` for repo health at startup. `0` skips it. | `1` (ON) |
| `TAKEWHALE_AUTH_PERSIST` | Persist auth state (users/grants) to disk. `0` keeps auth in-memory only. | `1` (ON) |
| `TAKEWHALE_GRANTS_ENFORCE` | Per-repo permission grants. `0` = off everywhere (flat roles only); `strict` = enforce on every repo, so one with no grants denies instead of falling back; unset = per repo (enforced only on repos that have grants). | unset (per repo) |
| `TAKEWHALE_LOCKS_ENFORCE` | Server rejects pushes that touch paths locked by another user. | `1` (ON) |
| `TAKEWHALE_LOCKS_MAX_COMMITS` | Max commits walked when computing touched paths for lock enforcement. | `1000` |

> **Removed from this table (DC-5).** `TAKEWHALE_APP_*`, `TAKEWHALE_LOG_LEVEL`,
> `TAKEWHALE_METRICS_ENABLED` / `_PORT` — all removed, no such variables —
> `TAKEWHALE_COMPRESSION_ENABLED` / `_LEVEL`, `TAKEWHALE_MAX_CONCURRENCY`,
> `TAKEWHALE_BUFFER_SIZE` and — again, all removed —
> `TAKEWHALE_HTTPS_ENABLED` / `TAKEWHALE_AUTH_ENABLED` were documented here but
> never did anything: they were read only by an env-var overlay on
> `ConfigLoader` that no load path ever called, writing into `[app]`,
> `[observability]`, `[compression]` and `[performance] max_concurrency`
> fields that nothing outside `takewhale-config`'s own tests read either. As of
> v0.4.0 that overlay and those dead config fields have been deleted outright
> (see [`env-knobs.md`](https://github.com/winnyboy5/takewhale-core/blob/main/env-knobs.md#server-app-config-overrides--removed)).
> The server's real settings live in `ServerConfig` (`takewhale-server.toml`),
> a different type these variables never touched.
>
> Set the corresponding key in `takewhale-server.toml` instead. Every variable
> still listed above is read directly by the code that acts on it.

### GC / Housekeeping

| Variable | Description | Default |
|----------|-------------|---------|
| `TAKEWHALE_GC_REFLOG_HORIZON_DAYS` | Reflog entries older than this stop being GC roots. `0` disables reflog roots. | `90` |
| `TAKEWHALE_GC_GRACE_SECS` | Prune grace period: gc refuses to collect unreachable objects written this recently, because rooting is racy against a concurrent writer. `0` disables the protection. Applies to loose objects, chunks, manifests and deltas on every backend. An object whose age cannot be read is kept, with a warning. | `3600` |
| `TAKEWHALE_NO_AUTO_GC` | Any value disables auto-gc for the current invocation. | unset (auto-gc ON) |
| `TAKEWHALE_REFLOG_MAX` | Max reflog entries retained per ref. | `1000` |
| `TAKEWHALE_SIGN` / `TAKEWHALE_SIGN_KEY` | Sign tags with SSH/ed25519 (`tag -a`), and the key path to sign/verify with. | `0` (OFF) / `~/.ssh/id_ed25519` |

## Observability

| Variable | Description | Default |
|----------|-------------|---------|
| `RUST_LOG` | Log **filter** for the server (e.g. `takewhale=debug`). The CLI prefers `TAKEWHALE_LOG`. | `takewhale_server=debug,tower_http=debug,takewhale_storage=warn` |
| `TAKEWHALE_LOG_FORMAT` | Log **output format** for either binary: `full`, `pretty`, `compact` or `json`. Overrides `log_format` in `takewhale-server.toml`; the CLI's `--log-format` flag wins over it. An unrecognised value is an error. | `full` (server), `pretty` (CLI) |

> `RUST_LOG_FORMAT` was documented here and in two other places and was
> read by no code at any point. Use `TAKEWHALE_LOG_FORMAT`.

### Log Filter Examples

```bash
# Show all debug logs
export RUST_LOG=debug

# Show debug for takewhale only, info for everything else
export RUST_LOG=takewhale=debug,info

# Show trace for a specific crate
export RUST_LOG=takewhale_versioning=trace

# Machine-readable logs, for a build agent or render-farm job
takewhale --log-format json add file.psd
TAKEWHALE_LOG_FORMAT=json takewhale add file.psd   # same switch, via the environment
```

## Cargo / Build (Development)

| Variable | Description |
|----------|-------------|
| `CARGO_TERM_COLOR` | Force color output: `always`, `never`, `auto` |
| `RUST_BACKTRACE` | Enable Rust backtraces: `1` or `full` |

## Integration Test Variables

Used by the CI integration test job and local integration testing:

| Variable | Value for local testing |
|----------|------------------------|
| `AWS_ACCESS_KEY_ID` | `minioadmin` |
| `AWS_SECRET_ACCESS_KEY` | `minioadmin` |
| `AWS_ENDPOINT_URL` | `http://localhost:9000` |
| `AWS_REGION` | `us-east-1` |
| `AZURE_STORAGE_CONNECTION_STRING` | `DefaultEndpointsProtocol=http;AccountName=devstoreaccount1;AccountKey=Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==;BlobEndpoint=http://localhost:10000/devstoreaccount1;` |
The GCS emulator tests set `STORAGE_EMULATOR_HOST` themselves in-process
(`crates/takewhale-storage/tests/gcs_emulator_tests.rs`) rather than reading it
from the shell — `GCS_EMULATOR_HOST` is not read by anything and does not
need to be exported for local testing, despite CI setting it as a workflow
env var.

See [Development Setup](../contributing/development.md#integration-tests-requires-docker) for running integration tests locally.

## Precedence Summary

For each setting, Takewhale resolves values in this order (first match wins):

1. CLI flag (e.g., `--author "Name <email>"`)
2. Environment variable (e.g., `TAKEWHALE_AUTHOR_NAME`)
3. Repository config (`.takewhale/config.toml`)
4. Built-in default

## See Also

- [Configuration Reference](./config.md) — `config.toml` file format
- [Storage Backend Configuration](../guides/storage-config.md) — backend-specific setup
