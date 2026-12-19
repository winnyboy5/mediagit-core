// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Repository utilities for Takewhale CLI
//!
//! Shared utilities for repository discovery, path handling, and storage backend creation.

use anyhow::{Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use takewhale_storage::StorageBackend;
use takewhale_versioning::{ObjectDatabase, RefDatabase};

/// Drop a Windows verbatim prefix (`\\?\C:\x` to `C:\x`, `\\?\UNC\h\s` to
/// `\\h\s`). `dunce` keeps the prefix for paths over 260 characters, reserved
/// names (`aux.txt`) and trailing dots; the repository root never carries it,
/// so a plain `strip_prefix` between the two fails (BUG-008).
fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p.to_path_buf()
    }
}

/// The one way to turn an absolute path into the repo-relative, `/`-separated
/// path that goes into the index and trees.
///
/// Both sides are brought to the same form first. A path that is not under
/// `repo_root`, or whose result is absolute or contains `..`, is an error:
/// falling back to the absolute path stored the user's local folder in history
/// and made every later checkout of that version fail (BUG-008).
pub fn repo_relative(repo_root: &Path, abs: &Path) -> Result<PathBuf> {
    let root = strip_verbatim(repo_root);
    let abs_plain = strip_verbatim(abs);
    let rel = abs_plain.strip_prefix(&root).map_err(|_| {
        anyhow::anyhow!(
            "'{}' is not inside the repository at '{}'",
            abs.display(),
            repo_root.display()
        )
    })?;
    if rel.as_os_str().is_empty() {
        anyhow::bail!(
            "'{}' is the repository folder itself, not a file",
            abs.display()
        );
    }
    // A backslash is a separator only on Windows; elsewhere it is a legal
    // name character.
    let rel = rel.to_string_lossy();
    let rel = if cfg!(windows) {
        rel.replace('\\', "/")
    } else {
        rel.into_owned()
    };
    takewhale_versioning::check_tracked_path(&rel)
        .map_err(|e| anyhow::anyhow!("'{}' cannot be tracked: {e}", abs.display()))?;
    Ok(PathBuf::from(rel))
}

/// A pathspec as a repo-relative scope string: `""` for the repository folder
/// itself (everything), else the `/`-separated relative path. `.` and `..` are
/// resolved lexically first. `None` if it lies outside the repository.
pub fn repo_scope(repo_root: &Path, path: &Path) -> Option<String> {
    use std::path::Component;
    let mut clean = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other.as_os_str()),
        }
    }
    // An existing path is judged in its canonical spelling, so the repository
    // folder written in another letter case (Windows) is still the root.
    let clean = if clean.exists() {
        dunce::canonicalize(&clean).unwrap_or(clean)
    } else {
        clean
    };
    if strip_verbatim(&clean) == strip_verbatim(repo_root) {
        return Some(String::new());
    }
    repo_relative(repo_root, &clean)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// Normalize a file path to a repo-relative path with forward slashes.
///
/// Handles `./`, `.\`, backslash separators, and non-canonical paths by:
/// 1. Attempting `dunce::canonicalize()` + [`repo_relative`]
/// 2. Falling back to manual normalization if canonicalization fails
///
/// A relative `path` is taken to already be repo-relative. An absolute path
/// outside `repo_root` is an error, never returned as-is.
///
/// # Arguments
/// * `path` - The path to normalize (absolute or relative)
/// * `repo_root` - The canonicalized repository root
///
/// # Returns
/// A repo-relative `PathBuf` with forward slashes (e.g. `dir/file.txt`)
pub fn normalize_path(path: &Path, repo_root: &Path) -> Result<PathBuf> {
    // Try canonicalize + repo_relative first (handles symlinks, 8.3 names, etc.)
    if let Ok(abs) = dunce::canonicalize(path)
        && let Ok(rel) = repo_relative(repo_root, &abs)
    {
        return Ok(rel);
    }

    // Fallback: manual normalization
    let s = path.to_string_lossy();

    // Strip leading ./ or .\ prefix
    let stripped = s
        .strip_prefix("./")
        .or_else(|| s.strip_prefix(".\\"))
        .unwrap_or(&s);

    // Normalize separators and collect components to resolve .. etc.
    let normalized = stripped.replace('\\', "/");
    let clean: PathBuf = Path::new(&normalized).components().collect();

    if clean.is_absolute() || strip_verbatim(&clean) != clean {
        repo_relative(repo_root, &clean)
    } else {
        let rel = clean.to_string_lossy().replace('\\', "/");
        takewhale_versioning::check_tracked_path(&rel)
            .map_err(|e| anyhow::anyhow!("'{}' cannot be tracked: {e}", path.display()))?;
        Ok(PathBuf::from(rel))
    }
}

/// Refuse, before anything is written, to build on an index or commits that
/// hold an absolute or `..` path (left by releases before BUG-008 was fixed).
/// Without this the same refusal fires at tree-write time, after refs or
/// merge/rebase state may already have moved. The error names the path and the
/// way out (`takewhale add --all`, or `takewhale reset -- PATH`).
pub async fn ensure_no_unsafe_paths(
    odb: &ObjectDatabase,
    repo_root: &Path,
    commits: &[takewhale_versioning::Oid],
) -> Result<()> {
    let index = takewhale_versioning::Index::load(repo_root)?;
    for e in index.entries() {
        takewhale_versioning::check_tracked_path(&e.path.to_string_lossy())
            .map_err(|e| anyhow::anyhow!("The staging area holds an unsafe path: {e}"))?;
    }
    for oid in commits {
        let commit = takewhale_versioning::Commit::deserialize(&odb.read(oid).await?)?;
        let tree = takewhale_versioning::Tree::deserialize(&odb.read(&commit.tree).await?)?;
        for entry in tree.iter() {
            takewhale_versioning::check_tracked_path(&entry.name).map_err(|e| {
                anyhow::anyhow!("Commit {} holds an unsafe path: {e}", oid.to_hex())
            })?;
        }
    }
    Ok(())
}

/// True when `dir` holds a `.takewhale` folder. An empty one is a half-deleted
/// repository, not a new one, so it is an error (IMP-021).
fn has_repo_dir(dir: &Path) -> Result<bool> {
    let m = dir.join(".takewhale");
    if !m.exists() {
        return Ok(false);
    }
    if m.read_dir().is_ok_and(|mut d| d.next().is_none()) {
        anyhow::bail!(
            "The .takewhale folder in {} is empty. This repository is damaged or incomplete.",
            dir.display()
        );
    }
    Ok(true)
}

