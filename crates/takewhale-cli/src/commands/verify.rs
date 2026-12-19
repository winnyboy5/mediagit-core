// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Verify command - Quick integrity verification

use crate::repo::create_storage_backend;
use anyhow::{Context, Result};
use clap::Parser;
use console::style;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use takewhale_storage::StorageBackend;
use takewhale_versioning::{
    Commit, FsckChecker, FsckOptions, IssueSeverity, ObjectDatabase, Oid, RefDatabase,
    resolve_revision,
};

// In machine mode stdout carries only the envelope: silence every human
// `println!` in this module.
macro_rules! println {
    ($($t:tt)*) => {
        if !crate::output::machine_mode() {
            std::println!($($t)*)
        }
    };
}

/// `--machine` data for `verify <COMMIT>` / `--start` / `--end`.
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct VerifyRangeReport {
    /// `None` when the range starts at the root.
    pub start: Option<String>,
    pub end: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub commits: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub verified: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub errors: u64,
    /// One line per commit that failed; any entry also fails the command.
    pub problems: Vec<String>,
}

/// Verify repository integrity with quick checks
///
/// The verify command performs a fast integrity check focusing on:
/// - Object checksum verification
/// - Reference validation
/// - Missing-object detection (connectivity walk from every ref)
///
/// For dangling-object detection, use `takewhale fsck --full` instead.
#[derive(Parser, Debug)]
#[command(after_help = "EXAMPLES:
    # Quick verification
    takewhale verify

    # Verify with detailed output
    takewhale verify --detailed

    # Verify specific commit range
    takewhale verify --start abc123 --end def456

VERIFY vs FSCK:
    verify  - Fast integrity check (checksums + refs + missing objects)
            - Use for quick health checks and CI pipelines
            - Does NOT check dangling objects

    fsck    - Comprehensive integrity check (full graph analysis)
            - Use for thorough repository audits
            - Checks connectivity, finds dangling/unreachable objects
            - Supports repair mode (--repair)

SEE ALSO:
    takewhale-fsck(1)")]
pub struct VerifyCmd {
    /// Commit to verify (OID, abbreviated hash, branch name, or HEAD).
    /// When provided, verifies the specific commit and its reachable objects.
    #[arg(value_name = "COMMIT")]
    pub commit: Option<String>,

    /// Verify all checksums
    #[arg(long)]
    pub checksums: bool,

    /// Start at this commit (verify commits from this point)
    #[arg(long, value_name = "COMMIT")]
    pub start: Option<String>,

    /// End at this commit (verify commits up to and including this point)
    #[arg(long, value_name = "COMMIT")]
    pub end: Option<String>,

    /// Quick verification (minimal checks)
    #[arg(long)]
    pub quick: bool,

    /// Detailed verification report
    #[arg(long)]
    pub detailed: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,

    /// Verbose mode
    #[arg(short, long)]
    pub verbose: bool,

    /// Same as -C/--repository (kept for old scripts)
    #[arg(long, value_name = "PATH", hide = true)]
    pub path: Option<String>,
}

impl VerifyCmd {
    pub async fn execute(&self) -> Result<()> {
        // Determine repository path
        let repo_path = match self.path.as_deref() {
            Some(p) => crate::repo::find_repo_root_from(std::path::Path::new(p))?,
            None => crate::repo::find_repo_root()?,
        };
        let takewhale_dir = repo_path.join(".takewhale");

        if !self.quiet && !crate::output::machine_mode() {
            println!(
                "{} Verifying repository integrity...",
                style("✔").cyan().bold()
            );
        }

        // Create storage backend
        let storage = create_storage_backend(&repo_path)
            .await
            .context("Failed to open repository. Is this a Takewhale repository?")?;

        // Handle commit range verification (or single-commit verify via positional arg)
        if self.commit.is_some() || self.start.is_some() || self.end.is_some() {
            return self
                .verify_commit_range(&takewhale_dir, storage.clone())
                .await;
        }

        // Same checker construction as `fsck`: refdb + repo root, so the
        // connectivity walk can see every ref and report missing objects.
        let checker = FsckChecker::new_with_refdb(storage, Some(RefDatabase::new(&takewhale_dir)))
            .with_repo_root(&repo_path);

        // Dangling detection stays off (expensive). Both presets keep the
        // connectivity walk on: it is the only thing that sees a deleted object.
        let mut options = if self.quick {
            FsckOptions::quick()
        } else {
            FsckOptions::default()
        };

        options.verbose = self.verbose || self.detailed;

        // Run verification
        let report = checker
            .check(options)
            .await
            .context("Verification failed")?;

        if crate::output::machine_mode() {
            return super::fsck::emit_integrity(
                &report,
                None,
                &takewhale_versioning::QuarantineStatus::default(),
            );
        }

        // Display results
        self.display_report(&report)?;

        // Exit with error if issues found
        if report.has_errors() {
            anyhow::bail!(
                "Verification failed with {} error(s)",
                report.issues_by_severity(IssueSeverity::Error).len()
            );
        }

        if !self.quiet {
            println!("{} All verifications passed", style("✅").green().bold());
        }

        Ok(())
    }

