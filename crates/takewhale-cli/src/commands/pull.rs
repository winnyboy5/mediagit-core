// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::super::repo::{collect_local_have, create_storage_backend, find_repo_root};
use super::rebase::RebaseCmd;
use crate::output;
use crate::progress::{OperationStats, ProgressTracker};
use anyhow::{Context, Result};
use clap::Parser;
use console::style;
use serde::Serialize;
use std::sync::Arc;
use std::time::Instant;
use takewhale_versioning::{CheckoutManager, Commit, MergeStrategy, RefDatabase};

/// `pull --machine` data. `result` is one of `up_to_date`, `fast_forward`,
/// `merged`, `rebased`, `fetched_branch` (a non-current branch was pulled) or
/// `dry_run`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct PullReport {
    pub remote: String,
    /// Full ref pulled, e.g. `refs/heads/main`.
    pub branch: String,
    pub result: String,
    pub old_head: Option<String>,
    pub new_head: Option<String>,
    pub tracking_refs_updated: usize,
    #[cfg_attr(test, ts(type = "number"))]
    pub bytes_downloaded: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub objects_received: u64,
}

/// Fetch and integrate remote changes
///
/// Fetches changes from a remote repository and integrates them into the
/// current branch. By default, this performs a fetch followed by a merge.
#[derive(Parser, Debug)]
#[command(after_help = "EXAMPLES:
    # Pull changes from origin into current branch
    takewhale pull

    # Pull specific branch from origin
    takewhale pull origin main

    # Pull and rebase instead of merge
    takewhale pull --rebase

    # Preview what would be pulled
    takewhale pull --dry-run

SEE ALSO:
    takewhale-push(1), takewhale-fetch(1), takewhale-merge(1), takewhale-rebase(1)")]
pub struct PullCmd {
    /// Remote name (defaults to origin)
    #[arg(value_name = "REMOTE")]
    pub remote: Option<String>,

    /// Branch to pull (defaults to tracking branch)
    #[arg(value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Rebase instead of merge
    #[arg(short = 'r', long)]
    pub rebase: bool,

    /// Merge strategy (hidden - Takewhale uses binary-aware merge for media files)
    #[arg(short = 's', long, value_name = "STRATEGY", hide = true)]
    pub strategy: Option<String>,

    /// Merge option (hidden - not applicable to binary media files)
    #[arg(short = 'X', long, value_name = "OPTION", hide = true)]
    pub strategy_option: Option<String>,

    /// Perform validation without pulling
    #[arg(long)]
    pub dry_run: bool,

    /// Continue after resolving conflicts
    #[arg(long = "continue", alias = "continue-pull", hide = true)]
    pub continue_pull: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,

    /// Verbose mode
    #[arg(short, long)]
    pub verbose: bool,
}

impl PullCmd {
    /// Human chatter is silent under `--machine` (stdout is the envelope only).
    fn quiet(&self) -> bool {
        self.quiet || output::machine_mode()
    }

    fn verbose(&self) -> bool {
        self.verbose && !output::machine_mode()
    }

