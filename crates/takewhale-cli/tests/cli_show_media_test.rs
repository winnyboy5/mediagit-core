// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Integration tests for P4b: media metadata surfaced in `takewhale show`.
//!
//! Uses the `dev-tests/dedup-pairs/jpg_v1.jpg` fixture (a real 3000x4000
//! JPEG re-export) to verify the `media: ...` line, the `TAKEWHALE_MEDIA_META=0`
//! kill switch, and that malformed media bytes never panic `show`.

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

// Dedup-pair fixtures, resolved from the workspace root at runtime.
// These were two cfg-gated absolute paths baked to one developer's
// machine, so everywhere else the lookups missed and the tests skipped.
fn dedup_pairs_dir() -> std::path::PathBuf {
    takewhale_test_utils::TestPaths::announce_fixture_root(
        takewhale_test_utils::TestPaths::project_root()
            .join("dev-tests")
            .join("dedup-pairs"),
        "dev-tests/dedup-pairs/",
    )
}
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

fn jpg_fixture() -> Option<PathBuf> {
    let path = dedup_pairs_dir().join("jpg_v1.jpg");
    path.exists().then_some(path)
}

/// Commit `src` into a fresh repo under `dest_name`. Returns the repo dir.
fn commit_file(src: &Path, dest_name: &str) -> TempDir {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    let dest = temp_dir.path().join(dest_name);
    fs::copy(src, &dest).unwrap();

    takewhale()
        .arg("add")
        .arg(dest_name)
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("add media file")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    temp_dir
}

#[test]
fn test_show_prints_media_line_for_committed_jpg() {
    let Some(jpg_path) = jpg_fixture() else {
        println!("SKIP: dev-tests/dedup-pairs/jpg_v1.jpg not found");
        return;
    };

    let temp_dir = commit_file(&jpg_path, "photo.jpg");

    takewhale()
        .arg("show")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("media:"))
        .stdout(predicate::str::contains("3000x4000"))
        .stdout(predicate::str::contains("jpeg"));
}

#[test]
fn test_show_media_line_suppressed_by_kill_switch() {
    let Some(jpg_path) = jpg_fixture() else {
        println!("SKIP: dev-tests/dedup-pairs/jpg_v1.jpg not found");
        return;
    };

    let temp_dir = commit_file(&jpg_path, "photo.jpg");

    takewhale()
        .arg("show")
        .arg("HEAD")
        .env("TAKEWHALE_MEDIA_META", "0")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("media:").not());
}

#[test]
fn test_show_truncated_jpg_does_not_panic() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Malformed/truncated JPEG bytes: a plausible-looking header with no
    // valid image data behind it.
    let dest = temp_dir.path().join("broken.jpg");
    fs::write(
        &dest,
        [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'],
    )
    .unwrap();

    takewhale()
        .arg("add")
        .arg("broken.jpg")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("add broken jpg")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("show")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("media:").not());
}
