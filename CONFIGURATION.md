# Takewhale Configuration Reference

Complete reference for configuring the Takewhale **client** (`.takewhale/config.toml`) and the Takewhale **server** (`takewhale-server.toml`), plus the operational environment variables that sit on top of both. Version: 0.8.0-rc.1.

All facts below were verified directly against the source (`crates/takewhale-config/src/schema.rs`, `crates/takewhale-server/src/config.rs`, `crates/takewhale-server/src/main.rs`, `crates/takewhale-cli/src/repo.rs`, and related read-sites) rather than assumed. Where a setting is defined but not actually wired to any runtime behavior, that is called out explicitly rather than left implied.

---

# Part 1 — Client: `.takewhale/config.toml`

## File location

```
<repo-root>/.takewhale/config.toml
```

Edit values with `takewhale config set <key> <value>`; `takewhale config schema` lists every settable key with its type and default.

Created by `takewhale init` / `takewhale clone`. All sections are optional in the file itself — any key not present falls back to its Rust-side default (`#[serde(default)]` in `schema.rs`). Loading goes through `Config::load()` (`Config::load` in `crates/takewhale-config/src/schema.rs`), which parses the TOML directly. An environment-variable overlay (`apply_env_overrides` / `load_with_overrides`) used to exist in `takewhale-config` with no caller outside its own tests; it has been removed as of v0.4.0, along with the fourteen `TAKEWHALE_APP_*`/`TAKEWHALE_COMPRESSION_*`/etc. env vars it alone read (see [`env-knobs.md`](env-knobs.md#server-app-config-overrides--removed)).

## Minimal example

```toml
[author]
name = "Alice Smith"
email = "alice@example.com"
```

## Full example (as written by `takewhale init`)

`takewhale init` writes every section below, so the file is not sparse in practice even though every key is optional:

```toml
cdc_seed = 4891203847502938471
repo_namespace = "my-project"
layout_version = 2
repo_id = "a1b2c3d4..."
config_version = 4

[storage]
backend = "filesystem"
base_path = "./.takewhale/objects"
create_dirs = true
sync = false
file_permissions = "0644"

[performance]

[author]
name = "Alice Smith"
email = "alice@example.com"

[remotes.origin]
url = "http://media-server.example.com/my-project"

[protected_branches.main]
prevent_deletion = true

[custom]
```

> **`config_version = 4` (2026-09-18) removed `[app]`, `[observability]`,
> `[observability.metrics]`, `[security]`, `[security.rate_limiting]`,
> `[performance.cache]` and `performance.buffer_size`.** Twenty-four keys, none
> of which had a read site anywhere outside `takewhale-config` itself. An older
> config is migrated automatically on first load — the original is kept at
> `config.toml.bak` and the dead sections are dropped from the rewritten file.
> Nothing needs to be done by hand.
>
> **Unknown keys are now rejected rather than ignored.** Before v4 a typo such
> as `cors_orgins` parsed, validated, reported success and did nothing, which
> is indistinguishable from a key that was removed and from one that never
> existed. `[custom]` is the sanctioned place for keys the schema does not
> define; anything there is preserved untouched.

---

## Top-level — repository identity & layout

Written once at `takewhale init` / `clone`; not meant to be hand-edited.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `cdc_seed` | u64 | `0` | Per-repo content-defined chunking seed. Generated at `init`, propagated to clones via protocol capabilities. `0` reproduces legacy unseeded chunk boundaries (pre-existing repos). |
| `repo_namespace` | string \| absent | *(derived)* | Per-repo storage namespace (layout v2): every object key is prefixed `<repo_namespace>/` so one bucket/root can host multiple repos. Absent on pre-v2 repos (falls back to a sanitized repo-dir basename). Never change it after init — existing keys would be orphaned. |
| `layout_version` | u32 | `1` if the field is absent from the file; new repos get `CURRENT_LAYOUT_VERSION` (`2`) | Physical storage layout version (`1` = flat pre-namespace, `2` = namespaced + hash fanout). Mirrored in the storage root's `LAYOUT` marker; a mismatched client fails fast. |
| `repo_id` | string \| absent | *(generated)* | Unique repo identifier recorded in the `LAYOUT` marker so a namespace collision between independent repos is a hard error instead of a silent key-space merge. |
| `config_version` | u32 | `0` if absent | `config.toml` schema version, migrated automatically by `MigrationManager` on load (distinct from `layout_version`). |

## `[author]` — author identity

Used when creating commits, merges, annotated tags and reverts. Can also be set user-wide in the single TOML file `~/.takewhaleconfig` (home is `HOME`, then `USERPROFILE`) with `takewhale config set author.name "..." --global`.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `name` | string \| absent | absent | Display name on commits. `commit`, `merge`, annotated `tag`, `revert` and `pull`'s merge commit refuse with `author_missing` until both name and email are set (flag > `TAKEWHALE_AUTHOR_NAME` env var > repository `[author].name` > user-wide `[author].name`). `lock create` and `unlock` refuse too (`unlock --force` needs no identity). Nothing is guessed from `$USER`. |
| `email` | string \| absent | absent | Email address on commits. |

## `[storage]` — storage backend

Selected with the `backend` key. All backend-specific fields sit **directly under `[storage]`** alongside `backend` — there is no nested `[storage.s3]`/`[storage.filesystem]` table. `StorageConfig` is a Rust enum tagged on `backend`, so exactly one backend's fields apply per repo.

### Local filesystem (default)

```toml
[storage]
backend = "filesystem"
base_path = "./data"
create_dirs = true
sync = false
file_permissions = "0644"
```

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `backend` | string | `"filesystem"` | Must be `"filesystem"`. |
| `base_path` | string | `"./data"` | Storage root directory. A relative path resolves against the repository root; `init` writes `.takewhale/objects`. |
| `create_dirs` | bool | `true` | Auto-create directories. |
| `sync` | bool | `false` | Sync writes to disk (slower, safer). |
| `file_permissions` | string | `"0644"` | Octal file permission string. |

### Amazon S3 (also used for S3-compatible services, e.g. MinIO)

```toml
[storage]
backend = "s3"
bucket = "my-bucket"
region = "us-east-1"
endpoint = "http://localhost:9000"   # MinIO / non-AWS S3-compatible endpoint
prefix = ""
access_key_id = "AKIA..."
secret_access_key = "..."
```

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `backend` | string | — | Must be `"s3"`. |
| `bucket` | string | — | **Required.** S3 bucket name. The bucket must already exist. Takewhale never creates one. |
| `region` | string | — | **Required.** AWS region. |
| `access_key_id` | string \| absent | absent | **Required in practice** — see below. |
| `secret_access_key` | string \| absent | absent | **Required in practice** — see below. |
| `endpoint` | string \| absent | absent | Custom endpoint — set this to point at MinIO or another S3-compatible service (e.g. `http://localhost:9000`). |
| `prefix` | string | `""` | Object key prefix. |

**Where the credentials come from.** The `takewhale` CLI reads them from this file only:
`create_storage_backend` (`takewhale-cli/src/repo.rs`) passes
`access_key_id`/`secret_access_key` straight through, and there is no IAM-role or
instance-profile path. `MinIOBackend::new_with_prefix` rejects an empty key
("access key cannot be empty").

**`takewhale-server` also reads the environment**, and the environment wins:
`TAKEWHALE_S3_ACCESS_KEY_ID` and `TAKEWHALE_S3_SECRET_ACCESS_KEY`. Each is resolved
on its own (environment, then the file), for every served S3 repository, the
startup probe and `takewhale-server storage-test`. If a credential is in neither
place the server says so and names both options. The log names where each came
from, never the value. Prefer the environment for services and containers so the
secret stays out of the file. `AWS_ACCESS_KEY_ID` and friends are still not read.

- Secrets set through `takewhale-server init --storage s3 --storage-secret-stdin` are
  written to the server config, which `init` makes owner-only on Unix. On the CLI
  side, `.takewhale/config.toml` holds them in clear text and Takewhale warns when
  it is world-readable. Since 0.8.0-rc.1 every save keeps config.toml owner-only
  (mode 0600 on Unix, an owner-only ACL on Windows); the warning still fires for a
  file you made world-readable yourself. Treat both files as secrets.
- CLI automation that has credentials in the environment must **render** them into
  `config.toml` rather than exporting them (this project's QA harness does).

> **Permissions.** The S3 credentials need `s3:GetObject`, `s3:PutObject`,
> `s3:DeleteObject` and `s3:ListBucket` on the bucket. Without `s3:ListBucket`,
> S3 answers 403 (not 404) for a key that does not exist, so a missing file
> looks like a refusal. A refused request is reported as refused, with its
> status and code, and no longer as a missing file.

> **Not supported, despite appearing in earlier revisions of this document:**
> `encryption` and `encryption_algorithm` under `[storage]`. There are no such
> fields on `S3Storage` and no server-side-encryption code on any S3 path. The
> storage structs reject unknown keys, so a config carrying these keys fails to
> load with a TOML parse error rather than silently doing nothing. For
> encryption that is real, see at-rest encryption (`takewhale key`), which
> encrypts object contents before they ever reach the bucket.

### Azure Blob Storage

```toml
[storage]
backend = "azure"
container = "media-container"
prefix = ""
auth = { type = "account_key", account_name = "mystorageaccount", account_key = "..." }
```

Credentials sit in a tagged `auth` block (`config_version` 3+). Variants:
`account_key` (`account_name` + `account_key`), `connection_string` (`value`),
`sas` (`account_name` + `token`), `emulator` (no fields, local Azurite). The
pre-v3 flat form is migrated automatically on first open; ambiguous or empty
flat configs fail with a message naming the replacement block. The backend
runs on Apache OpenDAL; presign is Service SAS from the account key. OpenDAL
hardcodes an SAS service version Azurite rejects, so presigned URLs cannot be
exercised against the emulator — verified as an emulator-only gap; real Azure
accepts the same SAS (see `crates/takewhale-storage/src/azure.rs`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `backend` | string | — | Must be `"azure"`. |
| `container` | string | — | **Required.** Blob container name. |
| `prefix` | string | `""` | Blob path prefix. |
| `auth` | table | — | **Required (config_version 3+).** Tagged block: `type = "account_key"` (`account_name` + `account_key`), `type = "connection_string"` (`value`), `type = "sas"` (`account_name` + `token`), or `type = "emulator"` (no fields, local Azurite). No environment-variable override exists for any of these — same config-file-only rule as S3. |

### Google Cloud Storage

```toml
[storage]
backend = "gcs"
bucket = "my-gcs-bucket"
project_id = "my-gcp-project"
prefix = ""
# credentials_path, or Application Default Credentials
```

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `backend` | string | — | Must be `"gcs"`. |
| `bucket` | string | — | **Required.** GCS bucket name. The bucket must already exist. |
| `project_id` | string | — | **Required.** GCP project ID. |
| `credentials_path` | string \| absent | absent | Path to service-account JSON key (prefer `GOOGLE_APPLICATION_CREDENTIALS`/ADC). |
| `prefix` | string | `""` | Object prefix. |

There is also a `"multi"` backend variant (`MultiBackendStorage`: `primary`, `replicas`, `backends`) defined in the schema; it is not covered further here as it is not part of the verified request scope for this document.

---

## Compression — not configurable

There is no `[compression]` section as of v0.4.0. It was removed from `schema.rs`: the keys it held (`enabled`, `algorithm`, `level`, `min_size`) were informational only — nothing outside `takewhale-config` itself ever read `config.compression.*`, and `SmartCompressor` (in `takewhale-versioning`) makes its algorithm/level choice purely from file type.

**Automatic algorithm selection by file type** (always active, not configurable):
- Already-compressed formats (JPEG, MP4, ZIP, DOCX, InDesign): stored as-is (`none`)
- PSD, AI, PDF: `zstd` at `Default` level (3); output larger than input is stored raw
- Raw formats, 3D models: `zstd` at `Best` level (19)
- Text, JSON, TOML: `brotli` at `Default` level (9; `zstd` above 500 MB)
- ML checkpoints: `zstd` at `Fast` level (1)

**Differences between versions (ZP) have no setting.** `takewhale gc --repack` stores older versions as differences from the next newer version. There is no config key or environment variable for it. It runs only with `gc --repack`, never on `add` or auto-gc.

---

## `[performance]` — performance tuning

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `upload_concurrency` | usize \| absent | `None` | Client-side parallel chunk-upload concurrency override. Precedence: `TAKEWHALE_UPLOAD_CONCURRENCY` env var, then this key, then an internal default of 32. Read in `crates/takewhale-cli/src/commands/push.rs`. |
| `download_concurrency` | usize \| absent | `None` | Client-side parallel chunk-download concurrency override. Precedence: `TAKEWHALE_DOWNLOAD_CONCURRENCY` env var, then this key, then an internal default of 32 (per-chunk path) or 24 (pack range-GET path). |
| `pack_workers` | usize \| absent | `None` | Server-side concurrent pack-write worker override. Precedence: `TAKEWHALE_PACK_WORKERS` env var, then this key, then an internal default of 8. |

Those three are the whole table. Each is an `Option` with an env var and an
internal default behind it, which is why an empty `[performance]` is the normal
state of a freshly initialised repository.

There is no `max_concurrency` or `chunk_write_concurrency` TOML key as of v0.4.0 — both were removed from `schema.rs` as dead knobs. Chunk-write concurrency is still controllable: `TAKEWHALE_CHUNK_WRITE_CONCURRENCY` is read directly by the chunked-write worker pool (`crates/takewhale-versioning/src/odb/chunks.rs`, two read sites, falling back to `num_cpus`) and remains live — see [`env-knobs.md`](env-knobs.md).

### Removed in `config_version` 4

`[performance.cache]`, `performance.buffer_size`, `[app]`, `[observability]`,
`[observability.metrics]`, `[security]` and `[security.rate_limiting]` are gone.
They were parsed and validated by `takewhale-config` and **read by nothing**, so
each one looked like a setting and was not. `[performance.connection_pool]` and
`[performance.timeouts]` never existed on this schema at any version; they were
being silently discarded by serde.

Where the real setting lives, for the ones that sound load-bearing:

| Removed | The thing that actually works |
|---|---|
| `[security] cors_origins` | `cors_allowed_origins` in `takewhale-server.toml` (Part 2) |
| `[security.rate_limiting]` | `enable_rate_limiting` / `rate_limit_rps` / `rate_limit_burst`, same file |
| `[security] tls_cert_path` / `tls_key_path` | `tls_cert_path` / `tls_key_path` in `takewhale-server.toml` |
| `[security] api_key` | `[remotes.<name>].api_key`, or `TAKEWHALE_API_KEY` |
| `[security] auth_enabled` | `enable_auth` in `takewhale-server.toml` |
| `[observability]` logging | `RUST_LOG` on the server; `TAKEWHALE_LOG` on the CLI (Part 3) |
| `[observability.metrics]` | `TAKEWHALE_METRICS_ADDR` (Part 3) |
| `[performance.cache]` | nothing — no cache implementation was ever written |
| `[performance] buffer_size` | nothing — no read site ever existed |
| `[performance.connection_pool]` / `[timeouts]` | the transport env knobs in [`env-knobs.md`](env-knobs.md) |
| `[app]` | nothing — a per-repo config has no application to name and no port to bind |

`encryption_at_rest` and `encryption_key_path` were removed the same way on
2026-08-17. At-rest encryption is per repository via `takewhale key init`; the
server side is `[encryption]` in `takewhale-server`'s own config.

---

## `[custom]` — your own keys

```toml
[custom]
studio_pipeline_id = "vfx-42"
```

Free-form. Takewhale never interprets anything here, and — unlike every removed
key above — it never pretends to. This is where a key goes now that unknown
keys at any other position are an error.

---

## `[remotes.<name>]` — remote repositories

```toml
[remotes.origin]
url = "http://media-server.example.com/my-project"

[remotes.backup]
url = "http://backup-server.example.com/my-project"
```

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `url` | string | — | **Required.** Remote server URL. |
| `fetch` | string \| absent | `url` | Fetch URL if different from `url`. |
| `push` | string \| absent | `url` | Push URL if different from `url`. |
| `default_fetch` | — | — | Accepted and ignored (removed; dropped on the next save). |
| `token` | string \| absent | absent | JWT bearer token for this remote. Stored in plaintext when written by hand or by `config set remotes.<name>.token`; reading it triggers a world/group-readable-file warning. |
| `api_key` | string \| absent | absent | API key for this remote. Same plaintext-storage caveat as `token`; `token` wins if both are set. |

**Credential resolution precedence** (verified in `crates/takewhale-cli/src/repo.rs`, function `resolve_credentials_tiered`, used by every remote command — fetch, pull, push, clone, download, lock):

```mermaid
flowchart LR
    A["takewhale needs a<br/>credential for a remote"] --> B{"TAKEWHALE_TOKEN or<br/>TAKEWHALE_API_KEY set?"}
    B -->|"Yes"| C["Use env credential"]
    B -->|"No"| D{"remotes.name.token<br/>or api_key in config.toml?"}
    D -->|"Yes"| E["Use config credential"]
    D -->|"No"| F{"OS keychain entry<br/>for this origin?<br/>(skip with TAKEWHALE_NO_KEYRING)"}
    F -->|"Yes"| G["Use keychain credential"]
    F -->|"No"| H["No credential"]
    E -.->|"cache after success"| KC["OS keychain<br/>(keyed by origin)"]
    G --> I{"401 response?"}
    I -->|"Yes"| J["Invalidate keychain entry, retry"]
```

`takewhale remote add --token` (or `--token-stdin`) keeps the token in the OS keychain, not in this file; with `TAKEWHALE_NO_KEYRING` set it fails with `keychain_unavailable`. A `token` written by hand or by `config set remotes.<name>.token` is stored in plain text and used as the second credential tier.

On a successful request, `remember_credentials` writes a credential taken from the config file into the OS keychain (unless `TAKEWHALE_NO_KEYRING` is set) so subsequent commands resolve from the faster keychain tier. A credential taken from `TAKEWHALE_TOKEN` or `TAKEWHALE_API_KEY` is never copied there, so a script or CI job cannot overwrite your own saved sign-in.

---

## `[branches.<name>]` — branch tracking

```toml
[branches.main]
remote = "origin"
merge = "refs/heads/main"
```

Set automatically by `takewhale push -u origin main`. Rarely edited manually.

## `[protected_branches.<name>]` — branch protection

```toml
[protected_branches.main]
prevent_deletion = true
```

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `prevent_deletion` | bool | `true` | Block branch deletion. |

Protection blocks deleting and renaming the branch; it does not block force pushes. Server-side force-push protection is planned. A `prevent_force_push` key in an older config is accepted and ignored.

---

# Part 2 — Server: `takewhale-server.toml`

Every key in `ServerConfig` (`ServerConfig` in `crates/takewhale-server/src/config.rs`), `#[serde(deny_unknown_fields)]` — an unrecognized key or section (including a `[storage]` table, see below) fails config load with a parse error rather than being silently ignored.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `port` | u16 | `3000` | HTTP listen port. |
| `host` | string | `"127.0.0.1"` | Bind address. |
| `repos_dir` | path | `"./repos"` | Directory containing served repositories. |
| `enable_tls` | bool | `false` | Enable HTTPS/TLS. Requires the binary to be built with the `tls` Cargo feature — `enable_tls = true` on a non-`tls` build fails at boot rather than silently serving plain HTTP. |
| `tls_port` | u16 | `3443` | HTTPS listen port (when `enable_tls = true`). |
| `tls_cert_path` | path \| absent | absent | TLS certificate (PEM). Required unless `tls_self_signed`. |
| `tls_key_path` | path \| absent | absent | TLS private key (PEM). Required unless `tls_self_signed`. |
| `tls_self_signed` | bool | `false` | Generate a self-signed certificate for `localhost` at boot (development only). |
| `tls_min_version` | `"1.2"` \| `"1.3"` \| absent | `"1.3"` | Minimum TLS protocol version to accept. Escape hatch for TLS 1.2-only clients/proxies; any other value fails config load. |
| `encryption.enabled` | bool | `false` | Server-side at-rest encryption switch: accept escrowed repository keys and permit encrypted repositories. Off by default; absent from existing configs, which parse unchanged. |
| `encryption.master_key_path` | path \| absent | absent | File holding the server's master key, which wraps every repository key it stores. Required when `encryption.enabled = true`. |
| `enable_auth` | bool | `false` | Enable JWT/API-key authentication. |
| `jwt_secret` | string \| absent | absent | Required when `enable_auth = true` (or set via `TAKEWHALE_JWT_SECRET`, which takes precedence — see Part 3). |
| `default_storage` | table \| absent | absent | Where repositories created through `POST /admin/repos` (and `takewhale remote repos create`) keep their objects, unless the request names its own. Absent means each repo keeps its own filesystem storage. A table with a `backend` key of `"s3"`, `"gcs"` or `"azure"` plus that backend's fields; see [Default storage for new repositories](#default-storage-for-new-repositories) below. Holds credentials when set, so keep the file private; the server logs its config with secrets redacted (the JWT secret included). |
| `allow_open_registration` | bool | **`false`** | Whether `POST /auth/register` is open to anonymous callers. Only meaningful when `enable_auth = true`. **Defaulted to `true` until 2026-09-18, and was wired to nothing at all** — setting it to `false` had no effect, so an anonymous caller could register on any fresh authenticated server, receive `Role::Read`, and read every repository through the no-grants fallback. It is now both wired and closed by default; bootstrap with `takewhale-server admin create`, or set `true` explicitly to restore open signup. |
| `log_format` | string | `"full"` | Log output format: `"full"` (tracing's default single-line form, what this server has always emitted), `"pretty"`, `"compact"` or `"json"`. `TAKEWHALE_LOG_FORMAT` overrides it. An unrecognised value is a hard startup error, not a silent fallback. `RUST_LOG` controls the filter and is unaffected. |
| `presigned_url_ttl_seconds` | u64 | `43200` (12 h) | TTL for presigned PUT URLs issued for direct-to-bucket uploads. Lower this if your cloud credentials use short-lived STS sessions. |
| `enable_rate_limiting` | bool | `false` | Enable request rate limiting. |
| `rate_limit_rps` | u64 | `1000` | Requests per second, when rate limiting is enabled. Sized for bulk media transfer (roughly one request per chunk on a push), not for browsing — an earlier `10` here caused 429 storms on ordinary pushes. |
| `rate_limit_burst` | u32 | `2000` | Burst allowance, when rate limiting is enabled. |
| `auth_store_dir` | path \| absent | *(resolved)* | Directory for `users.jsonl`/`api_keys.jsonl`. When unset, resolves to a sibling `auth/` directory next to `repos_dir` (`resolved_auth_store_dir`) — e.g. `repos_dir = "./repos"` → `./auth`. |
| `cors_allowed_origins` | array \| absent | absent (no CORS layer at all) | Allowed CORS origins, exact match (e.g. `"https://app.example.com"`). When unset, the server adds **no** CORS layer and emits no CORS headers — this is stricter than "allow none with headers present." |
| `verify_content_on_complete` | bool | `true` | Server-enforced BLAKE3 content verification of presigned uploads — chunk completion (`POST /:repo/chunks/complete`) and pack registration (`POST /:repo/packs/complete`). Verification runs in the **background**; pushes do not wait for it. See below. |

### How verification works, and what it costs (measured 2026-07-30)

Presigned uploads go client→bucket directly, so the server never sees those bytes.
The only way it can check them is to read them back — and doing that *synchronously*
was unaffordable.

**Measured on real S3:** a 1 GB push with synchronous verification was still
unfinished after 42 minutes, having verified 569 MiB at an aggregate **0.226 MiB/s**
— 33× slower than the ~7.5 MiB/s upload it accompanies, extrapolating to **~12.6
hours for a 10 GB push** against ~20 minutes without.

The cost was **contention, not bandwidth**. The client uploads packs concurrently, so
N `complete_pack` requests each pulled a whole 64 MiB pack back over the same link at
once. Throughput decayed monotonically as they piled up; the final pack, running
alone, was **45× faster**:

| pack | size | elapsed | throughput |
|---|---|---|---|
| 1 | 65.0 MiB | 1147.8 s | 0.057 MiB/s |
| 4 | 66.0 MiB | 1461.2 s | 0.045 MiB/s |
| 8 | 65.7 MiB | 2021.0 s | 0.032 MiB/s |
| **9 (alone)** | 37.1 MiB | **25.4 s** | **1.458 MiB/s** |

**So verification no longer blocks the push.** `complete_pack` writes a durable
`.pending` marker, registers the pack, and returns; a background worker verifies it
under a serialising semaphore (`TAKEWHALE_PACK_VERIFY_PACK_CONCURRENCY`, default 1 —
queueing for one shared link beats fighting over it). Push cost returns to upload
speed.

Two separate knobs, easy to confuse because until 2026-08-20 they shared one name:

| Variable | Axis | Default |
|---|---|---|
| `TAKEWHALE_PACK_VERIFY_PACK_CONCURRENCY` | how many **packs** verify at once | 1 |
| `TAKEWHALE_PACK_VERIFY_CONCURRENCY` | range-reads **inside one pack** | 16 |
| `TAKEWHALE_PACK_VERIFY_BUDGET_SECS` | wall-clock ceiling for one verify attempt | 300 |

Raising the pack axis is the intuitive cure for "my clone is stuck waiting on
verification" and it is the wrong one: measured 2026-08-20 against live GCS,
16 permits turned a 512 MB clone from **131 s into 2042 s** (15.5x worse), because
concurrent whole-pack read-backs thrash the one shared link — the same effect the
table above shows at 9-in-flight.

The budget is what actually protects a clone. A pack whose read *trickles* rather
than stops cannot be caught by a no-progress deadline: on 2026-08-20 one pack took
2628 s for 21 entries (~8 KB/s) while holding the single verify permit, and a clone
blocked behind it for 44 minutes. On breach the pack is parked (nothing
quarantined, no URL minted) so the remaining packs are not held hostage.

**Reads are never speculative**, which is what makes that safe:

| Read path | Behaviour for an **unverified** pack | For a **verified** pack |
|---|---|---|
| `download_chunk` | verifies the requested slice inline (bytes already in hand) | serves directly |
| `batch_get_pack_chunks` | same inline slice check | serves directly |
| `presign_pack_downloads` | **declines to mint** — returns no URL immediately, and starts verification in the background | **mints immediately, zero added cost** |

`presign_pack_downloads` will not mint for an unverified pack because once a URL
is minted the server is permanently out of that request path — there is no
revocation, only expiry (`presigned_url_ttl_seconds`, default 12 h).

**It declines rather than waits** (changed 2026-09-08). It previously verified
the whole pack inline and then minted; that wait is bandwidth-dependent work
sitting under a fixed client timeout (`TAKEWHALE_CONTROL_READ_TIMEOUT_SECS`,
300 s), and every pack of a freshly pushed repo is unverified while packs verify
one at a time. A clone died on exactly that cliff — the server logged the request
and never a response, and the client gave up 300.005 s later. Returning "no URL"
is this endpoint's existing contract for "fetch it through the proxy", and the
proxy verifies every chunk inline before serving it, so **nothing unverified
reaches the client either way**; the check simply moves onto the read the client
was going to do anyway, instead of paying for a second full read of the payload
first. Verification is still started, just not awaited, so the pack becomes
mintable shortly after the first clone touches it.

A pack is unverified only for the short window between push and the background
worker finishing, so in steady state every pull mints immediately and **media
keeps travelling client↔bucket directly in both directions**.

**Crash safety.** The `.pending` marker is written *before* the manifest and is the
source of truth: marker present ⇒ unverified. A crash mid-verification leaves the
marker, and the startup sweep re-queues that pack rather than silently trusting it.
An unreadable marker is logged and the pack left unverified — it never prevents boot.

**Turning it off** drops back to existence-only checks, which accept any bytes under
a claimed id: a client holding `repo:write` could poison the store, and nothing would
notice until someone reconstructed the file. There is no longer a performance reason
to disable it.

**Always on regardless of this setting:** the proxy upload path
(`PUT /:repo/chunks/:id`) verifies unconditionally. That check is free — the server
already holds those bytes in memory.


### No `[storage]` section here

Storage backend configuration is **per-repo**, living in each served repository's own `.takewhale/config.toml` under `[storage]` (see Part 1). `takewhale-server.toml` has no `[storage]` table — including one would fail to parse due to `deny_unknown_fields`. The one server-level storage setting is `default_storage`, described next.

### Default storage for new repositories

By default a repository created through the admin API (`POST /admin/repos`, or `takewhale remote repos create`) keeps its objects in its own folder under `repos_dir`. Set `default_storage` to make new repositories use a cloud bucket instead. A repository created with an explicit `storage` in the request keeps that one; existing repositories are not changed.

```toml
[default_storage]
backend = "s3"            # "s3", "gcs" or "azure"
bucket = "my-media-bucket"
region = "us-east-1"
endpoint = "http://localhost:9000"   # only for MinIO and other S3-compatible services
prefix = ""               # optional folder inside the bucket
access_key_id = "..."
secret_access_key = "..."
```

Omit the two keys only if the server has `TAKEWHALE_S3_ACCESS_KEY_ID` and `TAKEWHALE_S3_SECRET_ACCESS_KEY` set; otherwise creation fails with an error naming both options. The standard AWS credential sources are not read. GCS takes `bucket`, `project_id` and an optional `credentials_path` (a service-account JSON file; without it Application Default Credentials are used). Azure takes `container`, an optional `prefix` and an `auth` table, for example `auth = { type = "account_key", account_name = "...", account_key = "..." }` or `auth = { type = "connection_string", value = "..." }`. Azure support is in preview.

You do not have to write this by hand. `takewhale-server init` takes `--storage s3|gcs|azure` and the `--storage-*` flags below, with secrets on stdin only, and `takewhale-server storage-test` checks the credentials before you rely on them:

| Flag | Applies to | Meaning |
|------|-----------|---------|
| `--storage <KIND>` | all | `filesystem` (default, nothing is written), `s3`, `gcs` or `azure` |
| `--storage-bucket <NAME>` | s3, gcs | Bucket name (required for both) |
| `--storage-region <REGION>` | s3 | Region (default `us-east-1`) |
| `--storage-endpoint <URL>` | s3 | S3-compatible endpoint such as MinIO or R2 |
| `--storage-prefix <PREFIX>` | all cloud | Optional folder inside the bucket or container |
| `--storage-container <NAME>` | azure | Container name (required) |
| `--storage-account <NAME>` | azure | Storage account name (required with an account key) |
| `--storage-project <ID>` | gcs | Google Cloud project ID (required) |
| `--storage-secret-stdin` | all cloud | Read credentials from stdin as `name=value` lines |

With `--storage-secret-stdin` the lines are `access-key-id` and `secret-access-key` (S3, both or neither), `credentials-path` (GCS), or `connection-string` or `account-key` (Azure; a connection string wins if both are given). When `--admin-password-stdin` is also used, the password is the first line and the `name=value` lines follow. Secrets are never accepted as flags, so they stay out of shell history and process lists.

```bash
# Check an S3 or MinIO bucket without changing any config
printf 'access-key-id=KEY\nsecret-access-key=SECRET\n' | \
  takewhale-server storage-test --storage s3 --storage-bucket media \
    --storage-endpoint http://localhost:9000 --storage-secret-stdin
# prints {"ok":true} and exits 0, or {"ok":false,"error":"..."} and exits 1
```

`storage-test` writes a small probe object, reads it back and deletes it. It needs `--storage s3`, `gcs` or `azure`.

**Deleting a repository does not delete its cloud data.** `DELETE /admin/repos/:name` (and `takewhale remote repos delete`) reports `storage_retained: true` when the repository's objects live in a bucket, and leaves them there. Remove them in the bucket to reclaim the space.

### Config discovery

- Default config path is `takewhale-server.toml` in the process's current working directory.
- If that default path is missing, the server falls back to built-in defaults and logs a warning (`ServerConfig::load`) — first-run operators still get a working (loopback, no-auth) server.
- If an explicit path is given via `-c`/`--config` and that file is missing, the server **errors out** instead of silently using defaults — this prevents an operator from thinking S3/TLS/auth config is wired in when it isn't.

### CLI-argument overrides

`takewhale-server` (`crates/takewhale-server/src/main.rs:21-42`) accepts:

| Flag | Overrides |
|------|-----------|
| `-p`, `--port <PORT>` | `port` |
| `--host <HOST>` | `host` |
| `--data-dir <PATH>` | `repos_dir` |
| `-c`, `--config <PATH>` | which config file is loaded (default `takewhale-server.toml`) |
| `--exit-on-stdin-eof` | not a setting: shut down gracefully when standard input closes, so a parent program (the desktop app) can stop the server on any OS by closing the pipe |

CLI flags are applied after the config file is loaded, so they win over whatever the file says.

---

# Part 3 — Environment Variables

## Precedence rule

Where both an environment variable and a TOML key configure the same thing, **the environment variable wins**, e.g. `TAKEWHALE_JWT_SECRET` overrides `jwt_secret` (server logs a warning if both are set and different). Client credential resolution has its own precedence — see [`[remotes.<name>]`](#remotesname--remote-repositories) above: `TAKEWHALE_TOKEN`/`TAKEWHALE_API_KEY` > `remotes.<name>.token`/`.api_key` in config.toml > OS keychain. The **keychain is checked last** because it is a write-through cache, not a source of truth (`resolve_credentials_tiered` in `takewhale-cli/src/repo.rs`); `TAKEWHALE_NO_KEYRING` skips that tier entirely. This matches the flowchart in Part 1 — an earlier revision of this sentence had the keychain ahead of config.toml, which was backwards.

## Operational environment variables

| Variable | Default | Effect |
|----------|---------|--------|
| `TAKEWHALE_JWT_SECRET` | unset | Server: JWT signing secret, used when `enable_auth = true`. Wins over the config file's `jwt_secret` key (warns if both set). Required — from either source — when auth is enabled. |
| `TAKEWHALE_S3_ACCESS_KEY_ID` / `TAKEWHALE_S3_SECRET_ACCESS_KEY` | unset | Server: S3 credentials for served repositories and the default storage. Win over `access_key_id` / `secret_access_key` in the repo config, each independently. Neither place set is an error that names both. |
| `TAKEWHALE_ALLOW_INSECURE_BIND` | unset | Server: set to `1` to allow binding a non-loopback host with `enable_auth = false`. Without it, the server refuses to start in that combination. |
| `TAKEWHALE_METRICS_ADDR` | unset (metrics endpoint off) | Server: set to `host:port` (e.g. `127.0.0.1:9090`) to start a separate Prometheus `/metrics` listener at boot. Invalid `host:port` logs an error and leaves metrics disabled. |
| `TAKEWHALE_STARTUP_PROBE` | on (any value except `"0"`) | Server: validates every served repo's storage backend at boot before accepting traffic (up to 4 concurrent probes). Set to `0` to skip. |
| `TAKEWHALE_STARTUP_PROBE_TIMEOUT_SECS` | `90` | Server: wall-clock budget for the whole startup probe above. Raised from an original `30` after two false-failure incidents against slow-but-alive MinIO/GCS backends; junk or `0` falls back to the default rather than disabling the probe (`startup_probe_timeout_secs`). |
| `TAKEWHALE_TOKEN` | unset | Client: bearer token, highest-precedence credential source for talking to a remote. |
| `TAKEWHALE_API_KEY` | unset | Client: API-key credential (`X-Api-Key` header), checked after `TAKEWHALE_TOKEN`. Mutually exclusive with it (the token wins). |
| `TAKEWHALE_NO_KEYRING` | unset | Client: when set (any value), skips the OS-keychain credential tier entirely on both read and write. |
| `TAKEWHALE_REPO` | unset | Client: repo root override, set internally by `-C <path>`/some multi-step commands (rebase, merge, stash, cherry-pick) to guard the working repo across `.await` points. Not generally meant to be set by hand. |
| `TAKEWHALE_AUTHOR_NAME` | unset | Client: author name for new commits/locks/tags/merges. Precedence: `--author` flag > this env var > repository `[author].name` > user-wide `[author].name` (`~/.takewhaleconfig`). `commit`, `merge`, annotated `tag` and `revert` refuse without both name and email (`author_missing`). |
| `TAKEWHALE_AUTH_PERSIST` | on (any value except `"0"`) | Server: persist auth state (`users.jsonl`, `api_keys.jsonl`) to `auth_store_dir`. Set to `0` to force in-memory-only auth (no load, no save) — a persistence failure is otherwise a hard error. |
| `TAKEWHALE_GRANTS_ENFORCE` | per-repo (repos with no grants recorded fall back to flat roles — backward-compat) | Server: enforce per-repo access grants. `0` disables enforcement everywhere (flat roles only). `strict` forces per-repo enforcement everywhere, including a repo with no grants recorded (denies rather than falling back). |
| `TAKEWHALE_LOCKS_ENFORCE` | on (any value except `"0"`) | Server: enforce file-lock checks on push. Set to `0` to disable. |
| `TAKEWHALE_LOCKS_MAX_COMMITS` | `1000` | Server: lock enforcement fails open (allows the push) if the pushed commit range exceeds this many commits — bounds the cost of the tree-diff walk. |
| `TAKEWHALE_GC_GRACE_SECS` | `3600` | Client: how recently an object must have been written to be spared by `gc`. `0` turns the protection off (a data-loss risk with concurrent writers). It also delays freeing the chunks of large files that `gc --repack` stored as differences: a later `gc` frees them once they are older than this. |
| `TAKEWHALE_DELTA_ENABLED` | on | Client: `0` or `false` turns delta compression off for `add`, and for the temp chunk store `push` builds when it re-chunks large versions that `gc --repack` stored as differences. It cannot turn delta on past `--no-delta`. |
| `TAKEWHALE_CDC_SEED` | the repo `cdc_seed` | Client: overrides the chunk-boundary seed inside the chunker, for `add` and for the push re-chunk alike. Keep it the same across runs: a different seed re-chunks the same bytes differently. |
| `TAKEWHALE_SIGN` | off | Client: when `1`, `true` or `on` (case-insensitive), sign new annotated tags with SSHSIG (namespace `takewhale-tag`) using the key from `TAKEWHALE_SIGN_KEY`. |
| `TAKEWHALE_SIGN_KEY` | unset | Client: path to the SSH private key used for tag signing when `TAKEWHALE_SIGN` is enabled. Default: `~/.ssh/id_ed25519` (`%USERPROFILE%\.ssh\id_ed25519` on Windows). |
| `RUST_LOG` | `takewhale_server=debug,tower_http=debug,takewhale_storage=warn` (server); unset (CLI) | Log **filter**, both binaries. The server passes it to `EnvFilter`. The CLI reads `TAKEWHALE_LOG` first and falls back to `RUST_LOG` (`tracing_filter_from_env` in `takewhale-cli/src/main.rs`) — an earlier revision of this row claimed the CLI initialized no subscriber and read neither, which was wrong on both counts. |
| `TAKEWHALE_LOG` | unset | Client: log filter, checked before `RUST_LOG`. Set this first when a client appears to hang — `debug` surfaces the protocol-layer tracing that is otherwise invisible. |
| `TAKEWHALE_LOG_FORMAT` | `full` (server), `pretty` (CLI) | Log **output format**, both binaries: `full`, `pretty`, `compact`, `json`. Overrides `log_format` in `takewhale-server.toml`; the CLI's `--log-format` flag wins over it. An unrecognised value is a hard error, not a silent fallback. Distinct from the filter above. |

The full performance/tuning catalog (chunking, compression, upload/download concurrency, pack workers, retry/backoff, timeouts, etc.) lives in [`env-knobs.md`](env-knobs.md) and [`book/src/reference/environment.md`](book/src/reference/environment.md) — this table covers only the operational (auth/bind/metrics/locking/signing) set, not the performance-tuning knobs.

---

## Unverifiable / not independently confirmed

- The exact default `layout_version` shown in the "top-level identity" table (`1` when the field is absent, `2` for new repos) is derived from `default_layout_version()` and `CURRENT_LAYOUT_VERSION` in `schema.rs`; I did not additionally trace every migration path that might touch it.