    pub async fn execute(&self) -> Result<()> {
        reject_dead_pull_flags(
            self.continue_pull,
            self.strategy.as_deref(),
            self.strategy_option.as_deref(),
        )?;
        let start_time = Instant::now();
        let mut stats = OperationStats::for_operation("pull");
        let progress = ProgressTracker::new(self.quiet());

        let remote = self.remote.as_deref().unwrap_or("origin");

        // Validate repository
        let repo_root = find_repo_root()?;
        let storage_path = repo_root.join(".takewhale");
        let storage = create_storage_backend(&repo_root).await?;
        let refdb = RefDatabase::new(&storage_path);

        if self.dry_run && !self.quiet() {
            println!("{} Running in dry-run mode", style("ℹ").blue());
        }

        if !self.quiet() {
            println!(
                "{} Preparing to pull from {}...",
                style("📥").cyan().bold(),
                style(remote).yellow()
            );
        }

        // Validate local repository state and read HEAD once
        let head = refdb.read("HEAD").await.context("Failed to read HEAD")?;

        if self.verbose() {
            println!("  Remote: {}", remote);
            if let Some(branch) = &self.branch {
                println!("  Branch: {}", branch);
            }
            if self.rebase {
                println!("  Strategy: rebase");
            } else {
                println!("  Strategy: merge");
            }
        }

        // Load config to get remote URL
        let config = takewhale_config::Config::load(&repo_root).await?;
        let remote_url = config
            .resolve_remote_url(remote)
            .map_err(crate::output::remote_missing)?;

        if self.verbose() {
            println!("  Remote URL: {}", remote_url);
        }

        // Initialize protocol client. Honour [performance] upload_concurrency
        // from the repo config so users can tune parallel chunk fan-out
        // without setting TAKEWHALE_UPLOAD_CONCURRENCY in the env.
        let fetches_partial =
            takewhale_versioning::partial::load(&repo_root).is_some_and(|p| p.remote == remote);
        let (mut credentials, cred_source) =
            crate::repo::resolve_credentials_tiered(&repo_root, &config, remote);
        let build_client = |creds: takewhale_protocol::Credentials| {
            let mut c =
                takewhale_protocol::ProtocolClient::new(remote_url.clone()).with_credentials(creds);
            if let Some(n) = config.performance.upload_concurrency {
                c = c.with_concurrent_uploads(n);
            }
            if let Some(n) = config.performance.download_concurrency {
                c = c.with_concurrent_downloads(n);
            }
            // #154: fetches from the remote a partial clone came from leave
            // large files there; other remotes send everything.
            c.with_partial(fetches_partial)
        };
        let mut client = build_client(credentials.clone());

        // DC-7: refuse before any object moves when this repository and the
        // remote disagree about encryption. Without it a sealed object arrived
        // and failed deep in the compressor talking about MGEN envelopes, with
        // nothing naming the actual problem. The returned key is push's
        // business only -- read paths have nothing to escrow.
        let _ = crate::encryption::verify_remote_key_compatible(&repo_root, &client).await?;

        // Initialize ODB with smart compression for consistent read/write
        let odb = Arc::new(
            takewhale_versioning::ObjectDatabase::with_smart_compression(
                Arc::clone(&storage),
                1000,
            ),
        );

        // Determine remote ref to pull
        // Clone head.target early since we need it later for branch comparison
        let current_head_target = head.target.clone();
        let remote_ref = if let Some(branch) = &self.branch {
            // Normalize branch name to handle both short and full ref paths
            takewhale_versioning::normalize_ref_name(branch)
        } else {
            // Default: pull tracking branch for current HEAD (reuse head from above)
            current_head_target
                .clone()
                .ok_or_else(|| anyhow::anyhow!("HEAD is detached, please specify a branch"))?
        };

        if self.verbose() {
            println!("  Pulling ref: {}", remote_ref);
        }

        // Get current local ref state BEFORE downloading
        let local_ref = refdb.read(&remote_ref).await.ok();

        // ================================================================
        // STEP 1: Fetch ALL remote branch refs and update tracking refs
        // This ensures new branches pushed by other collaborators are visible
        // NOTE: This runs BEFORE the "already up to date" check so users
        // always see new remote branches even when current branch is synced
        // ================================================================
        // First authenticated call of this command — a cached keychain
        // credential may have expired; on a 401, invalidate it and retry
        // once with the next tier (I11).
        let all_remote_refs = match client.get_refs().await {
            Ok(r) => r,
            Err(e) if crate::repo::invalidate_on_unauthorized(&config, remote, cred_source, &e) => {
                credentials = crate::repo::resolve_credentials(&repo_root, &config, remote);
                client = build_client(credentials.clone());
                client.get_refs().await?
            }
            Err(e) => return Err(e),
        };
        crate::repo::remember_credentials(&config, remote, &credentials);
        let remote_branches: Vec<_> = all_remote_refs
            .refs
            .iter()
            .filter(|r| r.name.starts_with("refs/heads/"))
            .collect();

        // Get remote OID for current branch (for sync check below)
        let remote_oid_check = all_remote_refs
            .refs
            .iter()
            .find(|r| r.name == remote_ref)
            .map(|r| r.oid.clone());

        let mut tracking_refs_updated = 0;
        if !self.dry_run {
            // Create remotes directory for tracking refs
            let remotes_dir = storage_path.join("refs").join("remotes").join(remote);
            std::fs::create_dir_all(&remotes_dir)?;

            for branch_ref in &remote_branches {
                let branch_name = branch_ref
                    .name
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&branch_ref.name);
                let tracking_ref_name = format!("refs/remotes/{}/{}", remote, branch_name);

                // Parse remote OID and update tracking ref
                if let Ok(branch_oid) = takewhale_versioning::Oid::from_hex(&branch_ref.oid) {
                    // #93/#95: the branch being pulled gets its objects in STEP 2,
                    // and its tracking ref is written only after that download.
                    // Writing it here, before the objects exist, left a ref to a
                    // missing commit after an interrupted pull (#93). Writing it
                    // when merely the commit is local is not enough either: an
                    // interrupted pull can leave the commit and tree stored but a
                    // large file's manifest missing; the early ref then made
                    // `collect_local_have` advertise that commit, the server sent
                    // nothing, and every later pull failed checkout (#95).
                    if branch_ref.name == remote_ref {
                        continue;
                    }
                    // Create parent directories for nested branches (e.g., feature/auth)
                    let tracking_path = storage_path
                        .join("refs")
                        .join("remotes")
                        .join(remote)
                        .join(branch_name);
                    if let Some(parent) = tracking_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }

                    crate::repo::write_tracking_ref(
                        &refdb,
                        &repo_root,
                        &odb,
                        &tracking_ref_name,
                        branch_oid,
                    )
                    .await?;
                    tracking_refs_updated += 1;

                    if self.verbose() {
                        println!(
                            "  {} {} -> {}",
                            style("→").cyan(),
                            tracking_ref_name,
                            &branch_ref.oid[..8.min(branch_ref.oid.len())]
                        );
                    }
                }
            }

