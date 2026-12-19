// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[cfg(feature = "tls")]
use takewhale_security::TlsConfig;

/// Server-side at-rest encryption.
///
/// This is the switch. An earlier `security.encryption_at_rest` existed in
/// `takewhale-config` and was documented as the server's setting, but the server
/// loads [`ServerConfig`] and never read it — setting it did nothing at all. It
/// has been removed rather than left to look load-bearing.
///
/// What `enabled` turns on is the server's willingness to *hold* repository
/// keys: the escrow endpoints, and per-repo sealing of what it writes. It is
/// not a mandate — unencrypted repositories keep working on the same server,
/// and clients that send nothing encrypted are unaffected.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncryptionConfig {
    /// Accept escrowed repository keys and permit encrypted repositories.
    #[serde(default)]
    pub enabled: bool,

    /// File holding this server's master key, which wraps every repository key
    /// it stores.
    ///
    /// Required when `enabled` is true: without it the server would have to
    /// keep repository keys in the clear on its own disk, and the threat model
    /// this feature exists for — a compromised object store — usually means the
    /// object store's credentials are on that same disk.
    ///
    /// Same format the client accepts: 64 hex characters or 32 raw bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_key_path: Option<PathBuf>,
}

/// Server configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// Port to listen on (HTTP)
    #[serde(default = "default_port")]
    pub port: u16,

    /// Directory containing repositories
    #[serde(default = "default_repos_dir")]
    pub repos_dir: PathBuf,

    /// Host to bind to
    #[serde(default = "default_host")]
    pub host: String,

    /// Enable HTTPS/TLS
    #[serde(default)]
    pub enable_tls: bool,

    /// HTTPS port (when TLS is enabled)
    #[serde(default = "default_tls_port")]
    pub tls_port: u16,

    /// TLS certificate file path (PEM format)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_cert_path: Option<PathBuf>,

    /// TLS private key file path (PEM format)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_key_path: Option<PathBuf>,

    /// Use self-signed certificate for development
    #[serde(default)]
    pub tls_self_signed: bool,

    /// Minimum TLS protocol version to accept: `"1.2"` or `"1.3"`. Defaults
    /// to `"1.3"` when unset. This is an escape hatch for clients/proxies
    /// that only speak TLS 1.2 — an unrecognized value is a hard config
    /// error (see `build_tls_config`), not a silent fallback, matching this
    /// repo's closed-key-set convention for security settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_min_version: Option<String>,

    /// At-rest encryption of stored objects.
    ///
    /// Off by default, and absent from existing config files, which parse
    /// unchanged and keep behaving exactly as they did.
    #[serde(default)]
    pub encryption: EncryptionConfig,

    /// Enable authentication
    #[serde(default)]
    pub enable_auth: bool,

    /// JWT secret key (required when enable_auth = true)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jwt_secret: Option<String>,

    /// Storage written into every repo created via `POST /admin/repos` that does
    /// not name its own. Absent = each repo keeps its own filesystem storage.
    /// Holds credentials: log it only through [`ServerConfig::redacted`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_storage: Option<takewhale_config::StorageConfig>,

    /// Whether `POST /auth/register` is open to anonymous callers. Defaults
    /// to `false` (AU-3): an open endpoint on a server with no grants recorded
    /// let any caller register and read every repository. Bootstrap the first
    /// account with `takewhale-server admin create` instead, or set this to
    /// `true` explicitly to restore open signup. Only meaningful when
    /// `enable_auth = true`.
    #[serde(default = "default_allow_open_registration")]
    pub allow_open_registration: bool,

    /// Log output format: `"full"` (default), `"pretty"`, `"compact"` or `"json"`.
    ///
    /// D4: the `Json` variant has existed and been tested in
    /// `takewhale-observability` since that crate was written, and **no shipping
    /// binary could select it** — the server did not depend on the crate at all
    /// and built a bare `fmt::layer()`, while the CLI depended on it and
    /// hardcoded `LogFormat::Pretty`. A maintained, tested, unreachable code
    /// path is a standing claim that is not true, and structured logs are the
    /// difference between grepping a transfer incident and querying it.
    ///
    /// `TAKEWHALE_LOG_FORMAT` overrides this, so the format can be changed
    /// without editing a config file mid-incident. `RUST_LOG` still controls
    /// the filter and is unaffected.
    #[serde(default = "default_log_format")]
    pub log_format: String,

    /// TTL (seconds) for presigned PUT URLs issued to clients for direct-to-bucket uploads.
    /// 12 hours by default; may need lowering if credentials use short-lived STS sessions.
    #[serde(default = "default_presigned_url_ttl")]
    pub presigned_url_ttl_seconds: u64,

    /// Enable rate limiting
    #[serde(default)]
    pub enable_rate_limiting: bool,

    /// Rate limiting: requests per second
    #[serde(default = "default_rate_limit_rps")]
    pub rate_limit_rps: u64,

    /// Rate limiting: burst size
    #[serde(default = "default_rate_limit_burst")]
    pub rate_limit_burst: u32,

    /// Directory where auth state (users.jsonl, api_keys.jsonl) is
    /// persisted. Defaults to a sibling `auth/` directory next to
    /// `repos_dir` when unset — see [`ServerConfig::resolved_auth_store_dir`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_store_dir: Option<PathBuf>,

    /// Allowed CORS origins (exact match, e.g. "https://app.example.com").
    /// When unset (the default), no CORS layer is added — the server keeps
    /// today's behavior of emitting no CORS headers at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cors_allowed_origins: Option<Vec<String>>,

    /// Server-enforced content verification of presigned uploads: chunk
    /// completion (`POST /:repo/chunks/complete`) and pack registration
    /// (`POST /:repo/packs/complete`). Presigned bytes go client→bucket
    /// directly, so this is the only point the server can check them at all.
    ///
    /// Turning it off drops back to existence-only checks, which accept any
    /// bytes under a claimed id — a client holding a valid `repo:write` grant
    /// could poison the store, and nothing would notice until someone
    /// reconstructed the file.
    ///
    /// **Defaults to `true`.** It did not always: `bdfd897` turned it off on
    /// measured evidence, because verifying synchronously ran at an aggregate
    /// **0.226 MiB/s** on real S3 — a 1 GB push was still unfinished after 42
    /// minutes, extrapolating to ~12.6 h for 10 GB against ~20 min without.
    /// The cost was contention, not bandwidth: N concurrent `complete_pack`
    /// requests each dragged a whole 64 MiB pack back over one WAN link, and
    /// per-pack throughput decayed monotonically as they piled up (0.057 →
    /// 0.032 MiB/s) while the last pack, running alone, was 45x faster.
    ///
    /// That cost is now gone. `complete_pack` registers the pack and returns;
    /// verification runs in the background under a serialising semaphore
    /// (`TAKEWHALE_PACK_VERIFY_CONCURRENCY`), durably tracked by a `.pending`
    /// marker so a crash mid-verification is resumed by the startup sweep
    /// rather than silently dropped.
    ///
    /// Defaulting on is safe because bytes the server itself serves are never
    /// speculative: `download_chunk` and `batch_get_pack_chunks` verify the
    /// requested slice inline before serving it out of an unverified pack.
    ///
    /// Presigned DOWNLOAD URLs are no longer gated on this. Withholding a URL
    /// for an unverified pack sent the client down the per-chunk proxy path —
    /// 4,073 requests against 155 packs on the 16 GB corpus, measured
    /// 2026-09-15 — which collapsed a clone to 0.2 MB/s and ~12 h. The client
    /// BLAKE3-verifies every chunk it stores on both paths
    /// (`put_compressed_chunk`, plus a fail-closed `slice_verifies`), so the
    /// gate bought no integrity the client did not already enforce. See the
    /// block comment on `presign_pack_downloads`. This flag still controls
    /// whether packs are verified at all.
    ///
    /// The proxy upload path (`PUT /:repo/chunks/:id`) verifies unconditionally
    /// either way — that check is free, the server already holds those bytes.
    #[serde(default = "default_verify_content_on_complete")]
    pub verify_content_on_complete: bool,
}

