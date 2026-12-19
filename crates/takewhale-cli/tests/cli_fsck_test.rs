// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! `fsck` must report objects that are gone from the object store (BUG-002).
//! Pins the CLI wiring (refdb + repo root + options), not just the library.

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

/// Init a repo and commit `name`; returns the object files that `add` created.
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

fn assert_fsck_fails(repo: &Path) {
    assert_fsck_args_fail(repo, &[]);
}

fn assert_fsck_args_fail(repo: &Path, args: &[&str]) {
    let out = takewhale()
        .arg("fsck")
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
        "fsck failed without naming a missing object: {text}"
    );
}

#[test]
fn fsck_fails_when_a_referenced_blob_is_missing() {
    let tmp = TempDir::new().unwrap();
    let added = commit_file(tmp.path(), "a.txt", b"hello world");
    assert_eq!(added.len(), 1, "fixture: add should write exactly the blob");
    std::fs::remove_file(&added[0]).unwrap();
    assert_fsck_fails(tmp.path());
    assert_fsck_args_fail(tmp.path(), &["--quick"]);
}

/// Flip one byte in the middle of a stored object file.
fn flip_byte(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    std::fs::write(path, bytes).unwrap();
}

fn fsck_text(repo: &Path, args: &[&str]) -> (bool, String) {
    let out = takewhale()
        .arg("fsck")
        .args(args)
        .current_dir(repo)
        .assert()
        .get_output()
        .clone();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

/// Repair must bring the object back from the intact working file; then the
/// saved version has to be readable again (BUG-046: it used to be deleted).
fn assert_repair_restores(name: &str, data: &[u8], victim: impl Fn(&[PathBuf]) -> PathBuf) {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let added = commit_file(repo, name, data);
    flip_byte(&victim(&added));
    assert!(!fsck_text(repo, &["--full"]).0, "fixture: damage unseen");

    let (ok, text) = fsck_text(repo, &["--repair"]);
    assert!(
        ok,
        "repair from an intact working file must succeed: {text}"
    );
    let (ok, text) = fsck_text(repo, &["--full"]);
    assert!(ok, "repository must be clean after repair: {text}");

    std::fs::remove_file(repo.join(name)).unwrap();
    run(repo, &["reset", "--hard", "HEAD"]);
    assert_eq!(
        std::fs::read(repo.join(name)).unwrap(),
        data,
        "the restored version must equal the original bytes"
    );
}

#[test]
fn fsck_repair_restores_damaged_blob_from_working_file() {
    assert_repair_restores("photo.bin", &random_bytes(64 * 1024), |added| {
        assert_eq!(added.len(), 1, "fixture: add should write exactly the blob");
        added[0].clone()
    });
}

#[test]
fn fsck_repair_restores_damaged_chunk_from_working_file() {
    assert_repair_restores("big.bin", &random_bytes(6 * 1024 * 1024), |added| {
        added
            .iter()
            .find(|p| p.components().any(|c| c.as_os_str() == "chunks"))
            .expect("fixture: file was not chunked")
            .clone()
    });
}

#[test]
fn fsck_repair_without_a_source_quarantines_and_stays_red() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let data = random_bytes(64 * 1024);
    let added = commit_file(repo, "photo.bin", &data);
    assert_eq!(added.len(), 1, "fixture: add should write exactly the blob");
    flip_byte(&added[0]);
    let damaged = std::fs::read(&added[0]).unwrap();
    std::fs::remove_file(repo.join("photo.bin")).unwrap();

    let (ok, text) = fsck_text(repo, &["--repair"]);
    assert!(
        !ok,
        "nothing could be restored, exit must be non-zero: {text}"
    );
    assert!(
        text.contains("photo.bin"),
        "output must name the file that can no longer be restored: {text}"
    );
    let quarantined = files_under(&repo.join(".takewhale/quarantine"));
    assert_eq!(quarantined.len(), 1, "damaged bytes must be kept: {text}");
    assert_eq!(
        std::fs::read(&quarantined[0]).unwrap(),
        damaged,
        "quarantine must hold the exact damaged bytes"
    );
    let (ok, text) = fsck_text(repo, &[]);
    assert!(!ok, "fsck must stay red after a failed repair: {text}");
}