            if !self.quiet() && tracking_refs_updated > 0 {
                println!(
                    "{} Fetched {} remote tracking refs",
                    style("✓").green(),
                    tracking_refs_updated
                );
            }
        }

        // Check if current branch is already synchronized (avoid redundant object download)
        if let (Some(local), Some(remote_oid_hex)) = (
            local_ref.as_ref().and_then(|r| r.oid.as_ref()),
            remote_oid_check.as_ref(),
        ) {
            let local_oid_str = local.to_hex();
            if &local_oid_str == remote_oid_hex {
                // BUG-008 guard: matching OIDs are insufficient if the object
                // isn't actually in the local ODB (can happen when a branch
                // was fetched into a tracking ref but its objects were never
                // downloaded — clone ships only default-branch objects).
                let have_object = odb.exists(local).await.unwrap_or(false);
                if have_object {
                    // STEP 1 leaves the pulled branch's tracking ref to the
                    // post-download write (#95), which this early return skips.
                    // The local branch already points here, so the tracking ref
                    // can follow it.
                    if !self.dry_run
                        && let Some(branch_name) = remote_ref.strip_prefix("refs/heads/")
                    {
                        let tracking_ref = takewhale_versioning::Ref::new_direct(
                            format!("refs/remotes/{}/{}", remote, branch_name),
                            *local,
                        );
                        std::fs::create_dir_all(
                            storage_path.join("refs").join("remotes").join(remote),
                        )?;
                        refdb.write(&tracking_ref).await?;
                        tracking_refs_updated += 1;
                    }
                    if !self.quiet() {
                        println!("{} Already up to date", style("✓").green());
                        println!("  {} {}", style("→").cyan(), &remote_oid_hex[..8]);
                    }
                    if output::machine_mode() {
                        return output::emit_ok(&PullReport {
                            remote: remote.to_string(),
                            branch: remote_ref,
                            result: "up_to_date".to_string(),
                            old_head: Some(local_oid_str.clone()),
                            new_head: Some(local_oid_str),
                            tracking_refs_updated,
                            bytes_downloaded: 0,
                            objects_received: 0,
                        });
                    }
                    return Ok(());
                }
                // Fall through to pull — we know the OID but don't have the
                // object, so we need to download it.
            }
        }

        let old_head = local_ref
            .as_ref()
            .and_then(|r| r.oid.as_ref())
            .map(|o| o.to_hex());
        let mut result = "dry_run";
        let mut new_head: Option<String> = None;

        if !self.dry_run {
            // ================================================================
            // STEP 2: Pull the specific branch's objects
            // ================================================================
            // Build the "have" list from ALL local ref state for incremental
            // pull. Sending every local tip (branches, tags, remote tracking
            // refs) lets the server prune anything we already have from the
            // pack walk — not just the current branch's tip.
            let local_have = collect_local_have(&refdb, &odb).await;

            // Pull using streaming protocol (memory-efficient for large files)
            // Pass local OIDs to avoid downloading objects we already have
            // Use spinner: total bytes unknown, pull_streaming has no progress callback
            let download_pb = progress.spinner("Receiving objects...");

            // Use streaming pull - objects are written directly to ODB as they're received
            // Shared `chunks.lock` from the first chunk-exists check to the last
            // manifest write; dropped before any auto-gc.
            let chunks_lock = crate::chunks_lock::shared(&repo_root).await?;
            let chunked_oids = client.pull_streaming(&odb, &remote_ref, local_have).await?;

            if !self.quiet() {
                if chunked_oids.is_empty() {
                    println!(
                        "{} Received and unpacked objects (streaming)",
                        style("↓").cyan()
                    );
                } else {
                    println!(
                        "{} Received pack (streaming) + {} chunked objects",
                        style("↓").cyan(),
                        chunked_oids.len()
                    );
                }
            }
            download_pb.finish_with_message("Received objects");

            // Download chunked objects (large files)
            if !chunked_oids.is_empty() {
                // Total bytes seeded from manifests in Phase 1 via first on_progress call.
                let chunk_pb = progress.download_bar("Downloading large files", 0);

                let chunk_pb_ref = chunk_pb.clone();
                let (chunks_downloaded, chunk_bytes) = client
                    .download_chunked_objects(
                        &odb,
                        &chunked_oids,
                        move |bytes_done, bytes_total, msg| {
                            if chunk_pb_ref.length() != Some(bytes_total) {
                                chunk_pb_ref.set_length(bytes_total);
                                chunk_pb_ref.reset_eta();
                            }
                            // RP-3: no longer resets the ETA on large jumps.
                            // Progress is credited in pack/object-sized steps
                            // by design, so a "large jump" is the normal unit
                            // of progress, not an anomaly — discarding the
                            // estimator's history on each one left the ETA
                            // derived from a single huge delta, which is how a
                            // WAN transfer displayed 747 MiB/s. The "eta 231y"
                            // this guarded against is now handled where it
                            // belongs, by rendering an implausible ETA as
                            // `--` (see progress::format_eta).
                            chunk_pb_ref.set_position(bytes_done);
                            chunk_pb_ref.set_message(msg.to_string());
                        },
                    )
                    .await?;

                chunk_pb.finish_with_message(format!("Downloaded {} chunks", chunks_downloaded));

                stats.objects_received += chunks_downloaded as u64;
                // RP-2: without this the summary's "↓" never appeared, so a
                // pull that moved gigabytes reported no transfer at all.
                stats.bytes_downloaded += chunk_bytes;

                if !self.quiet() {
                    println!(
                        "{} Downloaded {} chunks for {} large files",
                        style("✓").green(),
                        chunks_downloaded,
                        chunked_oids.len()
                    );
                }
            }
            drop(chunks_lock);

            // Reuse remote OID fetched at the top of the function (L180)
            // instead of making a second get_refs() HTTP call.
            let remote_oid = remote_oid_check
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Remote ref '{}' not found", remote_ref))?;

            // Update local ref to match remote
            let remote_oid_parsed = takewhale_versioning::Oid::from_hex(&remote_oid)
                .map_err(|e| anyhow::anyhow!("Invalid remote OID: {}", e))?;

            // Update remote tracking ref first (refs/remotes/<remote>/<branch>)
            if remote_ref.starts_with("refs/heads/") {
                // Safe: we just checked for the prefix above
                let branch_name = remote_ref
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&remote_ref);
                let tracking_ref_name = format!("refs/remotes/{}/{}", remote, branch_name);

                // Create remotes directory if needed
                let remotes_dir = storage_path.join("refs").join("remotes").join(remote);
                std::fs::create_dir_all(&remotes_dir)?;

                let tracking_ref = takewhale_versioning::Ref::new_direct(
                    tracking_ref_name.clone(),
                    remote_oid_parsed,
                );
                refdb.write(&tracking_ref).await?;
                // The branch is downloaded now: fsck is strict about it again.
                crate::repo::prune_lazy_refs(&repo_root, &odb).await;

                if self.verbose() {
                    println!(
                        "  Updated tracking ref: {} -> {}",
                        tracking_ref_name,
                        &remote_oid[..8]
                    );
                }
            }

            // Integrate changes (merge or rebase) - ONLY if pulling the current branch
            // Check if we're pulling the current branch or a different one
            let is_pulling_current_branch = match &current_head_target {
                Some(target) => target == &remote_ref,
                None => false, // Detached HEAD - don't auto-merge
            };

            // Only write the local branch ref directly here when it's NOT the
            // current branch. For the current branch, the local ref must only
            // move as a RESULT of integration (fast-forward/rebase/merge)
            // below, never before it -- writing it here would silently
            // clobber a divergent local commit (BUG-RM-1).
            if !is_pulling_current_branch {
                let ref_update =
                    takewhale_versioning::Ref::new_direct(remote_ref.clone(), remote_oid_parsed);
                refdb.write(&ref_update).await?;
                result = "fetched_branch";
                new_head = Some(remote_oid.clone());

                if !self.quiet() {
                    println!(
                        "{} Updated {} to {}",
                        style("✓").green(),
                        remote_ref,
                        &remote_oid[..8]
                    );
                }

                // Pulled a different branch - just update refs, don't merge into current
                let branch_short = remote_ref
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&remote_ref);
                if !self.quiet() {
                    println!(
                        "{} Fetched branch '{}' (use: takewhale branch switch {})",
                        style("✓").green(),
                        branch_short,
                        branch_short
                    );
                }
            } else if self.rebase {
                // Rebase integration using the RebaseCmd
                let head = refdb.read("HEAD").await?;
                // HEAD is normally symbolic on a checked-out branch (oid: None,
                // target: Some("refs/heads/<branch>")). Resolve the real head
                // OID in that case instead of treating it as "no local commits"
                // (BUG-RM-1: that wrongly took the fast-forward path and
                // discarded divergent local commits).
                let head_oid = match head.oid {
                    Some(oid) => oid,
                    None => refdb.resolve("HEAD").await?,
                };

                let lca_finder = takewhale_versioning::LcaFinder::new(Arc::clone(&odb));
                if lca_finder
                    .is_ancestor(&head_oid, &remote_oid_parsed)
                    .await?
                {
                    // Local branch has no divergent commits -- plain fast-forward
                    fast_forward_to(
                        &refdb,
                        &odb,
                        &repo_root,
                        &head,
                        &remote_oid_parsed,
                        &remote_oid,
                        self.quiet(),
                        self.verbose(),
                    )
                    .await?;
                    result = "fast_forward";
                    new_head = Some(remote_oid.clone());
                } else {
                    // Get upstream ref name (e.g., "origin/main" or just "main")
                    let upstream_name = if remote_ref.starts_with("refs/heads/") {
                        // Use remote tracking ref as upstream
                        let branch_name = remote_ref
                            .strip_prefix("refs/heads/")
                            .unwrap_or(&remote_ref);
                        format!("{}/{}", remote, branch_name)
                    } else {
                        remote_oid.clone()
                    };

                    if self.verbose() {
                        let head_hex = head_oid.to_hex();
                        println!("  Rebasing {} onto {}", &head_hex[..8], &remote_oid[..8]);
                    }

                    // Create and execute rebase command
                    let rebase_cmd = RebaseCmd {
                        upstream: Some(upstream_name),
                        branch: None, // Rebase current branch
                        keep_empty: false,
                        abort: false,
                        continue_rebase: false,
                        skip: false,
                        quiet: self.quiet(),
                        verbose: self.verbose(),
                    };

                    rebase_cmd.apply().await?;
                    result = "rebased";
                    new_head = refdb.resolve("HEAD").await.ok().map(|o| o.to_hex());

                    if !self.quiet() {
                        println!("{} Rebased successfully", style("✓").green().bold());
                    }
                }
            } else {
                // Merge integration - only for CURRENT branch
                let head = refdb.read("HEAD").await?;
                // See rebase branch above: resolve symbolic HEAD to its real
                // OID instead of treating it as "no local commits" (BUG-RM-1).
                let head_oid = match head.oid {
                    Some(oid) => oid,
                    None => refdb.resolve("HEAD").await?,
                };

                let lca_finder = takewhale_versioning::LcaFinder::new(Arc::clone(&odb));
                if lca_finder
                    .is_ancestor(&head_oid, &remote_oid_parsed)
                    .await?
                {
                    // Local branch has no divergent commits -- plain fast-forward
                    fast_forward_to(
                        &refdb,
                        &odb,
                        &repo_root,
                        &head,
                        &remote_oid_parsed,
                        &remote_oid,
                        self.quiet(),
                        self.verbose(),
                    )
                    .await?;
                    result = "fast_forward";
                    new_head = Some(remote_oid.clone());
                } else {
                    // WT-3: refuse before the merge writes anything. The remote
                    // tip is the target: a conflict writes its added paths, so
                    // untracked files there must be checked, as `merge` does.
                    crate::worktree_guard::AtRisk::check(
                        &repo_root,
                        &odb,
                        Some(&head_oid),
                        Some(&remote_oid_parsed),
                    )
                    .await?
                    .ensure_clean("merge")?;
                    crate::worktree_guard::ensure_index_clean(
                        &repo_root,
                        &odb,
                        Some(&head_oid),
                        "merge",
                    )
                    .await?;

                    let merge_engine = takewhale_versioning::MergeEngine::new(Arc::clone(&odb));

                    if self.verbose() {
                        let head_hex = head_oid.to_hex();
                        println!("  Merging {} into {}", &remote_oid[..8], &head_hex[..8]);
                    }

                    let merge_result = merge_engine
                        .merge(&head_oid, &remote_oid_parsed, MergeStrategy::Recursive)
                        .await?;

                    let merge_message = format!(
                        "Merge branch '{}' into {}",
                        remote_ref
                            .strip_prefix("refs/heads/")
                            .unwrap_or(&remote_ref),
                        super::merge::short_branch(&head.target)
                    );

                    // Conflicts stop here exactly as `merge` does.
                    if !merge_result.conflicts.is_empty() {
                        return super::merge::stop_for_conflicts(
                            &merge_result,
                            &odb,
                            &repo_root,
                            head_oid,
                            remote_oid_parsed,
                            &merge_message,
                            self.verbose(),
                        )
                        .await;
                    }

                    // Create merge commit
                    if let Some(tree_oid) = merge_result.tree_oid {
                        let author = super::merge::merge_signature(&repo_root).await?;
                        // Create merge commit with both parents (local HEAD and remote)
                        let merge_commit = Commit::with_parents(
                            tree_oid,
                            vec![head_oid, remote_oid_parsed],
                            author.clone(),
                            author,
                            merge_message,
                        );
                        let commit_oid = merge_commit.write(&odb).await?;

                        // Update HEAD to merge commit
                        if let Some(target) = &head.target {
                            // HEAD is symbolic, update the target branch
                            let target_ref =
                                takewhale_versioning::Ref::new_direct(target.clone(), commit_oid);
                            refdb.write(&target_ref).await?;
                        } else {
                            // HEAD is detached, update HEAD directly
                            let head_ref = takewhale_versioning::Ref::new_direct(
                                "HEAD".to_string(),
                                commit_oid,
                            );
                            refdb.write(&head_ref).await?;
                        }

                        // Checkout working directory to match merge result,
                        // bounded to tracked paths so untracked work survives
                        // the rewrite (WT-1).
                        let tracked =
                            crate::worktree_guard::tracked_paths(&repo_root, &odb, Some(&head_oid))
                                .await?;
                        let checkout_mgr =
                            CheckoutManager::new(&odb, &repo_root).with_tracked_paths(tracked);
                        let files_count = checkout_mgr.checkout_commit(&commit_oid).await?;
                        if self.verbose() {
                            println!("  Checked out {} files", files_count);
                        }
                        result = "merged";
                        new_head = Some(commit_oid.to_hex());

                        if !self.quiet() {
                            let commit_hex = commit_oid.to_hex();
                            println!(
                                "{} Merged successfully to {}",
                                style("✓").green().bold(),
                                &commit_hex[..8]
                            );
                        }
                    } else {
                        anyhow::bail!("Merge failed: no tree result");
                    }
                }
            }
        } else if !self.quiet() {
            println!("{} Dry run complete (no changes made)", style("ℹ").blue());
        }

        // Print operation summary
        stats.duration_ms = start_time.elapsed().as_millis() as u64;
        if !self.quiet() && !self.dry_run {
            println!("\n{} {}", style("📊").cyan(), stats.summary());
        }

        // Save stats for later retrieval by stats command
        if !self.dry_run
            && let Err(e) = stats.save(&storage_path)
        {
            tracing::warn!("Failed to save operation stats: {}", e);
        }

        // Best-effort auto-gc: reclaims stale objects from partial fetches
        // and trim points changed by the pull. Skipped on dry-run.
        if !self.dry_run {
            let _ =
                crate::auto_gc::maybe_run(&repo_root, crate::auto_gc::TriggerMode::PostPull).await;
        }

        if output::machine_mode() {
            return output::emit_ok(&PullReport {
                remote: remote.to_string(),
                branch: remote_ref,
                result: result.to_string(),
                old_head,
                new_head,
                tracking_refs_updated,
                bytes_downloaded: stats.bytes_downloaded,
                objects_received: stats.objects_received,
            });
        }
        Ok(())
    }
}