/// Find the root of the Takewhale repository by walking up from current directory.
///
/// # Returns
/// - `Ok(PathBuf)` - Path to repository root (directory containing `.takewhale`)
/// - `Err` - If not inside a Takewhale repository
///
/// # Example
/// ```no_run
/// use takewhale_cli::repo::find_repo_root;
///
/// let root = find_repo_root()?;
/// println!("Repository at: {}", root.display());
/// # Ok::<(), anyhow::Error>(())
/// ```
pub fn find_repo_root() -> Result<PathBuf> {
    // Honor -C flag (stored as TAKEWHALE_REPO env var by main.rs)
    if let Ok(repo_path) = std::env::var("TAKEWHALE_REPO") {
        let path = PathBuf::from(&repo_path);
        // Try as-is first
        if has_repo_dir(&path)? {
            return Ok(path);
        }
        // Try canonicalized
        if let Ok(canonical) = dunce::canonicalize(&path)
            && has_repo_dir(&canonical)?
        {
            return Ok(canonical);
        }
        // Walk up from the given path
        return find_repo_root_from(&path);
    }

    let mut current = std::env::current_dir()?;

    loop {
        if has_repo_dir(&current)? {
            return Ok(current);
        }

        if !current.pop() {
            anyhow::bail!("Not a takewhale repository (or any parent up to mount point)");
        }
    }
}

/// Find repository root from a specific starting path.
///
/// # Arguments
/// * `start` - Starting directory to search from
///
/// # Returns
/// - `Ok(PathBuf)` - Path to repository root
/// - `Err` - If not inside a Takewhale repository
pub fn find_repo_root_from(start: &std::path::Path) -> Result<PathBuf> {
    let mut current = start.to_path_buf();

    loop {
        if has_repo_dir(&current)? {
            return Ok(current);
        }

        if !current.pop() {
            anyhow::bail!("Not a takewhale repository (or any parent up to mount point)");
        }
    }
}

/// Which credential-resolution tier answered (I11). Threaded through so a
/// 401 can invalidate specifically the OS-keychain cache without touching
/// an env var or an explicit `config.toml` value — those are the user's own
/// stated intent, and a failed request must never silently erase them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    Env,
    Config,
    Keychain,
    None,
}

/// Resolve client credentials for talking to `remote_name` (M2 client auth,
/// OS-keychain tier added for I10, reordered + origin-keyed for I11).
///
/// Precedence: env `TAKEWHALE_TOKEN` / `TAKEWHALE_API_KEY` → explicit
/// per-remote config (`remotes.<name>.token` / `.api_key` in config.toml) →
/// OS keychain (skipped entirely if `TAKEWHALE_NO_KEYRING` is set) → `None`.
/// `token` wins over `api_key` within the config tier if a remote somehow
/// has both set. Threaded into `ProtocolClient::with_credentials` by every
/// remote command (fetch, pull, push, clone, download, lock).
///
/// The config tier now outranks the keychain (I11): an explicitly
/// configured token is the operator's stated intent and must beat an opaque
/// write-cache — see [`remember_credentials`] for why the keychain is a
/// cache, not a source of truth. Env still wins over both, matching
/// `credentials_resolution_test.rs`'s "env beats config" assertion.
///
/// Missing/no remote entry (e.g. `clone`, which has no repo config yet) or
/// unknown `remote_name` falls straight through to the next tier.
///
/// Callers should follow up with [`remember_credentials`] once these
/// credentials have been accepted by the server, so the next invocation can
/// skip straight to the (faster, no file/env lookup) keychain tier. On a
/// 401, callers should use [`resolve_credentials_tiered`] instead so they
/// have a [`CredentialSource`] to pass to [`invalidate_on_unauthorized`].
pub fn resolve_credentials(
    repo_root: &Path,
    config: &takewhale_config::Config,
    remote_name: &str,
) -> takewhale_protocol::Credentials {
    resolve_credentials_tiered(repo_root, config, remote_name).0
}

/// The env tier: `TAKEWHALE_TOKEN`, then `TAKEWHALE_API_KEY` (blank = unset).
fn env_credentials() -> Option<takewhale_protocol::Credentials> {
    let var = |k| {
        std::env::var(k)
            .ok()
            .filter(|v: &String| !v.trim().is_empty())
    };
    var("TAKEWHALE_TOKEN")
        .map(takewhale_protocol::Credentials::Bearer)
        .or_else(|| var("TAKEWHALE_API_KEY").map(takewhale_protocol::Credentials::ApiKey))
}

/// Like [`resolve_credentials`], but also returns which tier answered — the
/// [`CredentialSource`] a caller needs to invalidate the keychain (and only
/// the keychain) on a 401 via [`invalidate_on_unauthorized`].
pub fn resolve_credentials_tiered(
    repo_root: &Path,
    config: &takewhale_config::Config,
    remote_name: &str,
) -> (takewhale_protocol::Credentials, CredentialSource) {
    if let Some(creds) = env_credentials() {
        return (creds, CredentialSource::Env);
    }
    if let Some(remote) = config.remotes.get(remote_name) {
        if let Some(token) = remote.token.as_deref().filter(|t| !t.trim().is_empty()) {
            warn_if_config_world_readable(repo_root);
            return (
                takewhale_protocol::Credentials::Bearer(token.to_string()),
                CredentialSource::Config,
            );
        }
        if let Some(key) = remote.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
            warn_if_config_world_readable(repo_root);
            return (
                takewhale_protocol::Credentials::ApiKey(key.to_string()),
                CredentialSource::Config,
            );
        }
    }
    if !keyring_disabled()
        && let Some(creds) = keyring_read_with_migration(config, remote_name)
    {
        return (creds, CredentialSource::Keychain);
    }
    (
        takewhale_protocol::Credentials::None,
        CredentialSource::None,
    )
}

/// True if the OS-keychain tier should be skipped entirely (opt-out knob,
/// I10) — resolution behaves exactly as it did before this feature existed.
fn keyring_disabled() -> bool {
    std::env::var_os("TAKEWHALE_NO_KEYRING").is_some()
}

