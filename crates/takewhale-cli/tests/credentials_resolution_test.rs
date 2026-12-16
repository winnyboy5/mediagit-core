// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

#![allow(unsafe_code)] // edition-2024: test-only env::set_var/remove_var requires unsafe

//! Client-auth credential resolution tests (M2 Step 1 + I10 OS-keychain tier
//! + I11 reorder/origin-key/401-invalidate).
//!
//! Precedence (I11): env `TAKEWHALE_TOKEN`/`TAKEWHALE_API_KEY` -> explicit
//! per-remote config (`remotes.<name>.token`/`.api_key`) -> OS keychain
//! (skippable via `TAKEWHALE_NO_KEYRING`) -> none. The config tier now
//! outranks the keychain: an explicitly configured token is the operator's
//! stated intent and must beat an opaque write-cache. The keychain is keyed
//! by *origin* (scheme+host+port), not the full remote URL, so one login
//! covers every repo on the same server.
//!
//! `credential_precedence_env_keychain_config_none` always sets
//! `TAKEWHALE_NO_KEYRING=1` so it never touches the real OS credential store
//! -- running `cargo test` shouldn't write real Windows Credential
//! Manager/macOS Keychain/Secret Service entries on a dev machine or CI
//! runner. The keychain tier itself is covered by
//! `keychain_tier_write_through_and_read_back` and
//! `keychain_legacy_full_url_entry_migrates_to_origin_key`, both opt-in
//! (`TAKEWHALE_TEST_REAL_KEYRING=1`) and each deletes the entries it creates.
//!
//! `TAKEWHALE_TOKEN`/`TAKEWHALE_API_KEY`/`TAKEWHALE_NO_KEYRING` are not touched
//! by any other test in this workspace (verified via grep). All tests below
//! share `ENV_LOCK` so they never race on these process-global vars even
//! though `cargo test` runs `#[test]` functions in this binary on parallel
//! threads.

use std::sync::Mutex;
use takewhale_cli::repo::{remember_credentials, resolve_credentials};
use takewhale_config::{Config, RemoteConfig};
use takewhale_protocol::Credentials;
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn config_with_remote(remote: RemoteConfig) -> Config {
    let mut config = Config::default();
    config.remotes.insert("origin".to_string(), remote);
    config
}

#[test]
fn credential_precedence_env_keychain_config_none() {
    let _guard = ENV_LOCK.lock().unwrap();
    let temp_dir = TempDir::new().unwrap();
    let repo_root = temp_dir.path();

    // Ensure a clean slate regardless of the outer environment. Keychain
    // disabled throughout this test -- it only exercises the env/config
    // tiers and their ordering relative to each other.
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_API_KEY") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::set_var("TAKEWHALE_NO_KEYRING", "1") };

    // 1. No config, no env -> None.
    let empty_config = Config::default();
    assert_eq!(
        resolve_credentials(repo_root, &empty_config, "origin"),
        Credentials::None
    );

    // 2. Env token set, no config -> Bearer from env.
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::set_var("TAKEWHALE_TOKEN", "env-token") };
    assert_eq!(
        resolve_credentials(repo_root, &empty_config, "origin"),
        Credentials::Bearer("env-token".to_string())
    );

    // 3. Env api key set (token unset), no config -> ApiKey from env.
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::set_var("TAKEWHALE_API_KEY", "env-key") };
    assert_eq!(
        resolve_credentials(repo_root, &empty_config, "origin"),
        Credentials::ApiKey("env-key".to_string())
    );
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_API_KEY") };

    // 4. Config token set AND env token set -> env wins now (I10 reordered
    //    env/explicit ahead of the file tier so env always overrides a
    //    checked-in or stale config.toml value).
    let mut remote = RemoteConfig::new("http://localhost:3000/repo");
    remote.token = Some("config-token".to_string());
    let config_with_token = config_with_remote(remote);
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::set_var("TAKEWHALE_TOKEN", "env-token-wins") };
    assert_eq!(
        resolve_credentials(repo_root, &config_with_token, "origin"),
        Credentials::Bearer("env-token-wins".to_string())
    );

    // 5. Config token set, no env -> config wins (file is still the last
    //    fallback tier, reached once env and keychain are both empty).
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };
    assert_eq!(
        resolve_credentials(repo_root, &config_with_token, "origin"),
        Credentials::Bearer("config-token".to_string())
    );

    // 6. Config api_key set (no config token, no env) -> config api_key.
    let mut remote = RemoteConfig::new("http://localhost:3000/repo");
    remote.api_key = Some("config-key".to_string());
    let config_with_key = config_with_remote(remote);
    assert_eq!(
        resolve_credentials(repo_root, &config_with_key, "origin"),
        Credentials::ApiKey("config-key".to_string())
    );

    // 7. Unknown remote name falls through to env, ignoring the "origin"
    //    entry entirely.
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::set_var("TAKEWHALE_TOKEN", "env-token-wins") };
    assert_eq!(
        resolve_credentials(repo_root, &config_with_token, "some-other-remote"),
        Credentials::Bearer("env-token-wins".to_string())
    );

    // Cleanup so this doesn't leak into any test that runs after it in the
    // same process.
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_API_KEY") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_NO_KEYRING") };
}