#[test]
fn fsck_fails_when_a_chunk_of_a_chunked_file_is_missing() {
    let tmp = TempDir::new().unwrap();
    let added = commit_file(tmp.path(), "big.bin", &random_bytes(6 * 1024 * 1024));
    let chunk = added
        .iter()
        .find(|p| p.components().any(|c| c.as_os_str() == "chunks"))
        .expect("fixture: file was not chunked");
    std::fs::remove_file(chunk).unwrap();
    assert_fsck_fails(tmp.path());
    assert_fsck_args_fail(tmp.path(), &["--quick"]);
}

/// A keyed (at-rest encrypted) repository: repair must never put plaintext
/// into the store, and a restored object must be sealed like its neighbours.
#[test]
fn fsck_repair_on_keyed_repo_never_writes_plaintext() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let keyfile = tmp.path().join("master.key");
    std::fs::write(&keyfile, "5e".repeat(32)).unwrap();
    let keyed = || {
        let mut c = takewhale();
        c.env("TAKEWHALE_ENCRYPTION_KEYFILE", &keyfile)
            .env("TAKEWHALE_NO_KEYRING", "1");
        c
    };
    let go = |args: &[&str]| keyed().args(args).current_dir(&repo).assert();

    go(&["init", "-q"]).success();
    go(&["key", "init"]).success();
    let data = random_bytes(64 * 1024);
    std::fs::write(repo.join("photo.bin"), &data).unwrap();
    let before = object_files(&repo);
    go(&["add", "photo.bin"]).success();
    let added: Vec<PathBuf> = object_files(&repo).difference(&before).cloned().collect();
    go(&["commit", "-m", "c"]).success();
    assert_eq!(added.len(), 1);
    assert!(
        std::fs::read(&added[0]).unwrap().starts_with(b"MGEN"),
        "fixture: sealed"
    );
    flip_byte(&added[0]);

    let out = keyed()
        .args(["fsck", "--repair"])
        .current_dir(&repo)
        .assert()
        .get_output()
        .clone();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // Object files only: the LAYOUT marker is legitimately plaintext.
    for f in object_files(&repo)
        .into_iter()
        .filter(|f| f.file_name().is_some_and(|n| n.len() == 64))
    {
        assert!(
            std::fs::read(&f).unwrap().starts_with(b"MGEN"),
            "plaintext object written into a keyed store: {} / {text}",
            f.display()
        );
    }
    assert!(out.status.success(), "keyed repair must restore: {text}");
    std::fs::remove_file(repo.join("photo.bin")).unwrap();
    go(&["reset", "--hard", "HEAD"]).success();
    assert_eq!(std::fs::read(repo.join("photo.bin")).unwrap(), data);
}

/// Commit `photo.bin`, damage its object, delete the working file and repair:
/// the object ends up quarantined (nothing could restore it).
fn quarantined_repo(repo: &Path, data: &[u8]) {
    let added = commit_file(repo, "photo.bin", data);
    flip_byte(&added[0]);
    std::fs::remove_file(repo.join("photo.bin")).unwrap();
    let (ok, text) = fsck_text(repo, &["--repair"]);
    assert!(!ok, "fixture: nothing could restore it: {text}");
    assert_eq!(files_under(&repo.join(".takewhale/quarantine")).len(), 1);
}

fn quarantine_bytes(repo: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    files_under(&repo.join(".takewhale/quarantine"))
        .into_iter()
        .map(|p| {
            let b = std::fs::read(&p).unwrap();
            (p, b)
        })
        .collect()
}

#[test]
fn quarantined_copy_is_dropped_once_the_object_is_restored() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let data = random_bytes(64 * 1024);
    quarantined_repo(repo, &data);

    std::fs::write(repo.join("photo.bin"), &data).unwrap();
    let (ok, text) = fsck_text(repo, &["--repair"]);
    assert!(ok, "the working file is back, repair must restore: {text}");
    assert!(
        files_under(&repo.join(".takewhale/quarantine")).is_empty(),
        "a healthy object needs no quarantined copy: {text}"
    );
    assert!(fsck_text(repo, &["--full"]).0);
}