fn default_port() -> u16 {
    3000
}

fn default_tls_port() -> u16 {
    3443
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}

fn default_repos_dir() -> PathBuf {
    PathBuf::from("./repos")
}

fn default_presigned_url_ttl() -> u64 {
    43200 // 12 hours
}

// Sized for bulk media transfer, not for browsing -- see the rationale on
// `RateLimitConfig::default`, which delegates here so the two cannot drift
// apart again. They had: this file said 10/20 while `security.rs` said
// 1000/2000, and 10/20 is what an operator actually got, because
// `takewhale-server init` enables rate limiting and these are the serde
// defaults behind it. A push is roughly one request per chunk, so 10/s turned
// every real push into a 429 storm.
pub(crate) fn default_rate_limit_rps() -> u64 {
    1000
}

pub(crate) fn default_rate_limit_burst() -> u32 {
    2000
}

fn default_log_format() -> String {
    // `full`, NOT `pretty`. This server built a bare `tracing_subscriber`
    // `fmt::layer()`, which is tracing's default single-line format;
    // `LogFormat::Pretty` is the multi-line `.pretty()` renderer and looks
    // nothing like it. `LogFormat::Full` was added to this crate's dependency
    // for exactly this reason, so that making `json` REACHABLE could not
    // silently change the format every existing log pipeline, drill script and
    // QA log parser already depends on.
    "full".to_string()
}

