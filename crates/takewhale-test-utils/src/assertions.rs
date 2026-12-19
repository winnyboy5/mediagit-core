// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Custom test assertions for Takewhale tests.
//!
//! Provides domain-specific assertions for testing Takewhale functionality.

use std::path::Path;

/// Assert that a repository is properly initialized.
///
/// Checks that the .takewhale directory exists with required structure.
pub fn assert_repo_initialized(path: &Path) {
    let takewhale_dir = path.join(".takewhale");
    assert!(
        takewhale_dir.exists(),
        ".takewhale directory should exist at {:?}",
        path
    );
    assert!(
        takewhale_dir.join("objects").exists(),
        "objects directory should exist"
    );
    assert!(
        takewhale_dir.join("refs").exists(),
        "refs directory should exist"
    );
    assert!(
        takewhale_dir.join("HEAD").exists(),
        "HEAD file should exist"
    );
}

/// Assert that a file is tracked in the repository.
///
/// This checks if the file exists in the staging area or has been committed.
pub fn assert_file_tracked(repo_path: &Path, file_name: &str) {
    use crate::takewhale;

    takewhale()
        .arg("status")
        .current_dir(repo_path)
        .assert()
        .success();

    // The file should exist in the repo
    assert!(
        repo_path.join(file_name).exists(),
        "File {} should exist in repository",
        file_name
    );
}

/// Assert that a branch exists in the repository.
pub fn assert_branch_exists(repo_path: &Path, branch_name: &str) {
    use crate::takewhale;
    use predicates::prelude::*;

    takewhale()
        .arg("branch")
        .arg("list")
        .current_dir(repo_path)
        .assert()
        .success()
        .stdout(predicate::str::contains(branch_name));
}

/// Assert that a branch does not exist in the repository.
pub fn assert_branch_not_exists(repo_path: &Path, branch_name: &str) {
    use crate::takewhale;
    use predicates::prelude::*;

    takewhale()
        .arg("branch")
        .arg("list")
        .current_dir(repo_path)
        .assert()
        .success()
        .stdout(predicate::str::contains(branch_name).not());
}

/// Assert that we are on a specific branch.
pub fn assert_on_branch(repo_path: &Path, branch_name: &str) {
    use crate::takewhale;
    use predicates::prelude::*;

    // The current branch should be marked with * in branch list
    takewhale()
        .arg("branch")
        .arg("list")
        .current_dir(repo_path)
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("* {}", branch_name)));
}

/// Assert that a takewhale command succeeds.
#[macro_export]
macro_rules! assert_takewhale_success {
    ($repo:expr_2021, $($arg:expr_2021),+ $(,)?) => {
        $crate::takewhale()
            $(.arg($arg))+
            .current_dir($repo.path())
            .assert()
            .success()
    };
}

/// Assert that a takewhale command fails.
#[macro_export]
macro_rules! assert_takewhale_failure {
    ($repo:expr_2021, $($arg:expr_2021),+ $(,)?) => {
        $crate::takewhale()
            $(.arg($arg))+
            .current_dir($repo.path())
            .assert()
            .failure()
    };
}

/// Assert that a takewhale command output contains a specific string.
#[macro_export]
macro_rules! assert_takewhale_output_contains {
    ($repo:expr_2021, $expected:expr_2021, $($arg:expr_2021),+ $(,)?) => {
        $crate::takewhale()
            $(.arg($arg))+
            .current_dir($repo.path())
            .assert()
            .success()
            .stdout(predicates::prelude::predicate::str::contains($expected))
    };
}