/// Exercises the real OS keychain: `remember_credentials` write-through
/// followed by `resolve_credentials` reading it back with no env/config
/// value to shadow it. Skipped by default (opt-in via
/// `TAKEWHALE_TEST_REAL_KEYRING=1`) since it writes an entry into whatever
/// credential store this machine has (Windows Credential Manager here) --
/// not something a routine `cargo test` run should do unprompted. Deletes
/// its one entry when done, pass or fail.
///
/// I11: the keychain is keyed by *origin* (scheme+host+port), not the full
/// remote URL -- the account below is deliberately a different repo path
/// (`takewhale-i10-keyring-test-repo-b`) than what a *different* remote on
/// the same host would use, to prove the entry is found by origin alone.
#[test]
fn keychain_tier_write_through_and_read_back() {
    if std::env::var_os("TAKEWHALE_TEST_REAL_KEYRING").is_none() {
        eprintln!(
            "skipping keychain_tier_write_through_and_read_back: set TAKEWHALE_TEST_REAL_KEYRING=1 to run against the real OS keychain"
        );
        return;
    }
    let _guard = ENV_LOCK.lock().unwrap();
    let temp_dir = TempDir::new().unwrap();
    let repo_root = temp_dir.path();

    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_API_KEY") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_NO_KEYRING") };

    let origin_account = "http://localhost:9999";
    let remote_url = "http://localhost:9999/takewhale-i10-keyring-test-repo-b";
    let mut remote = RemoteConfig::new(remote_url);
    remote.token = None; // nothing in config.toml -- only the keychain has it
    let config = config_with_remote(remote);

    // Belt-and-suspenders: delete any leftover entries from a previous
    // failed run before asserting on a fresh write. Cleans up both the
    // origin key this test writes to and the legacy full-URL key, in case
    // a prior version of this test (or a stale local keychain) left one.
    let cleanup = || {
        for account in [origin_account, remote_url] {
            if let Ok(entry) = keyring::Entry::new("takewhale", account) {
                let _ = entry.delete_credential();
            }
        }
    };
    cleanup();

    remember_credentials(
        &config,
        "origin",
        &Credentials::Bearer("keychain-token".to_string()),
    );

    // The entry must land under the origin key, not the full remote URL.
    let stored_under_origin =
        keyring::Entry::new("takewhale", origin_account).and_then(|e| e.get_password());
    assert!(
        stored_under_origin.is_ok(),
        "remember_credentials must write under the origin key, not the full remote URL"
    );

    let result = resolve_credentials(repo_root, &config, "origin");

    cleanup();

    assert_eq!(result, Credentials::Bearer("keychain-token".to_string()));
}

