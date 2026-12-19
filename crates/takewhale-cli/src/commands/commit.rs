// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Record changes to the repository.
//!
//! The `commit` command creates a new commit containing the currently staged changes.

use super::super::repo::{create_storage_backend, find_repo_root};
use anyhow::{Context, Result};
use clap::Parser;
use takewhale_versioning::{
    Commit, FileMode, Index, ObjectDatabase, Oid, Ref, RefDatabase, Reflog, ReflogEntry, Signature,
    Tree, TreeEntry,
};

/// `--machine` data for `commit`.
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct CommitReport {
    pub oid: String,
    /// Short name of the branch the commit landed on; `None` when detached.
    pub branch: Option<String>,
    /// First line of the commit message.
    pub summary: String,
}

/// `--machine` data for `commit --dry-run`: what a real commit would record.
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct CommitDryRunReport {
    /// `false` when nothing is staged and `--allow-empty` is absent: a real
    /// commit would fail with "nothing to commit".
    pub would_commit: bool,
    #[cfg_attr(test, ts(type = "number"))]
    pub staged: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub deleted: u64,
    pub staged_paths: Vec<String>,
    /// First line of the commit message.
    pub summary: String,
}

/// Record changes to the repository
///
/// Creates a new commit containing the currently staged changes. The commit
/// captures a snapshot of the project's currently staged changes along with
/// a descriptive message from the user.
#[derive(Parser, Debug)]
#[command(after_help = "EXAMPLES:
    # Commit staged changes with inline message
    takewhale commit -m \"Add new character model\"

    # Commit all modified tracked files
    takewhale commit -am \"Update texture maps\"

    # Commit with detailed message from file
    takewhale commit -F commit-message.txt

    # Preview what would be committed
    takewhale commit --dry-run

SEE ALSO:
    takewhale-add(1), takewhale-status(1), takewhale-log(1), takewhale-reset(1)")]
pub struct CommitCmd {
    /// Commit message
    #[arg(short, long, value_name = "MESSAGE")]
    pub message: Option<String>,

    /// Edit commit message in text editor
    #[arg(short = 'e', long)]
    pub edit: bool,

    /// Use the given file as the commit message
    #[arg(short = 'F', long, value_name = "FILE")]
    pub file: Option<String>,

    /// Stage changed and deleted tracked files before committing (new files are not added)
    #[arg(short = 'a', long)]
    pub all: bool,

    /// Stage listed paths before committing
    #[arg(long, value_name = "PATHS", num_args = 0..)]
    pub include: Vec<String>,

    /// Override the commit author
    #[arg(long, value_name = "NAME <EMAIL>")]
    pub author: Option<String>,

    /// Override the commit date
    #[arg(long, value_name = "DATE")]
    pub date: Option<String>,

    /// Allow empty commits
    #[arg(long)]
    pub allow_empty: bool,

    /// Sign off the commit
    #[arg(short = 's', long)]
    pub signoff: bool,

    /// Show what would be committed
    #[arg(long)]
    pub dry_run: bool,

    /// Quiet mode
    #[arg(short, long)]
    pub quiet: bool,

    /// Verbose mode
    #[arg(short, long)]
    pub verbose: bool,
}

