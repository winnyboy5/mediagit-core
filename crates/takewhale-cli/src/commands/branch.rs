// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::super::repo::{create_storage_backend, find_repo_root};
use crate::progress::{OperationStats, ProgressTracker};
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde::Serialize;
use std::time::Instant;
use takewhale_versioning::{LcaFinder, ObjectDatabase, Oid, Ref, RefDatabase, Reflog, ReflogEntry};

/// `--machine` data for `branch list`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct BranchListReport {
    /// Short name of the branch HEAD points at; `None` when detached.
    pub current: Option<String>,
    pub branches: Vec<BranchEntryReport>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct BranchEntryReport {
    /// `main`, or `origin/main` for a remote-tracking branch.
    pub name: String,
    pub oid: Option<String>,
    /// Remote-tracking branch (`--remote` / `--all`).
    pub remote: bool,
    /// e.g. `origin/main`; `None` when no upstream is configured.
    pub upstream: Option<String>,
    /// `None` when there is no upstream or it was never fetched.
    #[cfg_attr(test, ts(type = "number | null"))]
    pub ahead: Option<u64>,
    #[cfg_attr(test, ts(type = "number | null"))]
    pub behind: Option<u64>,
    pub protected: bool,
}

/// `--machine` data for `branch create|switch|rename`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct BranchActionReport {
    /// `create`, `switch` or `rename`.
    pub action: String,
    pub name: String,
    pub oid: Option<String>,
    /// `rename`: the previous name.
    pub previous_name: Option<String>,
    /// `switch`: working-tree files updated.
    #[cfg_attr(test, ts(type = "number | null"))]
    pub files_updated: Option<u64>,
}

/// `--machine` data for `branch delete`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct BranchDeleteReport {
    pub deleted: Vec<String>,
}

/// `--machine` data for `branch protect`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct BranchProtectReport {
    pub name: String,
    /// Protection in force after the command.
    pub protected: bool,
    /// `false` when `--unprotect` found nothing to remove.
    pub changed: bool,
}

fn short_ref(name: &str) -> String {
    name.replace('\\', "/")
        .trim_start_matches("refs/heads/")
        .trim_start_matches("refs/remotes/")
        .to_string()
}

/// Manage branches
///
/// Create, list, rename, and delete branches. Branches are lightweight references
/// to commits that allow parallel development workflows.
#[derive(Parser, Debug)]
// BUG-006: bare `branch` and `branch <name>` are translated in main.rs
// preprocess_args — list default with no positional, `create` default when
// a name is supplied (git-style sugar).
#[command(after_help = "USAGE NOTE:
    `branch` requires a subcommand. `takewhale branch <name>` is not valid —
    use `takewhale branch create <name>` to make a branch.

EXAMPLES:
    # List all local branches
    takewhale branch list

    # List all branches with verbose output
    takewhale branch list -v

    # Create a new branch
    takewhale branch create feature-branch

    # Create branch from specific commit
    takewhale branch create hotfix abc123

    # Switch to a branch
    takewhale branch switch main

    # Create and switch to new branch
    takewhale branch switch -c feature-branch

    # Rename current branch
    takewhale branch rename new-name

    # Rename specific branch
    takewhale branch rename old-name new-name

    # Delete a branch
    takewhale branch delete feature-branch

    # Show branch information
    takewhale branch show

SEE ALSO:
    takewhale-checkout(1), takewhale-merge(1), takewhale-tag(1)")]
pub struct BranchCmd {
    #[command(subcommand)]
    pub subcommand: BranchSubcommand,
}

#[derive(Subcommand, Debug)]
pub enum BranchSubcommand {
    /// List branches
    #[command(alias = "ls")]
    List(ListOpts),

    /// Create a new branch
    Create(CreateOpts),

    /// Switch to a branch
    #[command(alias = "checkout", alias = "co")]
    Switch(SwitchOpts),

    /// Delete a branch
    #[command(alias = "rm")]
    Delete(DeleteOpts),

    /// Protect a branch
    Protect(ProtectOpts),

    /// Rename a branch
    #[command(alias = "move", alias = "mv")]
    Rename(RenameOpts),

    /// Show branch information
    Show(ShowOpts),
    // `branch merge` was never implemented - it only ever returned an error telling the
    // user to run `takewhale merge`, which already does the job. Removed rather than
    // shipped as a subcommand that cannot succeed. Future work if branch-scoped merge
    // semantics ever diverge from `takewhale merge`.
}

/// List branches
#[derive(Parser, Debug)]
pub struct ListOpts {
    /// List remote branches
    #[arg(short, long)]
    pub remote: bool,

    /// List all branches (local and remote)
    #[arg(short = 'a', long)]
    pub all: bool,

    /// Show verbose output
    #[arg(short, long)]
    pub verbose: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,
}

/// Create a new branch
#[derive(Parser, Debug)]
pub struct CreateOpts {
    /// Branch name
    #[arg(value_name = "NAME")]
    pub name: String,

    /// Start point (defaults to HEAD)
    #[arg(value_name = "START_POINT")]
    pub start_point: Option<String>,

    /// Set upstream branch
    #[arg(short = 'u', long, value_name = "UPSTREAM")]
    pub set_upstream: Option<String>,

    /// Track a remote branch
    #[arg(long)]
    pub track: bool,

    /// Don't track
    #[arg(long)]
    pub no_track: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,
}

/// Switch to a branch
#[derive(Parser, Debug)]
pub struct SwitchOpts {
    /// Branch name
    #[arg(value_name = "BRANCH")]
    pub branch: String,

    /// Create and switch to new branch
    #[arg(short, long)]
    pub create: bool,

    /// When used with --create, set up upstream tracking. If `branch` looks
    /// like `<remote>/<name>` (e.g. `origin/feat-a`), the new local branch
    /// is named `<name>`, started from the `<remote>/<name>` tracking ref
    /// instead of HEAD, and set to track it.
    #[arg(long)]
    pub track: bool,

    /// Force switch even if local changes
    #[arg(short = 'f', long)]
    pub force: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,

    /// Run as a step of another command (`rebase <upstream> <branch>`): the
    /// caller owns the `--machine` envelope, so this one must not print its own.
    #[arg(skip)]
    pub embedded: bool,
}

/// Delete a branch
#[derive(Parser, Debug)]
pub struct DeleteOpts {
    /// Branch names to delete
    #[arg(value_name = "BRANCHES", required = true)]
    pub branches: Vec<String>,

    /// Force delete (ignore merge status; does not override branch protection)
    #[arg(short = 'D', long)]
    pub force: bool,