/// Service name every Takewhale keychain entry is stored under. Shared with
/// `encryption.rs`, which keys the at-rest master key under the same service.
pub(crate) const KEYRING_SERVICE: &str = "takewhale";

/// scheme+host+port for a remote URL — the shared "origin" normalization
/// used both as the keychain account key (I11, below) and to gate
/// credential attachment in `download`'s full-URL mode (see
/// [`host_matches_remote`]). Port is the explicit port if given, else the
/// scheme's well-known default (80/443/...); either URL failing to parse or
/// missing a host yields `None` (fail closed for `host_matches_remote`'s
/// caller; falls back to the bare URL string for the keychain-key caller).
pub(crate) fn remote_origin(url_str: &str) -> Option<String> {
    let url = url::Url::parse(url_str).ok()?;
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    Some(format!("{}://{}:{}", url.scheme(), host, port))
}

/// Keychain account key for a remote (I11): the *origin* (scheme+host+port)
/// of the resolved remote URL when one is configured and parses as a URL,
/// else the bare remote name. Re-keying by origin rather than the full
/// remote URL means one `auth login` covers every repo on the same server —
/// and lets `clone` find a credential before any repo-local config exists,
/// since the config tier has no token to fall back to at that point.
fn keyring_account(config: &takewhale_config::Config, remote_name: &str) -> String {
    let url = config
        .resolve_remote_url(remote_name)
        .unwrap_or_else(|_| remote_name.to_string());
    remote_origin(&url).unwrap_or(url)
}

/// Pre-I11 keychain entries were keyed by the full resolved remote URL
/// rather than its origin. Used only as a read-side migration fallback so
/// upgrading doesn't silently log out every existing user.
fn legacy_keyring_account(config: &takewhale_config::Config, remote_name: &str) -> String {
    config
        .resolve_remote_url(remote_name)
        .unwrap_or_else(|_| remote_name.to_string())
}

/// Read a previously-stored credential from the OS keychain. Any failure —
/// locked/unavailable keychain service, missing entry, corrupt payload —
/// degrades silently to `None`: a broken keyring must never break a
/// push/fetch that would otherwise work off env or config.toml.
fn keyring_read(account: &str) -> Option<takewhale_protocol::Credentials> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, account).ok()?;
    let stored = entry.get_password().ok()?;
    let (kind, value) = stored.split_once(':')?;
    match kind {
        "bearer" => Some(takewhale_protocol::Credentials::Bearer(value.to_string())),
        "apikey" => Some(takewhale_protocol::Credentials::ApiKey(value.to_string())),
        _ => None,
    }
}

/// Read the keychain tier with I11's origin migration: try the origin-keyed
/// account first, then (only if that key differs) the legacy full-URL
/// account. A legacy hit is written under the origin key and the legacy
/// entry removed, so migration happens exactly once per remote — every
/// failure along the way (parse, keyring I/O) degrades silently, same as
/// [`keyring_read`] itself.
fn keyring_read_with_migration(
    config: &takewhale_config::Config,
    remote_name: &str,
) -> Option<takewhale_protocol::Credentials> {
    let origin_account = keyring_account(config, remote_name);
    if let Some(creds) = keyring_read(&origin_account) {
        return Some(creds);
    }
    let legacy_account = legacy_keyring_account(config, remote_name);
    if legacy_account == origin_account {
        return None;
    }
    let creds = keyring_read(&legacy_account)?;
    if let Some(payload) = credential_payload(&creds)
        && let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &origin_account)
    {
        let _ = entry.set_password(&payload);
    }
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &legacy_account) {
        let _ = entry.delete_credential();
    }
    Some(creds)
}

/// Serialize a credential into the `"<kind>:<value>"` keychain payload
/// format read back by [`keyring_read`]. `None` for `Credentials::None`,
/// which is never itself written to the keychain.
fn credential_payload(creds: &takewhale_protocol::Credentials) -> Option<String> {
    match creds {
        takewhale_protocol::Credentials::Bearer(t) => Some(format!("bearer:{t}")),
        takewhale_protocol::Credentials::ApiKey(k) => Some(format!("apikey:{k}")),
        takewhale_protocol::Credentials::None => None,
    }
}

/// Write-through: persist `creds` into the OS keychain after the server has
/// accepted a request made with them, so the next command for this remote
/// resolves straight from the keychain tier when env/config don't provide
/// one (I11: the keychain tier is checked *after* config now, so this is
/// purely a fallback cache — it no longer risks shadowing a subsequently
/// fixed `config.toml`/env value).
///
/// Call only after a successful (non-error) response — never speculatively.
/// No-op if `TAKEWHALE_NO_KEYRING` is set, `creds` is `Credentials::None`, or
/// the keychain write fails (best-effort, same "never break a working
/// command" rule as the read side).
///
/// ponytail: re-writing a value that was itself just read from the keychain
/// is a harmless idempotent no-op, so every call site can call this
/// unconditionally after success without checking [`CredentialSource`] first.
pub fn remember_credentials(
    config: &takewhale_config::Config,
    remote_name: &str,
    creds: &takewhale_protocol::Credentials,
) {
    // Env credentials are per-process (a CI job, a script). Env outranks every
    // other tier, so if one is set it is what `creds` came from: caching it
    // would overwrite the user's own sign-in for this server.
    if keyring_disabled() || env_credentials().is_some() {
        return;
    }
    let Some(payload) = credential_payload(creds) else {
        return;
    };
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &keyring_account(config, remote_name)) {
        let _ = entry.set_password(&payload);
    }
}

/// Store credentials directly under an explicit server origin, bypassing
/// remote-name/config resolution entirely (`takewhale auth login`/`register`,
/// which may run before any repo — and therefore any `remotes.<name>`
/// config — exists). Once a repo is later cloned from that same origin,
/// [`remember_credentials`]'s normal per-remote path reads back from this
/// same keychain entry, since both key by origin (I11).
pub fn remember_credentials_for_origin(origin: &str, creds: &takewhale_protocol::Credentials) {
    if keyring_disabled() {
        return;
    }
    let Some(payload) = credential_payload(creds) else {
        return;
    };
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, origin) {
        let _ = entry.set_password(&payload);
    }
}

