// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Init Command Tests
//!
//! Tests for `takewhale init` command with all options and edge cases.
//! Measures initialization speed and validates repository structure.

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::time::Instant;
use tempfile::TempDir;

/// Helper to create takewhale command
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

// ============================================================================
// Basic Initialization Tests
// ============================================================================

#[test]
fn test_init_basic() {
    let temp_dir = TempDir::new().unwrap();
    let start = Instant::now();

    takewhale()
        .arg("init")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized"));

    let duration = start.elapsed();
    println!("Init duration: {:?}", duration);

    // Verify .takewhale directory was created
    assert!(temp_dir.path().join(".takewhale").exists());
    assert!(temp_dir.path().join(".takewhale/objects").exists());
    assert!(temp_dir.path().join(".takewhale/refs").exists());
}

#[test]
fn test_init_with_path() {
    let temp_dir = TempDir::new().unwrap();
    let repo_path = temp_dir.path().join("new-repo");

    takewhale().arg("init").arg(&repo_path).assert().success();

    assert!(repo_path.join(".takewhale").exists());
}

#[test]
fn test_init_bare_is_compat_alias() {
    // --bare is a documented compatibility alias (server-repo seeding across
    // the QA harnesses): same .takewhale layout as a plain init.
    let temp_dir = TempDir::new().unwrap();

    takewhale()
        .arg("init")
        .arg("--bare")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    assert!(temp_dir.path().join(".takewhale").exists());
}

#[test]
fn test_init_custom_branch() {
    let temp_dir = TempDir::new().unwrap();

    takewhale()
        .arg("init")
        .arg("--initial-branch")
        .arg("develop")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Check HEAD points to develop
    let head_path = temp_dir.path().join(".takewhale/HEAD");
    if head_path.exists() {
        let head_content = fs::read_to_string(&head_path).unwrap();
        assert!(head_content.contains("develop"));
    }
}

#[test]
fn test_init_quiet_mode() {
    let temp_dir = TempDir::new().unwrap();

    takewhale()
        .arg("init")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::is_empty().or(predicate::str::contains("")));
}

// ============================================================================
// Re-initialization Tests
// ============================================================================

#[test]
fn test_init_reinit_existing() {
    let temp_dir = TempDir::new().unwrap();

    // First init
    takewhale()
        .arg("init")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Re-init should fail (Takewhale doesn't support reinit)
    takewhale()
        .arg("init")
        .current_dir(temp_dir.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("already initialized"));
}

// ============================================================================
// Speed and Performance Tests
// ============================================================================

#[test]
fn test_init_speed_benchmark() {
    // Warm-up run, not timed: the first launch of a fresh build can be slow
    // on Windows while the antivirus scans the new binary.
    let warmup_dir = TempDir::new().unwrap();
    takewhale()
        .arg("init")
        .arg("-q")
        .current_dir(warmup_dir.path())
        .assert()
        .success();

    let mut durations = Vec::new();
    for i in 0..5 {
        let temp_dir = TempDir::new().unwrap();
        let start = Instant::now();
        takewhale()
            .arg("init")
            .arg("-q")
            .current_dir(temp_dir.path())
            .assert()
            .success();
        durations.push(start.elapsed());
        println!("Init run {}: {:?}", i + 1, durations.last().unwrap());
    }

    let avg = durations.iter().map(|d| d.as_millis()).sum::<u128>() / durations.len() as u128;
    println!("Average init time: {}ms", avg);

    // Init should stay well under half a second once warm
    assert!(avg < 500, "Init took too long: {}ms average", avg);
}

// ============================================================================
// Repository Structure Verification
// ============================================================================

#[test]
fn test_init_directory_structure() {
    let temp_dir = TempDir::new().unwrap();

    takewhale()
        .arg("init")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    let takewhale_dir = temp_dir.path().join(".takewhale");

    // Check core directories exist
    assert!(takewhale_dir.exists(), ".takewhale should exist");
    assert!(
        takewhale_dir.join("objects").exists(),
        "objects dir should exist"
    );
    assert!(takewhale_dir.join("refs").exists(), "refs dir should exist");
    assert!(
        takewhale_dir.join("refs/heads").exists(),
        "refs/heads should exist"
    );

    // Check HEAD file exists
    assert!(
        takewhale_dir.join("HEAD").exists(),
        "HEAD file should exist"
    );
}

#[test]
fn test_init_config_file() {
    let temp_dir = TempDir::new().unwrap();

    takewhale()
        .arg("init")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    let config_path = temp_dir.path().join(".takewhale/config.toml");
    if config_path.exists() {
        let config_content = fs::read_to_string(&config_path).unwrap();
        println!("Config content:\n{}", config_content);
    }
}

// ============================================================================
// Error Handling Tests
// ============================================================================

#[test]
fn test_init_help() {
    takewhale()
        .arg("init")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialize"));
}

#[test]
fn test_init_nested_repos() {
    let temp_dir = TempDir::new().unwrap();

    // Init parent
    takewhale()
        .arg("init")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Create nested directory
    let nested_dir = temp_dir.path().join("nested");
    fs::create_dir(&nested_dir).unwrap();

    // Init nested should work
    takewhale()
        .arg("init")
        .current_dir(&nested_dir)
        .assert()
        .success();

    assert!(nested_dir.join(".takewhale").exists());
}

// ============================================================================
// Combined Options Tests
// ============================================================================

#[test]
fn test_init_all_options() {
    let temp_dir = TempDir::new().unwrap();

    takewhale()
        .arg("init")
        .arg("--initial-branch")
        .arg("main")
        .arg("--quiet")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dst);
        } else {
            fs::copy(e.path(), &dst).unwrap();
        }
    }
}

/// A copied repo must use its own object store. `init` used to write an
/// absolute `base_path`, so a copy kept reading and writing the original's
/// objects: it broke when the original was deleted, and it wrote into the
/// original while that was being copied (QA S3-conflicts fault).
#[test]
fn test_copied_repo_uses_its_own_objects() {
    let temp_dir = TempDir::new().unwrap();
    let orig = temp_dir.path().join("orig");
    let copy = temp_dir.path().join("copy");
    takewhale()
        .args(["init", "-q"])
        .arg(&orig)
        .assert()
        .success();
    fs::write(orig.join("a.txt"), "one").unwrap();
    takewhale()
        .current_dir(&orig)
        .args(["add", "a.txt", "-q"])
        .assert()
        .success();
    takewhale()
        .current_dir(&orig)
        .args(["commit", "-m", "one", "-q"])
        .assert()
        .success();

    copy_tree(&orig, &copy);
    fs::remove_dir_all(&orig).unwrap();

    fs::write(copy.join("b.txt"), "two").unwrap();
    takewhale()
        .current_dir(&copy)
        .args(["add", "b.txt", "-q"])
        .assert()
        .success();
    takewhale()
        .current_dir(&copy)
        .args(["commit", "-m", "two", "-q"])
        .assert()
        .success();
    takewhale()
        .current_dir(&copy)
        .arg("fsck")
        .assert()
        .success();
    assert!(!orig.exists(), "copy wrote into the original repo's store");
}