    /// Delete only if merged
    #[arg(short = 'd', long)]
    pub delete_merged: bool,

    /// Delete remote tracking branches (e.g. origin/feature)
    #[arg(short = 'r', long)]
    pub remote: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,
}

/// Protect a branch
#[derive(Parser, Debug)]
pub struct ProtectOpts {
    /// Branch name
    #[arg(value_name = "BRANCH")]
    pub branch: String,

    /// Unprotect the branch
    #[arg(long)]
    pub unprotect: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,
}

/// Rename a branch
///
/// With one argument, renames the current branch: `branch rename <new-name>`
/// With two arguments, renames a specific branch:  `branch rename <old-name> <new-name>`
#[derive(Parser, Debug)]
pub struct RenameOpts {
    /// New name (1 arg) or old branch name (2 args)
    #[arg(value_name = "OLD_OR_NEW")]
    pub first_arg: String,

    /// New branch name when renaming a specific branch
    #[arg(value_name = "NEW_NAME")]
    pub second_arg: Option<String>,

    /// Force rename
    #[arg(short = 'f', long)]
    pub force: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,
}

/// Show branch information
#[derive(Parser, Debug)]
pub struct ShowOpts {
    /// Branch name (current branch if not specified)
    #[arg(value_name = "BRANCH")]
    pub branch: Option<String>,

    /// Show verbose information
    #[arg(short, long)]
    pub verbose: bool,
}

impl BranchCmd {
    pub async fn execute(&self) -> Result<()> {
        match &self.subcommand {
            BranchSubcommand::List(opts) => self.list(opts).await,
            BranchSubcommand::Create(opts) => self.create(opts).await,
            BranchSubcommand::Switch(opts) => self.switch(opts).await,
            BranchSubcommand::Delete(opts) => self.delete(opts).await,
            BranchSubcommand::Protect(opts) => self.protect(opts).await,
            BranchSubcommand::Rename(opts) => self.rename(opts).await,
            BranchSubcommand::Show(opts) => self.show(opts).await,
        }
    }

    async fn list(&self, opts: &ListOpts) -> Result<()> {
        use crate::output;
        use console::style;

        let repo_root = find_repo_root()?;
        let storage_path = repo_root.join(".takewhale");
        let _storage = create_storage_backend(&repo_root).await?;
        let refdb = RefDatabase::new(&storage_path);

        // Get current branch for highlighting
        let head = refdb.read("HEAD").await.ok();
        let current_branch = head.and_then(|h| h.target);

        if output::machine_mode() {
            let storage = create_storage_backend(&repo_root).await?;
            let odb = ObjectDatabase::with_smart_compression(storage, 1000);
            let config = takewhale_config::Config::load(&repo_root).await?;
            let mut branches = Vec::new();
            if !opts.remote {
                for r in refdb.list("heads").await? {
                    let name = short_ref(&r);
                    let oid = refdb.read(&r).await.ok().and_then(|x| x.oid);
                    let up =
                        super::status::resolve_upstream(&config, &refdb, &odb, &name, oid).await;
                    branches.push(BranchEntryReport {
                        protected: config.get_branch_protection(&name).is_some(),
                        oid: oid.map(|o| o.to_hex()),
                        remote: false,
                        upstream: up.as_ref().map(|u| u.name.clone()),
                        ahead: up.as_ref().and_then(|u| u.ahead),
                        behind: up.as_ref().and_then(|u| u.behind),
                        name,
                    });
                }
            }
            if opts.remote || opts.all {
                for r in refdb.list("remotes").await? {
                    let oid = refdb.read(&r).await.ok().and_then(|x| x.oid);
                    branches.push(BranchEntryReport {
                        name: short_ref(&r),
                        oid: oid.map(|o| o.to_hex()),
                        remote: true,
                        upstream: None,
                        ahead: None,
                        behind: None,
                        protected: false,
                    });
                }
            }
            return output::emit_ok(&BranchListReport {
                current: current_branch.as_deref().map(short_ref),
                branches,
            });
        }

        let mut any_branches_found = false;

        // List local branches (unless --remote only)
        if !opts.remote {
            let local_branches = refdb.list("heads").await?;

            if !local_branches.is_empty() {
                any_branches_found = true;

                for branch_name in local_branches {
                    // Normalize path separators for cross-platform compatibility (Windows uses \)
                    let normalized_branch = branch_name.replace('\\', "/");
                    let normalized_current =
                        current_branch.as_ref().map(|cb| cb.replace('\\', "/"));

                    let is_current = normalized_current
                        .as_ref()
                        .map(|cb| cb == &normalized_branch)
                        .unwrap_or(false);

                    let prefix = if is_current { "* " } else { "  " };
                    let display_name = normalized_branch
                        .strip_prefix("refs/heads/")
                        .unwrap_or(&normalized_branch);

                    if opts.verbose {
                        let branch_ref = refdb.read(&branch_name).await.ok();
                        let oid_display = branch_ref
                            .and_then(|r| r.oid)
                            .map(|o| o.to_string()[..8].to_string())
                            .unwrap_or_else(|| "unknown".to_string());
                        if is_current {
                            println!(
                                "{}{} -> {}",
                                style(prefix).green(),
                                style(display_name).green().bold(),
                                oid_display
                            );
                        } else {
                            println!("{}{} -> {}", prefix, display_name, oid_display);
                        }
                    } else if is_current {
                        println!(
                            "{}{}",
                            style(prefix).green(),
                            style(display_name).green().bold()
                        );
                    } else {
                        println!("{}{}", prefix, display_name);
                    }
                }
            }
        }

        // List remote branches (if --remote or --all)
        if opts.remote || opts.all {
            let remote_branches = refdb.list("remotes").await?;

            if !remote_branches.is_empty() {
                any_branches_found = true;

                // Add separator if we printed local branches
                if opts.all && !opts.remote {
                    println!(); // Empty line between local and remote
                }

                for branch_name in remote_branches {
                    // Normalize path separators for cross-platform compatibility
                    let normalized_branch = branch_name.replace('\\', "/");
                    let display_name = normalized_branch
                        .strip_prefix("refs/remotes/")
                        .unwrap_or(&normalized_branch);

                    if opts.verbose {
                        let branch_ref = refdb.read(&branch_name).await.ok();
                        let oid_display = branch_ref
                            .and_then(|r| r.oid)
                            .map(|o| o.to_string()[..8].to_string())
                            .unwrap_or_else(|| "unknown".to_string());
                        println!("  {} -> {}", style(display_name).red(), oid_display);
                    } else {
                        println!("  {}", style(display_name).red());
                    }
                }
            }
        }

        if !any_branches_found && !opts.quiet {
            if opts.remote {
                output::info("No remote branches found");
            } else {
                output::info("No branches found");
            }
        }

        Ok(())
    }

