// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #154 part 3: `clone --partial` downloads history and small files, but a
//! large file only when something needs it. A real server runs in-process,
//! as in the lazy-clone tests.

use assert_cmd::Command;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::net::TcpListener;

#[allow(deprecated)]
fn takewhale() -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("TAKEWHALE_AUTHOR_NAME", "Test User")
        .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com");
    c
}

fn run(dir: &Path, args: &[&str]) {
    takewhale().args(args).current_dir(dir).assert().success();
}

async fn start_test_server(repos_dir: PathBuf) -> (String, tokio::task::JoinHandle<()>) {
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

/// `n` bytes no codec can shrink and no two versions share.
fn noise(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn dir_bytes(p: &Path) -> u64 {
    let mut total = 0;
    for e in fs::read_dir(p).unwrap().flatten() {
        let m = e.metadata().unwrap();
        total += if m.is_dir() {
            dir_bytes(&e.path())
        } else {
            m.len()
        };
    }
    total
}

const MIB: usize = 1024 * 1024;

/// A pushed repository with three versions of a 6 MiB file and a small file.
async fn three_versions() -> (tokio::task::JoinHandle<()>, TempDir, String, Vec<Vec<u8>>) {
    let repos_root = TempDir::new().unwrap();
    let (base_url, handle) = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("media")).unwrap();
    let remote_url = format!("{base_url}/media");
    let source = TempDir::new().unwrap();
    run(source.path(), &["init", "-q"]);
    fs::write(source.path().join("notes.txt"), b"small file\n").unwrap();
    let versions: Vec<Vec<u8>> = (1..=3).map(|v| noise(v, 6 * MIB)).collect();
    for (i, v) in versions.iter().enumerate() {
        fs::write(source.path().join("scene.bin"), v).unwrap();
        run(source.path(), &["add", "scene.bin", "notes.txt"]);
        run(source.path(), &["commit", "-m", &format!("v{}", i + 1)]);
    }
    run(source.path(), &["remote", "add", "origin", &remote_url]);
    run(source.path(), &["push", "origin", "--all"]);
    drop(source);
    // keep the server's repos alive for the test
    std::mem::forget(repos_root);
    (handle, TempDir::new().unwrap(), remote_url, versions)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partial_clone_holds_only_the_checked_out_version() {
    let (_server, parent, url, versions) = three_versions().await;
    let full = parent.path().join("full");
    let part = parent.path().join("part");
    run(parent.path(), &["clone", &url, full.to_str().unwrap()]);
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );

    assert_eq!(fs::read(part.join("scene.bin")).unwrap(), versions[2]);
    assert_eq!(fs::read(part.join("notes.txt")).unwrap(), b"small file\n");
    assert!(part.join(".takewhale/partial").exists());
    let (full_b, part_b) = (
        dir_bytes(&full.join(".takewhale")),
        dir_bytes(&part.join(".takewhale")),
    );
    assert!(
        part_b < full_b / 2,
        "a partial clone stores about one version: {part_b} bytes vs {full_b} for a full clone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_version_downloads_when_restored() {
    let (_server, parent, url, versions) = three_versions().await;
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    let before = dir_bytes(&part.join(".takewhale"));
    run(&part, &["restore", "--source", "HEAD~2", "-y", "scene.bin"]);
    assert_eq!(fs::read(part.join("scene.bin")).unwrap(), versions[0]);
    assert!(
        dir_bytes(&part.join(".takewhale")) > before + 4 * MIB as u64,
        "restoring v1 must have downloaded it"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sparse_partial_clone_skips_large_files_outside_its_folders() {
    let repos_root = TempDir::new().unwrap();
    let (base_url, _server) = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("media")).unwrap();
    let url = format!("{base_url}/media");
    let source = TempDir::new().unwrap();
    run(source.path(), &["init", "-q"]);
    for (dir, seed) in [("shots", 11), ("props", 12)] {
        fs::create_dir_all(source.path().join(dir)).unwrap();
        fs::write(source.path().join(dir).join("a.bin"), noise(seed, 6 * MIB)).unwrap();
    }
    run(source.path(), &["add", "shots/a.bin", "props/a.bin"]);
    run(source.path(), &["commit", "-m", "two folders"]);
    run(source.path(), &["remote", "add", "origin", &url]);
    run(source.path(), &["push", "origin", "--all"]);

    let parent = TempDir::new().unwrap();
    let part = parent.path().join("part");
    run(
        parent.path(),
        &[
            "clone",
            "--partial",
            "--sparse",
            "shots",
            &url,
            part.to_str().unwrap(),
        ],
    );
    assert_eq!(
        fs::read(part.join("shots/a.bin")).unwrap(),
        noise(11, 6 * MIB)
    );
    assert!(!part.join("props/a.bin").exists());
    let stored = dir_bytes(&part.join(".takewhale"));
    assert!(
        stored < 9 * MIB as u64,
        "only the shots file is stored: {stored} bytes"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_does_not_download_the_previous_version() {
    let (_server, parent, url, _versions) = three_versions().await;
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    // HEAD now points at v2, which this clone never downloaded.
    run(&part, &["reset", "--soft", "HEAD~1"]);
    fs::write(part.join("scene.bin"), noise(99, 6 * MIB)).unwrap();
    let before = dir_bytes(&part.join(".takewhale"));
    run(&part, &["add", "scene.bin"]);
    let grew = dir_bytes(&part.join(".takewhale")) - before;
    assert!(
        grew < 9 * MIB as u64,
        "add stores the new version only, without fetching v2: grew {grew} bytes"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_outside_the_default_branch_brings_no_large_files() {
    let repos_root = TempDir::new().unwrap();
    let (base_url, _server) = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("media")).unwrap();
    let url = format!("{base_url}/media");
    let source = TempDir::new().unwrap();
    run(source.path(), &["init", "-q"]);
    fs::write(source.path().join("scene.bin"), noise(21, 6 * MIB)).unwrap();
    run(source.path(), &["add", "scene.bin"]);
    run(source.path(), &["commit", "-m", "main"]);
    run(source.path(), &["branch", "create", "feature"]);
    run(source.path(), &["branch", "switch", "feature"]);
    fs::write(source.path().join("side.bin"), noise(22, 6 * MIB)).unwrap();
    run(source.path(), &["add", "side.bin"]);
    run(source.path(), &["commit", "-m", "side"]);
    run(source.path(), &["tag", "create", "side-v1", "-m", "rel"]);
    run(source.path(), &["branch", "switch", "main"]);
    run(source.path(), &["remote", "add", "origin", &url]);
    run(source.path(), &["push", "origin", "--all"]);
    run(source.path(), &["push", "origin", "--tags"]);

    let parent = TempDir::new().unwrap();
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    assert!(part.join(".takewhale/refs/tags/side-v1").exists());
    let stored = dir_bytes(&part.join(".takewhale"));
    assert!(
        stored < 9 * MIB as u64,
        "the tag's side.bin stays on the server: {stored} bytes stored"
    );
}

#[test]
fn a_local_path_clone_refuses_partial() {
    let parent = TempDir::new().unwrap();
    let source = parent.path().join("src");
    fs::create_dir_all(&source).unwrap();
    run(&source, &["init", "-q"]);
    takewhale()
        .args(["clone", "--partial", source.to_str().unwrap(), "dst"])
        .current_dir(parent.path())
        .assert()
        .failure()
        .stderr(predicates::str::contains("--partial needs a server URL"));
    // A partial clone is not a full source either.
    fs::write(
        source.join(".takewhale/partial"),
        "remote origin\nfilter large\n",
    )
    .unwrap();
    takewhale()
        .args(["clone", source.to_str().unwrap(), "dst2"])
        .current_dir(parent.path())
        .assert()
        .failure()
        .stderr(predicates::str::contains("is a partial clone"));
}