fn default_allow_open_registration() -> bool {
    // AU-3: closed by default.
    //
    // This was `true` so that existing configs and drills behaved unchanged.
    // The cost was a cross-tenant read on any freshly provisioned server:
    // anonymous caller -> POST /auth/register -> Role::Read -> permissions
    // ["repo:read"] -> `check_permission` finds no grants on the repo, so
    // `grants_enforced` is false and `flat_check()` passes. Every repository
    // was readable by anyone who could reach the port.
    //
    // The other two legs of AU-3 were already closed — self-registration
    // creates Read rather than Write (`auth/handlers.rs`), and grant
    // enforcement is per-repo rather than global (AU-4) — which is what
    // bounded this to a read. It is still a full cross-tenant read.
    //
    // Nothing else is needed to make this safe: the bootstrap path already
    // exists and is complete (`takewhale-server admin create`, interactive
    // `run_init`, and `admin promote`), and the startup warning prints the
    // exact command. An operator who wants open signup sets the key
    // explicitly, and an explicit setting is honoured unchanged — serde only
    // calls this when the key is absent.
    false
}

fn default_verify_content_on_complete() -> bool {
    // true again, now that verification is off the push critical path.
    //
    // It was flipped to false in bdfd897 on measured evidence: synchronous
    // verification ran at 0.226 MiB/s aggregate on real S3 (~12.6 h extrapolated
    // for a 10 GB push against ~20 min without), because N concurrent
    // complete_pack requests each dragged a whole 64 MiB pack back over one WAN
    // link. That cost is gone: complete_pack now registers and returns, and
    // verification happens in the background under a serialising semaphore.
    //
    // Safe to default on because reads are never speculative -- an unverified
    // pack is verified before any byte of it is served, and before any presigned
    // URL for it is minted. See ServerConfig::verify_content_on_complete.
    true
}