    async fn create(&self, opts: &CreateOpts) -> Result<()> {
        use crate::output;

        let repo_root = find_repo_root()?;
        let storage_path = repo_root.join(".takewhale");
        let storage = create_storage_backend(&repo_root).await?;
        let refdb = RefDatabase::new(&storage_path);
        let odb =
            takewhale_versioning::ObjectDatabase::with_smart_compression(storage.clone(), 1000);

        // Validate branch name
        if opts.name.contains("..") || opts.name.starts_with('/') || opts.name.ends_with('/') {
            anyhow::bail!("Invalid branch name: {}", opts.name);
        }
        super::utils::reject_device_name(&opts.name)?;

        let branch_ref_name = format!("refs/heads/{}", opts.name);

        // Check if branch already exists
        if refdb.read(&branch_ref_name).await.is_ok() {
            anyhow::bail!("Branch '{}' already exists", opts.name);
        }

        // Get start point (defaults to HEAD) - resolve symbolic refs.
        //
        // BUG-010: accept Git-compatible shorthand for remote-tracking refs.
        // Try the input verbatim first (so explicit `refs/...` / `HEAD` / OIDs
        // keep working), then fall back to `refs/remotes/<input>` when the
        // user wrote something like `origin/feat-a`.
        let start_oid = if let Some(start_point) = &opts.start_point {
            // Route through the shared resolver so OIDs (full/abbrev), tags, and
            // HEAD~N all work as start points (BUG-VFX-2), then keep the
            // remote-shorthand fallback for `origin/feat` style inputs.
            match takewhale_versioning::resolve_revision(start_point, &refdb, &odb).await {
                Ok(oid) => oid,
                Err(primary_err) => {
                    let looks_like_remote_shorthand = start_point.contains('/')
                        && !start_point.starts_with("refs/")
                        && !start_point.starts_with("HEAD")
                        && start_point.len() != 64;
                    if looks_like_remote_shorthand {
                        let fallback = format!("refs/remotes/{}", start_point);
                        refdb
                            .resolve(&fallback)
                            .await
                            .with_context(|| format!("Invalid start point: {}", start_point))?
                    } else {
                        return Err(primary_err)
                            .context(format!("Invalid start point: {}", start_point));
                    }
                }
            }
        } else {
            // Use HEAD as start point (resolve symbolic ref)
            refdb
                .resolve("HEAD")
                .await
                .context("HEAD has no commit yet")?
        };

        // A start point that is a "not downloaded" tracking ref: download it,
        // so the new branch never points at a commit that is not here.
        let start_oid = if odb.exists(&start_oid).await.unwrap_or(false) {
            start_oid
        } else {
            let tracked = match opts
                .start_point
                .as_deref()
                .map(|s| s.strip_prefix("refs/remotes/").unwrap_or(s))
                .and_then(|s| s.split_once('/'))
            {
                Some((remote, branch))
                    if refdb
                        .resolve(&format!("refs/remotes/{remote}/{branch}"))
                        .await
                        .ok()
                        == Some(start_oid) =>
                {
                    Some((remote, branch))
                }
                _ => None,
            };
            let Some((remote, branch)) = tracked else {
                anyhow::bail!("Commit {} is not on this computer.", start_oid);
            };
            // No working-tree change here, so no dirty check (force).
            Self::download_branch(
                &repo_root,
                &refdb,
                storage.clone(),
                remote,
                branch,
                true,
                opts.quiet,
                None,
            )
            .await?
            .context("This branch is no longer on the server.")?
        };

        // Create the branch reference
        let branch_ref = Ref::new_direct(branch_ref_name.clone(), start_oid);
        refdb.write(&branch_ref).await?;

        if !opts.quiet {
            output::success(&format!("Created branch '{}' at {}", opts.name, start_oid));
        }

        // Upstream tracking (M2 plumbing, consumed by `status` in M4).
        // Source is `--set-upstream <remote>/<branch>` if given, else the
        // start point when `--track` was requested (matching git's
        // "track what you branched from" convention).
        if !opts.no_track {
            let track_source = opts
                .set_upstream
                .as_deref()
                .or_else(|| opts.track.then_some(opts.start_point.as_deref()).flatten());
            if let Some(source) = track_source {
                match source.split_once('/') {
                    Some((remote, remote_branch)) => {
                        let mut config = takewhale_config::Config::load(&repo_root).await?;
                        config.set_branch_upstream(
                            &opts.name,
                            remote,
                            format!("refs/heads/{}", remote_branch),
                        );
                        config.save(&repo_root)?;
                        if !opts.quiet {
                            output::info(&format!(
                                "Branch '{}' set up to track '{}/{}'",
                                opts.name, remote, remote_branch
                            ));
                        }
                    }
                    None if opts.set_upstream.is_some() => {
                        anyhow::bail!(
                            "--set-upstream expects <remote>/<branch> (got '{}')",
                            source
                        );
                    }
                    None => {
                        // --track given but the start point doesn't look like
                        // <remote>/<branch> (e.g. a bare OID or local ref) —
                        // nothing to track against; not an error.
                        if !opts.quiet {
                            output::warning(&format!(
                                "--track: start point '{}' doesn't look like <remote>/<branch>; no upstream recorded",
                                source
                            ));
                        }
                    }
                }
            }
        }

        if output::machine_mode() {
            return output::emit_ok(&BranchActionReport {
                action: "create".into(),
                name: opts.name.clone(),
                oid: Some(start_oid.to_hex()),
                previous_name: None,
                files_updated: None,
            });
        }

        Ok(())
    }