    fn display_report(&self, report: &takewhale_versioning::FsckReport) -> Result<()> {
        if self.detailed || self.verbose {
            println!();
            println!("{} Verification Statistics:", style("📊").cyan().bold());
            println!("  • Objects verified: {}", report.objects_checked);
            println!("  • References verified: {}", report.refs_checked);

            if report.corrupted_objects > 0 {
                println!(
                    "  • Corrupted objects: {}",
                    style(report.corrupted_objects).red().bold()
                );
            }
            if report.broken_refs > 0 {
                println!(
                    "  • Broken references: {}",
                    style(report.broken_refs).red().bold()
                );
            }
            if report.missing_objects > 0 {
                println!(
                    "  • Missing objects: {}",
                    style(report.missing_objects).red().bold()
                );
            }
            println!();
        }

        // Display errors if any
        let errors = report.issues_by_severity(IssueSeverity::Error);
        if !errors.is_empty() {
            println!("{} Verification Errors:", style("❌").red().bold());
            for issue in errors {
                println!("  • {}", style(&issue.message).red());
                if self.detailed {
                    if let Some(oid) = issue.oid {
                        println!("    OID: {}", style(oid.to_string()).dim());
                    }
                    if let Some(ref_name) = &issue.ref_name {
                        println!("    Ref: {}", style(ref_name).dim());
                    }
                }
            }
            println!();
        }

        // Display warnings if detailed
        if self.detailed {
            let warnings = report.issues_by_severity(IssueSeverity::Warning);
            if !warnings.is_empty() {
                println!("{} Warnings:", style("⚠").yellow().bold());
                for issue in warnings {
                    println!("  • {}", style(&issue.message).yellow());
                }
                println!();
            }
        }

        Ok(())
    }