/// Store an explicit remote bearer token in the OS keychain (never in
/// config.toml). Unlike [`remember_credentials`] this is not best-effort: a
/// missing keychain (`TAKEWHALE_NO_KEYRING`, headless box without a secret
/// service) is an error, so the token is never silently written in plaintext.
pub fn store_remote_token(
    config: &takewhale_config::Config,
    remote_name: &str,
    token: &str,
) -> anyhow::Result<()> {
    let unavailable = |why: String| {
        crate::output::CodedError::new(
            "keychain_unavailable",
            format!(
                "cannot store the remote token: {why}. Tokens are kept in the OS keychain, \
                 not config.toml; set TAKEWHALE_TOKEN instead, or run where a keychain is available"
            ),
        )
    };
    if keyring_disabled() {
        return Err(unavailable("the keychain is disabled (TAKEWHALE_NO_KEYRING)".into()).into());
    }
    keyring::Entry::new(KEYRING_SERVICE, &keyring_account(config, remote_name))
        .and_then(|e| e.set_password(&format!("bearer:{token}")))
        .map_err(|e| unavailable(e.to_string()))?;
    Ok(())
}

/// Resolve credentials for a bare server origin, with no repo/config
/// context: env `TAKEWHALE_TOKEN`/`TAKEWHALE_API_KEY`, then the OS keychain
/// keyed by `origin`, then `None`. Used by `takewhale auth *` when given an
/// explicit `--server` (or run outside any repository) — there is no
/// `remotes.<name>` to consult in that case, so this is a smaller tier chain
/// than [`resolve_credentials_tiered`], not a replacement for it: inside a
/// repo with no `--server` override, callers should still resolve against
/// the repo's own `origin` remote via [`resolve_credentials_tiered`] so the
/// config tier and legacy-key migration keep working.
pub fn resolve_credentials_for_origin(
    origin: &str,
) -> (takewhale_protocol::Credentials, CredentialSource) {
    if let Some(creds) = env_credentials() {
        return (creds, CredentialSource::Env);
    }
    if !keyring_disabled()
        && let Some(creds) = keyring_read(origin)
    {
        return (creds, CredentialSource::Keychain);
    }
    (
        takewhale_protocol::Credentials::None,
        CredentialSource::None,
    )
}

/// Delete the keychain entry stored under `origin` directly (`takewhale auth
/// logout` with no local repo/remote context, or an explicit `--server`).
/// Returns `true` if an entry was actually removed.
pub fn forget_credentials_for_origin(origin: &str) -> bool {
    if keyring_disabled() {
        return false;
    }
    keyring::Entry::new(KEYRING_SERVICE, origin)
        .ok()
        .and_then(|e| e.delete_credential().ok())
        .is_some()
}

/// Delete both the origin-keyed and (if different) legacy full-URL-keyed
/// keychain entries for `remote_name` (`takewhale auth logout` run inside a
/// repo). Returns `true` if either was removed.
pub fn forget_credentials(config: &takewhale_config::Config, remote_name: &str) -> bool {
    if keyring_disabled() {
        return false;
    }
    let origin_account = keyring_account(config, remote_name);
    let origin_removed = keyring::Entry::new(KEYRING_SERVICE, &origin_account)
        .ok()
        .and_then(|e| e.delete_credential().ok())
        .is_some();
    let legacy_account = legacy_keyring_account(config, remote_name);
    let legacy_removed = if legacy_account != origin_account {
        keyring::Entry::new(KEYRING_SERVICE, &legacy_account)
            .ok()
            .and_then(|e| e.delete_credential().ok())
            .is_some()
    } else {
        false
    };
    origin_removed || legacy_removed
}

/// True if the server answered 401 Unauthorized (a typed `HttpError` anywhere
/// in the chain).
fn is_unauthorized(err: &anyhow::Error) -> bool {
    err.chain().any(|c| {
        c.downcast_ref::<takewhale_protocol::http_error::HttpError>()
            .is_some_and(|h| h.status == 401)
    })
}

/// True if a 401 observed on a call made with `source` credentials should
/// invalidate the keychain: only when `source` is
/// [`CredentialSource::Keychain`] — an env var or an explicit config.toml
/// token is the user's own stated intent and must never be silently erased
/// by a failed request; only the opaque write-cache is safe to blow away
/// automatically. Split out from [`invalidate_on_unauthorized`] so the
/// decision can be unit-tested without touching a real keychain.
fn should_invalidate_keychain(source: CredentialSource, err: &anyhow::Error) -> bool {
    source == CredentialSource::Keychain && is_unauthorized(err)
}

/// On a 401 whose credential came from the keychain, delete that keychain
/// entry so the next [`resolve_credentials`]/[`resolve_credentials_tiered`]
/// call for this remote falls through to the next tier instead of reusing
/// the same bad cached value forever (I11). Returns `true` if it
/// invalidated anything — callers should then re-resolve and retry the call
/// once. No-op (`false`) for every other tier or non-401 error.
pub fn invalidate_on_unauthorized(
    config: &takewhale_config::Config,
    remote_name: &str,
    source: CredentialSource,
    err: &anyhow::Error,
) -> bool {
    if !should_invalidate_keychain(source, err) {
        return false;
    }
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &keyring_account(config, remote_name)) {
        let _ = entry.delete_credential();
    }
    true
}