    /// `switch <name>` when there is no local branch `<name>` but a remote
    /// has it: download its commit if needed. Returns `None` when the local
    /// branch exists or no remote has the branch (the caller then reports
    /// "not found").
    ///
    /// Writes no ref and no config: the caller runs its own safety checks
    /// and then calls [`RemoteBranch::create`]. Only downloaded objects
    /// remain if the switch is refused later. For a branch with a tracking
    /// ref, the dirty-tree check runs before anything is downloaded.
    async fn fetch_remote_branch(
        repo_root: &std::path::Path,
        refdb: &RefDatabase,
        storage: std::sync::Arc<dyn takewhale_storage::StorageBackend>,
        name: &str,
        force: bool,
        quiet: bool,
        current: Option<&Oid>,
    ) -> Result<Option<RemoteBranch>> {
        if refdb.exists(&format!("refs/heads/{name}")).await? {
            return Ok(None);
        }
        let mut remotes: Vec<String> = refdb
            .list("remotes")
            .await?
            .iter()
            .filter_map(|r| {
                let rest = r.strip_prefix("refs/remotes/")?;
                let (remote, branch) = rest.split_once('/')?;
                (branch == name).then(|| remote.to_string())
            })
            .collect();
        remotes.sort();
        let remote = match remotes.as_slice() {
            // No tracking ref: the branch may have been made on the server
            // after the clone or the last fetch. Ask the current branch's
            // remote, else origin.
            [] => match Self::remote_to_ask(repo_root, refdb).await? {
                Some(r) => r,
                None => return Ok(None),
            },
            [only] => only.clone(),
            many if many.iter().any(|r| r == "origin") => "origin".to_string(),
            many => anyhow::bail!(
                "More than one remote has a branch called '{}' ({}). Create it yourself with 'branch create --track'.",
                name,
                many.join(", ")
            ),
        };
        let Some(tip) = Self::download_branch(
            repo_root, refdb, storage, &remote, name, force, quiet, current,
        )
        .await?
        else {
            return Ok(None);
        };
        Ok(Some(RemoteBranch { remote, tip }))
    }

    /// Make sure `<remote>/<name>` is on this computer: download it when its
    /// tracking ref is missing or points at a commit that was never
    /// downloaded. Returns the tip. `None` only when there was no tracking
    /// ref and the server does not have the branch either.
    ///
    /// A dirty tree is refused before the network unless `force` (callers
    /// that do not touch the working tree pass `true`) or there is no
    /// tracking ref yet (the name may be a typo). Unreachable server with no
    /// tracking ref: `branch_not_found`.
    #[allow(clippy::too_many_arguments)]
    async fn download_branch(
        repo_root: &std::path::Path,
        refdb: &RefDatabase,
        storage: std::sync::Arc<dyn takewhale_storage::StorageBackend>,
        remote: &str,
        name: &str,
        force: bool,
        quiet: bool,
        current: Option<&Oid>,
    ) -> Result<Option<Oid>> {
        let tracking = format!("refs/remotes/{remote}/{name}");
        let odb = takewhale_versioning::ObjectDatabase::with_smart_compression(storage, 1000);
        const OFFLINE: &str =
            "This branch is not downloaded yet. Connect to the server and try again.";
        let known = refdb.resolve(&tracking).await.ok();
        let have = match &known {
            Some(t) => odb.exists(t).await.unwrap_or(false),
            None => false,
        };

        if !have {
            // Refuse a dirty tree before a download, but only for a branch
            // known to exist: a mistyped name must say "not found". With no
            // tracking ref the fetch below only asks; the caller's own check
            // still runs before the working tree is touched.
            if !force && known.is_some() {
                crate::worktree_guard::AtRisk::check(repo_root, &odb, current, None)
                    .await?
                    .ensure_clean("branch switch")?;
            }
            let fetch = super::fetch::FetchCmd {
                remote: Some(remote.to_string()),
                branch: Some(name.to_string()),
                all: false,
                prune: false,
                // Same progress as `fetch`: the download can be large.
                quiet,
                verbose: false,
                embedded: true,
            };
            if let Err(e) = fetch.execute().await {
                let chain = crate::output::scrub(&format!("{e:#}"));
                tracing::debug!("download of branch {name} failed: {chain}");
                if is_connection_error(&e) {
                    if known.is_none() {
                        return Err(crate::output::CodedError::new(
                            "branch_not_found",
                            format!(
                                "Branch '{name}' is not here, and the server could not be reached to look for it."
                            ),
                        )
                        .into());
                    }
                    anyhow::bail!(OFFLINE);
                } else if chain.contains("not found on remote") {
                    if known.is_none() {
                        // Asked on spec; the server does not have it either.
                        return Ok(None);
                    }
                    anyhow::bail!("This branch is no longer on the server.");
                } else {
                    anyhow::bail!(
                        "Could not download this branch: {}",
                        chain.lines().next().unwrap_or("unknown problem")
                    );
                }
            }
        }
        // The server may have moved the branch on; use what fetch wrote.
        let tip = refdb.resolve(&tracking).await?;
        if !odb.exists(&tip).await.unwrap_or(false) {
            anyhow::bail!(OFFLINE);
        }
        Ok(Some(tip))
    }

    /// The remote to ask for a branch it has no tracking ref for: the current
    /// branch's upstream remote, else `origin`. `None` when neither is set up.
    async fn remote_to_ask(
        repo_root: &std::path::Path,
        refdb: &RefDatabase,
    ) -> Result<Option<String>> {
        let config = takewhale_config::Config::load(repo_root).await?;
        let remotes = config.list_remotes();
        let current = refdb.read("HEAD").await.ok().and_then(|h| h.target);
        let upstream = current
            .as_deref()
            .and_then(|r| r.strip_prefix("refs/heads/"))
            .and_then(|b| config.get_branch_upstream(b))
            .map(|(remote, _)| remote.to_string());
        Ok(upstream
            .into_iter()
            .chain(Some("origin".to_string()))
            .find(|r| remotes.contains(r)))
    }