/// Env credentials (`TAKEWHALE_TOKEN` / `TAKEWHALE_API_KEY`) are per-process.
/// `remember_credentials` must not write them into the keychain: that let a
/// script pushing with an API key overwrite the user's saved sign-in for the
/// same server, and revoking that key then locked the user out (found by the
/// desktop real-app test w5.spec.ts). Opt-in, same reason as the tests above.
#[test]
fn env_credentials_are_never_written_to_the_keychain() {
    if std::env::var_os("TAKEWHALE_TEST_REAL_KEYRING").is_none() {
        eprintln!(
            "skipping env_credentials_are_never_written_to_the_keychain: set TAKEWHALE_TEST_REAL_KEYRING=1 to run against the real OS keychain"
        );
        return;
    }
    let _guard = ENV_LOCK.lock().unwrap();
    let origin_account = "http://localhost:9997";
    let config = config_with_remote(RemoteConfig::new(
        "http://localhost:9997/takewhale-env-not-cached",
    ));
    let read = || keyring::Entry::new("takewhale", origin_account).and_then(|e| e.get_password());
    let cleanup = || {
        if let Ok(entry) = keyring::Entry::new("takewhale", origin_account) {
            let _ = entry.delete_credential();
        }
    };
    cleanup();
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_NO_KEYRING") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };

    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::set_var("TAKEWHALE_API_KEY", "env-only-key") };
    remember_credentials(
        &config,
        "origin",
        &Credentials::ApiKey("env-only-key".to_string()),
    );
    let after_env = read();
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_API_KEY") };

    // Without env credentials the write-through still works.
    remember_credentials(
        &config,
        "origin",
        &Credentials::Bearer("login-token".to_string()),
    );
    let after_login = read();
    cleanup();

    assert!(
        after_env.is_err(),
        "an env-sourced credential was written to the keychain: {after_env:?}"
    );
    assert!(
        after_login.is_ok(),
        "normal write-through must still store the credential"
    );
}

/// I11: an explicit `config.toml` token must beat a stale keychain entry --
/// this is the precise bug the reorder fixes (previously the keychain, a
/// cache, was checked *before* config, the source of truth). Opt-in, same
/// reason as the tests above.
#[test]
fn config_token_beats_stale_keychain_entry() {
    if std::env::var_os("TAKEWHALE_TEST_REAL_KEYRING").is_none() {
        eprintln!(
            "skipping config_token_beats_stale_keychain_entry: set TAKEWHALE_TEST_REAL_KEYRING=1 to run against the real OS keychain"
        );
        return;
    }
    let _guard = ENV_LOCK.lock().unwrap();
    let temp_dir = TempDir::new().unwrap();
    let repo_root = temp_dir.path();

    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_API_KEY") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_NO_KEYRING") };

    let origin_account = "http://localhost:9997";
    let remote_url = "http://localhost:9997/takewhale-i11-config-vs-keychain";
    let mut remote = RemoteConfig::new(remote_url);
    remote.token = Some("config-token".to_string());
    let config = config_with_remote(remote);

    let cleanup = || {
        if let Ok(entry) = keyring::Entry::new("takewhale", origin_account) {
            let _ = entry.delete_credential();
        }
    };
    cleanup();

    // Stale keychain entry -- as if a previous login for this server is
    // still cached, and doesn't match the token now configured explicitly.
    keyring::Entry::new("takewhale", origin_account)
        .unwrap()
        .set_password("bearer:stale-keychain-token")
        .unwrap();

    let result = resolve_credentials(repo_root, &config, "origin");

    cleanup();

    assert_eq!(result, Credentials::Bearer("config-token".to_string()));
}