/// `StorageConfig` with every credential replaced, safe to log.
pub fn redact_storage(s: &takewhale_config::StorageConfig) -> takewhale_config::StorageConfig {
    use takewhale_config::{AzureAuth, StorageConfig};
    const R: &str = "<redacted>";
    let mut s = s.clone();
    match &mut s {
        StorageConfig::S3(c) => {
            c.access_key_id = c.access_key_id.as_ref().map(|_| R.into());
            c.secret_access_key = c.secret_access_key.as_ref().map(|_| R.into());
        }
        StorageConfig::Azure(c) => {
            if matches!(&c.auth, Some(a) if !matches!(a, AzureAuth::Emulator)) {
                c.auth = Some(AzureAuth::ConnectionString { value: R.into() });
            }
            c.legacy = Default::default();
        }
        _ => {}
    }
    s
}

impl ServerConfig {
    /// A copy that is safe to write to a log.
    pub fn redacted(&self) -> Self {
        let mut c = self.clone();
        c.jwt_secret = c.jwt_secret.map(|_| "<redacted>".into());
        c.default_storage = c.default_storage.as_ref().map(redact_storage);
        c
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            port: default_port(),
            repos_dir: default_repos_dir(),
            host: default_host(),
            encryption: EncryptionConfig::default(),
            enable_tls: false,
            tls_port: default_tls_port(),
            tls_cert_path: None,
            tls_key_path: None,
            tls_self_signed: false,
            tls_min_version: None,
            enable_auth: false,
            jwt_secret: None,
            default_storage: None,
            allow_open_registration: default_allow_open_registration(),
            log_format: default_log_format(),
            presigned_url_ttl_seconds: default_presigned_url_ttl(),
            enable_rate_limiting: false,
            rate_limit_rps: default_rate_limit_rps(),
            rate_limit_burst: default_rate_limit_burst(),
            auth_store_dir: None,
            cors_allowed_origins: None,
            verify_content_on_complete: default_verify_content_on_complete(),
        }
    }
}

impl ServerConfig {
    /// Load configuration from the given path, or use defaults if the file does not exist.
    ///
    /// If `config_path` differs from the default ("takewhale-server.toml") and the file
    /// is missing, return an error instead of silently falling back — this prevents
    /// operators from thinking their S3/TLS/auth config is wired when it isn't.
    pub fn load(config_path: &str) -> Result<Self> {
        let (config, warning) = Self::load_reporting(config_path)?;
        if let Some(w) = warning {
            tracing::warn!("{w}");
        }
        Ok(config)
    }

    /// [`Self::load`], but handing back the "no config file" warning instead of
    /// emitting it.
    ///
    /// `main` needs this because the log FORMAT now comes from the config, so
    /// the config has to be read before the tracing subscriber exists — and a
    /// `tracing::warn!` with no subscriber installed goes nowhere. Returning
    /// the message lets the caller log it once the subscriber is up, rather
    /// than duplicating the "does the default path exist" condition and letting
    /// the two drift.
    pub fn load_reporting(config_path: &str) -> Result<(Self, Option<String>)> {
        // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- operator config path
        let path = PathBuf::from(config_path);
        let is_default = config_path == "takewhale-server.toml";

        if path.exists() {
            // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- operator config path
            let content = std::fs::read_to_string(&path).context("Failed to read config file")?;

            let config: Self = toml::from_str(&content).with_context(|| {
                format!(
                    "Failed to parse config file {} (unknown keys are rejected; \
                     check for typos or deprecated sections)",
                    path.display()
                )
            })?;
            Ok((config, None))
        } else if is_default {
            Ok((
                Self::default(),
                Some(format!(
                    "No config file at '{}'; using built-in defaults \
                     (port=3000, host=127.0.0.1, auth=off, rate_limit=off)",
                    path.display()
                )),
            ))
        } else {
            anyhow::bail!(
                "config file not found: {} (specified via --config)",
                path.display()
            )
        }
    }