impl CommitCmd {
    pub async fn execute(&self) -> Result<()> {
        use crate::output;

        // Wall clock for the `[bench] op=commit` line emitted on the success path
        // below. Started here rather than after the early-return guards so the
        // measurement covers the whole command, matching `add`'s.
        let bench_wall_start = std::time::Instant::now();

        // I1: a stopped merge, rebase, cherry-pick or revert owns the index and
        // HEAD until its own `--continue`/`--abort`. A plain commit here builds
        // on the wrong parent and drops out on the next `--continue`.
        // ponytail: one supported path; `merge --no-commit` also finishes
        // through `merge --continue`.
        let repo_dir = find_repo_root().ok().map(|r| r.join(".takewhale"));
        if let Some(op) = repo_dir
            .as_deref()
            .and_then(super::status::in_progress_operation)
        {
            // Each hint opens with its command in backticks.
            let cmd = |h: &str| h.split('`').nth(1).unwrap_or(h).to_string();
            anyhow::bail!(
                "A {} is in progress. Finish it first: `{}` or `{}`.",
                op.label.to_lowercase(),
                cmd(op.hints[0]),
                cmd(op.hints[1]),
            );
        }
        // Bisect keeps HEAD on the original branch while the tree holds an old
        // version: a commit now would sit on the wrong files, and `bisect
        // reset` would then move the branch back and drop it.
        if repo_dir.is_some_and(|d| d.join("BISECT_STATE").exists()) {
            anyhow::bail!(
                "A bisect is in progress. Finish it first: `takewhale bisect reset`. Undo or copy elsewhere any edits you want to keep first."
            );
        }

        // Determine the commit message with git's precedence: -m wins, then
        // -F (read from file), then -e (or no source, if a tty) opens an
        // editor. If none of -m/-F/-e was given and stdin isn't a tty, there
        // is no way to obtain a message non-interactively.
        // A staged squash leaves its message in MERGE_MSG (no MERGE_HEAD: that
        // is the merge still waiting for `merge --continue`).
        let merge_msg_path = find_repo_root()
            .ok()
            .map(|r| r.join(".takewhale"))
            .filter(|d| !d.join("MERGE_HEAD").exists())
            .map(|d| d.join("MERGE_MSG"))
            .filter(|p| p.is_file());
        let message: String = if let Some(m) = &self.message {
            m.clone()
        } else if let Some(file_path) = &self.file {
            std::fs::read_to_string(file_path)
                .with_context(|| format!("Failed to read commit message file: {}", file_path))?
                .trim_end_matches(['\n', '\r'])
                .to_string()
        } else if let Some(path) = merge_msg_path.as_ref().filter(|_| !self.edit) {
            std::fs::read_to_string(path)
                .context("Failed to read MERGE_MSG")?
                .trim_end_matches(['\n', '\r'])
                .to_string()
        } else if self.edit || std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            edit_commit_message()?
        } else {
            output::ensure_interactive("commit message")?;
            return Err(anyhow::anyhow!("no commit message provided"));
        };

        // Validate empty message (ISS-007 fix)
        if message.trim().is_empty() {
            return Err(anyhow::anyhow!(
                "Aborting commit due to empty commit message"
            ));
        }

        // Find repository root (needed for config loading, signoff identity resolution)
        let repo_root = find_repo_root()?;

        // `-a` is `add -u`: tracked files only, changed and deleted, and
        // never a sparse-excluded file (BUG-014).
        if self.all {
            let mut add = <super::add::AddCmd as clap::Parser>::parse_from(["add", "-u"]);
            add.quiet = self.quiet;
            add.stage().await?;
        }

        // Stage paths if --include is used
        if !self.include.is_empty() {
            let staged_count =
                super::add::stage_files_for_commit(&self.include, &repo_root).await?;
            if !self.quiet {
                output::info(&format!("Staged {} file(s) from --include", staged_count));
            }
        }

        // Apply --signoff if requested (after resolving author identity below)
        // Defer actual appending until after author_name/email are resolved

        if self.dry_run {
            if output::machine_mode() {
                let index = Index::load(&repo_root)?;
                let mut staged_paths: Vec<String> = index
                    .entries()
                    .map(|e| e.path.to_string_lossy().replace('\\', "/"))
                    .filter(|p| !takewhale_versioning::is_stage_debris_key(p))
                    .collect();
                staged_paths.sort();
                return output::emit_ok(&CommitDryRunReport {
                    would_commit: !index.is_empty() || self.allow_empty,
                    staged: staged_paths.len() as u64,
                    deleted: index.deleted_count() as u64,
                    staged_paths,
                    summary: message.lines().next().unwrap_or("").to_string(),
                });
            }
            output::info("Running in dry-run mode");
            return Ok(());
        }

        if !self.quiet {
            output::progress("Creating commit...");
        }

        // Initialize storage and databases
        let storage_path = repo_root.join(".takewhale");
        let storage = create_storage_backend(&repo_root).await?;
        let odb = ObjectDatabase::with_smart_compression(storage.clone(), 1000);
        let refdb = RefDatabase::new(&storage_path);

        // Load the index
        let index = Index::load(&repo_root)?;

        // Check if there are staged changes
        if index.is_empty() && !self.allow_empty {
            output::warning("No changes staged for commit");
            output::info("Use \"takewhale add <file>...\" to stage changes");
            output::info("Use \"takewhale commit --allow-empty\" to create an empty commit");
            anyhow::bail!("nothing to commit");
        }

        // Get current HEAD to find parent (resolve symbolic refs) - do this before building tree
        let parent_oid = refdb.resolve("HEAD").await.ok();

        // Build tree from parent commit (if exists) + index entries
        // Each commit should be a complete snapshot, not just changes
        let mut tree = Tree::new();

