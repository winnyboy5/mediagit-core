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
    // An empty second repository, for tests that need another remote.
    fs::create_dir_all(repos_root.path().join("media2")).unwrap();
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

fn stdout_of(dir: &Path, args: &[&str]) -> String {
    let out = takewhale().args(args).current_dir(dir).assert().success();
    String::from_utf8_lossy(&out.get_output().stdout).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pushing_a_new_branch_downloads_nothing() {
    let (_server, parent, url, versions) = three_versions().await;
    // A second server branch, which a partial clone records but never
    // downloads. Its 2 MiB file is below the large-file size, so reading that
    // branch's tip would download it.
    let seed = parent.path().join("seed");
    run(parent.path(), &["clone", &url, seed.to_str().unwrap()]);
    run(&seed, &["branch", "create", "extra"]);
    run(&seed, &["branch", "switch", "extra"]);
    fs::write(seed.join("extra.bin"), noise(55, 2 * MIB)).unwrap();
    run(&seed, &["add", "extra.bin"]);
    run(&seed, &["commit", "-m", "extra"]);
    run(&seed, &["push", "-u", "origin", "extra"]);
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    run(&part, &["branch", "create", "feature"]);
    run(&part, &["branch", "switch", "feature"]);
    fs::write(part.join("notes.txt"), b"changed\n").unwrap();
    run(&part, &["add", "notes.txt"]);
    run(&part, &["commit", "-m", "notes"]);
    let before = dir_bytes(&part.join(".takewhale"));
    run(&part, &["push", "-u", "origin", "feature"]);
    let grew = dir_bytes(&part.join(".takewhale")) - before;
    assert!(
        grew < MIB as u64,
        "push downloaded old versions: grew {grew} bytes"
    );

    // The server has the branch whole: a full clone of it has every version.
    let full = parent.path().join("full");
    run(
        parent.path(),
        &["clone", "--branch", "feature", &url, full.to_str().unwrap()],
    );
    assert_eq!(fs::read(full.join("notes.txt")).unwrap(), b"changed\n");
    run(&full, &["restore", "--source", "HEAD~3", "-y", "scene.bin"]);
    assert_eq!(fs::read(full.join("scene.bin")).unwrap(), versions[0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pushing_to_another_remote_is_refused() {
    let (_server, parent, url, _versions) = three_versions().await;
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    run(&part, &["remote", "add", "other", &url]);
    takewhale()
        .args(["push", "other", "main"])
        .current_dir(&part)
        .assert()
        .failure()
        .stderr(predicates::str::contains("partial clone of 'origin'"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_leaves_new_large_files_on_the_server() {
    let (_server, parent, url, _versions) = three_versions().await;
    let part = parent.path().join("part");
    let full = parent.path().join("full");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    run(parent.path(), &["clone", &url, full.to_str().unwrap()]);
    let v4 = noise(4, 6 * MIB);
    fs::write(full.join("scene.bin"), &v4).unwrap();
    run(&full, &["add", "scene.bin"]);
    run(&full, &["commit", "-m", "v4"]);
    run(&full, &["push", "origin", "main"]);

    let before = dir_bytes(&part.join(".takewhale"));
    run(&part, &["fetch", "origin"]);
    let grew = dir_bytes(&part.join(".takewhale")) - before;
    assert!(grew < MIB as u64, "fetch downloaded v4: grew {grew} bytes");
    // A pull then downloads only the version it checks out.
    run(&part, &["pull", "origin", "main"]);
    assert_eq!(fs::read(part.join("scene.bin")).unwrap(), v4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fsck_counts_promised_files_and_stays_healthy() {
    let (_server, parent, url, _versions) = three_versions().await;
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    let before = dir_bytes(&part.join(".takewhale"));
    let out = stdout_of(&part, &["fsck"]);
    assert!(
        out.contains("Large files not downloaded yet (partial clone): 2"),
        "fsck output: {out}"
    );
    assert_eq!(
        dir_bytes(&part.join(".takewhale")),
        before,
        "fsck must not download"
    );
    // verify of one commit treats its not-yet-downloaded file the same way.
    run(&part, &["verify", "HEAD~2"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn widening_a_sparse_partial_clone_downloads_the_new_folder() {
    let repos_root = TempDir::new().unwrap();
    let (base_url, _server) = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("media")).unwrap();
    let url = format!("{base_url}/media");
    let source = TempDir::new().unwrap();
    run(source.path(), &["init", "-q"]);
    for (dir, seed) in [("shots", 31), ("props", 32)] {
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
    assert!(!part.join("props/a.bin").exists());
    run(&part, &["sparse-checkout", "set", "shots", "props"]);
    assert_eq!(
        fs::read(part.join("props/a.bin")).unwrap(),
        noise(32, 6 * MIB)
    );
    run(&part, &["sparse-checkout", "disable"]);
    assert_eq!(
        fs::read(part.join("shots/a.bin")).unwrap(),
        noise(31, 6 * MIB)
    );
}

/// The issue's acceptance case: twenty versions of a large file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn twenty_versions_a_partial_clone_stays_small_through_gc() {
    let repos_root = TempDir::new().unwrap();
    let (base_url, _server) = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("media")).unwrap();
    let url = format!("{base_url}/media");
    let source = TempDir::new().unwrap();
    run(source.path(), &["init", "-q"]);
    for v in 1..=20u64 {
        fs::write(source.path().join("scene.bin"), noise(100 + v, 6 * MIB)).unwrap();
        run(source.path(), &["add", "scene.bin"]);
        run(source.path(), &["commit", "-m", &format!("v{v}")]);
    }
    run(source.path(), &["remote", "add", "origin", &url]);
    run(source.path(), &["push", "origin", "--all"]);
    drop(source);

    let parent = TempDir::new().unwrap();
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    let stored = dir_bytes(&part.join(".takewhale"));
    assert!(
        stored < 9 * MIB as u64,
        "20 versions, one stored: {stored} bytes"
    );
    assert_eq!(
        fs::read(part.join("scene.bin")).unwrap(),
        noise(120, 6 * MIB)
    );

    run(&part, &["gc"]);
    run(&part, &["fsck"]);
    // After gc the stored version still reads back byte for byte.
    fs::remove_file(part.join("scene.bin")).unwrap();
    run(&part, &["restore", "--source", "HEAD", "-y", "scene.bin"]);
    assert_eq!(
        fs::read(part.join("scene.bin")).unwrap(),
        noise(120, 6 * MIB)
    );
    run(
        &part,
        &["restore", "--source", "HEAD~19", "-y", "scene.bin"],
    );
    assert_eq!(
        fs::read(part.join("scene.bin")).unwrap(),
        noise(101, 6 * MIB)
    );
    let after = dir_bytes(&part.join(".takewhale"));
    assert!(
        after < 15 * MIB as u64,
        "restoring v1 downloads one more version only: {after} bytes"
    );
}

/// Every file below a directory called `name`, anywhere under `dir`.
fn files_under(dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), false)];
    while let Some((d, inside)) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                let inside = inside || p.file_name().is_some_and(|n| n == name);
                stack.push((p, inside));
            } else if inside {
                out.push(p);
            }
        }
    }
    out
}

/// A large file of a commit never pushed is not promised by anyone: if it is
/// lost, fsck reports it and push refuses instead of skipping it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_unpushed_file_fails_fsck_and_push() {
    let (_server, parent, url, _versions) = three_versions().await;
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    let before: std::collections::HashSet<_> = files_under(&part.join(".takewhale"), "manifests")
        .into_iter()
        .collect();
    fs::write(part.join("new.bin"), noise(77, 6 * MIB)).unwrap();
    run(&part, &["add", "new.bin"]);
    run(&part, &["commit", "-m", "new"]);
    let added: Vec<_> = files_under(&part.join(".takewhale"), "manifests")
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect();
    assert_eq!(added.len(), 1, "one new manifest: {added:?}");
    fs::remove_file(&added[0]).unwrap();

    let lost = added[0].file_name().unwrap().to_string_lossy().into_owned();
    for args in [&["fsck"][..], &["push", "origin", "main"][..]] {
        let out = takewhale().args(args).current_dir(&part).assert().failure();
        let o = out.get_output();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(
            text.contains(&lost[..12]),
            "{args:?} must name the lost file {lost}: {text}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_from_another_remote_brings_its_large_files() {
    let (_server, parent, url, _versions) = three_versions().await;
    let part = parent.path().join("part");
    let full = parent.path().join("full");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    run(parent.path(), &["clone", &url, full.to_str().unwrap()]);
    fs::write(full.join("scene.bin"), noise(4, 6 * MIB)).unwrap();
    run(&full, &["add", "scene.bin"]);
    run(&full, &["commit", "-m", "v4"]);
    // A second repository on the same server stands in for another remote.
    let other = url.replace("/media", "/media2");
    run(&full, &["remote", "add", "other", &other]);
    run(&full, &["push", "other", "--all"]);

    run(&part, &["remote", "add", "other", &other]);
    let before = dir_bytes(&part.join(".takewhale"));
    run(&part, &["fetch", "other"]);
    let grew = dir_bytes(&part.join(".takewhale")) - before;
    assert!(
        grew > 5 * MIB as u64,
        "the fetcher only downloads from origin, so other's v4 must come now: grew {grew}"
    );
}

/// Widening a sparse partial clone downloads the new folder's large files in
/// one batch, not one request per file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn widening_downloads_the_new_files_in_one_batch() {
    let repos_root = TempDir::new().unwrap();
    let (base_url, _server) = start_test_server(repos_root.path().to_path_buf()).await;
    fs::create_dir_all(repos_root.path().join("media")).unwrap();
    let url = format!("{base_url}/media");
    let source = TempDir::new().unwrap();
    run(source.path(), &["init", "-q"]);
    fs::create_dir_all(source.path().join("shots")).unwrap();
    fs::create_dir_all(source.path().join("props")).unwrap();
    fs::write(source.path().join("shots/a.bin"), noise(40, 6 * MIB)).unwrap();
    for i in 0..3u64 {
        fs::write(
            source.path().join(format!("props/{i}.bin")),
            noise(41 + i, 6 * MIB),
        )
        .unwrap();
    }
    run(source.path(), &["add", "shots", "props"]);
    run(source.path(), &["commit", "-m", "folders"]);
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
    let out = takewhale()
        .args(["sparse-checkout", "set", "shots", "props"])
        .env("TAKEWHALE_LOG", "debug")
        .current_dir(&part)
        .assert()
        .success();
    let o = out.get_output();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let fetches = log.matches("fetching promised objects").count();
    assert_eq!(fetches, 1, "one batched download for three files:\n{log}");
    for i in 0..3u64 {
        assert_eq!(
            fs::read(part.join(format!("props/{i}.bin"))).unwrap(),
            noise(41 + i, 6 * MIB)
        );
    }
}

/// No check downloads anything, in any of fsck's modes or verify's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checks_download_nothing() {
    let (_server, parent, url, _versions) = three_versions().await;
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    let before = dir_bytes(&part.join(".takewhale"));
    for args in [
        &["fsck", "--full"][..],
        &["fsck", "--all"][..],
        &["verify"][..],
        &["verify", "--checksums"][..],
    ] {
        takewhale().args(args).current_dir(&part).assert().success();
        assert_eq!(
            dir_bytes(&part.join(".takewhale")),
            before,
            "{args:?} downloaded something"
        );
    }
}

/// #180: pointing the same remote name at another server does not get round
/// the push guard.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pushing_after_the_remote_url_changed_is_refused() {
    let (_server, parent, url, _versions) = three_versions().await;
    let part = parent.path().join("part");
    run(
        parent.path(),
        &["clone", "--partial", &url, part.to_str().unwrap()],
    );
    let other = url.replace("/media", "/media2");
    run(&part, &["remote", "set-url", "origin", &other]);
    takewhale()
        .args(["push", "origin", "main"])
        .current_dir(&part)
        .assert()
        .failure()
        .stderr(predicates::str::contains("this partial clone came from"));
}