    /// Resolve the log format, with `TAKEWHALE_LOG_FORMAT` overriding the config
    /// file so it can be changed without editing a file mid-incident.
    ///
    /// An unrecognised value is an ERROR, not a silent fallback to `pretty`.
    /// Falling back would make `log_format = "jsn"` produce a working server
    /// whose logs are quietly in the wrong format for whatever is parsing them
    /// — the same shape as every defect this cycle has been spent on.
    pub fn resolve_log_format(&self) -> Result<takewhale_observability::LogFormat> {
        self.resolve_log_format_with(std::env::var("TAKEWHALE_LOG_FORMAT").ok())
    }

    /// [`Self::resolve_log_format`] with the environment passed in.
    ///
    /// Split out so the precedence can be tested without mutating process
    /// environment: this crate denies `unsafe`, `std::env::set_var` needs it in
    /// edition 2024, and tests share a process — an env-mutating test is a
    /// test that fails depending on what ran beside it.
    pub fn resolve_log_format_with(
        &self,
        env_override: Option<String>,
    ) -> Result<takewhale_observability::LogFormat> {
        let (raw, source) = match env_override {
            Some(v) if !v.trim().is_empty() => (v, "TAKEWHALE_LOG_FORMAT"),
            _ => (self.log_format.clone(), "log_format in the config file"),
        };
        takewhale_observability::LogFormat::parse(raw.trim())
            .with_context(|| format!("invalid {source}: {raw:?}"))
    }

    /// Get the full bind address
    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// Get the full TLS bind address
    pub fn tls_bind_addr(&self) -> String {
        format!("{}:{}", self.host, self.tls_port)
    }

    /// Resolve the directory where auth state (users.jsonl, api_keys.jsonl)
    /// is persisted: `auth_store_dir` if set, otherwise a sibling `auth/`
    /// directory next to `repos_dir`.
    pub fn resolved_auth_store_dir(&self) -> PathBuf {
        self.auth_store_dir.clone().unwrap_or_else(|| {
            self.repos_dir
                .parent()
                .map(|p| p.join("auth"))
                .unwrap_or_else(|| PathBuf::from("auth"))
        })
    }

    /// Build TlsConfig from server configuration
    #[cfg(feature = "tls")]
    pub fn build_tls_config(&self) -> Result<TlsConfig> {
        use takewhale_security::{TlsConfigBuilder, TlsVersion};

        if !self.enable_tls {
            return Ok(TlsConfig::default());
        }

        let mut builder = TlsConfigBuilder::new().enable();

        // Escape hatch for TLS 1.2-only clients/proxies. Default (key absent)
        // stays 1.3. An unrecognized value is a hard error, not a silent
        // fallback — a typo here must not look configured while it isn't.
        if let Some(version) = &self.tls_min_version {
            let version = match version.as_str() {
                "1.2" => TlsVersion::V1_2,
                "1.3" => TlsVersion::V1_3,
                other => anyhow::bail!(
                    "invalid tls_min_version '{other}': accepted values are \"1.2\", \"1.3\""
                ),
            };
            builder = builder.min_tls_version(version);
        }

        if self.tls_self_signed {
            // Use self-signed certificate for development
            builder = builder.self_signed("localhost");
        } else {
            // Use provided certificate paths
            let cert_path = self
                .tls_cert_path
                .as_ref()
                .context("TLS certificate path is required when not using self-signed")?;
            let key_path = self
                .tls_key_path
                .as_ref()
                .context("TLS key path is required when not using self-signed")?;

            builder = builder.certificate_paths(cert_path, key_path);
        }

        builder.build().context("Failed to build TLS configuration")
    }