/// Fast-forward HEAD to the given OID: update the ref (symbolic or direct),
/// checkout the working directory, and print status messages.
#[allow(clippy::too_many_arguments)]
async fn fast_forward_to(
    refdb: &RefDatabase,
    odb: &std::sync::Arc<takewhale_versioning::ObjectDatabase>,
    repo_root: &std::path::Path,
    head: &takewhale_versioning::Ref,
    oid: &takewhale_versioning::Oid,
    oid_hex: &str,
    quiet: bool,
    verbose: bool,
) -> Result<()> {
    // WT-1/WT-3: refuse *before* moving the ref. A fast-forward rewrites the
    // working tree exactly like `merge`/`switch` do, and this is the ordinary
    // outcome of a routine `pull` — so it was the most reachable path by which
    // uncommitted edits were overwritten and untracked files deleted.
    let head_oid = refdb.resolve("HEAD").await.ok();
    crate::worktree_guard::AtRisk::check_exact(repo_root, odb, head_oid.as_ref(), Some(oid))
        .await?
        .ensure_clean("pull")?;

    // Update the right ref — symbolic HEAD updates the target branch, detached
    // HEAD updates HEAD directly.
    if let Some(target) = &head.target {
        let target_ref = takewhale_versioning::Ref::new_direct(target.clone(), *oid);
        refdb.write(&target_ref).await?;
    } else {
        let head_ref = takewhale_versioning::Ref::new_direct("HEAD".to_string(), *oid);
        refdb.write(&head_ref).await?;
    }

    // Checkout working directory to match new HEAD. Bounded to tracked paths so
    // untracked work is never collateral, even though the guard above already
    // refused on collisions (WT-1).
    let tracked = crate::worktree_guard::tracked_paths(repo_root, odb, head_oid.as_ref()).await?;
    let checkout_mgr = CheckoutManager::new(odb, repo_root).with_tracked_paths(tracked);
    let files_count = checkout_mgr.checkout_commit(oid).await?;
    if verbose {
        println!("  Checked out {} files", files_count);
    }

    if !quiet {
        println!(
            "{} Fast-forwarded to {}",
            style("✓").green().bold(),
            &oid_hex[..8]
        );
    }

    Ok(())
}

