// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! BUG-033: when both sides changed the same file, `pull` must stop in the
//! same conflict state as `merge` (markers, MERGE_HEAD, unresolved path), and
//! `merge --continue` must finish it with a two-parent commit.

use assert_cmd::Command;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::net::TcpListener;

#[allow(deprecated)]
fn takewhale(dir: &Path) -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("TAKEWHALE_AUTHOR_NAME", "Test User")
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

fn save(dir: &Path, text: &str, msg: &str) {
    fs::write(dir.join("notes.txt"), text).unwrap();
    takewhale(dir).args(["add", "notes.txt"]).assert().success();
    takewhale(dir)
        .args(["commit", "-m", msg])
        .assert()
        .success();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_conflict_stops_like_merge_and_continue_makes_two_parents() {
    let repos_root = TempDir::new().unwrap();
    let base_url = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("p33")).unwrap();
    let url = format!("{base_url}/p33");

    let ben = TempDir::new().unwrap();
    let b = ben.path();
    takewhale(b).args(["init", "-q"]).assert().success();
    save(b, "base\n", "base");
    takewhale(b)
        .args(["remote", "add", "origin", &url])
        .assert()
        .success();
    takewhale(b)
        .args(["push", "-u", "origin"])
        .assert()
        .success();

    let parent = TempDir::new().unwrap();
    let a = parent.path().join("ana");
    takewhale(parent.path())
        .arg("clone")
        .arg(&url)
        .arg(&a)
        .assert()
        .success();

    save(b, "ben\n", "ben edit");
    takewhale(b).args(["push", "origin"]).assert().success();
    save(&a, "ana\n", "ana edit");

    // The pull stops with a conflict, exit 1, like `merge` does.
    takewhale(&a).args(["pull", "origin"]).assert().code(1);
    assert!(
        a.join(".takewhale/MERGE_HEAD").exists(),
        "MERGE_HEAD written"
    );
    let on_disk = fs::read_to_string(a.join("notes.txt")).unwrap();
    assert!(on_disk.contains("<<<<<<<"), "markers on disk: {on_disk}");
    let status = takewhale(&a).arg("status").output().unwrap();
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("notes.txt"),
        "status shows the conflict"
    );

    // Resolve and finish: the commit has two parents.
    fs::write(a.join("notes.txt"), "both\n").unwrap();
    takewhale(&a).args(["add", "notes.txt"]).assert().success();
    takewhale(&a)
        .args(["merge", "--continue"])
        .assert()
        .success();
    let head = fs::read_to_string(a.join(".takewhale/refs/heads/main")).unwrap();
    let storage = takewhale_cli::repo::create_storage_backend(&a)
        .await
        .unwrap();
    let odb = takewhale_versioning::ObjectDatabase::with_smart_compression(storage, 1000);
    let commit = takewhale_versioning::Commit::read(
        &odb,
        &takewhale_versioning::Oid::from_hex(head.trim()).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(commit.parents.len(), 2, "merge commit has two parents");
}

/// A conflicting pull must not overwrite an untracked file at a path the
/// remote adds: refuse first, change nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_conflict_refuses_untracked_collision() {
    let repos_root = TempDir::new().unwrap();
    let base_url = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("p35")).unwrap();
    let url = format!("{base_url}/p35");

    let ben = TempDir::new().unwrap();
    let b = ben.path();
    takewhale(b).args(["init", "-q"]).assert().success();
    save(
        b, "base
", "base",
    );
    takewhale(b)
        .args(["remote", "add", "origin", &url])
        .assert()
        .success();
    takewhale(b)
        .args(["push", "-u", "origin"])
        .assert()
        .success();

    let parent = TempDir::new().unwrap();
    let a = parent.path().join("ana");
    takewhale(parent.path())
        .arg("clone")
        .arg(&url)
        .arg(&a)
        .assert()
        .success();

    fs::write(
        b.join("new.txt"),
        "remote new
",
    )
    .unwrap();
    takewhale(b).args(["add", "new.txt"]).assert().success();
    save(
        b, "ben
", "ben edit",
    );
    takewhale(b).args(["push", "origin"]).assert().success();
    save(
        &a, "ana
", "ana edit",
    );
    fs::write(
        a.join("new.txt"),
        "precious local
",
    )
    .unwrap();

    let out = takewhale(&a).args(["pull", "origin"]).output().unwrap();
    assert!(!out.status.success(), "pull must refuse");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("new.txt"), "names the file: {text}");
    assert_eq!(
        fs::read_to_string(a.join("new.txt")).unwrap(),
        "precious local
",
        "untracked file intact"
    );
    assert!(!a.join(".takewhale/MERGE_HEAD").exists(), "no MERGE_HEAD");
    assert_eq!(
        fs::read_to_string(a.join("notes.txt")).unwrap(),
        "ana
"
    );
}

/// BUG-023: a clean pull merge is named after the branches and has the
/// configured author, not a placeholder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_clean_merge_records_configured_author_and_short_name() {
    let repos_root = TempDir::new().unwrap();
    let base_url = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("p23")).unwrap();
    let url = format!("{base_url}/p23");

    let ben = TempDir::new().unwrap();
    let b = ben.path();
    takewhale(b).args(["init", "-q"]).assert().success();
    save(b, "base\n", "base");
    takewhale(b)
        .args(["remote", "add", "origin", &url])
        .assert()
        .success();
    takewhale(b)
        .args(["push", "-u", "origin"])
        .assert()
        .success();

    let parent = TempDir::new().unwrap();
    let a = parent.path().join("ana");
    takewhale(parent.path())
        .arg("clone")
        .arg(&url)
        .arg(&a)
        .assert()
        .success();

    // Different files on each side, so the merge is clean.
    fs::write(b.join("ben.txt"), "ben\n").unwrap();
    takewhale(b).args(["add", "ben.txt"]).assert().success();
    takewhale(b)
        .args(["commit", "-m", "ben file"])
        .assert()
        .success();
    takewhale(b).args(["push", "origin"]).assert().success();
    fs::write(a.join("ana.txt"), "ana\n").unwrap();
    takewhale(&a).args(["add", "ana.txt"]).assert().success();
    takewhale(&a)
        .args(["commit", "-m", "ana file"])
        .assert()
        .success();

    takewhale(&a).args(["pull", "origin"]).assert().success();
    let log = takewhale(&a).arg("log").output().unwrap();
    let log = String::from_utf8_lossy(&log.stdout).to_string();
    assert!(log.contains("Merge branch 'main' into main"), "{log}");
    assert!(!log.contains("Takewhale User"), "{log}");
    assert!(log.contains("Test User"), "{log}");
}
