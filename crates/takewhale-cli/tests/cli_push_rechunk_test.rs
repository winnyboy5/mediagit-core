// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
//! Hook 2 / T5: a large version that `gc --repack` stored as a difference is
//! sent to a remote as manifest + chunks (re-chunked in a temp store), never as
//! a whole blob in the metadata pack, and the temp store never outlives the push.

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
        .env("TAKEWHALE_GC_GRACE_SECS", "0");
    c
}

fn human(dir: &Path, args: &[&str]) {
    takewhale().args(args).current_dir(dir).assert().success();
}

fn random(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Six MiB: chunked by `add`.
fn version(i: u8) -> Vec<u8> {
    let mut v = random(1, 6 * 1024 * 1024);
    v[i as usize * 1000..i as usize * 1000 + 64].fill(i + 1);
    v
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    entries
        .flatten()
        .flat_map(|e| {
            let p = e.path();
            if p.is_dir() { files_under(&p) } else { vec![p] }
        })
        .collect()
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

/// A repo of `n` 6 MiB versions of `clip.bin`, `gc --repack` already run (so
/// all but the newest are stored as differences). Returns the commit-time oids,
/// oldest first.
fn converted_repo(dir: &Path, n: u8) -> Vec<String> {
    human(dir, &["init", "-q"]);
    let mut oids = Vec::new();
    for i in 0..n {
        std::fs::write(dir.join("clip.bin"), version(i)).unwrap();
        human(dir, &["add", "clip.bin"]);
        human(dir, &["commit", "-m", &format!("v{i}")]);
        oids.push(takewhale_versioning::Oid::hash(&version(i)).to_hex());
    }
    let out = takewhale()
        .args(["--machine", "gc", "--repack", "--yes"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        v["data"]["large_stored_as_differences"].as_u64().unwrap() >= 2,
        "{v}"
    );
    oids
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_converted_history_to_empty_remote() {
    let repos = TempDir::new().unwrap();
    let (base, _server) = start_server(repos.path().to_path_buf()).await;
    std::fs::create_dir_all(repos.path().join("rc")).unwrap();
    let url = format!("{base}/rc");

    let src = TempDir::new().unwrap();
    let oids = converted_repo(src.path(), 4);
    human(src.path(), &["remote", "add", "origin", &url]);
    human(src.path(), &["push", "origin", "main"]);

    // The server holds a manifest for every version, none as a whole blob.
    let server_files = files_under(&repos.path().join("rc"));
    for oid in &oids {
        assert!(
            server_files.iter().any(|p| {
                let s = p.to_string_lossy().replace('\\', "/");
                s.contains("manifests/") && s.ends_with(oid.as_str())
            }),
            "no manifest on the server for {oid}"
        );
    }
    let size_meta = server_files.iter().any(|p| {
        p.extension().is_some_and(|e| e == "meta")
            && std::fs::read_to_string(p).is_ok_and(|t| t.contains("size:"))
    });
    assert!(
        !size_meta,
        "a converted version reached the server as a difference"
    );

    // Nothing is left behind locally.
    assert!(
        files_under(&src.path().join(".takewhale/tmp")).is_empty(),
        "the push left temp files"
    );

    // A clone restores every version byte-exact.
    let parent = TempDir::new().unwrap();
    let copy = parent.path().join("copy");
    human(parent.path(), &["clone", &url, copy.to_str().unwrap()]);
    human(&copy, &["fsck", "--full"]);
    for (back, i) in (0..4u8).rev().enumerate() {
        if back > 0 {
            human(&copy, &["reset", "--hard", "HEAD~1"]);
        }
        let data = std::fs::read(copy.join("clip.bin")).unwrap();
        assert_eq!(
            takewhale_versioning::Oid::hash(&data).to_hex(),
            oids[i as usize]
        );
    }
}

/// The manifests a server repo holds, by file name. A manifest lists its chunk ids.
fn server_manifests(repo: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    files_under(repo)
        .iter()
        .filter(|p| {
            p.to_string_lossy()
                .replace(char::from(92), "/")
                .contains("manifests/")
        })
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(p).unwrap(),
            )
        })
        .collect()
}

/// A push re-chunks with the repo's own seed and the real file name, so the
/// chunk ids are the ones `add` made: a repo that was never converted, with the
/// same config, puts the same chunks on its server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_rechunk_uses_repo_seed_and_name() {
    let repos = TempDir::new().unwrap();
    let (base, _server) = start_server(repos.path().to_path_buf()).await;
    for r in ["a", "b"] {
        std::fs::create_dir_all(repos.path().join(r)).unwrap();
    }
    let nd = |dir: &Path, args: &[&str]| {
        takewhale()
            .env("TAKEWHALE_DELTA_ENABLED", "0")
            .args(args)
            .current_dir(dir)
            .assert()
            .success();
    };

    let a = TempDir::new().unwrap();
    let b = TempDir::new().unwrap();
    human(a.path(), &["init", "-q"]);
    human(b.path(), &["init", "-q"]);
    // Same repo config, so the same CDC seed.
    std::fs::copy(
        a.path().join(".takewhale/config.toml"),
        b.path().join(".takewhale/config.toml"),
    )
    .unwrap();
    for dir in [a.path(), b.path()] {
        for i in 0..3u8 {
            std::fs::write(dir.join("clip.bin"), version(i)).unwrap();
            nd(dir, &["add", "clip.bin"]);
            nd(dir, &["commit", "-m", &format!("v{i}")]);
        }
    }
    // Only `a` is converted.
    nd(a.path(), &["gc", "--repack", "--yes"]);
    for (dir, name) in [(a.path(), "a"), (b.path(), "b")] {
        nd(dir, &["remote", "add", "origin", &format!("{base}/{name}")]);
        nd(dir, &["push", "origin", "main"]);
    }
    let (ca, cb) = (
        server_manifests(&repos.path().join("a")),
        server_manifests(&repos.path().join("b")),
    );
    assert_eq!(ca.len(), 3, "a manifest for every version");
    assert_eq!(ca, cb, "re-chunked manifests differ from add's");
}