#[test]
fn quarantine_of_a_still_missing_object_survives_fsck_and_gc() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    quarantined_repo(repo, &random_bytes(64 * 1024));
    let before = quarantine_bytes(repo);

    // Outcomes are not asserted: the repository is broken on purpose. Only
    // the quarantine folder is.
    let _ = fsck_text(repo, &[]);
    let _ = fsck_text(repo, &["--repair"]);
    for args in [&["gc"][..], &["gc", "--repack"][..]] {
        let out = takewhale().args(args).current_dir(repo).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("reachability"),
            "gc must get as far as walking the repository, else this proves nothing: {args:?} {text}"
        );
    }

    assert_eq!(
        before,
        quarantine_bytes(repo),
        "quarantine must be untouched"
    );
}

#[test]
fn fsck_prints_quarantine_count_and_size() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    quarantined_repo(repo, &random_bytes(64 * 1024));
    let size = quarantine_bytes(repo)
        .values()
        .map(|b| b.len() as u64)
        .sum::<u64>();

    let (_, text) = fsck_text(repo, &[]);
    assert!(text.to_lowercase().contains("quarantine"), "{text}");

    let out = takewhale()
        .args(["--machine", "fsck"])
        .current_dir(repo)
        .output()
        .unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("machine output is one JSON line");
    assert_eq!(v["data"]["quarantine_count"], 1, "{v}");
    assert_eq!(v["data"]["quarantine_bytes"], size, "{v}");
}

fn purge(repo: &Path, args: &[&str]) -> (bool, String) {
    let out = takewhale()
        .args(["fsck", "--purge-quarantine"])
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

#[test]
fn purge_quarantine_without_yes_deletes_nothing() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    quarantined_repo(repo, &random_bytes(64 * 1024));
    let before = quarantine_bytes(repo);

    // Not a terminal here: it must refuse and say how to proceed.
    let (ok, text) = purge(repo, &[]);
    assert!(!ok, "no confirmation, exit must be non-zero: {text}");
    assert!(text.contains("--yes"), "{text}");
    assert_eq!(before, quarantine_bytes(repo));

    let out = takewhale()
        .args(["--machine", "fsck", "--purge-quarantine"])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(!out.status.success(), "--machine needs --yes too");
    assert_eq!(before, quarantine_bytes(repo));
}

#[test]
fn purge_quarantine_with_yes_empties_it_and_names_lost_files() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    quarantined_repo(repo, &random_bytes(64 * 1024));
    let size = quarantine_bytes(repo)
        .values()
        .map(|b| b.len())
        .sum::<usize>();
    // A working file is back, but purge must not repair anything.
    std::fs::write(repo.join("photo.bin"), random_bytes(64 * 1024)).unwrap();

    let (ok, text) = purge(repo, &["--yes"]);
    assert!(ok, "{text}");
    assert!(files_under(&repo.join(".takewhale/quarantine")).is_empty());
    assert!(
        text.contains("photo.bin"),
        "must repeat the lost file: {text}"
    );
    assert!(text.contains(&size.to_string()), "must print bytes: {text}");
    assert!(
        !fsck_text(repo, &[]).0,
        "purge must not have repaired the object"
    );
}

#[test]
fn purge_quarantine_machine_reports_what_it_deleted() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    quarantined_repo(repo, &random_bytes(64 * 1024));
    let out = takewhale()
        .args(["--machine", "fsck", "--purge-quarantine", "--yes"])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["data"]["deleted_count"], 1, "{v}");
    assert_eq!(v["data"]["unrestorable_files"][0], "photo.bin", "{v}");
}

#[test]
fn purge_quarantine_on_empty_quarantine_is_a_clean_no_op() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    commit_file(repo, "a.txt", b"hello");
    let (ok, text) = purge(repo, &[]);
    assert!(ok, "{text}");
}

