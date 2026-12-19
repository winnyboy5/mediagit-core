// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! `verify` must notice objects that are gone from the object store (BUG-002).
//!
//! It used to build its checker with no refdb and with connectivity off, so a
//! committed repository whose blob, manifest or chunk had been deleted still
//! printed "All verifications passed".

use assert_cmd::Command;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

#[allow(deprecated)]
fn takewhale() -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("TAKEWHALE_AUTHOR_NAME", "Test User")
        .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com");
    c
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_under(&p));
        } else {
            out.push(p);
        }
    }
    out
}

fn object_files(repo: &Path) -> BTreeSet<PathBuf> {
    files_under(&repo.join(".takewhale/objects"))
        .into_iter()
        .collect()
}

fn run(repo: &Path, args: &[&str]) {
    takewhale().args(args).current_dir(repo).assert().success();
}

/// Init a repo and commit `name`; returns the object files that `add` created
/// (the blob, or the manifest and chunks).
fn commit_file(repo: &Path, name: &str, data: &[u8]) -> Vec<PathBuf> {
    run(repo, &["init", "-q"]);
    std::fs::write(repo.join(name), data).unwrap();
    let before = object_files(repo);
    run(repo, &["add", name]);
    let added: Vec<PathBuf> = object_files(repo).difference(&before).cloned().collect();
    run(repo, &["commit", "-m", "c"]);
    added
}