    async fn switch(&self, opts: &SwitchOpts) -> Result<()> {
        use crate::output;
        use takewhale_versioning::{CheckoutManager, Index, ObjectDatabase};

        let start_time = Instant::now();
        let mut stats = OperationStats::for_operation("switch");
        let progress = ProgressTracker::new(opts.quiet);

        let repo_root = find_repo_root()?;
        let storage_path = repo_root.join(".takewhale");
        let storage = create_storage_backend(&repo_root).await?;
        let refdb = RefDatabase::new(&storage_path);

        // Strip refs/heads/ prefix if already present
        let stripped = opts
            .branch
            .strip_prefix("refs/heads/")
            .unwrap_or(&opts.branch);

        // `--track` shorthand: `branch switch -c --track origin/feat-a`
        // creates a local branch named "feat-a" (not "origin/feat-a")
        // tracking origin/feat-a, started from that remote-tracking ref
        // instead of HEAD — mirrors `branch create`'s BUG-010 shorthand.
        let track_shorthand = if opts.create && opts.track {
            stripped.split_once('/')
        } else {
            None
        };
        let branch_name = track_shorthand.map(|(_, name)| name).unwrap_or(stripped);
        let branch_ref_name = format!("refs/heads/{}", branch_name);

        // OPTIMIZATION: Get current commit BEFORE updating HEAD
        // This enables differential checkout (only update changed files)
        let current_commit_oid = refdb.resolve("HEAD").await.ok();

        let mut pending: Option<RemoteBranch> = None;
        // `-c`: the new branch's start commit. The ref is written only after
        // the worktree check below, so a refused switch leaves no branch.
        let mut create_at: Option<Oid> = None;

        // If create flag is set, create the branch first
        if opts.create {
            // Check if branch already exists
            if refdb.read(&branch_ref_name).await.is_ok() {
                anyhow::bail!("Branch '{}' already exists", branch_name);
            }

            let start_oid = if let Some((remote, remote_branch)) = track_shorthand {
                let remote_tracking_ref = format!("refs/remotes/{}/{}", remote, remote_branch);
                refdb.resolve(&remote_tracking_ref).await.with_context(|| {
                    format!(
                        "--track: remote-tracking ref '{}' not found",
                        remote_tracking_ref
                    )
                })?;
                // The tracking ref may name a commit that was never
                // downloaded ("not downloaded" branch): get it before the
                // local branch is written, or checkout fails half-way.
                Self::download_branch(
                    &repo_root,
                    &refdb,
                    storage.clone(),
                    remote,
                    remote_branch,
                    opts.force,
                    opts.quiet,
                    current_commit_oid.as_ref(),
                )
                .await?
                .context("This branch is no longer on the server.")?
            } else {
                // Get current HEAD for start point (resolve symbolic ref)
                refdb
                    .resolve("HEAD")
                    .await
                    .context("HEAD has no commit yet")?
            };

            create_at = Some(start_oid);
        } else {
            // BUG-006: a branch that only exists as a tracking ref (the
            // clone did not download it) is downloaded here; the local branch
            // is created below, after the safety checks.
            pending = Self::fetch_remote_branch(
                &repo_root,
                &refdb,
                storage.clone(),
                branch_name,
                opts.force,
                opts.quiet,
                current_commit_oid.as_ref(),
            )
            .await?;
            if pending.is_none() && !refdb.exists(&branch_ref_name).await? {
                // Coded so the app can say it plainly.
                return Err(crate::output::CodedError::new(
                    "branch_not_found",
                    format!("Branch '{}' is not here or on the server.", opts.branch),
                )
                .into());
            }
        }

        // Get the commit that the target branch points to
        let target_commit_oid = match (&pending, create_at) {
            (Some(p), _) => p.tip,
            (None, Some(start)) => start,
            (None, None) => refdb.resolve(&branch_ref_name).await.context(format!(
                "Failed to resolve branch '{}' to a commit",
                opts.branch
            ))?,
        };

        let odb = ObjectDatabase::with_smart_compression(storage.clone(), 1000);

        // BUG-CLI-B1 / QA-001, now via the shared guard (WT-2: the old
        // in-place dirty-check only iterated the top level of the HEAD tree,
        // so a modified file in any subdirectory was silently overwritten).
        if !opts.force {
            crate::worktree_guard::AtRisk::check_exact(
                &repo_root,
                &odb,
                current_commit_oid.as_ref(),
                Some(&target_commit_oid),
            )
            .await?
            .ensure_clean("branch switch")?;
        }

        if let Some(start_oid) = create_at {
            // Create the branch reference
            let branch_ref = Ref::new_direct(branch_ref_name.clone(), start_oid);
            refdb.write(&branch_ref).await?;

            if !opts.quiet {
                output::success(&format!("Created branch '{}'", branch_name));
            }

            // Upstream tracking (M2 plumbing, consumed by `status` in M4).
            if let Some((remote, remote_branch)) = track_shorthand {
                let mut config = takewhale_config::Config::load(&repo_root).await?;
                config.set_branch_upstream(
                    branch_name,
                    remote,
                    format!("refs/heads/{}", remote_branch),
                );
                config.save(&repo_root)?;
                if !opts.quiet {
                    output::info(&format!(
                        "Branch '{}' set up to track '{}/{}'",
                        branch_name, remote, remote_branch
                    ));
                }
            } else if opts.track && !opts.quiet {
                output::warning(&format!(
                    "--track: '{}' doesn't look like <remote>/<branch>; no upstream recorded",
                    opts.branch
                ));
            }
        }

        if let Some(p) = &pending {
            p.create(&repo_root, &refdb, branch_name, opts.quiet)
                .await?;
        }

        // Update HEAD to point to the branch. I5: the checkout below can still
        // refuse (case pair, unsafe name), so the old HEAD is put back then.
        let old_head = refdb.read("HEAD").await.ok();
        let head = Ref::new_symbolic("HEAD".to_string(), branch_ref_name.clone());
        refdb.write(&head).await?;

        // Update working directory to match the target branch's commit.
        // WT-1: the `checkout_commit` fallback below (no current commit) would
        // otherwise delete untracked files that merely happen not to be in the
        // target tree. `checkout_diff` deletes only files of the old tree, so this only binds the
        // initial-checkout path.
        let old_tracked =
            crate::worktree_guard::tracked_paths(&repo_root, &odb, current_commit_oid.as_ref())
                .await?;
        let checkout_mgr =
            CheckoutManager::new(&odb, &repo_root).with_tracked_paths(old_tracked.clone());

        let checkout_pb = progress.spinner("Updating working directory");

        // OPTIMIZATION: Use differential checkout when we have a current commit
        // This only updates files that actually changed between commits
        let checkout_result = async {
            let n = if let Some(ref current_oid) = current_commit_oid {
                // Differential checkout: only update changed files
                let checkout_stats = checkout_mgr
                    .checkout_diff(current_oid, &target_commit_oid)
                    .await
                    .context("Failed to update working directory")?;
                checkout_stats.files_changed()
            } else {
                // No current commit (initial checkout) - do full checkout
                checkout_mgr
                    .checkout_commit(&target_commit_oid)
                    .await
                    .context("Failed to update working directory")?
            };
            anyhow::Ok(n)
        }
        .await;
        let files_updated = match checkout_result {
            Ok(n) => n,
            Err(e) => {
                if let Some(h) = &old_head {
                    let _ = refdb.write(h).await;
                }
                return Err(e);
            }
        };

        checkout_pb.finish_with_message("Working directory updated");

        stats.files_updated = files_updated as u64;

        // Record reflog entry for branch switch
        let reflog = Reflog::new(&storage_path);
        let old_oid = current_commit_oid.unwrap_or_else(|| Oid::from_bytes([0u8; 32]));
        let reflog_msg = format!(
            "checkout: moving from {} to {}",
            old_oid.to_hex().get(..8).unwrap_or("00000000"),
            branch_name
        );
        let entry = ReflogEntry::now(
            old_oid,
            target_commit_oid,
            "user",
            "user@takewhale",
            &reflog_msg,
        );
        let _ = reflog.append("HEAD", &entry).await;

        // Clear the index (staging area) when switching branches
        // This ensures a clean state on the new branch
        // A staged new file (in neither tree) is carried over, like git.
        let target_files = CheckoutManager::new(&odb, &repo_root)
            .tracked_files_at(&target_commit_oid)
            .await?;
        let mut index = Index::load(&repo_root)?;
        let carried: Vec<_> = index
            .entries()
            .filter(|e| !old_tracked.contains(&e.path) && !target_files.contains_key(&e.path))
            .cloned()
            .collect();
        index.clear();
        for e in carried {
            index.add_entry(e);
        }
        index.save(&repo_root)?;

        if !opts.quiet {
            output::success(&format!("Switched to branch '{}'", branch_name));
            if files_updated > 0 {
                output::info(&format!(
                    "Updated {} file(s) in working directory",
                    files_updated
                ));
            }
        }

        // Print operation summary
        stats.duration_ms = start_time.elapsed().as_millis() as u64;
        if !opts.quiet && !output::machine_mode() && stats.files_updated > 0 {
            println!("\n📊 {}", stats.summary());
        }

        // Save stats for later retrieval by stats command
        if let Err(e) = stats.save(&storage_path) {
            tracing::warn!("Failed to save operation stats: {}", e);
        }

        if output::machine_mode() && !opts.embedded {
            return output::emit_ok(&BranchActionReport {
                action: "switch".into(),
                name: branch_name.to_string(),
                oid: Some(target_commit_oid.to_hex()),
                previous_name: None,
                files_updated: Some(files_updated as u64),
            });
        }

        Ok(())
    }