/// Refuse `--continue`, `-s` and `-X` rather than accepting and ignoring them.
///
/// These three are `hide = true` and so appear in no `--help` output anyone
/// reads - `continue_pull`, `strategy` and `strategy_option` are each read
/// exactly zero times in this file. (`--abort` and `--no-commit` were the same
/// kind of stub and have been removed outright.)
///
/// `--continue` is the dangerous one: `pull --continue` after a conflicted pull performed an ordinary *new* pull
/// and reported success, so the user believes they resumed the operation they
/// were in the middle of. The failure is silent and the state is wrong.
///
/// `-s`/`-X` mirror the same defect already fixed in `merge`: a user who thinks
/// they chose which side wins finds out from the merged content.
///
/// Extracted from `execute` so it is assertable - `execute` needs a real
/// repository, and the one behaviour worth pinning is that these REFUSE rather
/// than silently do nothing.
fn reject_dead_pull_flags(
    continue_pull: bool,
    strategy: Option<&str>,
    strategy_option: Option<&str>,
) -> anyhow::Result<()> {
    if continue_pull {
        anyhow::bail!(
            "pull --continue is not implemented in Takewhale.
             It was accepted but never read, so it performed an ordinary pull
             rather than resuming the one that stopped in conflict.
             A pull that hit conflicts left a merge in progress: resolve the
             files, then run 'takewhale merge --continue'."
        );
    }
    if let Some(o) = strategy_option {
        anyhow::bail!(
            "pull -X/--strategy-option is not supported in Takewhale (got '{o}').
             It was accepted but never applied, so passing it changed nothing."
        );
    }
    if let Some(o) = strategy {
        anyhow::bail!(
            "pull -s/--strategy is not supported in Takewhale (got '{o}').
             It was accepted but never applied, so passing it changed nothing.
             Takewhale uses a binary-aware merge for media files; to choose a
             strategy explicitly, merge separately with
             'takewhale merge -s ours|theirs|recursive'."
        );
    }
    Ok(())
}