/// The server refuses the metadata pack, after the re-chunk has run: the temp
/// store is still removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_rechunk_temp_removed_on_error() {
    use axum::response::IntoResponse;
    let repos = TempDir::new().unwrap();
    std::fs::create_dir_all(repos.path().join("rc")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = takewhale_server::create_router(Arc::new(takewhale_server::AppState::new(
        repos.path().to_path_buf(),
    )))
    .layer(axum::middleware::from_fn(
        |req: axum::extract::Request, next: axum::middleware::Next| async move {
            if req.uri().path().ends_with("/objects/pack") {
                return axum::http::StatusCode::BAD_REQUEST.into_response();
            }
            next.run(req).await
        },
    ));
    let _server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let src = TempDir::new().unwrap();
    converted_repo(src.path(), 3);
    human(
        src.path(),
        &["remote", "add", "origin", &format!("{base}/rc")],
    );
    takewhale()
        .args(["push", "origin", "main"])
        .current_dir(src.path())
        .assert()
        .failure();
    let left = files_under(&src.path().join(".takewhale/tmp"));
    assert!(left.is_empty(), "the failed push left {left:?}");
}

/// Clone `url` and check every version of `name` back to the first.
fn clone_and_check(url: &str, name: &str, oids: &[String]) {
    let parent = TempDir::new().unwrap();
    let copy = parent.path().join("copy");
    human(parent.path(), &["clone", url, copy.to_str().unwrap()]);
    human(&copy, &["fsck", "--full"]);
    for (back, i) in (0..oids.len()).rev().enumerate() {
        if back > 0 {
            human(&copy, &["reset", "--hard", "HEAD~1"]);
        }
        let data = std::fs::read(copy.join(name)).unwrap();
        assert_eq!(takewhale_versioning::Oid::hash(&data).to_hex(), oids[i]);
    }
}