    async fn delete(&self, opts: &DeleteOpts) -> Result<()> {
        use crate::output;

        let repo_root = find_repo_root()?;
        let storage_path = repo_root.join(".takewhale");
        let _storage = create_storage_backend(&repo_root).await?;
        let refdb = RefDatabase::new(&storage_path);

        let mut deleted_count = 0;
        // `--machine`: warnings are silent, so skips become one error at the end.
        let mut deleted_names: Vec<String> = Vec::new();
        let mut problems: Vec<String> = Vec::new();

        // Handle remote tracking branch deletion (e.g. origin/feature)
        if opts.remote {
            for branch_name in &opts.branches {
                // Parse "remote/branch" by splitting on first '/'
                let (remote_name, branch_part) = match branch_name.split_once('/') {
                    Some((r, b)) => (r, b),
                    None => {
                        problems.push(format!("invalid remote branch name '{}'", branch_name));
                        if !opts.quiet {
                            output::warning(&format!(
                                "Invalid remote branch name '{}' (expected format: remote/branch)",
                                branch_name
                            ));
                        }
                        continue;
                    }
                };

                let remote_ref_name = format!("refs/remotes/{}/{}", remote_name, branch_part);

                // Verify ref exists and delete
                match refdb.read(&remote_ref_name).await {
                    Ok(_) => {
                        refdb.delete(&remote_ref_name).await?;
                        if let Err(e) =
                            takewhale_versioning::lazy_refs::forget(&repo_root, &remote_ref_name)
                        {
                            tracing::warn!("lazy-refs not updated: {e}");
                        }
                        deleted_count += 1;
                        deleted_names.push(branch_name.clone());

                        if !opts.quiet {
                            output::success(&format!(
                                "Deleted remote-tracking branch '{}'",
                                branch_name
                            ));
                        }
                    }
                    Err(_) => {
                        problems.push(format!(
                            "remote-tracking branch '{}' not found",
                            branch_name
                        ));
                        if !opts.quiet {
                            output::warning(&format!(
                                "Remote-tracking branch '{}' not found",
                                branch_name
                            ));
                        }
                    }
                }
            }

            if output::machine_mode() {
                return Self::finish_delete_machine(deleted_names, problems);
            }

            if !opts.quiet && deleted_count == 0 {
                output::info("No remote-tracking branches were deleted");
            }

            return Ok(());
        }

        // Local branch deletion
        // Load config to check branch protection
        let config = takewhale_config::Config::load(&repo_root).await?;

        // Get current branch to prevent deletion
        let head = refdb.read("HEAD").await?;
        let current_branch = head.target;

        // UX-1: `-d` promises "delete only if merged" but was never read —
        // it deleted exactly as unconditionally as `-D`. Set up the
        // reachability check it needs. `-D` still skips it entirely.
        let merged_check = if opts.delete_merged && !opts.force {
            let odb = std::sync::Arc::new(ObjectDatabase::with_smart_compression(
                _storage.clone(),
                1000,
            ));
            let head_oid = refdb.resolve("HEAD").await.ok();
            Some((LcaFinder::new(odb), head_oid))
        } else {
            None
        };
        let mut unmerged: Vec<String> = Vec::new();
        let mut protected: Vec<String> = Vec::new();
        let mut current: Vec<String> = Vec::new();

        for branch_name in &opts.branches {
            let branch_ref_name = format!("refs/heads/{}", branch_name);

            // Check if trying to delete current branch
            if Some(&branch_ref_name) == current_branch.as_ref() {
                current.push(branch_name.clone());
                problems.push(format!("cannot delete current branch '{}'", branch_name));
                if !opts.quiet {
                    output::warning(&format!("Cannot delete current branch '{}'", branch_name));
                }
                continue;
            }

            // Check branch protection
            if let Some(protection) = config.get_branch_protection(branch_name)
                && protection.prevent_deletion
            {
                protected.push(branch_name.clone());
                problems.push(format!("branch '{}' is protected", branch_name));
                if !opts.quiet {
                    output::warning(&format!(
                        "Branch '{}' is protected (unprotect it first; -D does not override protection)",
                        branch_name
                    ));
                }
                continue;
            }

            // UX-1: refuse to drop work that lives nowhere else.
            if let Some((lca, head_oid)) = &merged_check
                && let Ok(branch_oid) = refdb.resolve(&branch_ref_name).await
                && !Self::is_merged(lca, &config, &refdb, branch_name, &branch_oid, *head_oid)
                    .await?
            {
                unmerged.push(branch_name.clone());
                problems.push(format!("branch '{}' is not fully merged", branch_name));
                if !opts.quiet {
                    output::warning(&format!(
                        "The branch '{}' is not fully merged (use -D to force delete)",
                        branch_name
                    ));
                }
                continue;
            }

            // Verify branch exists
            match refdb.read(&branch_ref_name).await {
                Ok(_) => {
                    // Delete the branch reference
                    refdb.delete(&branch_ref_name).await?;
                    deleted_count += 1;
                    deleted_names.push(branch_name.clone());

                    if !opts.quiet {
                        output::success(&format!("Deleted branch '{}'", branch_name));
                    }
                }
                Err(_) => {
                    problems.push(format!("branch '{}' not found", branch_name));
                    if !opts.quiet {
                        output::warning(&format!("Branch '{}' not found", branch_name));
                    }
                }
            }
        }

        if output::machine_mode() {
            return Self::finish_delete_machine(deleted_names, problems);
        }

        if !opts.quiet
            && deleted_count == 0
            && unmerged.is_empty()
            && protected.is_empty()
            && current.is_empty()
        {
            output::info("No branches were deleted");
        }

        if !current.is_empty() {
            anyhow::bail!("Cannot delete the current branch {}", current.join(", "));
        }

        if !protected.is_empty() {
            anyhow::bail!(
                "The branch(es) {} are protected; unprotect them first",
                protected.join(", ")
            );
        }

        if !unmerged.is_empty() {
            anyhow::bail!(
                "The branch(es) {} are not fully merged; use -D to delete anyway",
                unmerged.join(", ")
            );
        }

        Ok(())
    }