        // First, if we have a parent commit, copy all its tree entries
        // BUT skip files that are marked for deletion in the index
        if let Some(parent_oid_val) = &parent_oid {
            // Read parent commit and its tree
            let parent_commit_data = odb.read(parent_oid_val).await?;
            let parent_commit: takewhale_versioning::Commit =
                takewhale_versioning::format::deserialize(&parent_commit_data)
                    .context("Failed to deserialize parent commit")?;

            let parent_tree_data = odb.read(&parent_commit.tree).await?;
            let parent_tree: Tree = takewhale_versioning::format::deserialize(&parent_tree_data)
                .context("Failed to deserialize parent tree")?;

            // Build a set of deleted paths for fast lookup (normalized for cross-platform)
            let deleted_paths: std::collections::HashSet<String> = index
                .deleted_paths()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect();

            // Copy entries from parent tree, but skip deleted ones
            for entry in parent_tree.iter() {
                // Normalize entry name for comparison
                let entry_name_normalized = entry.name.replace('\\', "/");
                if !deleted_paths.contains(&entry_name_normalized) {
                    tree.add_entry(entry.clone());
                }
            }
        }

        // Staged-entry count for the `[bench] op=commit` line. Taken from the index
        // rather than the finished tree: the tree also carries entries inherited from
        // the parent commit, which this command did no work for.
        let bench_files = index.entries().count() as u64;

        // Then, add/update entries from index (these override parent entries with same name)
        for entry in index.entries() {
            let path_str = entry.path.to_string_lossy();
            // Legacy on-disk indexes from before the merge fix may still
            // carry ::stageN debris entries; never let them reach a tree.
            if takewhale_versioning::is_stage_debris_key(&path_str) {
                continue;
            }
            let file_mode = if entry.mode & 0o111 != 0 {
                FileMode::Executable
            } else {
                FileMode::Regular
            };

            // Use full path, not just filename
            tree.add_entry(TreeEntry::new(path_str.to_string(), file_mode, entry.oid));
        }

        let tree_bytes = tree.serialize()?;
        let tree_oid = odb
            .write(takewhale_versioning::ObjectType::Tree, &tree_bytes)
            .await
            .context("Failed to write tree object")?;

        // Create commit signature
        // Priority: --author, then TAKEWHALE_AUTHOR_NAME / _EMAIL, then repo
        // config.toml [author], then user-wide ~/.takewhaleconfig [author]
        // (see crate::author). Never guessed.
        // UX-6: refuse to author a commit as nobody.
        //
        // This used to fall back to `$USER`, then to the literal
        // `Unknown <unknown@localhost>`. Two problems. `$USER` is unset on
        // Windows (it is `USERNAME` there), so on this project's own primary
        // platform essentially every unconfigured commit was authored
        // "Unknown" — and commit authorship is immutable, so the loss is
        // permanent and shows up only when someone reads the history later.
        //
        // The `$USER`-derived form is not a fix either: `alice@localhost` is a
        // fabricated address that *looks* real, which is worse in a history
        // than an honest refusal. Identity must be stated, not guessed.
        let (author_name, author_email) =
            super::super::author::resolve_author(&repo_root, self.author.as_deref(), "commit")
                .await?;

        // Apply --signoff if requested (append after author identity is resolved)
        let message = if self.signoff {
            let signoff_line = format!("Signed-off-by: {} <{}>", author_name, author_email);
            // Only append if not already present
            if message.contains(&signoff_line) {
                message
            } else {
                format!("{}\n\n{}", message, signoff_line)
            }
        } else {
            message
        };

        // Parse --date if provided, otherwise use current time
        let signature = if let Some(date_str) = &self.date {
            // Parse RFC3339 date format (e.g., "2026-01-15T10:30:00Z")
            let date = chrono::DateTime::parse_from_rfc3339(date_str)
                .with_context(|| format!("Invalid RFC3339 date format: {}", date_str))?;
            let utc_date = date.with_timezone(&chrono::Utc);
            Signature::new(author_name.clone(), author_email.clone(), utc_date)
        } else {
            Signature::now(author_name.clone(), author_email.clone())
        };

        // Create commit object
        let commit = if let Some(parent) = parent_oid {
            Commit::with_parents(
                tree_oid,
                vec![parent],
                signature.clone(),
                signature,
                message.to_string(),
            )
        } else {
            Commit::new(tree_oid, signature.clone(), signature, message.to_string())
        };

        // Serialize and write commit
        // BUG-011: refuse a newly introduced case-only pair before any ref moves.
        commit.check_case_collisions(&odb).await?;
        let commit_bytes = commit.serialize()?;
        let commit_oid = odb
            .write(takewhale_versioning::ObjectType::Commit, &commit_bytes)
            .await
            .context("Failed to write commit object")?;