/// `push --repair` has no upload step for a temp store: a converted version
/// goes up whole there, and the remote still reads back byte-exact.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_repair_with_converted_versions_reads_back() {
    let repos = TempDir::new().unwrap();
    let (base, server) = start_server(repos.path().to_path_buf()).await;
    std::fs::create_dir_all(repos.path().join("rp")).unwrap();
    let url = format!("{base}/rp");
    let src = TempDir::new().unwrap();
    let oids = converted_repo(src.path(), 4);
    human(src.path(), &["remote", "add", "origin", &url]);
    human(src.path(), &["push", "origin", "main"]);
    // Make the server really lack the converted versions: the push sent them
    // as manifests, so drop those. Only a repair that sends the blobs whole
    // can bring them back.
    let slashed = |p: &PathBuf| p.to_string_lossy().replace(char::from(92), "/");
    let local = files_under(&src.path().join(".takewhale"));
    let converted: Vec<String> = oids
        .iter()
        .filter(|o| {
            !local
                .iter()
                .any(|p| slashed(p).contains("manifests/") && p.ends_with(o.as_str()))
        })
        .cloned()
        .collect();
    assert!(
        converted.len() >= 2,
        "expected converted versions, got {converted:?}"
    );
    let mut dropped = 0;
    for p in files_under(&repos.path().join("rp")) {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if slashed(&p).contains("manifests/") && converted.contains(&name) {
            std::fs::remove_file(&p).unwrap();
            dropped += 1;
        }
    }
    assert!(
        dropped >= 2,
        "expected converted manifests on the server, dropped {dropped}"
    );
    // A restarted server has no cached manifests, so it sees the deletion.
    server.abort();
    let (base, _server) = start_server(repos.path().to_path_buf()).await;
    let url = format!("{base}/rp");
    human(src.path(), &["remote", "remove", "origin"]);
    human(src.path(), &["remote", "add", "origin", &url]);
    human(src.path(), &["push", "origin", "main", "--repair"]);
    assert!(
        files_under(&src.path().join(".takewhale/tmp")).is_empty(),
        "the repair left temp files"
    );
    let on_server = files_under(&repos.path().join("rp"));
    let whole: Vec<_> = on_server
        .iter()
        .filter(|p| slashed(p).contains("objects/"))
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    for oid in &oids[..oids.len() - 1] {
        if on_server
            .iter()
            .any(|p| slashed(p).contains("manifests/") && p.ends_with(oid))
        {
            continue;
        }
        assert!(
            whole.contains(oid),
            "repair did not send {oid} to the server"
        );
    }
    clone_and_check(&url, "clip.bin", &oids);
}

/// A large `.jpg` is chunked by `add` (streaming path) but the push chunker
/// skips compressed formats: such a converted version goes whole in the
/// metadata pack, and the remote still reads it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_unchunkable_converted_version_goes_whole() {
    let repos = TempDir::new().unwrap();
    let (base, _server) = start_server(repos.path().to_path_buf()).await;
    std::fs::create_dir_all(repos.path().join("wh")).unwrap();
    let url = format!("{base}/wh");
    let src = TempDir::new().unwrap();
    let dir = src.path();
    human(dir, &["init", "-q"]);
    let mut oids = Vec::new();
    for i in 0..3u8 {
        std::fs::write(dir.join("clip.jpg"), version(i)).unwrap();
        human(dir, &["add", "clip.jpg"]);
        human(dir, &["commit", "-m", &format!("v{i}")]);
        oids.push(takewhale_versioning::Oid::hash(&version(i)).to_hex());
    }
    human(dir, &["gc", "--repack", "--yes"]);
    human(dir, &["remote", "add", "origin", &url]);
    human(dir, &["push", "origin", "main"]);
    assert!(files_under(&dir.join(".takewhale/tmp")).is_empty());

    // The two converted versions are whole objects on the server; the newest
    // was never converted and is a manifest.
    let on_server = files_under(&repos.path().join("wh"));
    let slashed = |p: &PathBuf| p.to_string_lossy().replace(char::from(92), "/");
    let has = |kind: &str, oid: &str| {
        on_server
            .iter()
            .any(|p| slashed(p).contains(kind) && slashed(p).ends_with(oid))
    };
    assert!(
        has("objects/", &oids[0]) && has("objects/", &oids[1]),
        "converted versions did not go whole"
    );
    assert!(has("manifests/", &oids[2]));
    clone_and_check(&url, "clip.jpg", &oids);
}