    fn finish_delete_machine(deleted: Vec<String>, problems: Vec<String>) -> Result<()> {
        if !problems.is_empty() {
            anyhow::bail!(
                "{} (deleted: {})",
                problems.join("; "),
                if deleted.is_empty() {
                    "none".to_string()
                } else {
                    deleted.join(", ")
                }
            );
        }
        crate::output::emit_ok(&BranchDeleteReport { deleted })
    }

    /// UX-1: a branch is merged when its tip is reachable from HEAD, or from
    /// its own upstream (work that has been pushed is not lost by deletion).
    async fn is_merged(
        lca: &LcaFinder,
        config: &takewhale_config::Config,
        refdb: &RefDatabase,
        branch_name: &str,
        branch_oid: &Oid,
        head_oid: Option<Oid>,
    ) -> Result<bool> {
        if let Some(head_oid) = head_oid
            && lca.is_ancestor(branch_oid, &head_oid).await?
        {
            return Ok(true);
        }

        if let Some((remote, merge_ref)) = config.get_branch_upstream(branch_name) {
            let short = merge_ref.strip_prefix("refs/heads/").unwrap_or(merge_ref);
            let upstream_ref = format!("refs/remotes/{}/{}", remote, short);
            if let Ok(upstream_oid) = refdb.resolve(&upstream_ref).await
                && lca.is_ancestor(branch_oid, &upstream_oid).await?
            {
                return Ok(true);
            }
        }

        Ok(false)
    }

    async fn protect(&self, opts: &ProtectOpts) -> Result<()> {
        use crate::output;

        let repo_root = find_repo_root()?;
        let mut config = takewhale_config::Config::load(&repo_root).await?;

        // Normalize branch name
        let branch_name = opts
            .branch
            .strip_prefix("refs/heads/")
            .unwrap_or(&opts.branch)
            .to_string();

        if opts.unprotect {
            // Remove protection
            let removed = config.unprotect_branch(&branch_name).is_some();
            if output::machine_mode() {
                if removed {
                    config.save(&repo_root)?;
                }
                return output::emit_ok(&BranchProtectReport {
                    name: branch_name,
                    protected: false,
                    changed: removed,
                });
            }
            if removed {
                config.save(&repo_root)?;
                if !opts.quiet {
                    output::success(&format!("Removed protection from branch '{}'", branch_name));
                }
            } else if !opts.quiet {
                output::warning(&format!("Branch '{}' was not protected", branch_name));
            }
        } else {
            // Add protection
            config.protect_branch(&branch_name);
            config.save(&repo_root)?;
            if output::machine_mode() {
                return output::emit_ok(&BranchProtectReport {
                    name: branch_name,
                    protected: true,
                    changed: true,
                });
            }

            if !opts.quiet {
                output::success(&format!(
                    "Protected branch '{}' (deleting and renaming are blocked)",
                    branch_name
                ));
            }
        }

        Ok(())
    }

    async fn rename(&self, opts: &RenameOpts) -> Result<()> {
        use crate::output;

        let repo_root = find_repo_root()?;
        let storage_path = repo_root.join(".takewhale");
        let _storage = create_storage_backend(&repo_root).await?;
        let refdb = RefDatabase::new(&storage_path);

        // Determine old and new branch names.
        // With one arg: rename current branch to first_arg.
        // With two args: rename first_arg to second_arg (like git branch -m old new).
        let (old_branch, new_branch) = if let Some(ref new_name) = opts.second_arg {
            (opts.first_arg.clone(), new_name.clone())
        } else {
            // Only one arg: rename current branch
            let head = refdb.read("HEAD").await?;
            let current = match head.target {
                Some(target) => target
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&target)
                    .to_string(),
                None => anyhow::bail!("HEAD is not pointing to a branch"),
            };
            (current, opts.first_arg.clone())
        };

        let old_ref_name = format!("refs/heads/{}", old_branch);
        let new_ref_name = format!("refs/heads/{}", new_branch);

        // Validate new branch name
        if new_branch.contains("..") || new_branch.starts_with('/') || new_branch.ends_with('/') {
            anyhow::bail!("Invalid branch name: {}", new_branch);
        }
        super::utils::reject_device_name(&new_branch)?;

        // Check if old branch exists
        let old_ref = refdb
            .read(&old_ref_name)
            .await
            .context(format!("Branch '{}' not found", old_branch))?;

        // A protected branch can neither move away nor be overwritten.
        let config = takewhale_config::Config::load(&repo_root).await?;
        for name in [&old_branch, &new_branch] {
            if config
                .get_branch_protection(name)
                .is_some_and(|p| p.prevent_deletion)
                && (name == &old_branch || refdb.read(&new_ref_name).await.is_ok())
            {
                anyhow::bail!("Branch '{}' is protected; unprotect it first", name);
            }
        }

        // Check if new branch already exists (unless force)
        if !opts.force && refdb.read(&new_ref_name).await.is_ok() {
            anyhow::bail!(
                "Branch '{}' already exists. Use --force to overwrite.",
                new_branch
            );
        }

        // Get the OID from the old branch
        let branch_oid = old_ref
            .oid
            .ok_or_else(|| anyhow::anyhow!("Branch has no commit"))?;

        // Create new branch reference
        let new_ref = Ref::new_direct(new_ref_name.clone(), branch_oid);
        refdb.write(&new_ref).await?;