        // VC-2: update the ref BEFORE clearing the index.
        //
        // This used to be the other way round, to avoid leaving a stale index
        // if the ref write failed. But between clearing the index and writing
        // the ref, the new commit/tree/blobs were reachable from *nothing* —
        // not the index (just cleared) and not any ref (not yet written) — and
        // gc has no grace period for freshly written objects. auto-gc fires
        // after `add` and `commit`, so a gc landing in that window deleted the
        // objects, and the ref write then published a commit whose tree and
        // blobs no longer existed: an unrecoverable repo.
        //
        // Reordered, the failure modes swap for the better. If the ref write
        // fails the index is untouched, so the user simply retries. If the
        // index clear fails the commit has already succeeded and is safe; the
        // index merely still lists entries that are now committed, which is
        // cosmetic and self-corrects on the next add/commit.

        // Update HEAD reference
        let head_ref = refdb.read("HEAD").await?;
        let ref_update_result = match head_ref {
            Ref {
                ref_type: takewhale_versioning::RefType::Symbolic,
                target: Some(branch),
                ..
            } => {
                // Update branch reference (normal case)
                let branch_ref = Ref::new_direct(branch.clone(), commit_oid);
                refdb
                    .write(&branch_ref)
                    .await
                    .context("Failed to update branch reference")
            }
            Ref {
                ref_type: takewhale_versioning::RefType::Direct,
                ..
            } => {
                // Detached HEAD - update HEAD directly to point to new commit
                let head_direct = Ref::new_direct("HEAD".to_string(), commit_oid);
                refdb
                    .write(&head_direct)
                    .await
                    .context("Failed to update HEAD in detached state")
            }
            _ => Err(anyhow::anyhow!("HEAD is in an invalid state")),
        };

        // Ref write failed: the index was never touched, so the staged state
        // is intact and the user can simply retry. No restore needed.
        ref_update_result?;

        // Any commit ends a staged squash, whether or not it used the text.
        if let Some(path) = &merge_msg_path {
            let _ = std::fs::remove_file(path);
        }

        // The commit is now durable and reachable. Clearing the index is
        // bookkeeping — if it fails, warn but do not fail the commit, which
        // has already succeeded.
        {
            let mut index = Index::load(&repo_root)?;
            index.clear();
            if let Err(e) = index.save(&repo_root) {
                tracing::warn!(
                    "Commit {} succeeded but the index could not be cleared: {}. \
                     Staged entries will clear on the next add or commit.",
                    commit_oid.to_hex(),
                    e
                );
            }
        }

        // Record reflog entry for HEAD and the branch
        let reflog = Reflog::new(&storage_path);
        let old_oid = parent_oid.unwrap_or_else(|| Oid::from_bytes([0u8; 32]));
        let reflog_msg = format!("commit: {}", message);
        let entry = ReflogEntry::now(
            old_oid,
            commit_oid,
            &author_name,
            &author_email,
            &reflog_msg,
        );
        // Best-effort: don't fail the commit if reflog write fails
        let _ = reflog.append("HEAD", &entry).await;
        let mut branch_short = None;
        if let Ok(head_ref) = refdb.read("HEAD").await
            && let Some(branch) = head_ref.target
        {
            let _ = reflog.append(&branch, &entry).await;
            branch_short = Some(
                branch
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&branch)
                    .to_string(),
            );
        }

        if !self.quiet {
            output::success(&format!("Created commit {}", commit_oid));
            if self.verbose {
                output::detail("Message", &message);
                output::detail("Author", &format!("{} <{}>", author_name, author_email));
            }
        }

        // Best-effort auto-gc: reclaims orphans from re-staged files.
        // Thresholded internally, silent unless work was actually done.
        let _ =
            crate::auto_gc::maybe_run(&repo_root, crate::auto_gc::TriggerMode::PostCommit).await;

        // Emitted after auto-gc deliberately: it runs on every commit and its cost is
        // part of what a commit actually charges the user, so excluding it would make
        // the gate measure something no one experiences. No-op unless TAKEWHALE_BENCH=1.
        takewhale_protocol::bench::emit_commit_summary(bench_wall_start, bench_files);

        if output::machine_mode() {
            return output::emit_ok(&CommitReport {
                oid: commit_oid.to_hex(),
                branch: branch_short,
                summary: message.lines().next().unwrap_or("").to_string(),
            });
        }

        Ok(())
    }
}