/// Pseudo-random (xorshift) bytes: constant bytes give CDC no cut points.
fn random_bytes(n: usize) -> Vec<u8> {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Run `verify` with `args` and demand a failure that mentions a missing object.
fn assert_verify_fails(repo: &Path, args: &[&str]) {
    let out = takewhale()
        .arg("verify")
        .args(args)
        .current_dir(repo)
        .assert()
        .failure()
        .get_output()
        .clone();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_lowercase();
    assert!(
        text.contains("missing"),
        "verify {args:?} failed without naming a missing object: {text}"
    );
}

#[test]
fn verify_passes_on_an_intact_repository() {
    let tmp = TempDir::new().unwrap();
    commit_file(tmp.path(), "a.txt", b"hello world");
    run(tmp.path(), &["verify"]);
    run(tmp.path(), &["verify", "--checksums"]);
    run(tmp.path(), &["verify", "--quick"]);
}

#[test]
fn verify_fails_when_a_referenced_blob_is_missing() {
    let tmp = TempDir::new().unwrap();
    let added = commit_file(tmp.path(), "a.txt", b"hello world");
    assert_eq!(added.len(), 1, "fixture: add should write exactly the blob");
    std::fs::remove_file(&added[0]).unwrap();

    assert_verify_fails(tmp.path(), &[]);
    assert_verify_fails(tmp.path(), &["--checksums"]);
    assert_verify_fails(tmp.path(), &["--quick"]);
}

/// Two commits; the second adds `b.txt`, whose blob is then deleted.
fn two_commits_second_blob_missing(repo: &Path) {
    commit_file(repo, "a.txt", b"first");
    std::fs::write(repo.join("b.txt"), b"second").unwrap();
    let before = object_files(repo);
    run(repo, &["add", "b.txt"]);
    let added: Vec<PathBuf> = object_files(repo).difference(&before).cloned().collect();
    run(repo, &["commit", "-m", "second"]);
    assert_eq!(added.len(), 1, "fixture: add should write exactly the blob");
    std::fs::remove_file(&added[0]).unwrap();
}

#[test]
fn verify_commit_form_fails_when_a_blob_is_missing() {
    let tmp = TempDir::new().unwrap();
    two_commits_second_blob_missing(tmp.path());
    assert_verify_fails(tmp.path(), &["HEAD"]);
}

#[test]
fn verify_range_form_fails_when_a_blob_is_missing() {
    let tmp = TempDir::new().unwrap();
    two_commits_second_blob_missing(tmp.path());
    assert_verify_fails(tmp.path(), &["--start", "HEAD~1", "--end", "HEAD"]);
}

#[test]
fn verify_commit_and_range_forms_pass_on_an_intact_repository() {
    let tmp = TempDir::new().unwrap();
    commit_file(tmp.path(), "a.txt", b"first");
    run(tmp.path(), &["verify", "HEAD"]);
    run(tmp.path(), &["verify", "--start", "HEAD", "--end", "HEAD"]);
}

#[test]
fn verify_fails_when_a_chunk_of_a_chunked_file_is_missing() {
    let tmp = TempDir::new().unwrap();
    // Above the 5 MiB streaming threshold, so the file is chunked.
    let added = commit_file(tmp.path(), "big.bin", &random_bytes(6 * 1024 * 1024));
    let chunk = added
        .iter()
        .find(|p| p.components().any(|c| c.as_os_str() == "chunks"))
        .expect("fixture: file was not chunked");
    std::fs::remove_file(chunk).unwrap();

    assert_verify_fails(tmp.path(), &[]);
    assert_verify_fails(tmp.path(), &["--checksums"]);
    assert_verify_fails(tmp.path(), &["--quick"]);
}

/// `verify` must read blobs stored as `deltas/<oid>`: they have no loose file
/// and no manifest, so a flipped byte there used to go unnoticed.
#[test]
fn verify_fails_on_corrupt_blob_delta() {
    use takewhale_storage::{LocalBackend, NamespacedBackend, StorageBackend};
    use takewhale_versioning::{ObjectDatabase, ObjectType, Oid};

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let mut v1 = vec![b'a'; 10_000];
    v1.extend_from_slice(b"UNIQUE_TAIL_BASE");
    let mut v2 = vec![b'a'; 10_000];
    v2.extend_from_slice(b"UNIQUE_TAIL_TARG");
    commit_file(repo, "f.bin", &v1);
    std::fs::write(repo.join("f.bin"), &v2).unwrap();
    let before = object_files(repo);
    run(repo, &["add", "f.bin"]);
    let added: Vec<PathBuf> = object_files(repo).difference(&before).cloned().collect();
    run(repo, &["commit", "-m", "second"]);
    assert_eq!(added.len(), 1, "fixture: add should write exactly the blob");

    // Re-store v2 as a delta of v1 and drop its loose copy.
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let ns = std::fs::read_to_string(repo.join(".takewhale/config.toml"))
            .unwrap()
            .lines()
            .find_map(|l| l.strip_prefix("repo_namespace = "))
            .expect("fixture: repo_namespace")
            .trim_matches('"')
            .to_string();
        let local = std::sync::Arc::new(
            LocalBackend::new(repo.join(".takewhale/objects"))
                .await
                .unwrap(),
        );
        let storage = std::sync::Arc::new(NamespacedBackend::new(local, ns).unwrap());
        let odb = ObjectDatabase::with_smart_compression(storage.clone(), 100);
        assert!(odb.exists(&Oid::hash(&v1)).await.unwrap(), "fixture: base");
        odb.read(&Oid::hash(&v1))
            .await
            .expect("fixture: base readable");
        let base = Oid::hash(&v1);
        odb.write_delta_against_base(ObjectType::Blob, &v2, "f.bin", base)
            .await
            .unwrap()
            .expect("fixture: delta must be accepted");
        std::fs::remove_file(&added[0]).unwrap();
        run(repo, &["verify"]); // intact delta passes

        // Intact: both versions restore byte-exact through a fresh ODB.
        let fresh = ObjectDatabase::with_smart_compression(storage.clone(), 100);
        assert_eq!(fresh.read(&Oid::hash(&v1)).await.unwrap(), v1);
        assert_eq!(fresh.read(&Oid::hash(&v2)).await.unwrap(), v2);

        let v2_oid = Oid::hash(&v2);
        let key = format!("deltas/{}", v2_oid.to_hex());
        let meta_key = format!("{key}.meta");
        let good = storage.get(&key).await.unwrap();
        let good_meta = storage.get(&meta_key).await.unwrap();
        let mut flipped = good.clone();
        flipped[good.len() / 2] ^= 0xFF;
        let bad_base = format!("base:{}:depth:1", Oid::hash(b"nowhere").to_hex());
        let damages: [(&str, &str, Vec<u8>); 3] = [
            ("flipped byte", &key, flipped),
            ("truncated delta", &key, good[..good.len() / 2].to_vec()),
            ("corrupt .meta", &meta_key, bad_base.into_bytes()),
        ];
        for (what, damaged_key, bytes) in damages {
            let original = storage.get(damaged_key).await.unwrap();
            storage.put(damaged_key, &bytes).await.unwrap();
            for args in [&["verify"][..], &["verify", "--quick"]] {
                let out = takewhale()
                    .args(args)
                    .current_dir(repo)
                    .assert()
                    .failure()
                    .get_output()
                    .clone();
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                assert!(
                    text.contains(&v2_oid.to_hex()),
                    "{what}: verify {args:?} did not name the corrupt blob: {text}"
                );
            }
            storage.put(damaged_key, &original).await.unwrap();
            run(repo, &["verify"]); // restored: passes again
        }
        assert_eq!(good, storage.get(&key).await.unwrap());
        assert_eq!(good_meta, storage.get(&meta_key).await.unwrap());
    });
}