        // Update HEAD if renaming current branch
        let head = refdb.read("HEAD").await?;
        if head.target.as_ref() == Some(&old_ref_name) {
            let new_head = Ref::new_symbolic("HEAD".to_string(), new_ref_name.clone());
            refdb.write(&new_head).await?;
        }

        // Delete old branch reference
        refdb.delete(&old_ref_name).await?;

        if !opts.quiet {
            output::success(&format!(
                "Renamed branch '{}' to '{}'",
                old_branch, new_branch
            ));
        }

        if output::machine_mode() {
            return output::emit_ok(&BranchActionReport {
                action: "rename".into(),
                name: new_branch,
                oid: Some(branch_oid.to_hex()),
                previous_name: Some(old_branch),
                files_updated: None,
            });
        }

        Ok(())
    }

    async fn show(&self, opts: &ShowOpts) -> Result<()> {
        use crate::output;

        let repo_root = find_repo_root()?;
        let storage_path = repo_root.join(".takewhale");
        let _storage = create_storage_backend(&repo_root).await?;
        let refdb = RefDatabase::new(&storage_path);

        // Determine which branch to show
        let branch_name = if let Some(name) = &opts.branch {
            name.clone()
        } else {
            // Get current branch from HEAD
            let head = refdb.read("HEAD").await?;
            match head.target {
                Some(target) => target
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&target)
                    .to_string(),
                None => anyhow::bail!("HEAD is not pointing to a branch"),
            }
        };

        let branch_ref_name = format!("refs/heads/{}", branch_name);

        // Get branch reference
        let branch_ref = refdb
            .read(&branch_ref_name)
            .await
            .context(format!("Branch '{}' not found", branch_name))?;

        if output::machine_mode() {
            let storage = create_storage_backend(&repo_root).await?;
            let odb = ObjectDatabase::with_smart_compression(storage, 1000);
            let config = takewhale_config::Config::load(&repo_root).await?;
            let up = super::status::resolve_upstream(
                &config,
                &refdb,
                &odb,
                &branch_name,
                branch_ref.oid,
            )
            .await;
            return output::emit_ok(&BranchEntryReport {
                protected: config.get_branch_protection(&branch_name).is_some(),
                oid: branch_ref.oid.map(|o| o.to_hex()),
                remote: false,
                upstream: up.as_ref().map(|u| u.name.clone()),
                ahead: up.as_ref().and_then(|u| u.ahead),
                behind: up.as_ref().and_then(|u| u.behind),
                name: branch_name,
            });
        }

        output::header(&format!("Branch: {}", branch_name));

        if let Some(oid) = branch_ref.oid {
            output::detail("Commit", &oid.to_string());
        } else {
            output::info("No commits yet");
        }

        Ok(())
    }
}

/// A branch that exists on a remote, downloaded but not yet created locally.
struct RemoteBranch {
    remote: String,
    tip: Oid,
}

impl RemoteBranch {
    /// Create the local branch and its upstream setting together.
    async fn create(
        &self,
        repo_root: &std::path::Path,
        refdb: &RefDatabase,
        name: &str,
        quiet: bool,
    ) -> Result<()> {
        // Upstream first: a failed save then leaves no branch without one.
        let mut config = takewhale_config::Config::load(repo_root).await?;
        config.set_branch_upstream(name, &self.remote, format!("refs/heads/{name}"));
        config.save(repo_root)?;
        if let Err(e) = refdb
            .write(&Ref::new_direct(format!("refs/heads/{name}"), self.tip))
            .await
        {
            // No branch was made, so no upstream entry may stay for it.
            config.remove_branch_upstream(name);
            let _ = config.save(repo_root);
            return Err(e);
        }
        if !quiet {
            crate::output::info(&format!(
                "Downloaded branch '{name}' from '{}'",
                self.remote
            ));
        }
        Ok(())
    }
}

/// True when the server could not be reached at all (no route, refused,
/// timed out), as opposed to answering with a refusal.
///
/// A TLS or certificate failure is not "offline": it is a refusal the user
/// has to hear about. Some download paths flatten the error to text before it
/// gets here, so the wording is checked as well as the type.
fn is_connection_error(e: &anyhow::Error) -> bool {
    let text = format!("{e:#}").to_lowercase();
    if ["certificate", "tls", "ssl", "handshake"]
        .iter()
        .any(|k| text.contains(k))
    {
        return false;
    }
    e.chain().any(|c| {
        c.downcast_ref::<reqwest::Error>()
            .is_some_and(|r| r.is_connect() || r.is_timeout())
    }) || [
        "error sending request",
        "connection refused",
        "connection reset",
        "connection closed",
        "connection aborted",
        "broken pipe",
        "timed out",
        "dns error",
        "unreachable",
    ]
    .iter()
    .any(|k| text.contains(k))
}

#[cfg(test)]
mod connection_tests {
    use super::is_connection_error;

    fn e(msg: &str) -> anyhow::Error {
        anyhow::anyhow!("{msg}")
    }

    #[test]
    fn dropped_connections_count_even_when_flattened_to_text() {
        assert!(is_connection_error(&e(
            "chunk 3 failed: error sending request for url (http://h/r)"
        )));
        assert!(is_connection_error(&e("Connection reset by peer")));
        assert!(is_connection_error(&e("operation timed out")));
    }

    #[test]
    fn tls_failures_and_refusals_do_not() {
        assert!(!is_connection_error(&e(
            "error sending request: invalid peer certificate: UnknownIssuer"
        )));
        assert!(!is_connection_error(&e("tls handshake eof")));
        assert!(!is_connection_error(&e("401 Unauthorized")));
        assert!(!is_connection_error(&e("Branch 'x' not found on remote")));
    }
}

#[cfg(test)]
mod remote_branch_create_tests {
    use super::*;

    /// SEC-4: a failed ref write must not leave an upstream entry behind for
    /// a branch that does not exist.
    #[tokio::test]
    async fn failed_ref_write_leaves_no_upstream_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = tmp.path().join(".takewhale");
        // A folder where the ref file belongs makes the write fail.
        std::fs::create_dir_all(storage.join("refs/heads/feat")).unwrap();
        let refdb = RefDatabase::new(&storage);
        let rb = RemoteBranch {
            remote: "origin".into(),
            tip: Oid::hash(b"tip"),
        };

        let res = rb.create(tmp.path(), &refdb, "feat", true).await;

        assert!(res.is_err(), "ref write should have failed");
        let config = takewhale_config::Config::load(tmp.path()).await.unwrap();
        assert!(config.get_branch_upstream("feat").is_none());
    }
}
