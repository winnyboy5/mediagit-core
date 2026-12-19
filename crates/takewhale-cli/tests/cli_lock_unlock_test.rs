// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! `lock unlock` on a server without auth: the owner releases their own lock
//! without `--force`, someone else cannot, and `--force` still works.
//!
//! Before, a no-auth server had no identity to compare on unlock, so every
//! plain unlock was refused (403) and only `--force` worked, including in the
//! desktop app's Unlock button on the user's own lock.

use assert_cmd::Command;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::net::TcpListener;

#[allow(deprecated)]
fn takewhale(dir: &Path, author: &str) -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("TAKEWHALE_AUTHOR_NAME", author)
        .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com")
        .current_dir(dir);
    c
}

async fn start_test_server(repos_dir: std::path::PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = Arc::new(takewhale_server::AppState::new(repos_dir));
    let app = takewhale_server::create_router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    format!("http://{}", addr)
}

fn locked_paths(dir: &Path) -> String {
    let out = takewhale(dir, "alice")
        .args(["lock", "list"])
        .assert()
        .success();
    String::from_utf8(out.get_output().stdout.clone()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_unlocks_without_force_on_no_auth_server() {
    let repos = TempDir::new().unwrap();
    let base = start_test_server(repos.path().to_path_buf()).await;
    fs::create_dir_all(repos.path().join("locks-repo")).unwrap();

    let work = TempDir::new().unwrap();
    let p = work.path();
    takewhale(p, "alice")
        .args(["init", "-q"])
        .assert()
        .success();
    fs::write(p.join("hero.psd"), b"layers").unwrap();
    takewhale(p, "alice")
        .args(["add", "hero.psd"])
        .assert()
        .success();
    takewhale(p, "alice")
        .args(["commit", "-m", "init"])
        .assert()
        .success();
    let url = format!("{base}/locks-repo");
    takewhale(p, "alice")
        .args(["remote", "add", "origin", &url])
        .assert()
        .success();
    takewhale(p, "alice")
        .args(["push", "-u", "origin"])
        .assert()
        .success();

    // Someone else cannot release alice's lock without --force.
    takewhale(p, "alice")
        .args(["lock", "create", "hero.psd"])
        .assert()
        .success();
    takewhale(p, "bob")
        .args(["lock", "unlock", "hero.psd"])
        .assert()
        .failure();
    assert!(locked_paths(p).contains("hero.psd"));

    // The owner can, without --force.
    takewhale(p, "alice")
        .args(["lock", "unlock", "hero.psd"])
        .assert()
        .success();
    assert!(!locked_paths(p).contains("hero.psd"));

    // --force still releases anyone's lock.
    takewhale(p, "alice")
        .args(["lock", "create", "hero.psd"])
        .assert()
        .success();
    takewhale(p, "bob")
        .args(["lock", "unlock", "hero.psd", "--force"])
        .assert()
        .success();
    assert!(!locked_paths(p).contains("hero.psd"));
}

/// #129: a no-auth server records the client-sent owner, so the owner is never
/// guessed from `$USER`: with no identity configured, `lock create` refuses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lock_create_refuses_without_an_identity() {
    let repos = TempDir::new().unwrap();
    let base = start_test_server(repos.path().to_path_buf()).await;
    fs::create_dir_all(repos.path().join("locks-repo")).unwrap();
    let work = TempDir::new().unwrap();
    let p = work.path();
    takewhale(p, "alice")
        .args(["init", "-q"])
        .assert()
        .success();
    takewhale(p, "alice")
        .args(["remote", "add", "origin", &format!("{base}/locks-repo")])
        .assert()
        .success();

    let home = TempDir::new().unwrap();
    let mut c = takewhale(p, "x");
    c.env_remove("TAKEWHALE_AUTHOR_NAME")
        .env_remove("TAKEWHALE_AUTHOR_EMAIL")
        .env_remove("TAKEWHALE_TOKEN")
        .env_remove("TAKEWHALE_API_KEY")
        .env("TAKEWHALE_NO_KEYRING", "1")
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("USER", "someone");
    let out = c
        .args(["lock", "create", "hero.psd"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let t = String::from_utf8_lossy(&out);
    assert!(t.contains("author identity is not configured"), "{t}");
}

/// A stray token must not turn a missing identity into a shared owner: with
/// credentials set and no identity, `lock create` still refuses. `--force`
/// bypasses the server's owner check, so `unlock --force` needs no identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credentials_do_not_replace_an_identity_but_force_unlock_needs_none() {
    let repos = TempDir::new().unwrap();
    let base = start_test_server(repos.path().to_path_buf()).await;
    fs::create_dir_all(repos.path().join("locks-repo")).unwrap();
    let work = TempDir::new().unwrap();
    let p = work.path();
    takewhale(p, "alice")
        .args(["init", "-q"])
        .assert()
        .success();
    takewhale(p, "alice")
        .args(["remote", "add", "origin", &format!("{base}/locks-repo")])
        .assert()
        .success();

    takewhale(p, "alice")
        .args(["lock", "create", "hero.psd"])
        .assert()
        .success();

    let home = TempDir::new().unwrap();
    let anon = |c: &mut Command| {
        c.env_remove("TAKEWHALE_AUTHOR_NAME")
            .env_remove("TAKEWHALE_AUTHOR_EMAIL")
            .env_remove("TAKEWHALE_TOKEN")
            .env("TAKEWHALE_API_KEY", "k")
            .env("TAKEWHALE_NO_KEYRING", "1")
            .env("HOME", home.path())
            .env("USERPROFILE", home.path());
    };
    let mut c = takewhale(p, "x");
    anon(&mut c);
    let out = c
        .args(["lock", "create", "other.psd"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8_lossy(&out).contains("author identity is not configured"));

    let mut c = takewhale(p, "x");
    anon(&mut c);
    c.args(["lock", "unlock", "hero.psd", "--force"])
        .assert()
        .success();
    assert!(!locked_paths(p).contains("hero.psd"));
}

/// Re-review #129: a plain unlock (no `--force`) sends the owner for the
/// server's owner check, so with no identity it refuses with `author_missing`
/// instead of sending nothing or a guessed name. The lock stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unlock_without_force_refuses_without_an_identity() {
    let repos = TempDir::new().unwrap();
    let base = start_test_server(repos.path().to_path_buf()).await;
    fs::create_dir_all(repos.path().join("locks-repo")).unwrap();
    let work = TempDir::new().unwrap();
    let p = work.path();
    takewhale(p, "alice")
        .args(["init", "-q"])
        .assert()
        .success();
    takewhale(p, "alice")
        .args(["remote", "add", "origin", &format!("{base}/locks-repo")])
        .assert()
        .success();
    takewhale(p, "alice")
        .args(["lock", "create", "hero.psd"])
        .assert()
        .success();

    let home = TempDir::new().unwrap();
    let mut c = takewhale(p, "x");
    c.env_remove("TAKEWHALE_AUTHOR_NAME")
        .env_remove("TAKEWHALE_AUTHOR_EMAIL")
        .env_remove("TAKEWHALE_TOKEN")
        .env_remove("TAKEWHALE_API_KEY")
        .env("TAKEWHALE_NO_KEYRING", "1")
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("USER", "alice")
        .env("USERNAME", "alice");
    let out = c
        .args(["lock", "unlock", "hero.psd"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let t = String::from_utf8_lossy(&out);
    assert!(t.contains("author identity is not configured"), "{t}");
    assert!(locked_paths(p).contains("hero.psd"));
}

/// Re-review #129: a blank or all-space `--owner` is unset, not an owner: the
/// lock is recorded under the configured identity, never under "   ".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lock_create_blank_owner_falls_through_to_identity() {
    let repos = TempDir::new().unwrap();
    let base = start_test_server(repos.path().to_path_buf()).await;
    fs::create_dir_all(repos.path().join("locks-repo")).unwrap();
    let work = TempDir::new().unwrap();
    let p = work.path();
    takewhale(p, "alice")
        .args(["init", "-q"])
        .assert()
        .success();
    takewhale(p, "alice")
        .args(["remote", "add", "origin", &format!("{base}/locks-repo")])
        .assert()
        .success();

    for (file, owner) in [("a.psd", ""), ("b.psd", "   ")] {
        takewhale(p, "alice")
            .args(["lock", "create", file, "--owner", owner])
            .assert()
            .success();
    }
    let listed = locked_paths(p);
    for file in ["a.psd", "b.psd"] {
        let line = listed
            .lines()
            .find(|l| l.starts_with(file))
            .unwrap_or_else(|| panic!("{file} not locked:\n{listed}"));
        assert_eq!(
            line.split('\t').nth(1),
            Some("alice"),
            "blank --owner was recorded as the owner: {line:?}"
        );
    }
}