/// True if `typed_url` and `remote_url` point at the same host for
/// credential-attachment purposes (F4): same origin (scheme+host+effective
/// port — see [`remote_origin`]). Path, query, and userinfo are ignored;
/// either URL failing to parse is treated as "no match" (fail closed).
///
/// Used only to gate credential attachment in `download`'s full-URL mode:
/// env/config credentials are attached only if the user-typed URL's host
/// matches one of the repo's configured remotes, so a typo'd or malicious
/// host never receives a token meant for the real remote.
pub fn host_matches_remote(typed_url: &str, remote_url: &str) -> bool {
    match (remote_origin(typed_url), remote_origin(remote_url)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Best-effort warning when a credential was just read from a config.toml
/// that's readable by group/other. Unix-only (real permission bits); on
/// Windows this is a no-op rather than shelling out to `icacls` for a
/// one-line advisory — add real ACL inspection if this ever matters more
/// than a nudge.
#[cfg(unix)]
fn warn_if_config_world_readable(repo_root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let config_path = repo_root.join(".takewhale").join("config.toml");
    if let Ok(meta) = std::fs::metadata(&config_path)
        && meta.permissions().mode() & 0o077 != 0
    {
        eprintln!(
            "warning: {} is readable by group/other and may contain a remote token or API key — consider `chmod 600` on it",
            config_path.display()
        );
    }
}

#[cfg(not(unix))]
fn warn_if_config_world_readable(_repo_root: &Path) {
    // ponytail: best-effort only, see doc comment above.
}

/// Determine the effective repo namespace (layout v2): env override wins,
/// then the value persisted in config.toml at init/clone time, then a
/// sanitized basename of the repo root as a last-resort fallback for repos
/// whose config predates `repo_namespace` (never written on disk in that
/// case — recomputed identically every time, since repo root doesn't move).
fn resolve_repo_namespace(repo_root: &Path, config: &takewhale_config::Config) -> String {
    if let Ok(ns) = std::env::var("TAKEWHALE_REPO_NAMESPACE")
        && !ns.trim().is_empty()
    {
        return takewhale_storage::sanitize_namespace(&ns);
    }
    if let Some(ns) = &config.repo_namespace
        && !ns.trim().is_empty()
    {
        return takewhale_storage::sanitize_namespace(ns);
    }
    // Canonicalize first: callers may pass `.` (fsck/verify `--path` default)
    // or a `..`-ending path, neither of which has a file name.
    let canonical = dunce::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let basename = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".to_string());
    takewhale_storage::sanitize_namespace(&basename)
}

/// Resolve this repository's identity (namespace-collision guard, M2).
///
/// Returns the `repo_id` persisted in `config.repo_id`. For configs written
/// before this field existed (`None`), generates a fresh one and writes it
/// back to `config.toml` immediately — "generate-and-write on first open" —
/// so the value is stable across subsequent invocations rather than being
/// silently unowned or regenerated every run (which would make the
/// collision guard useless: a marker adopted with a throwaway id would
/// mismatch on the very next open).
async fn resolve_repo_id(repo_root: &Path, config: &takewhale_config::Config) -> Result<String> {
    if let Some(id) = &config.repo_id
        && !id.trim().is_empty()
    {
        return Ok(id.clone());
    }
    let id = takewhale_storage::generate_repo_id();
    let mut updated = config.clone();
    updated.repo_id = Some(id.clone());
    updated
        .save(repo_root)
        .context("Failed to persist newly generated repo_id to config.toml")?;
    Ok(id)
}

/// Create the appropriate storage backend based on repository config.
///
/// Reads `.takewhale/config.toml` to determine backend type (filesystem, S3, Azure, GCS).
/// Falls back to local filesystem if config is missing or uses default storage.
///
/// Layout v2: the returned backend is always wrapped in
/// [`takewhale_storage::NamespacedBackend`] so every key is transparently
/// prefixed `"<repo_namespace>/"` — this is one of exactly two production
/// construction sites (the other is the server's `build_storage_backend`);
/// every backend arm below funnels through the same wrap-before-return path.
///
/// # Arguments
/// * `repo_root` - Root of the takewhale repository (parent of .takewhale/)
///
/// # Returns
/// An `Arc<dyn StorageBackend>` configured per the repository's config.toml
pub async fn create_storage_backend(repo_root: &Path) -> Result<Arc<dyn StorageBackend>> {
    // BUG-003: opening storage creates files (config, layout marker). Only
    // `init` and `clone` build `.takewhale` first; every other caller must
    // already be inside a repository, or a read command would invent one.
    if !repo_root.join(".takewhale").is_dir() {
        anyhow::bail!("Not a takewhale repository: {}", repo_root.display());
    }
    // DC-7/D3: the at-rest key is installed once per process, from the root
    // `find_repo_root()` walks *upward* to. Every local ODB gets its storage
    // from here, so this is the one place that can tell whether the repository
    // about to be opened is the one that key belongs to. It is not: `takewhale
    // clone <url> sub` run inside an encrypted repo would seal `sub`'s objects
    // under the outer repo's key, and `sub` gets no key file of its own.
    // Checked before any I/O — a guard after the first write is not a guard.
    //
    // The unlock comes first: it is deferred to here (see
    // `encryption::install_armed_key`) so commands that never build storage do
    // not pay for a key they never use, which means the scope check has to run
    // after it or it would have nothing installed to compare against.
    crate::encryption::install_armed_key()?;
    takewhale_compression::ensure_key_scope(repo_root)?;

    let takewhale_dir = repo_root.join(".takewhale");

    // `Config::load` already returns the default when config.toml is absent,
    // so an `Err` here means the file EXISTS and could not be read — and that
    // must not be swallowed.
    //
    // It used to be (`.unwrap_or_default()`), and the consequence was silent
    // repository damage rather than a failed command: a default config has no
    // `repo_namespace`, no `repo_id` and `cdc_seed = 0`, so `resolve_repo_id`
    // below would mint a fresh id and PERSIST the whole default config over the
    // real one. The repo lost its chunking seed (changing every future chunk
    // boundary), its storage namespace (pointing writes at a different prefix),
    // and its identity — then reported a namespace collision with itself on the
    // next command. Reachable from any unreadable config; found by making the
    // parser strict, which turned "rare" into "a typo away".
    let config = takewhale_config::Config::load(repo_root).await?;

    let ns = resolve_repo_namespace(repo_root, &config);
    let repo_id = resolve_repo_id(repo_root, &config).await?;
    let inner = create_inner_storage_backend(repo_root, &takewhale_dir, &config).await?;
    let namespaced = takewhale_storage::NamespacedBackend::new(inner, ns)
        .context("Failed to construct namespaced storage backend")?;

    takewhale_storage::check_or_write_layout_marker(
        &namespaced,
        takewhale_config::CURRENT_LAYOUT_VERSION,
        &repo_id,
    )
    .await
    .context("Layout version check failed")?;

    Ok(Arc::new(namespaced))
}

async fn create_inner_storage_backend(
    repo_root: &Path,
    takewhale_dir: &Path,
    config: &takewhale_config::Config,
) -> Result<Arc<dyn StorageBackend>> {
    match &config.storage {
        takewhale_config::StorageConfig::FileSystem(fs_config) => {
            let storage_path = if std::path::Path::new(&fs_config.base_path).is_absolute() {
                PathBuf::from(&fs_config.base_path)
            } else if fs_config.base_path == "./data" {
                // Default config value - use .takewhale
                takewhale_dir.to_path_buf()
            } else {
                repo_root.join(&fs_config.base_path)
            };
            let storage = takewhale_storage::LocalBackend::new(&storage_path)
                .await
                .context("Failed to initialize filesystem storage backend")?;
            Ok(Arc::new(storage))
        }
        takewhale_config::StorageConfig::S3(s3_config) => {
            // The CLI reads credentials from the config file only. Without this,
            // empty keys surface later as a signature error from the server.
            let has = |v: &Option<String>| v.as_ref().is_some_and(|s| !s.is_empty());
            if !has(&s3_config.access_key_id) || !has(&s3_config.secret_access_key) {
                anyhow::bail!(
                    "S3 credentials are missing. Set storage.access_key_id and \
                     storage.secret_access_key in .takewhale/config.toml."
                );
            }
            if let Some(endpoint) = &s3_config.endpoint {
                // S3-compatible (MinIO, DigitalOcean Spaces, etc.)
                let storage = takewhale_storage::MinIOBackend::new_with_prefix(
                    endpoint,
                    &s3_config.bucket,
                    s3_config.access_key_id.as_deref().unwrap_or(""),
                    s3_config.secret_access_key.as_deref().unwrap_or(""),
                    &s3_config.prefix,
                )
                .await
                .context("Failed to initialize S3-compatible storage backend")?;
                Ok(Arc::new(storage))
            } else {
                // AWS S3
                let aws_endpoint = format!("https://s3.{}.amazonaws.com", s3_config.region);
                let storage = takewhale_storage::MinIOBackend::new_with_prefix(
                    &aws_endpoint,
                    &s3_config.bucket,
                    s3_config.access_key_id.as_deref().unwrap_or(""),
                    s3_config.secret_access_key.as_deref().unwrap_or(""),
                    &s3_config.prefix,
                )
                .await
                .context("Failed to initialize AWS S3 storage backend")?;
                Ok(Arc::new(storage))
            }
        }
        takewhale_config::StorageConfig::Azure(azure_config) => {
            // Credential choice is the config enum's job now; this match is
            // total, so a new auth variant is a compile error here rather than
            // a runtime "requires either ..." bail.
            use takewhale_config::AzureAuth;
            let Some(auth) = &azure_config.auth else {
                anyhow::bail!(
                    "Azure backend config is missing its `auth` block (pre-v3 flat format?); \
                        run any takewhale command in the repo to migrate, or see CONFIGURATION.md"
                );
            };
            let storage = match auth {
                AzureAuth::ConnectionString { value } => {
                    takewhale_storage::AzureBackend::with_connection_string_and_prefix(
                        &azure_config.container,
                        value,
                        &azure_config.prefix,
                    )
                    .await
                    .context("Failed to initialize Azure storage backend")?
                }
                AzureAuth::AccountKey {
                    account_name,
                    account_key,
                } => takewhale_storage::AzureBackend::with_account_key_and_prefix(
                    account_name,
                    &azure_config.container,
                    account_key,
                    &azure_config.prefix,
                )
                .await
                .context("Failed to initialize Azure storage backend")?,
                AzureAuth::Sas {
                    account_name,
                    token,
                } => takewhale_storage::AzureBackend::with_sas_token_and_prefix(
                    account_name,
                    &azure_config.container,
                    token,
                    &azure_config.prefix,
                )
                .await
                .context("Failed to initialize Azure storage backend")?,
                AzureAuth::Emulator => {
                    takewhale_storage::AzureBackend::with_connection_string_and_prefix(
                        &azure_config.container,
                        takewhale_config::AZURITE_DEV_CONNECTION_STRING,
                        &azure_config.prefix,
                    )
                    .await
                    .context("Failed to initialize Azure storage backend (emulator)")?
                }
            };
            Ok(Arc::new(storage))
        }
        takewhale_config::StorageConfig::GCS(gcs_config) => {
            let credentials_path = gcs_config.credentials_path.as_deref().unwrap_or("");

            let mut config =
                takewhale_storage::GcsConfig::new(&gcs_config.project_id, &gcs_config.bucket);
            if !gcs_config.prefix.is_empty() {
                config.prefix = Some(gcs_config.prefix.clone());
            }

            let storage = if credentials_path.is_empty() {
                takewhale_storage::GcsBackend::with_default_credentials_and_config(config)
                    .await
                    .context("Failed to initialize GCS storage backend")?
            } else {
                takewhale_storage::GcsBackend::with_config(config, credentials_path)
                    .await
                    .context("Failed to initialize GCS storage backend")?
            };
            Ok(Arc::new(storage))
        }
        takewhale_config::StorageConfig::Multi(_) => {
            anyhow::bail!("Multi-backend storage is not yet implemented");
        }
    }
}

/// Collect the tip OIDs of every local ref (heads, tags, remotes) as a
/// deduplicated list of hex strings suitable for use as the `have` field in a
/// pack-negotiation request.
///
/// This is the *small* shape of have-set negotiation: rather than shipping
/// the full object closure across the wire, we send only ref tips (tens of
/// OIDs even for large repos) and let the server expand the closure locally
/// from its own ODB. Any symbolic refs are resolved to their underlying OID;
/// any refs that fail to read are skipped silently — stale or corrupted
/// local state must not block a fetch.
///
/// Used by `fetch` and `pull` to enable incremental object transfer.
///
/// **BUG-008 correctness note:** every OID emitted here must be present in
/// the local ODB. Clone pre-populates `refs/remotes/origin/<branch>` for
/// **every** advertised branch but only ships objects reachable from the
/// default branch. If we advertise an OID as "have" without verifying the
/// object is actually present, the server will prune its closure and send
/// nothing — leaving the user unable to pull the non-default branch.
///
/// We filter via [`ObjectDatabase::exists`] which does a cache probe plus
/// a single storage-existence check (no content read), so the added cost
/// is O(number_of_refs) cheap I/O with zero memory overhead.
pub async fn collect_local_have(refdb: &RefDatabase, odb: &ObjectDatabase) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();

    // Walk every namespace that can plausibly mirror objects on the server:
    // - heads: local branches the user may have pushed
    // - remotes: tracking refs (guaranteed to exist on the server modulo race)
    // - tags: lightweight + annotated tag tips
    for namespace in ["heads", "remotes", "tags"] {
        let ref_names = match refdb.list(namespace).await {
            Ok(names) => names,
            Err(_) => continue,
        };

        for name in ref_names {
            // Prefer `resolve` so symbolic refs (HEAD → refs/heads/main) get
            // followed to their direct OID.
            if let Ok(oid) = refdb.resolve(&name).await {
                let hex = oid.to_hex();
                if !seen.insert(hex.clone()) {
                    continue;
                }
                // Only advertise as "have" if the object really is in our ODB.
                // Skipping silently on `exists()` errors is deliberate: a
                // transient storage hiccup should trigger a full re-download
                // rather than claim to have data we can't read.
                if odb.exists(&oid).await.unwrap_or(false) {
                    out.push(hex);
                }
            }
        }
    }

    out
}

/// End the "not downloaded yet" exemption for every branch whose commit is now
/// local (BUG-006). Call it wherever objects may have arrived. A failure only
/// warns: the download itself succeeded.
pub async fn prune_lazy_refs(repo_root: &Path, odb: &ObjectDatabase) {
    if let Err(e) = takewhale_versioning::lazy_refs::prune_present(repo_root, odb).await {
        crate::output::warning(&format!(
            "Could not update the list of branches that are not downloaded: {e}"
        ));
    }
}

/// Write a tracking ref for a server branch whose objects may not be local, and
/// list it as "not downloaded" when its commit is absent, so fsck stays clean.
/// Every writer of a tracking ref that skips the download goes through here.
pub async fn write_tracking_ref(
    refdb: &RefDatabase,
    repo_root: &Path,
    odb: &ObjectDatabase,
    name: &str,
    oid: takewhale_versioning::Oid,
) -> Result<()> {
    refdb
        .write(&takewhale_versioning::Ref::new_direct(
            name.to_string(),
            oid,
        ))
        .await?;
    // ponytail: load-modify-save without a lock. Two commands at once can drop an
    // entry; fsck then fails safe and the next fetch puts it back.
    let mut lazy = takewhale_versioning::lazy_refs::load(repo_root);
    let changed = if odb.exists(&oid).await.unwrap_or(false) {
        lazy.remove(name).is_some()
    } else {
        lazy.insert(name.to_string(), oid) != Some(oid)
    };
    if changed {
        takewhale_versioning::lazy_refs::save(repo_root, &lazy)
            .context("Could not record the branches that were not downloaded")?;
    }
    Ok(())
}

/// Like [`collect_local_have`] but skips the object-presence filter.
///
/// Useful for push paths where the client has just written the objects
/// locally and is trying to tell the server which ones not to send back.
/// Fetch/pull callers must use [`collect_local_have`] to avoid the
/// advertised-but-missing remote-tracking OID problem described there.
#[allow(dead_code)]
pub async fn collect_local_have_unchecked(refdb: &RefDatabase) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for namespace in ["heads", "remotes", "tags"] {
        let ref_names = match refdb.list(namespace).await {
            Ok(names) => names,
            Err(_) => continue,
        };
        for name in ref_names {
            if let Ok(oid) = refdb.resolve(&name).await {
                let hex = oid.to_hex();
                if seen.insert(hex.clone()) {
                    out.push(hex);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_find_repo_root_from() {
        let temp = TempDir::new().unwrap();
        let repo_root = temp.path();

        // Create .takewhale directory
        std::fs::create_dir(repo_root.join(".takewhale")).unwrap();
        // An empty one now counts as damaged (IMP-021), so give it a HEAD.
        std::fs::write(repo_root.join(".takewhale").join("HEAD"), "").unwrap();

        // Create nested directory
        let nested = repo_root.join("src").join("commands");
        std::fs::create_dir_all(&nested).unwrap();

        // Should find root from nested path
        let found = find_repo_root_from(&nested).unwrap();
        assert_eq!(found, repo_root);
    }

    /// BUG-003: opening storage outside a repository must fail and write nothing.
    #[tokio::test]
    async fn create_storage_backend_refuses_a_folder_without_takewhale() {
        let temp = TempDir::new().unwrap();
        let result = create_storage_backend(temp.path()).await;
        assert!(result.is_err(), "storage opened outside a repository");
        assert_eq!(
            std::fs::read_dir(temp.path()).unwrap().count(),
            0,
            "a failed open left files behind"
        );
    }

    /// M6: an S3 config without keys says so, instead of a signature error later.
    #[tokio::test]
    async fn s3_without_credentials_names_the_missing_config() {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().join(".takewhale");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[storage]\nbackend = \"s3\"\nbucket = \"my-bucket\"\nregion = \"us-east-1\"\n",
        )
        .unwrap();
        let err = create_storage_backend(temp.path()).await.err().unwrap();
        assert!(
            format!("{err:#}").contains("S3 credentials are missing"),
            "{err:#}"
        );
    }

    #[test]
    fn test_find_repo_root_from_not_found() {
        let temp = TempDir::new().unwrap();
        // No .takewhale directory
        let result = find_repo_root_from(temp.path());
        assert!(result.is_err());
    }

    /// `fsck`/`verify` pass their `--path` default (`.`) straight through, and
    /// `.`/`..` have no file name. The namespace must still be the directory's
    /// real name, or the command reads an empty `repo/` prefix in the bucket
    /// and reports a healthy repository as missing its objects.
    #[test]
    fn namespace_fallback_uses_real_dir_name_for_dot_paths() {
        if std::env::var_os("TAKEWHALE_REPO_NAMESPACE").is_some() {
            return; // env override wins by design; nothing to check
        }
        let temp = TempDir::new().unwrap();
        let proj = temp.path().join("my-proj");
        std::fs::create_dir_all(proj.join("sub")).unwrap();
        let config = takewhale_config::Config::default();
        let via_dotdot = resolve_repo_namespace(&proj.join("sub").join(".."), &config);
        assert_eq!(via_dotdot, takewhale_storage::sanitize_namespace("my-proj"));
    }

    #[test]
    fn strip_verbatim_drops_only_the_prefix() {
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\C:\a\b.txt")),
            PathBuf::from(r"C:\a\b.txt")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\host\share\x")),
            PathBuf::from(r"\\host\share\x")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"C:\a\b.txt")),
            PathBuf::from(r"C:\a\b.txt")
        );
    }

    #[cfg(windows)]
    #[test]
    fn repo_relative_handles_verbatim_and_refuses_outside() {
        let root = Path::new(r"C:\work\repo");
        // The shape `dunce::canonicalize` returns for >260 chars, reserved names.
        assert_eq!(
            repo_relative(root, Path::new(r"\\?\C:\work\repo\r\aux.txt")).unwrap(),
            PathBuf::from("r/aux.txt")
        );
        assert_eq!(
            repo_relative(root, Path::new(r"C:\work\repo\a b\c.txt")).unwrap(),
            PathBuf::from("a b/c.txt")
        );
        let err = repo_relative(root, Path::new(r"\\?\D:\elsewhere\x.txt")).unwrap_err();
        assert!(format!("{err:#}").contains("elsewhere"), "{err:#}");
        // Never falls back to returning an absolute path.
        assert!(repo_relative(root, Path::new(r"C:\work\other\x.txt")).is_err());
        assert!(normalize_path(Path::new(r"D:\elsewhere\x.txt"), root).is_err());
    }

    #[test]
    fn repo_relative_refuses_the_repository_folder_itself() {
        let root = std::env::temp_dir();
        assert!(repo_relative(&root, &root).is_err());
    }

    #[test]
    fn repo_relative_refuses_parent_dirs() {
        let root = std::env::temp_dir();
        assert!(repo_relative(&root, &root.join("a").join("..").join("..").join("x")).is_err());
    }

    #[test]
    fn test_normalize_path_strips_dot_slash() {
        let temp = TempDir::new().unwrap();
        let repo_root = dunce::canonicalize(temp.path()).unwrap();

        // Create a file to test with
        let file_path = repo_root.join("test.ai");
        std::fs::write(&file_path, "test").unwrap();

        // ./test.ai should normalize to test.ai
        let dot_slash = Path::new("./test.ai");
        let result = normalize_path(dot_slash, &repo_root).unwrap();
        assert_eq!(result, PathBuf::from("test.ai"));
    }

    #[test]
    fn test_normalize_path_absolute() {
        let temp = TempDir::new().unwrap();
        let repo_root = dunce::canonicalize(temp.path()).unwrap();

        let file_path = repo_root.join("subdir").join("file.psd");
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, "test").unwrap();

        let result = normalize_path(&file_path, &repo_root).unwrap();
        assert_eq!(result, PathBuf::from("subdir/file.psd"));
    }

    #[test]
    fn test_normalize_path_backslash() {
        let temp = TempDir::new().unwrap();
        let repo_root = dunce::canonicalize(temp.path()).unwrap();

        // Simulate Windows-style path
        let result = normalize_path(Path::new(".\\test.ai"), &repo_root).unwrap();
        assert_eq!(result, PathBuf::from("test.ai"));
    }

    #[test]
    fn host_matches_remote_exact_match() {
        assert!(host_matches_remote(
            "http://host.example/repo/file.png",
            "http://host.example/repo"
        ));
    }

    #[test]
    fn host_matches_remote_case_insensitive_host() {
        assert!(host_matches_remote(
            "http://Host.Example/repo/file.png",
            "http://host.example/repo"
        ));
    }

    #[test]
    fn host_matches_remote_explicit_matches_default_port_http() {
        assert!(host_matches_remote(
            "http://host.example:80/repo/file.png",
            "http://host.example/repo"
        ));
    }

    #[test]
    fn host_matches_remote_explicit_matches_default_port_https() {
        assert!(host_matches_remote(
            "https://host.example:443/repo/file.png",
            "https://host.example/repo"
        ));
    }

    #[test]
    fn host_matches_remote_different_port_no_match() {
        assert!(!host_matches_remote(
            "http://host.example:8080/repo/file.png",
            "http://host.example/repo"
        ));
    }

    #[test]
    fn host_matches_remote_different_scheme_no_match() {
        assert!(!host_matches_remote(
            "https://host.example/repo/file.png",
            "http://host.example/repo"
        ));
    }

    #[test]
    fn host_matches_remote_ignores_path_and_userinfo() {
        assert!(host_matches_remote(
            "http://user:pass@host.example/some/other/path",
            "http://host.example/completely-different-repo-path"
        ));
    }

    #[test]
    fn host_matches_remote_different_host_no_match() {
        assert!(!host_matches_remote(
            "http://evil.example/repo/file.png",
            "http://host.example/repo"
        ));
    }

    // --- I11: origin normalization + 401-invalidation predicate ---

    #[test]
    fn remote_origin_maps_explicit_default_port_and_bare_url_to_one_key() {
        // https://h:443/x and https://h/y must collapse to the same
        // keychain account key: 443 is https's well-known default, so an
        // explicit :443 and no port at all are the same origin.
        assert_eq!(
            remote_origin("https://h:443/x"),
            remote_origin("https://h/y")
        );
    }

    #[test]
    fn remote_origin_different_port_is_a_different_key() {
        assert_ne!(
            remote_origin("https://h:8443/x"),
            remote_origin("https://h/y")
        );
    }

    #[test]
    fn should_invalidate_keychain_only_for_keychain_source_and_401() {
        let err_401: anyhow::Error =
            takewhale_protocol::http_error::http_error("GET", "/info/refs", 401, "").into();
        let err_500: anyhow::Error =
            takewhale_protocol::http_error::http_error("GET", "/info/refs", 500, "").into();
        // Text alone is not a 401: only the typed error counts.
        let err_text = anyhow::anyhow!("GET /info/refs failed with status: 401 Unauthorized");
        assert!(!should_invalidate_keychain(
            CredentialSource::Keychain,
            &err_text
        ));

        assert!(should_invalidate_keychain(
            CredentialSource::Keychain,
            &err_401
        ));
        assert!(!should_invalidate_keychain(
            CredentialSource::Keychain,
            &err_500
        ));
        assert!(!should_invalidate_keychain(CredentialSource::Env, &err_401));
        assert!(!should_invalidate_keychain(
            CredentialSource::Config,
            &err_401
        ));
        assert!(!should_invalidate_keychain(
            CredentialSource::None,
            &err_401
        ));
    }
}