    /// Build TlsConfig (stub for non-TLS builds)
    #[cfg(not(feature = "tls"))]
    pub fn build_tls_config(&self) -> Result<()> {
        if self.enable_tls {
            anyhow::bail!(
                "TLS is enabled in configuration but not compiled in. Rebuild with --features tls"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rejects_unknown_top_level_keys() {
        // Guard for BUG-004: unknown keys/sections must not be silently dropped.
        let toml_str = r#"
            port = 5061
            [storage]
            backend = "s3"
        "#;
        let err = toml::from_str::<ServerConfig>(toml_str)
            .expect_err("unknown [storage] section must not parse");
        let msg = err.to_string();
        assert!(
            msg.contains("storage") || msg.contains("unknown"),
            "expected unknown-field rejection, got: {msg}"
        );
    }

    #[test]
    fn test_rejects_unknown_leaf_key() {
        let toml_str = r#"
            port = 5061
            enable_s3 = true
        "#;
        let err = toml::from_str::<ServerConfig>(toml_str)
            .expect_err("unknown `enable_s3` must not parse");
        let msg = err.to_string();
        assert!(
            msg.contains("enable_s3") || msg.contains("unknown"),
            "expected unknown-field rejection, got: {msg}"
        );
    }

    #[test]
    fn test_load_explicit_path_missing_bails() {
        let err = ServerConfig::load("nonexistent-config-for-bug-004.toml")
            .expect_err("explicit missing path must bail");
        let msg = err.to_string();
        assert!(
            msg.contains("not found") || msg.contains("nonexistent-config-for-bug-004"),
            "expected missing-path error, got: {msg}"
        );
    }

    #[test]
    fn test_load_default_path_missing_uses_defaults() {
        // Default path "takewhale-server.toml" is allowed to be missing
        // so first-run users get sensible defaults. Run from a temp dir
        // to guarantee the default file is not present.
        let tmp = tempfile::tempdir().expect("tempdir");
        let cwd = std::env::current_dir().expect("cwd");
        std::env::set_current_dir(tmp.path()).expect("chdir");
        let result = ServerConfig::load("takewhale-server.toml");
        std::env::set_current_dir(cwd).expect("restore cwd");
        let cfg = result.expect("default path missing must fall back to defaults");
        assert_eq!(cfg.port, 3000);
        assert!(!cfg.enable_auth);
    }

    #[test]
    fn test_serialize_load_roundtrip() {
        // ServerConfig has `deny_unknown_fields`, and its five Option fields
        // previously had no `skip_serializing_if`, so a naive serialize
        // emitted explicit `None`s that the loader would still accept as
        // TOML nulls are simply absent keys - but the real hazard this
        // guards is any future field losing its `skip_serializing_if`.
        // Round-trip through the exact same `toml::to_string` +
        // `ServerConfig::load`-equivalent path a wizard would use.
        let cfg = ServerConfig::default();
        let serialized = toml::to_string(&cfg).expect("serialize default config");
        let reloaded: ServerConfig =
            toml::from_str(&serialized).expect("wizard-written TOML must parse back");
        assert_eq!(reloaded.port, cfg.port);
        assert_eq!(
            reloaded.allow_open_registration,
            cfg.allow_open_registration
        );
        assert!(reloaded.jwt_secret.is_none());

        // Also round-trip with the Option fields populated, so a config
        // written after `takewhale-server init` with auth enabled parses too.
        let cfg2 = ServerConfig {
            enable_auth: true,
            jwt_secret: Some("a-secret".to_string()),
            auth_store_dir: Some(PathBuf::from("/data/auth")),
            allow_open_registration: false,
            ..Default::default()
        };
        let serialized2 = toml::to_string(&cfg2).expect("serialize populated config");
        let reloaded2: ServerConfig =
            toml::from_str(&serialized2).expect("populated wizard TOML must parse back");
        assert_eq!(reloaded2.jwt_secret, cfg2.jwt_secret);
        assert_eq!(reloaded2.auth_store_dir, cfg2.auth_store_dir);
        assert!(!reloaded2.allow_open_registration);
    }

    #[test]
    #[cfg(feature = "tls")]
    fn test_tls_min_version_absent_defaults_to_1_3() {
        let cfg = ServerConfig {
            enable_tls: true,
            tls_self_signed: true,
            tls_min_version: None,
            ..Default::default()
        };
        let tls_config = cfg.build_tls_config().expect("build_tls_config");
        assert_eq!(
            tls_config.min_tls_version,
            takewhale_security::TlsVersion::V1_3
        );
    }

    #[test]
    #[cfg(feature = "tls")]
    fn test_tls_min_version_1_2_is_honoured() {
        let cfg = ServerConfig {
            enable_tls: true,
            tls_self_signed: true,
            tls_min_version: Some("1.2".to_string()),
            ..Default::default()
        };
        let tls_config = cfg.build_tls_config().expect("build_tls_config");
        assert_eq!(
            tls_config.min_tls_version,
            takewhale_security::TlsVersion::V1_2
        );
    }

    #[test]
    #[cfg(feature = "tls")]
    fn test_tls_min_version_rejects_bogus_value() {
        let cfg = ServerConfig {
            enable_tls: true,
            tls_self_signed: true,
            tls_min_version: Some("1.1".to_string()),
            ..Default::default()
        };
        let err = cfg
            .build_tls_config()
            .expect_err("bogus tls_min_version must be a hard error");
        let msg = err.to_string();
        assert!(
            msg.contains("1.1"),
            "error should name the bad value: {msg}"
        );
        assert!(
            msg.contains("1.2") && msg.contains("1.3"),
            "error should name accepted values: {msg}"
        );
    }

    // ---- D4: log format ------------------------------------------------

    /// The load-bearing half of wiring `takewhale-observability` in.
    ///
    /// This server built a bare `tracing_subscriber::fmt::layer()`, which is
    /// tracing's `full` format. `LogFormat::Pretty` is the multi-line
    /// `.pretty()` renderer and looks nothing like it, so defaulting to
    /// `Pretty` would have changed the shape of every line the QA harness
    /// parses out of a campaign log — a behaviour change dressed as a
    /// refactor. `LogFormat::Full` exists for this.
    #[test]
    fn the_default_log_format_is_what_the_server_already_emitted() {
        let cfg = ServerConfig::default();
        assert_eq!(cfg.log_format, "full");
        assert_eq!(
            cfg.resolve_log_format_with(None).unwrap(),
            takewhale_observability::LogFormat::Full,
            "defaulting to Pretty would silently reformat every server log line"
        );
    }

    /// A config value must actually reach the subscriber. `log_format` joining
    /// the dead-config family on the day it was added would be its own joke.
    #[test]
    fn the_config_value_selects_the_format() {
        let cfg = ServerConfig {
            log_format: "json".to_string(),
            ..Default::default()
        };
        assert_eq!(
            cfg.resolve_log_format_with(None).unwrap(),
            takewhale_observability::LogFormat::Json
        );
    }

    /// An unrecognised value is refused, not quietly treated as the default.
    /// `log_format = "jsn"` must not produce a running server whose logs are in
    /// the wrong format for whatever is parsing them.
    #[test]
    fn an_unknown_log_format_is_a_hard_error() {
        let cfg = ServerConfig {
            log_format: "jsn".to_string(),
            ..Default::default()
        };
        let msg = cfg
            .resolve_log_format_with(None)
            .expect_err("an unknown format must be refused")
            .to_string();
        assert!(msg.contains("jsn"), "the error must name the value: {msg}");
    }

    /// `load_reporting` hands the "no config file" warning back instead of
    /// logging it, because `main` now reads the config BEFORE the subscriber
    /// exists. If it logged instead, that warning would be emitted into a
    /// process with no subscriber installed and silently vanish.
    #[test]
    fn a_missing_default_config_reports_a_warning_rather_than_logging_it() {
        let (config, warning) =
            ServerConfig::load_reporting("takewhale-server.toml").expect("defaults are fine");
        if !std::path::Path::new("takewhale-server.toml").exists() {
            let w = warning.expect("a missing default config must report a warning");
            assert!(w.contains("using built-in defaults"), "{w}");
            assert_eq!(config.port, default_port());
        }
    }
}
