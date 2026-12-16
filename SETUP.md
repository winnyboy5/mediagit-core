# Takewhale Setup Guide

Takewhale is a standalone version-control system for media files — not built
on Git internals, but a purpose-built VCS with chunk-level deduplication,
BLAKE3-addressed objects, and pluggable storage backends (local filesystem,
AWS S3, Azure Blob, GCS, MinIO). It ships two binaries: `takewhale` (the
client) and `takewhale-server` (an optional HTTP(S) server for push/pull
collaboration). Current release: **0.8.0-rc.1**.

## Which track am I?

```mermaid
flowchart TD
    A["Start"] --> B{"Installing/running<br/>takewhale-server for a team,<br/>or building from source?"}
    B -->|"Installing / running server"| C["Track A — Operators"]
    B -->|"Building Takewhale itself,<br/>running the test suite"| D["Track B — Developers"]
    A --> E{"Just using Takewhale solo?"}
    E -->|"Yes"| F["No server needed —<br/>init/add/commit/log work locally"]
```

- **Track A — Operators**: you want to install Takewhale and/or run
  `takewhale-server` to host repositories for a team. Start there.
- **Track B — Developers**: you're building Takewhale itself from source,
  running the test suite, or working against the local dev harness.
  Start there instead.

You don't need a server at all to use Takewhale solo — `takewhale init`,
`add`, `commit`, `log`, etc. work entirely locally against `.takewhale/`. The
server is only needed for `push`/`pull`/`clone`/`fetch` against a shared repo.

---

## Track A — Operators (self-hosting)

### 1. Install

**Pre-built binaries (recommended).** Each GitHub Release archive bundles
both the `takewhale` client and the `takewhale-server` binary, plus a
`.sha256` checksum file:

| Platform | Archive |
|----------|---------|
| Linux x86_64 | `takewhale-0.8.0-rc.1-x86_64-linux.tar.gz` |
| Linux ARM64 | `takewhale-0.8.0-rc.1-aarch64-linux.tar.gz` |
| macOS Intel | `takewhale-0.8.0-rc.1-x86_64-macos.tar.gz` |
| macOS Apple Silicon | `takewhale-0.8.0-rc.1-aarch64-macos.tar.gz` |
| Windows x86_64 | `takewhale-0.8.0-rc.1-x86_64-windows.zip` |

