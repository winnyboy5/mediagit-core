// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
//! GUI fix 2026-12-08: errors the app can act on, server branches made after a
//! clone, and a switch that downloads shows progress.

use assert_cmd::Command;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::net::TcpListener;

#[allow(deprecated)]
fn takewhale() -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("TAKEWHALE_AUTHOR_NAME", "Test User")
        .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com")
        .env("TAKEWHALE_NO_KEYRING", "1")
        .env("TAKEWHALE_NO_AUTO_GC", "1");
    c
}

fn ok(dir: &Path, args: &[&str]) {
    takewhale().args(args).current_dir(dir).assert().success();
}

/// `--machine` run: (stdout envelope, stderr progress lines).
fn machine(dir: &Path, args: &[&str]) -> (serde_json::Value, String) {
    let out = takewhale()
        .arg("--machine")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let env = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "not an envelope ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    });
    (env, String::from_utf8_lossy(&out.stderr).into_owned())
}

fn code(env: &serde_json::Value) -> &str {
    env["error"]["code"].as_str().unwrap_or("")
}

async fn start_server(repos_dir: PathBuf) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(takewhale_server::AppState::new(repos_dir));
    let app = takewhale_server::create_router(state);
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    (base_url, handle)
}

/// A repo with one saved version on `main`.
fn repo_with_commit(dir: &Path) {
    ok(dir, &["init"]);
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    ok(dir, &["add", "a.txt"]);
    ok(dir, &["commit", "-m", "one"]);
}