#[cfg(test)]
mod dead_flag_tests {
    use super::reject_dead_pull_flags;

    /// The whole point: absent flags must not start failing pulls. Asserted
    /// first because a guard that rejects everything would pass every test
    /// below and break every real pull.
    #[test]
    fn ordinary_pull_is_unaffected() {
        assert!(reject_dead_pull_flags(false, None, None).is_ok());
    }

    /// `--continue` silently performed a fresh pull and reported success, which
    /// on a resume-after-conflict flag means the user believes the operation
    /// they were in the middle of was completed.
    #[test]
    fn continue_is_refused_and_names_the_alternative() {
        let e = reject_dead_pull_flags(true, None, None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("not implemented"), "{e}");
        assert!(
            e.contains("merge --continue"),
            "must point at what does work: {e}"
        );
    }

    #[test]
    fn strategy_option_is_refused_and_echoes_the_value() {
        let e = reject_dead_pull_flags(false, None, Some("ours"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("--strategy-option"), "{e}");
        assert!(
            e.contains("ours"),
            "echo the value back so the user sees it was read: {e}"
        );
    }

    #[test]
    fn strategy_is_refused_and_echoes_the_value() {
        let e = reject_dead_pull_flags(false, Some("recursive"), None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("--strategy"), "{e}");
        assert!(e.contains("recursive"), "{e}");
    }
}