/// The editor command: `VISUAL`, then `EDITOR` (git's order; blank counts as
/// unset), else notepad / vi. A value naming an existing file runs as-is, so an
/// unquoted Windows path (`C:\Program Files\x.exe`) works; anything else is split
/// like a shell would (`code --wait`). On Windows a backslash is a literal path
/// character, never an escape.
fn editor_argv(visual: Option<String>, editor: Option<String>) -> Result<Vec<String>> {
    let Some(raw) = [visual, editor]
        .into_iter()
        .flatten()
        .find(|v| !v.trim().is_empty())
    else {
        return Ok(vec![
            if cfg!(windows) { "notepad" } else { "vi" }.to_string(),
        ]);
    };
    if std::path::Path::new(raw.trim()).is_file() {
        return Ok(vec![raw.trim().to_string()]);
    }
    let escaped = if cfg!(windows) {
        raw.replace('\\', "\\\\")
    } else {
        raw.clone()
    };
    let argv = shell_words::split(&escaped)
        .with_context(|| format!("Cannot parse the editor command: {raw}"))?;
    anyhow::ensure!(!argv.is_empty(), "The editor command is empty");
    Ok(argv)
}

/// Open an editor (`$VISUAL`, then `$EDITOR`, else `notepad` on Windows or `vi`
/// elsewhere) on a temp file seeded with a commented status hint, matching
/// git's `-e` / no-message-source commit flow. Comment lines (starting with
/// `#`) are stripped from the result; emptiness is validated by the caller.
fn edit_commit_message() -> Result<String> {
    crate::output::ensure_interactive("commit message")?;
    let argv = editor_argv(std::env::var("VISUAL").ok(), std::env::var("EDITOR").ok())?;

    let tmp_path = std::env::temp_dir().join(
        // Lowercase prefix on purpose: an all-caps `TAKEWHALE_...` token in source
        // reads as an environment variable to the docs gate, and this is a temp
        // FILE name, not a knob. Naming it like one put a phantom variable on
        // the undocumented-knob list.
        format!("takewhale-COMMIT_EDITMSG-{}", std::process::id()),
    );
    std::fs::write(
        &tmp_path,
        "\n# Please enter the commit message for your changes. Lines starting\n\
         # with '#' will be ignored, and an empty message aborts the commit.\n",
    )
    .context("Failed to create commit message temp file")?;

    let status = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .arg(&tmp_path)
        .status()
        .with_context(|| format!("Failed to launch editor: {}", argv.join(" ")));
    let status = match status {
        Ok(s) => s,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
    };

    if !status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        anyhow::bail!("Editor exited with an error, aborting commit");
    }

    let content =
        std::fs::read_to_string(&tmp_path).context("Failed to read commit message temp file")?;
    let _ = std::fs::remove_file(&tmp_path);

    let message = content
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");

    Ok(message.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::editor_argv;
    fn s(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    #[test]
    fn visual_wins_over_editor() {
        assert_eq!(editor_argv(s("vis"), s("ed")).unwrap(), ["vis"]);
    }
    #[test]
    fn empty_visual_falls_back_to_editor() {
        assert_eq!(editor_argv(s(" "), s("ed")).unwrap(), ["ed"]);
    }
    #[test]
    fn arguments_are_split() {
        assert_eq!(
            editor_argv(None, s("code --wait")).unwrap(),
            ["code", "--wait"]
        );
    }
    #[test]
    fn quoted_program_with_space() {
        assert_eq!(
            editor_argv(None, s("\"/opt/my ed/ed\" -w")).unwrap(),
            ["/opt/my ed/ed", "-w"]
        );
    }
    #[test]
    fn existing_file_path_is_one_arg() {
        // Unquoted path with spaces (and backslashes on Windows): shell-words would mangle it.
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("my editor.exe");
        std::fs::write(&exe, "").unwrap();
        let raw = exe.display().to_string();
        assert_eq!(editor_argv(None, Some(raw.clone())).unwrap(), [raw]);
    }
    #[test]
    fn default_when_unset() {
        #[cfg(windows)]
        let want = "notepad";
        #[cfg(not(windows))]
        let want = "vi";
        assert_eq!(editor_argv(None, None).unwrap(), [want]);
    }
    #[cfg(windows)]
    #[test]
    fn windows_backslashes_are_literal() {
        assert_eq!(
            editor_argv(None, s(r"C:\tools\ed.exe --wait")).unwrap(),
            [r"C:\tools\ed.exe", "--wait"]
        );
        assert_eq!(
            editor_argv(None, s(r#""C:\Program Files\ed.exe" -w"#)).unwrap(),
            [r"C:\Program Files\ed.exe", "-w"]
        );
    }
    #[test]
    fn unbalanced_quote_is_an_error() {
        assert!(editor_argv(None, s("\"code --wait")).is_err());
    }
}