#[test]
fn push_without_remote_is_remote_missing() {
    let d = TempDir::new().unwrap();
    repo_with_commit(d.path());
    let (env, _) = machine(d.path(), &["push"]);
    assert_eq!(code(&env), "remote_missing", "{env}");
    for args in [&["pull"][..], &["fetch"][..]] {
        let (env, _) = machine(d.path(), args);
        assert_eq!(code(&env), "remote_missing", "{args:?}: {env}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn push_of_new_branch_is_no_upstream() {
    let repos = TempDir::new().unwrap();
    let (base, _server) = start_server(repos.path().to_path_buf()).await;
    std::fs::create_dir_all(repos.path().join("r")).unwrap();
    let d = TempDir::new().unwrap();
    let src = d.path();
    repo_with_commit(src);
    ok(src, &["remote", "add", "origin", &format!("{base}/r")]);
    ok(src, &["push", "origin", "main"]);
    ok(src, &["branch", "create", "feat"]);
    ok(src, &["branch", "switch", "feat"]);

    let (env, _) = machine(src, &["push"]);
    assert_eq!(code(&env), "no_upstream", "{env}");
    let msg = env["error"]["message"].as_str().unwrap();
    assert!(
        msg.starts_with("Branch 'feat' is not on the server yet.\n\n"),
        "first paragraph is the plain sentence: {msg}"
    );
    // Publishing is the fix the app offers.
    let (env, _) = machine(src, &["push", "--set-upstream", "origin", "feat"]);
    assert_eq!(env["ok"], true, "{env}");
}

/// A branch made on the server after the clone: a plain fetch records it
/// without downloading it, and a switch gets it, even with no fetch first.
#[tokio::test(flavor = "multi_thread")]
async fn server_branch_made_after_clone() {
    let repos = TempDir::new().unwrap();
    let (base, _server) = start_server(repos.path().to_path_buf()).await;
    std::fs::create_dir_all(repos.path().join("r")).unwrap();
    let d = TempDir::new().unwrap();
    let src = d.path().join("src");
    std::fs::create_dir(&src).unwrap();
    repo_with_commit(&src);
    let url = format!("{base}/r");
    ok(&src, &["remote", "add", "origin", &url]);
    ok(&src, &["push", "origin", "main"]);
    ok(d.path(), &["clone", &url, "c"]);
    let c = d.path().join("c");

    // Two new server branches, each with a large file of its own.
    for b in ["late", "later"] {
        ok(&src, &["branch", "create", b]);
        ok(&src, &["branch", "switch", b]);
        std::fs::write(src.join(format!("{b}.bin")), vec![b.len() as u8; 6 << 20]).unwrap();
        ok(&src, &["add", &format!("{b}.bin")]);
        ok(&src, &["commit", "-m", b]);
        ok(&src, &["push", "-u", "origin", b]);
    }

    // `late`: plain fetch records it without its objects; fsck stays clean.
    ok(&c, &["fetch"]);
    let tracking = c.join(".takewhale/refs/remotes/origin/late");
    assert!(
        tracking.exists(),
        "fetch did not record the new server branch"
    );
    ok(&c, &["fsck"]);
    let (env, progress) = machine(&c, &["branch", "switch", "late"]);
    assert_eq!(env["ok"], true, "{env}");
    assert!(
        progress.contains(r#""unit":"bytes""#),
        "a switch that downloads reports bytes: {progress}"
    );
    assert_eq!(std::fs::read(c.join("late.bin")).unwrap().len(), 6 << 20);

    // `later`: no fetch at all; the switch asks the server.
    let (env, _) = machine(&c, &["branch", "switch", "later"]);
    assert_eq!(env["ok"], true, "{env}");
    assert!(c.join("later.bin").exists());
    ok(&c, &["fsck"]);

    // A name the server does not have either.
    let (env, _) = machine(&c, &["branch", "switch", "nowhere"]);
    assert_eq!(code(&env), "branch_not_found", "{env}");
}

/// A mistyped name is "not found", not "you have changes" or "offline":
/// unsaved work is only checked once the branch is known to exist.
#[tokio::test(flavor = "multi_thread")]
async fn mistyped_branch_is_not_found_with_changes_or_offline() {
    let repos = TempDir::new().unwrap();
    let (base, _server) = start_server(repos.path().to_path_buf()).await;
    std::fs::create_dir_all(repos.path().join("r")).unwrap();
    let d = TempDir::new().unwrap();
    let src = d.path();
    repo_with_commit(src);
    ok(src, &["remote", "add", "origin", &format!("{base}/r")]);
    ok(src, &["push", "origin", "main"]);
    std::fs::write(src.join("a.txt"), "unsaved").unwrap();

    let (env, _) = machine(src, &["branch", "switch", "featrue"]);
    assert_eq!(code(&env), "branch_not_found", "online: {env}");

    // A port nobody listens on.
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_url = format!("http://{}/r", dead.local_addr().unwrap());
    drop(dead);
    ok(src, &["remote", "set-url", "origin", &dead_url]);
    let (env, _) = machine(src, &["branch", "switch", "featrue"]);
    assert_eq!(code(&env), "branch_not_found", "offline: {env}");
    let msg = env["error"]["message"].as_str().unwrap();
    assert!(msg.contains("could not be reached"), "{msg}");
    assert_eq!(
        std::fs::read_to_string(src.join("a.txt")).unwrap(),
        "unsaved"
    );
}

/// A real server-only branch (no tracking ref yet) that changes a file with
/// unsaved work: it is downloaded, then the switch is refused and the work
/// stays.
#[tokio::test(flavor = "multi_thread")]
async fn server_only_branch_with_unsaved_work_is_refused_untouched() {
    let repos = TempDir::new().unwrap();
    let (base, _server) = start_server(repos.path().to_path_buf()).await;
    std::fs::create_dir_all(repos.path().join("r")).unwrap();
    let d = TempDir::new().unwrap();
    let src = d.path().join("src");
    std::fs::create_dir(&src).unwrap();
    repo_with_commit(&src);
    let url = format!("{base}/r");
    ok(&src, &["remote", "add", "origin", &url]);
    ok(&src, &["push", "origin", "main"]);
    ok(d.path(), &["clone", &url, "c"]);
    let c = d.path().join("c");
    ok(&src, &["branch", "create", "edit"]);
    ok(&src, &["branch", "switch", "edit"]);
    std::fs::write(src.join("a.txt"), "theirs").unwrap();
    ok(&src, &["add", "a.txt"]);
    ok(&src, &["commit", "-m", "edit"]);
    ok(&src, &["push", "-u", "origin", "edit"]);

    std::fs::write(c.join("a.txt"), "mine").unwrap();
    let (env, _) = machine(&c, &["branch", "switch", "edit"]);
    assert_eq!(code(&env), "would_overwrite", "{env}");
    assert_eq!(std::fs::read_to_string(c.join("a.txt")).unwrap(), "mine");
    assert!(!c.join(".takewhale/refs/heads/edit").exists());
}

/// BUG-040: under `--machine` a due auto-gc is not run inside the save (the
/// app would wait for the whole scan); the reply says `gc_due` instead.
#[test]
fn machine_commit_leaves_due_gc_to_the_app() {
    let d = TempDir::new().unwrap();
    repo_with_commit(d.path());
    std::fs::write(d.path().join("b.txt"), "b").unwrap();
    ok(d.path(), &["add", "b.txt"]);
    let out = takewhale()
        .env_remove("TAKEWHALE_NO_AUTO_GC")
        .env("TAKEWHALE_AUTO_GC_INTERVAL", "1")
        .args(["--machine", "commit", "-m", "two"])
        .current_dir(d.path())
        .output()
        .unwrap();
    let env: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(env["ok"], true, "{env}");
    assert_eq!(env["gc_due"], true, "{env}");
    // Not due: the field is absent.
    std::fs::write(d.path().join("c.txt"), "c").unwrap();
    ok(d.path(), &["add", "c.txt"]);
    let (env, _) = machine(d.path(), &["commit", "-m", "three"]);
    assert!(env.get("gc_due").is_none(), "{env}");
}
