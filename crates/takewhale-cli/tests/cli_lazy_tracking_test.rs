// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
//! Release recheck 2026-12-08: a tracking ref written without its commit must
//! be marked "not downloaded" by every writer, and `pull` of a chunked branch
//! must report what it downloaded.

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

/// Bytes that do not compress, so the wire size is about the file size.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9E3779B97F4A7C15u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Server with `main` pushed from `src`, plus a clone `c` of it.
async fn server_src_clone(
    d: &Path,
    repos: &Path,
) -> (String, PathBuf, PathBuf, tokio::task::JoinHandle<()>) {
    let (base, server) = start_server(repos.to_path_buf()).await;
    std::fs::create_dir_all(repos.join("r")).unwrap();
    let src = d.join("src");
    std::fs::create_dir(&src).unwrap();
    ok(&src, &["init"]);
    std::fs::write(src.join("a.txt"), "a").unwrap();
    ok(&src, &["add", "a.txt"]);
    ok(&src, &["commit", "-m", "one"]);
    let url = format!("{base}/r");
    ok(&src, &["remote", "add", "origin", &url]);
    ok(&src, &["push", "origin", "main"]);
    ok(d, &["clone", &url, "c"]);
    (url, src, d.join("c"), server)
}

fn push_new_branch(src: &Path, name: &str, file: &str, bytes: Vec<u8>) {
    ok(src, &["branch", "create", name]);
    ok(src, &["branch", "switch", name]);
    std::fs::write(src.join(file), bytes).unwrap();
    ok(src, &["add", file]);
    ok(src, &["commit", "-m", name]);
    ok(src, &["push", "-u", "origin", name]);
}

/// Bug 1: `pull origin main` records a new server branch as a tracking ref
/// without its commit; fsck must call that "not downloaded", not broken.
/// `fetch` also repairs a ref that lost its mark.
#[tokio::test(flavor = "multi_thread")]
async fn pull_marks_new_server_branch_not_downloaded() {
    let repos = TempDir::new().unwrap();
    let d = TempDir::new().unwrap();
    let (_url, src, c, _server) = server_src_clone(d.path(), repos.path()).await;
    push_new_branch(&src, "feat-z", "z.txt", b"z".to_vec());

    ok(&c, &["pull", "origin", "main"]);
    assert!(c.join(".takewhale/refs/remotes/origin/feat-z").exists());
    ok(&c, &["fsck"]);

    // A repository already in the broken state: no mark. fetch repairs it.
    std::fs::remove_file(c.join(".takewhale/lazy-refs")).unwrap();
    ok(&c, &["fetch"]);
    ok(&c, &["fsck"]);
}

/// Bug 2: the figures of a pull of a chunked branch say what was downloaded.
#[tokio::test(flavor = "multi_thread")]
async fn pull_of_chunked_branch_reports_download() {
    let repos = TempDir::new().unwrap();
    let d = TempDir::new().unwrap();
    let (_url, src, c, _server) = server_src_clone(d.path(), repos.path()).await;
    push_new_branch(&src, "big", "big.bin", noise(8 << 20));

    let out = takewhale()
        .args(["--machine", "pull", "origin", "big"])
        .current_dir(&c)
        .output()
        .unwrap();
    let env: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(env["ok"], true, "{env}");
    let got = env["data"]["bytes_downloaded"].as_u64().unwrap();
    assert!(
        got >= 4 << 20,
        "bytes_downloaded {got} for an 8 MiB file: {env}"
    );
}

/// G-01c: the app's "Start working on it" runs `branch switch --create
/// --track origin/<b>` on a branch that is only a "not downloaded" tracking
/// ref. It must download the branch, switch, and leave fsck clean.
#[tokio::test(flavor = "multi_thread")]
async fn switch_create_track_downloads_a_branch_not_downloaded() {
    let repos = TempDir::new().unwrap();
    let d = TempDir::new().unwrap();
    let (_url, src, c, _server) = server_src_clone(d.path(), repos.path()).await;
    push_new_branch(&src, "feat-y", "y.txt", b"from the server".to_vec());
    ok(&c, &["pull", "origin", "main"]);

    ok(
        &c,
        &["branch", "switch", "--create", "--track", "origin/feat-y"],
    );
    assert_eq!(std::fs::read(c.join("y.txt")).unwrap(), b"from the server");
    ok(&c, &["fsck"]);
}

/// Same gap without a switch: `branch create <b> origin/<b>` must not leave a
/// local branch pointing at a commit that is not on this computer.
#[tokio::test(flavor = "multi_thread")]
async fn branch_create_from_a_branch_not_downloaded_downloads_it() {
    let repos = TempDir::new().unwrap();
    let d = TempDir::new().unwrap();
    let (_url, src, c, _server) = server_src_clone(d.path(), repos.path()).await;
    push_new_branch(&src, "feat-x", "x.txt", b"x".to_vec());
    ok(&c, &["pull", "origin", "main"]);

    ok(&c, &["branch", "create", "feat-x", "origin/feat-x"]);
    ok(&c, &["fsck"]);
}