#[test]
fn fsck_on_a_fresh_repository_is_perfect() {
    let tmp = TempDir::new().unwrap();
    run(tmp.path(), &["init", "-q"]);
    let (ok, text) = fsck_text(tmp.path(), &[]);
    assert!(ok, "{text}");
    assert!(
        text.contains("PERFECT"),
        "an empty repository is healthy: {text}"
    );
}

#[test]
fn purge_quarantine_also_removes_saved_refs() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    run(repo, &["init", "-q"]);
    let saved = repo.join(".takewhale/quarantine/refs/refs/heads/old");
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(&saved, "00\n").unwrap();

    let (ok, text) = purge(repo, &["--yes"]);
    assert!(ok, "{text}");
    assert!(!saved.exists(), "{text}");
}

#[test]
fn fsck_repair_words_the_loss_as_saved_versions() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let added = commit_file(repo, "photo.bin", &random_bytes(64 * 1024));
    flip_byte(&added[0]);
    // The working copy is intact, only the saved version is lost.
    std::fs::write(repo.join("photo.bin"), b"edited since").unwrap();
    let (ok, text) = fsck_text(repo, &["--repair"]);
    assert!(!ok, "{text}");
    assert!(
        text.contains("have saved versions that can no longer be restored"),
        "{text}"
    );
}

/// The sweep deletes a quarantined copy only when the store object verifies
/// NOW, in this run: present-but-damaged does not count, and a dry run never
/// deletes.
#[test]
fn sweep_deletes_a_copy_only_after_the_object_verifies_in_this_run() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let added = commit_file(repo, "photo.bin", &random_bytes(64 * 1024));
    let obj = &added[0];
    let good = std::fs::read(obj).unwrap();
    let hex = obj.file_name().unwrap().to_string_lossy().into_owned();
    let copy = repo.join(".takewhale/quarantine/loose").join(&hex);
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, b"an old damaged copy").unwrap();

    // The object exists but is damaged: not verified, so the copy stays.
    flip_byte(obj);
    let _ = fsck_text(repo, &[]);
    assert!(copy.exists(), "present is not verified");

    // Healthy again, but a dry run changes nothing.
    std::fs::write(obj, &good).unwrap();
    let (ok, text) = fsck_text(repo, &["--dry-run"]);
    assert!(ok && copy.exists(), "dry run must not delete: {text}");

    let (ok, text) = fsck_text(repo, &[]);
    assert!(ok, "{text}");
    assert!(!copy.exists(), "verified now: the copy goes");
}

#[test]
fn purge_quarantine_dry_run_deletes_nothing() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    quarantined_repo(repo, &random_bytes(64 * 1024));
    let before = quarantine_bytes(repo);
    let (ok, text) = purge(repo, &["--dry-run", "--yes"]);
    assert!(ok, "{text}");
    assert_eq!(before, quarantine_bytes(repo), "dry run deleted: {text}");
    assert!(text.contains("photo.bin"), "it lists what would go: {text}");
}

#[test]
fn purge_quarantine_deletes_only_what_it_listed() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    quarantined_repo(repo, &random_bytes(64 * 1024));
    let stray = repo.join(".takewhale/quarantine/notes.txt");
    std::fs::write(&stray, "mine").unwrap();
    let (ok, text) = purge(repo, &["--yes"]);
    assert!(ok, "{text}");
    assert!(stray.exists(), "a file that was never listed must survive");
    assert!(files_under(&repo.join(".takewhale/quarantine/loose")).is_empty());
}

#[test]
fn fsck_on_init_plus_add_is_clean() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    run(repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "staged only").unwrap();
    run(repo, &["add", "a.txt"]);
    let (ok, text) = fsck_text(repo, &[]);
    assert!(ok, "{text}");
    assert!(!text.contains("missing ref"), "{text}");
}

#[test]
fn fsck_fails_when_history_exists_but_every_ref_is_gone() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    commit_file(repo, "a.txt", b"hello");
    for f in files_under(&repo.join(".takewhale/refs")) {
        std::fs::remove_file(f).unwrap();
    }
    let (ok, text) = fsck_text(repo, &[]);
    assert!(!ok, "{text}");
    assert!(text.contains("saved versions"), "{text}");
}