    /// Verify a specific range of commits
    async fn verify_commit_range(
        &self,
        takewhale_dir: &Path,
        storage: Arc<dyn StorageBackend>,
    ) -> Result<()> {
        let refdb = RefDatabase::new(takewhale_dir);
        let odb = Arc::new(ObjectDatabase::with_smart_compression(
            storage.clone(),
            1000,
        ));

        // Resolve start commit (defaults to root)
        let start_oid = if let Some(ref start) = self.start {
            self.resolve_commit(&refdb, &odb, start).await?
        } else {
            None
        };

        // Resolve end commit: --end flag > positional COMMIT arg > HEAD
        let end_oid = if let Some(ref end) = self.end {
            self.resolve_commit(&refdb, &odb, end).await?
        } else if let Some(ref commit) = self.commit {
            self.resolve_commit(&refdb, &odb, commit).await?
        } else {
            // Default to HEAD
            let head = refdb.read("HEAD").await?;
            if let Some(target) = &head.target {
                let target_ref = refdb.read(target).await?;
                target_ref.oid
            } else {
                head.oid
            }
        };

        let end_oid = end_oid.ok_or_else(|| anyhow::anyhow!("Cannot determine end commit"))?;

        if !self.quiet {
            let start_str = start_oid
                .map(|o| o.to_string()[..7].to_string())
                .unwrap_or_else(|| "(root)".to_string());
            println!(
                "  Range: {} → {}",
                style(&start_str).cyan(),
                style(&end_oid.to_string()[..7]).cyan()
            );
        }

        // Collect commits in range
        let commits_in_range = self
            .collect_commits_in_range(&odb, start_oid, end_oid)
            .await?;

        if !self.quiet {
            println!("  Commits to verify: {}", commits_in_range.len());
        }

        // Verify each commit
        let mut errors = 0;
        let mut verified = 0;
        let mut problems: Vec<String> = Vec::new();

        for commit_oid in &commits_in_range {
            // Verify commit object exists and is valid
            match odb.read(commit_oid).await {
                Ok(data) => {
                    // Try to parse as commit
                    match Commit::deserialize(&data) {
                        Ok(commit) => {
                            verified += 1;

                            if self.verbose {
                                let msg = commit.message.lines().next().unwrap_or("");
                                println!(
                                    "  {} {} {}",
                                    style("✓").green(),
                                    &commit_oid.to_string()[..7],
                                    style(msg).dim()
                                );
                            }

                            // Verify tree exists
                            if odb.read(&commit.tree).await.is_err() {
                                errors += 1;
                                problems
                                    .push(format!("{commit_oid}: missing tree {}", commit.tree));
                                if !self.quiet {
                                    println!(
                                        "  {} {} missing tree {}",
                                        style("✗").red(),
                                        &commit_oid.to_string()[..7],
                                        &commit.tree.to_string()[..7]
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            errors += 1;
                            problems.push(format!("{commit_oid}: invalid commit: {e}"));
                            if !self.quiet {
                                println!(
                                    "  {} {} invalid commit: {}",
                                    style("✗").red(),
                                    &commit_oid.to_string()[..7],
                                    e
                                );
                            }
                        }
                    }
                }
                Err(e) => {
                    errors += 1;
                    problems.push(format!("{commit_oid}: missing or corrupt: {e}"));
                    if !self.quiet {
                        println!(
                            "  {} {} missing or corrupt: {}",
                            style("✗").red(),
                            &commit_oid.to_string()[..7],
                            e
                        );
                    }
                }
            }
        }

        // Tree contents: the loop above stops at `commit.tree`. Same
        // existence walk fsck uses, restricted to the selected commits.
        // Repo root so a partial clone's not-yet-downloaded files (#154) are
        // told apart from missing ones.
        let checker = FsckChecker::new_with_refdb(storage, Some(RefDatabase::new(takewhale_dir)))
            .with_repo_root(takewhale_dir.parent().unwrap_or(takewhale_dir));
        let contents = checker
            .check_commits(&commits_in_range)
            .await
            .context("Verification failed")?;
        for issue in contents.issues_by_severity(IssueSeverity::Error) {
            errors += 1;
            problems.push(issue.message.clone());
            if !self.quiet {
                println!("  {} {}", style("✗").red(), issue.message);
            }
        }

        if crate::output::machine_mode() {
            // Failures are data here, not just an exit code.
            crate::output::emit_ok(&VerifyRangeReport {
                start: start_oid.map(|o| o.to_hex()),
                end: end_oid.to_hex(),
                commits: commits_in_range.len() as u64,
                verified,
                errors,
                problems,
            })?;
            if errors > 0 {
                std::process::exit(1);
            }
            return Ok(());
        }

        // Summary
        if !self.quiet {
            println!();
            if errors == 0 {
                println!(
                    "{} Verified {} commits in range - all OK",
                    style("✅").green().bold(),
                    verified
                );
            } else {
                println!(
                    "{} Verified {} commits, {} errors found",
                    style("❌").red().bold(),
                    verified,
                    errors
                );
            }
        }

        if errors > 0 {
            anyhow::bail!("Verification failed with {} error(s)", errors);
        }

        Ok(())
    }

    /// Resolve a commit reference to an OID.
    ///
    /// Delegates to `resolve_revision` which handles: full OIDs, abbreviated OIDs,
    /// symbolic refs (HEAD), branch names, and parent notation (HEAD~N, branch~N).
    async fn resolve_commit(
        &self,
        refdb: &RefDatabase,
        odb: &ObjectDatabase,
        spec: &str,
    ) -> Result<Option<Oid>> {
        resolve_revision(spec, refdb, odb)
            .await
            .map(Some)
            .with_context(|| format!("Cannot resolve commit: {}", spec))
    }

    /// Collect commits between start and end (walking back from end to start)
    async fn collect_commits_in_range(
        &self,
        odb: &Arc<ObjectDatabase>,
        start_oid: Option<Oid>,
        end_oid: Oid,
    ) -> Result<Vec<Oid>> {
        let mut commits = Vec::new();
        let mut visited = HashSet::new();
        let mut queue = vec![end_oid];

        while let Some(current) = queue.pop() {
            // Stop if we've reached the start commit
            if let Some(start) = start_oid
                && current == start
            {
                continue;
            }

            if visited.contains(&current) {
                continue;
            }
            visited.insert(current);
            commits.push(current);

            // Read commit to get parents
            if let Ok(data) = odb.read(&current).await
                && let Ok(commit) = Commit::deserialize(&data)
            {
                for parent in commit.parents {
                    if !visited.contains(&parent) {
                        queue.push(parent);
                    }
                }
            }
        }

        // Reverse to get chronological order
        commits.reverse();
        Ok(commits)
    }
}