Download from [GitHub Releases](https://github.com/winnyboy5/takewhale-core/releases).

**Linux / macOS — one-liner install script:**
```bash
curl -fsSL https://raw.githubusercontent.com/winnyboy5/takewhale-core/main/install.sh | sh
```

The script installs only the `takewhale` client. For `takewhale-server`,
download the archive and copy `takewhale-server` out of it.

**Linux x86_64 — manual:**
```bash
curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-linux.tar.gz \
  | tar xz -C /usr/local/bin
```

**Windows x86_64 (PowerShell):**
```powershell
Invoke-WebRequest -Uri "https://github.com/winnyboy5/takewhale-core/releases/download/v0.8.0-rc.1/takewhale-0.8.0-rc.1-x86_64-windows.zip" -OutFile takewhale.zip
Expand-Archive takewhale.zip -DestinationPath "$env:LOCALAPPDATA\Takewhale\bin"
# Add to PATH:
[Environment]::SetEnvironmentVariable("Path", "$env:Path;$env:LOCALAPPDATA\Takewhale\bin", "User")
```

This gives you both `takewhale.exe` and `takewhale-server.exe` in the same
archive — no separate download for the server.

**Package managers.** Packaging sources live in the repo under `packaging/`:
- `packaging/apt/build-deb.sh` — builds a `.deb`
- `packaging/chocolatey/takewhale.nuspec` — Chocolatey package spec (Windows)
- `packaging/homebrew/takewhale.rb` — Homebrew formula (macOS/Linux)

These are build recipes, not hosted package feeds — check the repo's release
notes/README for whether a published package index exists yet before
assuming `apt install takewhale` or `brew install takewhale` work out of the box.

**Docker.** The image is built from the root `Dockerfile`: a `debian:bookworm-slim`
base with `takewhale` and `takewhale-server` copied in from
`docker-binaries/${TARGETARCH}/` (populated by CI, not built from source in
the image). The `ENTRYPOINT` is `takewhale` (the CLI, default `CMD ["--help"]`)
— to run the server instead, override the entrypoint:

```bash
docker pull ghcr.io/winnyboy5/takewhale-core:0.8.0-rc.1
docker run --rm ghcr.io/winnyboy5/takewhale-core:0.8.0-rc.1 takewhale --version

# Run the server (override entrypoint), mounting a host dir for repo data:
docker run --rm -p 3000:3000 -v $(pwd)/repos:/data \
  --entrypoint takewhale-server \
  ghcr.io/winnyboy5/takewhale-core:0.8.0-rc.1 --data-dir /data
```

### 2. Minimal server

Running `takewhale-server` with no arguments and no config file works — it
boots on built-in defaults and logs a warning:

```bash
takewhale-server
# WARN No config file at 'takewhale-server.toml'; using built-in defaults
#      (port=3000, host=127.0.0.1, auth=off, rate_limit=off)
```

Defaults: `port = 3000`, `host = 127.0.0.1`, `repos_dir = ./repos`, auth off,
rate limiting off.

Config file discovery: the server looks for `takewhale-server.toml` in the
current working directory. If that exact default filename is missing, it
silently falls back to defaults (with the warning above). If you pass an
**explicit** path via `-c`/`--config` and that file doesn't exist, the
server hard-errors instead of falling back — this is deliberate, so a typo'd
`--config` path can't silently boot on defaults while you think your S3/TLS
config is loaded.

CLI flags override the config file:

| Flag | Overrides |
|------|-----------|
| `-p`, `--port <PORT>` | `port` |
| `--host <HOST>` | `host` |
| `--data-dir <PATH>` | `repos_dir` |
| `-c`, `--config <PATH>` | config file path (default `takewhale-server.toml`) |

```bash
takewhale-server --port 8080 --host 0.0.0.0 --data-dir /srv/takewhale/repos
```

### 3. Production server config

`takewhale-server.toml` uses `deny_unknown_fields` — any key it doesn't
recognize (including a `[storage]` section, which is a **repo-level**
concept, not a server one) causes a hard parse error at boot. Only the keys
below are valid at the top level:

```toml
# Network
port = 3000
host = "0.0.0.0"

# Repository storage root — each subdirectory here is a served repo
repos_dir = "./repos"

# TLS (requires the server binary built with the `tls` Cargo feature,
# which is ON by default — see Track B)
enable_tls = false
tls_port = 3443
tls_cert_path = "/etc/takewhale/cert.pem"
tls_key_path = "/etc/takewhale/key.pem"
tls_self_signed = false   # dev convenience: generate a self-signed cert instead
tls_min_version = "1.3"   # default; "1.2" is the escape hatch for old clients/proxies.
                          # An unrecognized value is a hard boot error, not a fallback.

# Authentication
enable_auth = true
jwt_secret = "replace-with-a-long-random-secret"   # or set TAKEWHALE_JWT_SECRET instead
allow_open_registration = false                    # default (closed). Set true to let anonymous callers
                                                   # POST /auth/register (they get the Read role).
                                                   # Only read when enable_auth = true
presigned_url_ttl_seconds = 43200                  # 12h; TTL for direct-to-bucket upload URLs
auth_store_dir = "./auth"                          # default: sibling `auth/` dir next to repos_dir

# Rate limiting. These ARE the defaults — do not lower them casually. A push is
# roughly one request per chunk, so the 10/20 this example used to show turned
# every real push into a 429 storm (see the comment above
# `default_rate_limit_rps` in crates/takewhale-server/src/config.rs).
enable_rate_limiting = true
rate_limit_rps = 1000
rate_limit_burst = 2000

# CORS — omit entirely to add no CORS layer (no CORS headers emitted at all)
cors_allowed_origins = ["https://app.example.com"]

# Server-side verification of presigned uploads at chunk/pack completion.
# Defaults to true. Presigned bytes go client→bucket directly, so this is the
# only point the server can check them; turning it off drops to existence-only
# checks, which accept any bytes under a claimed id. Verification runs in the
# background, so it is off the push critical path.
verify_content_on_complete = true

# At-rest encryption of stored objects. Off by default; absent from existing
# config files, which parse unchanged. `master_key_path` is required when
# enabled — it wraps every repository key the server escrows.
[encryption]
enabled = false
master_key_path = "/etc/takewhale/master.key"   # 64 hex chars or 32 raw bytes
```

There is intentionally **no `[storage]` section** in this file — storage
backend configuration is per-repo, not per-server (see §6).

### 4. Auth bootstrap

The `init` wizard sets up auth end-to-end in one step — config, JWT secret,
and the first admin user:

```bash
takewhale-server init --enable-auth
# wizard prompts for host/port/data-dir and the first admin's
# username/email/password; writes takewhale-server.toml with a random
# JWT secret, registration defaults CLOSED, rate limiting enabled
```

Non-interactive (e.g. scripted/CI provisioning):

```bash
# The password comes from the environment, never a flag: a command-line
# argument is visible in `ps` (world-readable on most systems) and is kept
# in shell history long after the bootstrap that needed it.
TAKEWHALE_ADMIN_PASSWORD='a-strong-password' \
takewhale-server init --non-interactive --enable-auth \
  --admin-username alice --admin-email alice@example.com
```

A program that wants to avoid the environment as well can pipe the password in
with `--admin-password-stdin` (it needs `--non-interactive`, and wins over
`TAKEWHALE_ADMIN_PASSWORD`). The same `init` also takes `--storage s3|gcs|azure`
with `--storage-*` flags to make new repositories use a cloud bucket; see
[Default storage for new repositories](CONFIGURATION.md#default-storage-for-new-repositories).

Then start the server and log in from the client:

```bash
takewhale-server --config takewhale-server.toml
takewhale auth login --server https://host   # prompts for username + masked password
```

When run inside a repository, `auth login` also records the authenticated
identity as that repo's commit author (config `[author]` name/email), so your
commits are attributed to your account without a separate `takewhale config`
step. A `--author` flag or `TAKEWHALE_AUTHOR_*` env var still takes precedence.

```mermaid
sequenceDiagram
    participant Op as Operator
    participant Init as takewhale-server init
    participant Srv as takewhale-server
    participant User as Client user
    participant KC as OS keychain

    Op->>Init: takewhale-server init --enable-auth
    Init-->>Op: takewhale-server.toml + JWT secret + first admin
    Op->>Srv: takewhale-server --config takewhale-server.toml
    User->>Srv: takewhale auth login --server https://host
    Srv-->>User: JWT access token
    User->>KC: credential cached by origin
    User->>Srv: takewhale clone / push (credential resolved from KC)
```

Admin bootstrap works even without a running server:

```bash
takewhale-server admin create alice alice@example.com --password a-strong-password
# first-admin bootstrap, offline — writes directly to users.jsonl (role Admin)
```

`--force` is required if the server is currently live (it full-rewrites
`users.jsonl` on the next mutation, so restart the server afterward). It sits
on `admin` itself, before the subcommand — `takewhale-server admin --force
create alice ...` — as does `-c/--config`, which resolves the auth store dir
and the host:port used for the running-server guard.

Auth state (`users.jsonl`, `api_keys.jsonl`, `grants.jsonl`) persists as
JSONL files under `auth_store_dir` (default: a sibling `auth/` directory
next to `repos_dir`). Set `TAKEWHALE_AUTH_PERSIST=0` to force pure in-memory
behavior (no load, no writes) — useful for ephemeral test servers.

Per-repo grants and the admin endpoints
(`GET/DELETE /auth/users`, `POST/DELETE /auth/users/{id}/grants`,
`GET/DELETE /auth/keys`) are documented in
[`book/src/reference/authentication.md`](book/src/reference/authentication.md).

#### Advanced / scripting: REST directly

The client flow above wraps these endpoints; call them directly only for
scripting or when no `takewhale` client is available:

```bash
curl -X POST http://host:3000/auth/register \
  -H "Content-Type: application/json" \
  -d '{"username": "bob", "email": "bob@example.com", "password": "a-strong-password"}'

curl -X POST http://host:3000/auth/login \
  -H "Content-Type: application/json" \
  -d '{"identifier": "bob@example.com", "password": "a-strong-password"}'
# → returns a JWT access token ("identifier" accepts username or email)
```

Self-registration (`POST /auth/register`) is refused unless
`allow_open_registration = true`; when open it always creates a **Read**-role
account — there is no client-controlled `role` field. Promote a
self-registered user with `takewhale auth admin set-role bob write` (or `admin`)
(requires an existing Admin), or use `takewhale-server admin create-user`
offline (see below).

#### Managing users and keys

Once an admin is logged in, day-to-day user/key management goes through the
client:

```bash
printf "bob@example.com
hunter2
" | takewhale auth admin create-user bob --role write
takewhale auth admin set-role bob admin
takewhale auth admin list-users
takewhale auth key create --name ci     # prints the plaintext key once
takewhale auth key list
takewhale auth key revoke <id>
```

Offline equivalents (no running server, direct `users.jsonl` edits) are
available via `takewhale-server admin`:
`create-user <user> <email> --role read|write|admin --password P`,
`list`, `promote <user>`, `demote <user>`, `reset-password <user> --password P`.

#### Roles and per-repo grants

Every user has one of three roles:

| Role | Permissions | Notes |
|------|-------------|-------|
| `Read` | `repo:read` | Read-only access to repos (self-registration default) |
| `Write` | `repo:read`, `repo:write` | Can push (assigned by an admin; `auth admin create-user --role write`) |
| `Admin` | All above + `repo:admin`, `user:manage` | Bypasses per-repo grants; can manage users/keys |

For finer-grained access control, an Admin can assign **per-repo grants**
to scope a user's access to specific repositories:

```bash
takewhale auth admin grant alice design-assets write
takewhale auth admin revoke-grant alice design-assets
```

(equivalent REST: `POST`/`DELETE /auth/users/<alice-id>/grants` with a
`{"repo": "...", "level": "..."}` body and an admin bearer token.)

**Important:** enforcement is decided per repository. A repo that has at
least one grant is checked against grants (a user with no grant there is
denied even if the flat role would allow it); a repo with no grants keeps the
flat role check, however many grants exist elsewhere. Set
`TAKEWHALE_GRANTS_ENFORCE=strict` to deny on repos with no grants too, or `=0`
to turn grants off everywhere.

Full reference:
[`book/src/reference/authentication.md`](book/src/reference/authentication.md).

#### Running without authentication

Omit `enable_auth` or set `enable_auth = false`. On loopback (`127.0.0.1` /
`localhost`) this works out of the box — all endpoints are open and no
credentials are needed on the client side. Auth endpoints (`/auth/register`,
`/auth/login`, etc.) are not mounted at all when auth is disabled.

To run auth-disabled on a non-loopback address (e.g. behind a reverse proxy
with its own auth layer):

```bash
TAKEWHALE_ALLOW_INSECURE_BIND=1 takewhale-server
```

### 5. TLS

TLS support is gated behind the server's `tls` Cargo feature — which is
**on by default** for binaries built from source or distributed via the
release archives. If a binary is ever built with `--no-default-features`
(no `tls`), setting `enable_tls = true` in the config fails loudly at boot
rather than silently serving plain HTTP.

Set `tls_self_signed = true` for a dev-friendly self-signed cert, or provide
real `tls_cert_path`/`tls_key_path` PEM files for production. When TLS is
enabled, the server runs **both** the HTTP listener (`port`) and the HTTPS
listener (`tls_port`, default `3443`) concurrently — HTTP is not disabled.

The minimum protocol version is TLS 1.3 unless you set `tls_min_version = "1.2"`
as an escape hatch for clients or proxies that can't speak 1.3. Any other value
fails the boot rather than falling back silently.

### 6. Repos and storage backends

Each served repository lives at `<repos_dir>/<name>` and is just a
Takewhale repo (it has its own `.takewhale/config.toml`). The server reads
that repo's own `[storage]` section **at request time** to decide where
object data lives — this is why the server-level TOML has no `[storage]`
key of its own; storage is configured per repo, not globally.

Minimal `[storage]` snippets (drop into `<repo>/.takewhale/config.toml` or a
sibling `config.toml`), based on the working per-backend configs the QA suite
uses — `dev-tests/qa-suite/config/backends/{local,minio,aws,azure,gcs}.toml`,
all five checked in:

**Local filesystem:**
```toml
[storage]
backend = "filesystem"
base_path = "./objects"   # absolute or relative to the repo dir
create_dirs = true
```

**Silo(MinIO) (S3-compatible):**
```toml
[storage]
backend = "s3"
bucket = "my-bucket"
region = "us-east-1"
access_key_id = "minioadmin"
secret_access_key = "minioadmin"
endpoint = "http://localhost:9000"   # presence of `endpoint` routes to the MinIO-compatible path
prefix = "media/"
```

**AWS S3** (omit `endpoint` — its absence is what selects the native AWS
SigV4 path instead of the MinIO-compatible path):
```toml
[storage]
backend = "s3"
bucket = "my-bucket"
region = "ap-south-1"
access_key_id = "AKIA..."
secret_access_key = "..."
prefix = "media/"
```

**Azure Blob Storage:**
```toml
[storage]
backend = "azure"
container = "my-container"
prefix = "media/"
auth = { type = "account_key", account_name = "myaccount", account_key = "..." }
# or: auth = { type = "connection_string", value = "..." }
# or: auth = { type = "sas", account_name = "myaccount", token = "sv=..." }
# or: auth = { type = "emulator" }   # local Azurite
```

**Google Cloud Storage:**
```toml
[storage]
backend = "gcs"
bucket = "my-bucket"
project_id = "my-gcp-project"
credentials_path = "path/to/service-account.json"   # omit to fall back to ADC
```

At boot, the server runs a **startup probe** that validates every repo's
storage backend can actually be constructed (credentials resolve, bucket
reachable, etc.) before it starts accepting traffic — a bad S3/Azure/GCS
config fails the boot instead of surfacing as a 500 on a client's first
request. Set `TAKEWHALE_STARTUP_PROBE=0` to skip it (e.g. if a backend is
briefly unreachable and you want to boot anyway).

### 7. Client connect

Point the client at a server repo:

```bash
takewhale remote add origin http://host:3000/<repo-name>
```

**Only `http://` and `https://` reach the remote protocol.** `takewhale remote add`
accepts only `http://` and `https://` URLs. `clone` treats any other string as
a local directory path (a folder containing `.takewhale`), so pass the path
directly, not a `file://` URL.

Credentials are resolved in this order:
1. Environment: `TAKEWHALE_TOKEN` (JWT) or `TAKEWHALE_API_KEY`
2. `remotes.<name>.token` or `remotes.<name>.api_key` in the repo's
   `.takewhale/config.toml` (`token` wins if both are set)
3. OS keychain, keyed by server origin (skip this tier with `TAKEWHALE_NO_KEYRING`)

An **explicit config token outranks the keychain cache** — editing
`remotes.<name>.token` takes effect immediately. After a successful request,
a credential taken from the config file is cached to the OS keychain (keyed by
origin) so later commands across every repo on that server resolve without
re-prompting; this write-through only happens on a successful server response,
never speculatively. A credential taken from `TAKEWHALE_TOKEN` or
`TAKEWHALE_API_KEY` is never copied there, so a script or CI job cannot
overwrite your own saved sign-in. If a keychain-sourced credential is rejected with `401`, that
entry is invalidated and the next tier is tried — no stale token can wedge you.

There is no top-level `auth_token` config key — if you see that referenced
anywhere, it's a stale doc artifact, not a real field.

```bash
export TAKEWHALE_TOKEN="<jwt-from-login>"
takewhale clone http://host:3000/<repo-name>
takewhale push
takewhale pull
```

File locking for exclusive-checkout workflows (binary assets that can't
merge) is available via `takewhale lock` — see
[`book/src/cli/lock.md`](book/src/cli/lock.md).

---

## Track B — Developers (from source)

### Prerequisites

- **Rust 1.97+** (pinned via `rust-version` in the workspace `Cargo.toml`) — verify with `rustc --version`
- Linux/macOS: `build-essential`/`xcode-select` toolchain, `pkg-config`, `libssl-dev` (per `DEVELOPMENT_GUIDE.md`)
- Docker, if you want to test against a local MinIO backend

### Build

```bash
git clone https://github.com/winnyboy5/takewhale-core.git
cd takewhale-core
cargo build              # debug build
cargo build --release    # release build
```

The `takewhale-server` crate builds the `tls` feature **by default**
(`default = ["tls"]` in `crates/takewhale-server/Cargo.toml`) — you don't
need to pass `--features tls` explicitly unless you've built with
`--no-default-features` and want to add it back:

```bash
cargo build --release --no-default-features --features tls -p takewhale-server
```

Binaries land at `./target/{debug,release}/takewhale{,-server}`.

### Run the dev harness

**`dev-tests/dev-server/` is gitignored.** the `dev-tests/*` rule in `.gitignore`
ignores it and re-includes only `!dev-tests/qa-suite/` (itself minus `work/`,
`logs/`, `reports/`, `fixtures-synthetic/` and `.venv/`); a few older files
(`compat-fixture`, `dedup-*`, `gen_dedup_pairs.py`, `compare_dedup.ps1`)
predate the rule and stay tracked. So `dev-server/` is a scratch directory a
maintainer accumulates locally, not something a fresh clone has — build your own
harness rather than looking for one that isn't there:

```bash
mkdir -p /tmp/mg-dev && cd /tmp/mg-dev
/path/to/target/debug/takewhale-server init --non-interactive --data-dir ./repos
/path/to/target/debug/takewhale-server
```

Two checked-in server configs are worth reading first:
`crates/takewhale-server/takewhale-server.example.toml` and
`takewhale-server-production.example.toml`. For `[storage]`, the five
per-backend configs under `dev-tests/qa-suite/config/backends/` are tracked and
current — those are repo-level `[storage]` snippets, not alternate server
configs, since the server config never has a `[storage]` key.

### Local MinIO for backend testing

```bash
docker compose -f docker-compose.minio.yml up -d
```

This runs `pgsty/silo` — the Pigsty community fork of MinIO, adopted after
upstream discontinued its open-source edition. Silo keeps the S3 API and
on-disk format, so it's a drop-in; the service, container, and volume are
still named `minio` on purpose, since the QA suite's A7 backend-outage drill
and the documented `MG_QA_MINIO` endpoint knob depend on that name (see the
header comment in `docker-compose.minio.yml`).

S3 API on `localhost:9000`, web console on `localhost:9001`, default
credentials `minioadmin`/`minioadmin`. A ready-made MinIO `[storage]`
template is at `dev-tests/qa-suite/config/backends/minio.toml`.

### Test suites

```bash
cargo test --workspace
```

For broader integration/economics/abuse/perf coverage against real or
MinIO-backed storage, see the QA harness at
`dev-tests/qa-suite/scripts/run_all.ps1` (PowerShell; env-knob driven,
credentials via `dev-tests/qa-suite/scripts/campaign_env.ps1`).

A default run executes `00`–`08`, then `12` (safety), `13` (docs) and `14`
(docs surface), and finally `09`, which aggregates them into the report; the
`SCALE` tier (`MG_QA_TIER=SCALE`) inserts `10` before `09`. Phase `11`
(memprofile) is opt-in via `-Phases`. A phase *token* globs to
`scripts\<token>*.ps1`, so one token can run several scripts — `07` alone
covers abuse, auth, cli_auth, creds, ratelimit, setup and users.

---

## Further reading

- [`CONFIGURATION.md`](CONFIGURATION.md) — complete client + server configuration reference
- [`env-knobs.md`](env-knobs.md) — performance/behavior tuning environment variables
- [`book/`](book/) — user guide (CLI command reference, workflows)
- [`DEVELOPMENT_GUIDE.md`](DEVELOPMENT_GUIDE.md) — building, testing, and contributing to Takewhale itself