/// I11: a 401 on a keychain-sourced credential must invalidate the entry so
/// the next resolution falls through to the next tier (here, `None`, since
/// no config/env value exists). Opt-in, same reason as the tests above.
#[test]
fn unauthorized_invalidates_keychain_and_falls_through() {
    if std::env::var_os("TAKEWHALE_TEST_REAL_KEYRING").is_none() {
        eprintln!(
            "skipping unauthorized_invalidates_keychain_and_falls_through: set TAKEWHALE_TEST_REAL_KEYRING=1 to run against the real OS keychain"
        );
        return;
    }
    let _guard = ENV_LOCK.lock().unwrap();
    let temp_dir = TempDir::new().unwrap();
    let repo_root = temp_dir.path();

    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_API_KEY") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_NO_KEYRING") };

    let origin_account = "http://localhost:9996";
    let remote_url = "http://localhost:9996/takewhale-i11-invalidate-repo";
    let mut remote = RemoteConfig::new(remote_url);
    remote.token = None;
    let config = config_with_remote(remote);

    let cleanup = || {
        if let Ok(entry) = keyring::Entry::new("takewhale", origin_account) {
            let _ = entry.delete_credential();
        }
    };
    cleanup();

    remember_credentials(
        &config,
        "origin",
        &Credentials::Bearer("expiring-token".to_string()),
    );

    let (creds, source) =
        takewhale_cli::repo::resolve_credentials_tiered(repo_root, &config, "origin");
    assert_eq!(creds, Credentials::Bearer("expiring-token".to_string()));
    assert_eq!(source, takewhale_cli::repo::CredentialSource::Keychain);

    let err: anyhow::Error =
        takewhale_protocol::http_error::http_error("GET", "/info/refs", 401, "").into();
    let invalidated =
        takewhale_cli::repo::invalidate_on_unauthorized(&config, "origin", source, &err);
    assert!(
        invalidated,
        "a 401 on a keychain credential must invalidate it"
    );

    let (creds_after, source_after) =
        takewhale_cli::repo::resolve_credentials_tiered(repo_root, &config, "origin");
    assert_eq!(creds_after, Credentials::None);
    assert_eq!(source_after, takewhale_cli::repo::CredentialSource::None);

    cleanup();
}

/// I11 migration: a pre-I11 keychain entry keyed by the full remote URL
/// must still be found on read, and gets rewritten under the new origin key
/// so migration happens exactly once. Opt-in for the same reason as
/// `keychain_tier_write_through_and_read_back`.
#[test]
fn keychain_legacy_full_url_entry_migrates_to_origin_key() {
    if std::env::var_os("TAKEWHALE_TEST_REAL_KEYRING").is_none() {
        eprintln!(
            "skipping keychain_legacy_full_url_entry_migrates_to_origin_key: set TAKEWHALE_TEST_REAL_KEYRING=1 to run against the real OS keychain"
        );
        return;
    }
    let _guard = ENV_LOCK.lock().unwrap();
    let temp_dir = TempDir::new().unwrap();
    let repo_root = temp_dir.path();

    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_TOKEN") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_API_KEY") };
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("TAKEWHALE_NO_KEYRING") };

    let origin_account = "http://localhost:9998";
    let legacy_account = "http://localhost:9998/takewhale-i10-keyring-legacy-repo";
    let mut remote = RemoteConfig::new(legacy_account);
    remote.token = None;
    let config = config_with_remote(remote);

    let cleanup = || {
        for account in [origin_account, legacy_account] {
            if let Ok(entry) = keyring::Entry::new("takewhale", account) {
                let _ = entry.delete_credential();
            }
        }
    };
    cleanup();

    // Simulate a pre-I11 entry: written directly under the full-URL key,
    // bypassing `remember_credentials` (which would write origin-keyed).
    keyring::Entry::new("takewhale", legacy_account)
        .unwrap()
        .set_password("bearer:legacy-token")
        .unwrap();

    let result = resolve_credentials(repo_root, &config, "origin");
    assert_eq!(result, Credentials::Bearer("legacy-token".to_string()));

    // The read must have migrated the entry to the origin key...
    let migrated = keyring::Entry::new("takewhale", origin_account).and_then(|e| e.get_password());
    assert_eq!(migrated.ok().as_deref(), Some("bearer:legacy-token"));

    // ...and removed the legacy one.
    let legacy_gone = keyring::Entry::new("takewhale", legacy_account)
        .and_then(|e| e.get_password())
        .is_err();
    assert!(
        legacy_gone,
        "legacy full-URL entry should be removed after migration"
    );

    cleanup();
}
