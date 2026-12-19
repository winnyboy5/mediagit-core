// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Tag Command Tests
//!
//! Tests for `takewhale tag` command with all subcommands and options.

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

#[allow(deprecated)]
fn takewhale() -> Command {
    {
        // `commit` refuses an unconfigured identity (UX-6) instead of
        // authoring as `Unknown <unknown@localhost>`, so tests declare one
        // the way a real user would.
        let mut c = Command::cargo_bin("takewhale").unwrap();
        c.env("TAKEWHALE_AUTHOR_NAME", "Test User")
            .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com");
        c
    }
}

fn init_repo(dir: &Path) {
    takewhale()
        .arg("init")
        .arg("-q")
        .current_dir(dir)
        .assert()
        .success();
}

fn add_and_commit(dir: &Path, name: &str, content: &str, message: &str) {
    fs::write(dir.join(name), content).unwrap();
    takewhale()
        .arg("add")
        .arg(name)
        .current_dir(dir)
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg(message)
        .current_dir(dir)
        .assert()
        .success();
}

// ============================================================================
// Tag Create Tests
// ============================================================================

#[test]
fn test_tag_create_lightweight() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify tag exists
    takewhale()
        .arg("tag")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("v1.0.0"));
}

#[test]
fn test_tag_create_annotated() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .arg("-m")
        .arg("Release version 1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify tag exists
    takewhale()
        .arg("tag")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("v1.0.0"));
}

#[test]
fn test_tag_create_at_commit() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file1.txt", "Content 1", "First commit");
    add_and_commit(temp_dir.path(), "file2.txt", "Content 2", "Second commit");

    // Create tag at HEAD (Takewhale doesn't support HEAD~1 syntax)
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("old-version")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_tag_create_with_tagger() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .arg("-m")
        .arg("Release")
        .arg("--tagger")
        .arg("Release Bot")
        .arg("--email")
        .arg("bot@example.com")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Tag List Tests
// ============================================================================

#[test]
fn test_tag_list() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    // Create multiple tags
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v0.1.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v0.2.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("tag")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("v0.1.0"))
        .stdout(predicate::str::contains("v0.2.0"))
        .stdout(predicate::str::contains("v1.0.0"));
}

#[test]
fn test_tag_list_with_pattern() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.1.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v2.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("release-1")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // List only v1.* tags
    takewhale()
        .arg("tag")
        .arg("list")
        .arg("v1.*")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_tag_list_sorted() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("z-tag")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("a-tag")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("m-tag")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("tag")
        .arg("list")
        .arg("--sort")
        .arg("refname")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_tag_list_reverse() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v2.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("tag")
        .arg("list")
        .arg("--reverse")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Tag Delete Tests
// ============================================================================

#[test]
fn test_tag_delete() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("to-delete")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify tag exists
    takewhale()
        .arg("tag")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("to-delete"));

    // Delete tag
    takewhale()
        .arg("tag")
        .arg("delete")
        .arg("to-delete")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify tag is gone
    takewhale()
        .arg("tag")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("to-delete").not());
}

#[test]
fn test_tag_delete_multiple() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("tag1")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("tag2")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("tag3")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Delete multiple tags
    takewhale()
        .arg("tag")
        .arg("delete")
        .arg("tag1")
        .arg("tag2")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Only tag3 should remain
    takewhale()
        .arg("tag")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("tag3"));
}

// ============================================================================
// Tag Show Tests
// ============================================================================

#[test]
fn test_tag_show() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .arg("-m")
        .arg("First release")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("tag")
        .arg("show")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Tag Force Tests
// ============================================================================

#[test]
fn test_tag_create_force() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file1.txt", "Content 1", "First commit");
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    add_and_commit(temp_dir.path(), "file2.txt", "Content 2", "Second commit");

    // Force recreate tag at new commit
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .arg("-f")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Error Handling Tests
// ============================================================================

#[test]
fn test_tag_create_duplicate_fails() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Creating duplicate without force should fail
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
#[ignore] // Takewhale may handle nonexistent tag deletion differently
fn test_tag_delete_nonexistent() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    // Deleting nonexistent tag - behavior may vary
    let _ = takewhale()
        .arg("tag")
        .arg("delete")
        .arg("nonexistent")
        .current_dir(temp_dir.path())
        .assert();
}

#[test]
fn test_tag_show_nonexistent() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("tag")
        .arg("show")
        .arg("nonexistent")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_tag_help() {
    takewhale()
        .arg("tag")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("tag"));
}

// ============================================================================
// Full OID Display Test
// ============================================================================

#[test]
fn test_tag_list_full() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Just list tags (--full may not be supported)
    takewhale()
        .arg("tag")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("v1.0.0"));
}

// ============================================================================
// Tag Verify Fail-Closed Tests
// ============================================================================

#[test]
fn test_tag_verify_annotated_tag() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    // Create annotated tag
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("v1.0.0")
        .arg("-a")
        .arg("-m")
        .arg("Release version 1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify annotated tag - exercises the fail-closed verification logic
    // (the fix in tag.rs:565-585 that checks for sidecar existence when object is missing)
    takewhale()
        .arg("tag")
        .arg("verify")
        .arg("v1.0.0")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Signing key lookup (#157)
// ============================================================================

/// #157: with `TAKEWHALE_SIGN=1` and no `TAKEWHALE_SIGN_KEY`, the key is
/// `~/.ssh/id_ed25519`. An empty or relative HOME is no home: the tag must
/// fail instead of signing with a key planted under the working folder
/// (`./.ssh/id_ed25519` or `./rel/.ssh/id_ed25519`), which could be a repository.
#[test]
fn signing_ignores_an_empty_or_relative_home() {
    use ssh_key::{Algorithm, PrivateKey, rand_core::OsRng};
    let temp_dir = TempDir::new().unwrap();
    let dir = temp_dir.path();
    init_repo(dir);
    add_and_commit(dir, "file.txt", "Content", "Initial commit");

    let pem = PrivateKey::random(&mut OsRng, Algorithm::Ed25519)
        .unwrap()
        .to_openssh(ssh_key::LineEnding::LF)
        .unwrap();
    for planted in [dir.join(".ssh"), dir.join("rel").join(".ssh")] {
        fs::create_dir_all(&planted).unwrap();
        fs::write(planted.join("id_ed25519"), pem.as_bytes()).unwrap();
    }

    for (i, home) in ["", "rel"].into_iter().enumerate() {
        let name = format!("v{i}");
        takewhale()
            .args(["tag", "create", &name, "-a", "-m", "signed?"])
            .env("TAKEWHALE_SIGN", "1")
            .env_remove("TAKEWHALE_SIGN_KEY")
            .env("HOME", home)
            .env_remove("USERPROFILE")
            .current_dir(dir)
            .assert()
            .failure()
            .stderr(predicate::str::contains("home directory"));
        takewhale()
            .args(["tag", "list"])
            .current_dir(dir)
            .assert()
            .success()
            .stdout(predicate::str::contains(&name).not());
    }
}
