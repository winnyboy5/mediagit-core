// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Merge engine for 3-way merge operations
//!
//! This module orchestrates LCA finding, tree diffing, and conflict detection
//! to perform complete merge operations with various strategies.

use crate::{
    Commit, Conflict, ConflictDetector, Index, IndexEntry, LcaFinder, ObjectDatabase, ObjectType,
    Oid, Tree, TreeDiffer,
};
use anyhow::{Context, Result, anyhow};
use std::path::Path;
use std::sync::Arc;
use tracing::{debug, instrument, trace};

/// Merge strategy to use when conflicts are detected
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeStrategy {
    /// Recursive 3-way merge (default)
    /// Automatically merges non-conflicting changes, reports conflicts
    #[default]
    Recursive,

    /// Always take our version on conflict
    Ours,

    /// Always take their version on conflict
    Theirs,
}

/// Fast-forward merge information
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastForwardInfo {
    /// The commit being fast-forwarded from
    pub from: Oid,

    /// The commit being fast-forwarded to
    pub to: Oid,

    /// Whether this is a fast-forward merge
    pub is_fast_forward: bool,
}

/// Result of a merge operation
#[derive(Debug, Clone)]
pub struct MergeResult {
    /// Result tree OID (if successful or using conflict resolution strategy)
    pub tree_oid: Option<Oid>,

    /// Conflicts detected (empty if no conflicts or strategy resolved them)
    pub conflicts: Vec<Conflict>,

    /// Whether the merge was fully successful without conflicts
    pub success: bool,

    /// Fast-forward information (if applicable)
    pub fast_forward: Option<FastForwardInfo>,

    /// Merge strategy used
    pub strategy: MergeStrategy,

    /// With conflicts: the three-way result of every path that did not
    /// conflict (the same rule a clean merge commits). `apply_merge_to_workdir`
    /// writes and stages these; a raw side tree would bring back old copies.
    pub clean_tree: Option<Tree>,
}

impl MergeResult {
    /// Check if the merge has unresolved conflicts
    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }

    /// Check if this was a fast-forward merge
    pub fn is_fast_forward(&self) -> bool {
        self.fast_forward
            .as_ref()
            .map(|ff| ff.is_fast_forward)
            .unwrap_or(false)
    }
}

/// Merge engine orchestrating the complete merge process
pub struct MergeEngine {
    odb: Arc<ObjectDatabase>,
    lca_finder: LcaFinder,
    __differ: TreeDiffer,
    conflict_detector: ConflictDetector,
}

impl MergeEngine {
    /// Create a new merge engine
    pub fn new(odb: Arc<ObjectDatabase>) -> Self {
        Self {
            lca_finder: LcaFinder::new(Arc::clone(&odb)),
            __differ: TreeDiffer::new(Arc::clone(&odb)),
            conflict_detector: ConflictDetector::new(Arc::clone(&odb)),
            odb,
        }
    }

    /// Perform a merge operation between two commits
    ///
    /// This is the main entry point for merge operations. It:
    /// 1. Finds the merge base (LCA)
    /// 2. Checks for fast-forward possibility
    /// 3. Performs 3-way merge if needed
    /// 4. Detects and handles conflicts based on strategy
    /// 5. Builds the result tree
    #[instrument(level = "debug", skip(self, ours, theirs))]
    pub async fn merge(
        &self,
        ours: &Oid,
        theirs: &Oid,
        strategy: MergeStrategy,
    ) -> Result<MergeResult> {
        debug!("Starting merge: ours={}, theirs={}", ours, theirs);

        // Trivial case: same commit
        if ours == theirs {
            debug!("Trivial merge: commits are identical");
            let commit = Commit::read(&self.odb, ours).await?;
            return Ok(MergeResult {
                tree_oid: Some(commit.tree),
                conflicts: Vec::new(),
                success: true,
                fast_forward: None,
                strategy,
                clean_tree: None,
            });
        }

        // Check for fast-forward
        if let Some(ff_result) = self.check_fast_forward(ours, theirs, strategy).await? {
            return Ok(ff_result);
        }

        // Find merge base (LCA)
        let merge_bases = self.lca_finder.find_merge_base(ours, theirs).await?;
        if merge_bases.is_empty() {
            return Err(anyhow!("No common ancestor found between commits"));
        }

        // Use first merge base (handle multiple bases by using first one)
        let base_oid = &merge_bases[0];
        debug!("Merge base: {}", base_oid);

        // Load trees
        let base_commit = Commit::read(&self.odb, base_oid).await?;
        let ours_commit = Commit::read(&self.odb, ours).await?;
        let theirs_commit = Commit::read(&self.odb, theirs).await?;

        let base_tree = Tree::read(&self.odb, &base_commit.tree).await?;
        let ours_tree = Tree::read(&self.odb, &ours_commit.tree).await?;
        let theirs_tree = Tree::read(&self.odb, &theirs_commit.tree).await?;

        // Perform 3-way merge
        self.three_way_merge(&base_tree, &ours_tree, &theirs_tree, strategy)
            .await
    }

    /// Perform a 3-way merge with explicit tree OIDs (no LCA computation)
    ///
    /// Unlike `merge()` which takes commit OIDs and automatically computes
    /// the merge base (LCA), this method takes explicit tree OIDs for
    /// base, ours, and theirs. This is required for operations like `revert`
    /// where the merge base is known and must not be auto-computed.
    ///
    /// For `revert <commit>`:
    /// - **base** = tree of the commit being reverted
    /// - **ours** = tree of HEAD  
    /// - **theirs** = tree of the commit's parent
    pub async fn merge_trees(
        &self,
        base_tree_oid: &Oid,
        ours_tree_oid: &Oid,
        theirs_tree_oid: &Oid,
        strategy: MergeStrategy,
    ) -> Result<MergeResult> {
        debug!(
            "merge_trees: base={}, ours={}, theirs={}",
            base_tree_oid, ours_tree_oid, theirs_tree_oid
        );

        let base_tree = Tree::read(&self.odb, base_tree_oid).await?;
        let ours_tree = Tree::read(&self.odb, ours_tree_oid).await?;
        let theirs_tree = Tree::read(&self.odb, theirs_tree_oid).await?;

        self.three_way_merge(&base_tree, &ours_tree, &theirs_tree, strategy)
            .await
    }

    /// Check if a fast-forward merge is possible
    async fn check_fast_forward(
        &self,
        ours: &Oid,
        theirs: &Oid,
        strategy: MergeStrategy,
    ) -> Result<Option<MergeResult>> {
        // Check if theirs is ancestor of ours (already up to date)
        if self.lca_finder.is_ancestor(theirs, ours).await? {
            debug!("Already up to date: theirs is ancestor of ours");
            let commit = Commit::read(&self.odb, ours).await?;
            return Ok(Some(MergeResult {
                tree_oid: Some(commit.tree),
                conflicts: Vec::new(),
                success: true,
                fast_forward: Some(FastForwardInfo {
                    from: *ours,
                    to: *ours,
                    is_fast_forward: false, // No actual fast-forward needed
                }),
                strategy,
                clean_tree: None,
            }));
        }

        // Check if ours is ancestor of theirs (can fast-forward)
        if self.lca_finder.is_ancestor(ours, theirs).await? {
            debug!("Fast-forward possible: ours is ancestor of theirs");
            let commit = Commit::read(&self.odb, theirs).await?;
            return Ok(Some(MergeResult {
                tree_oid: Some(commit.tree),
                conflicts: Vec::new(),
                success: true,
                fast_forward: Some(FastForwardInfo {
                    from: *ours,
                    to: *theirs,
                    is_fast_forward: true,
                }),
                strategy,
                clean_tree: None,
            }));
        }

        Ok(None)
    }

    /// Perform 3-way merge between base, ours, and theirs trees
    #[instrument(level = "debug", skip(self, base, ours, theirs))]
    async fn three_way_merge(
        &self,
        base: &Tree,
        ours: &Tree,
        theirs: &Tree,
        strategy: MergeStrategy,
    ) -> Result<MergeResult> {
        debug!("Performing 3-way merge with strategy: {:?}", strategy);

        // Detect conflicts
        let conflicts = self
            .conflict_detector
            .detect_conflicts(base, ours, theirs)
            .await?;

        debug!("Detected {} conflicts", conflicts.len());

        // Build merged tree based on strategy
        let mut clean_tree = None;
        let (tree_oid, final_conflicts, success) = match strategy {
            MergeStrategy::Recursive => {
                // Every path that did not conflict, merged three-way.
                let tree = self
                    .build_merged_tree(base, ours, theirs, &conflicts)
                    .await?;
                if conflicts.is_empty() {
                    let tree_oid = tree.write(&self.odb).await?;
                    (Some(tree_oid), Vec::new(), true)
                } else {
                    // No result tree: the conflicts are the user's to settle.
                    clean_tree = Some(tree);
                    (None, conflicts, false)
                }
            }
            MergeStrategy::Ours => {
                // Always use our version, resolve conflicts in our favor
                let tree = self.build_merged_tree_ours(base, ours, theirs).await?;
                let tree_oid = tree.write(&self.odb).await?;
                (Some(tree_oid), Vec::new(), true)
            }
            MergeStrategy::Theirs => {
                // Always use their version, resolve conflicts in their favor
                let tree = self.build_merged_tree_theirs(base, ours, theirs).await?;
                let tree_oid = tree.write(&self.odb).await?;
                (Some(tree_oid), Vec::new(), true)
            }
        };

        Ok(MergeResult {
            tree_oid,
            conflicts: final_conflicts,
            success,
            fast_forward: None,
            strategy,
            clean_tree,
        })
    }

    /// Build the three-way merged tree of every path not in `conflicts`.
    async fn build_merged_tree(
        &self,
        base: &Tree,
        ours: &Tree,
        theirs: &Tree,
        conflicts: &[Conflict],
    ) -> Result<Tree> {
        let mut merged = Tree::new();

        // Get all unique paths across all trees
        let mut all_paths = std::collections::HashSet::new();
        all_paths.extend(base.entries.keys().map(|s| s.as_str()));
        all_paths.extend(ours.entries.keys().map(|s| s.as_str()));
        all_paths.extend(theirs.entries.keys().map(|s| s.as_str()));
        for c in conflicts {
            all_paths.remove(c.path.as_str());
        }

        for path in all_paths {
            let base_entry = base.entries.get(path);
            let ours_entry = ours.entries.get(path);
            let theirs_entry = theirs.entries.get(path);

            trace!("Merging path: {}", path);

            // Determine which version to use
            let entry = match (base_entry, ours_entry, theirs_entry) {
                // All three present
                (Some(base), Some(ours), Some(theirs)) => {
                    if ours.oid == theirs.oid {
                        // Same content on both sides
                        Some(ours.clone())
                    } else if base.oid == ours.oid {
                        // We didn't change, they did
                        Some(theirs.clone())
                    } else if base.oid == theirs.oid {
                        // They didn't change, we did
                        Some(ours.clone())
                    } else {
                        // Both changed differently - this should be a conflict
                        // For clean merge, this shouldn't happen
                        return Err(anyhow!(
                            "Unexpected conflict in clean merge for path: {}",
                            path
                        ));
                    }
                }

                // File deleted on one or both sides
                (Some(base), Some(ours), None) => {
                    if base.oid == ours.oid {
                        // We didn't change it, they deleted it - accept deletion
                        None
                    } else {
                        // We changed it, they deleted it - this is a conflict
                        return Err(anyhow!(
                            "Unexpected conflict (modify/delete) in clean merge for path: {}",
                            path
                        ));
                    }
                }
                (Some(base), None, Some(theirs)) => {
                    if base.oid == theirs.oid {
                        // They didn't change it, we deleted it - accept deletion
                        None
                    } else {
                        // They changed it, we deleted it - this is a conflict
                        return Err(anyhow!(
                            "Unexpected conflict (delete/modify) in clean merge for path: {}",
                            path
                        ));
                    }
                }
                (Some(_), None, None) => {
                    // Both deleted - accept deletion
                    None
                }

                // File added on one or both sides
                (None, Some(ours), Some(theirs)) => {
                    if ours.oid == theirs.oid {
                        // Same addition on both sides
                        Some(ours.clone())
                    } else {
                        // Different additions - this is a conflict
                        return Err(anyhow!(
                            "Unexpected conflict (add/add) in clean merge for path: {}",
                            path
                        ));
                    }
                }
                (None, Some(ours), None) => {
                    // We added it
                    Some(ours.clone())
                }
                (None, None, Some(theirs)) => {
                    // They added it
                    Some(theirs.clone())
                }

                // Impossible case
                (None, None, None) => None,
            };

            if let Some(entry) = entry {
                merged.add_entry(entry);
            }
        }

        Ok(merged)
    }

    /// Build merged tree using "ours" strategy
    async fn build_merged_tree_ours(
        &self,
        base: &Tree,
        ours: &Tree,
        theirs: &Tree,
    ) -> Result<Tree> {
        let mut merged = Tree::new();

        // Get all unique paths
        let mut all_paths = std::collections::HashSet::new();
        all_paths.extend(base.entries.keys().map(|s| s.as_str()));
        all_paths.extend(ours.entries.keys().map(|s| s.as_str()));
        all_paths.extend(theirs.entries.keys().map(|s| s.as_str()));

        for path in all_paths {
            let base_entry = base.entries.get(path);
            let ours_entry = ours.entries.get(path);
            let theirs_entry = theirs.entries.get(path);

            // "Ours" strategy: prefer our version in conflicts
            let entry = match (base_entry, ours_entry, theirs_entry) {
                // If we have it, use ours
                (_, Some(ours), _) => Some(ours.clone()),

                // If we don't have it but they do, check if we deleted it
                (Some(_), None, Some(_theirs)) => {
                    // We deleted it - honor our deletion
                    None
                }
                (None, None, Some(theirs)) => {
                    // They added it and we didn't - take theirs
                    Some(theirs.clone())
                }

                // We don't have it and they don't either
                _ => None,
            };

            if let Some(entry) = entry {
                merged.add_entry(entry);
            }
        }

        Ok(merged)
    }

    /// Build merged tree using "theirs" strategy
    async fn build_merged_tree_theirs(
        &self,
        base: &Tree,
        ours: &Tree,
        theirs: &Tree,
    ) -> Result<Tree> {
        let mut merged = Tree::new();

        // Get all unique paths
        let mut all_paths = std::collections::HashSet::new();
        all_paths.extend(base.entries.keys().map(|s| s.as_str()));
        all_paths.extend(ours.entries.keys().map(|s| s.as_str()));
        all_paths.extend(theirs.entries.keys().map(|s| s.as_str()));

        for path in all_paths {
            let base_entry = base.entries.get(path);
            let ours_entry = ours.entries.get(path);
            let theirs_entry = theirs.entries.get(path);

            // "Theirs" strategy: prefer their version in conflicts
            let entry = match (base_entry, ours_entry, theirs_entry) {
                // If they have it, use theirs
                (_, _, Some(theirs)) => Some(theirs.clone()),

                // If they don't have it but we do, check if they deleted it
                (Some(_), Some(_ours), None) => {
                    // They deleted it - honor their deletion
                    None
                }
                (None, Some(ours), None) => {
                    // We added it and they didn't - take ours
                    Some(ours.clone())
                }

                // They don't have it and we don't either
                _ => None,
            };

            if let Some(entry) = entry {
                merged.add_entry(entry);
            }
        }

        Ok(merged)
    }

    /// Check if fast-forward merge is possible from 'from' to 'to'
    pub async fn can_fast_forward(&self, from: &Oid, to: &Oid) -> Result<bool> {
        if from == to {
            return Ok(true);
        }
        self.lca_finder.is_ancestor(from, to).await
    }
}

/// Apply a merge result to the working directory.
///
/// For clean paths (not conflicting): the three-way result
/// (`result.clean_tree`) is written and staged where it differs from
/// `ours_tree`, and paths it dropped are deleted and staged as deleted, so
/// `ours_tree` with the index on top ([`tree_with_index`]) is the merge
/// result. Paths equal to ours are left alone.
///
/// For conflicting paths: writes a conflict-marker file (or one side, for
/// binaries), stages it and flags the path unresolved.
///
/// Also writes `.takewhale/MERGE_HEAD`, `MERGE_MSG` (`message`, the text the
/// stopped operation will commit with) and `ORIG_HEAD`.
#[allow(clippy::too_many_arguments)]
pub async fn apply_merge_to_workdir(
    result: &MergeResult,
    ours_tree: &Tree,
    odb: &Arc<ObjectDatabase>,
    workdir: &Path,
    index: &mut Index,
    theirs_tip: Oid,
    orig_head: Oid,
    message: &str,
) -> Result<()> {
    let takewhale_dir = workdir.join(".takewhale");

    // Collect conflict paths for fast lookup
    let conflict_paths: std::collections::HashSet<&str> =
        result.conflicts.iter().map(|c| c.path.as_str()).collect();

    // BUG-028: the clean part is the three-way result, never a raw side tree
    // (that copied earlier versions and undid ours' own changes).
    let clean = result
        .clean_tree
        .as_ref()
        .context("merge result has no clean tree for its conflicts")?;

    // Paths ours has that the merge dropped: a clean deletion.
    for path_str in ours_tree.entries.keys() {
        if conflict_paths.contains(path_str.as_str()) || clean.entries.contains_key(path_str) {
            continue;
        }
        let dest = crate::checkout::worktree_path(workdir, Path::new(path_str))?;
        match std::fs::remove_file(&dest) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("Failed to delete {}", path_str)),
        }
        index.mark_deleted(std::path::PathBuf::from(path_str));
    }

    for (path_str, entry) in &clean.entries {
        // Unchanged from ours: nothing to write or stage. Every file written
        // here is staged, so a skip or an abort knows to put it back.
        if ours_tree.entries.get(path_str).map(|o| o.oid) == Some(entry.oid) {
            continue;
        }
        // Write to workdir, streamed: a chunked blob can be far larger than RAM.
        let dest = crate::checkout::worktree_path(workdir, Path::new(path_str))?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create dirs for {}", path_str))?;
        }
        let size = odb
            .read_to_file(&entry.oid, &dest)
            .await
            .with_context(|| format!("Failed to write {}", path_str))?;

        let index_entry = IndexEntry::new(
            std::path::PathBuf::from(path_str),
            entry.oid,
            entry.mode.as_u32(),
            size,
            None,
        );
        index.add_entry(index_entry);
    }

    // --- Write conflict marker files and multi-stage index entries ---
    for conflict in &result.conflicts {
        let path_str = &conflict.path;

        // Read each side's blob content (may be absent for delete conflicts)
        let (ours_bytes, ours_chunked) =
            read_blob_opt(odb, conflict.ours.as_ref().map(|s| s.oid)).await?;
        let (theirs_bytes, theirs_chunked) =
            read_blob_opt(odb, conflict.theirs.as_ref().map(|s| s.oid)).await?;

        // Binary detection: a NUL byte in either side means inline text markers
        // would corrupt the file (e.g. a 74MB PSD becoming 149MB of "merged" garbage).
        // Chunked blobs are large media by construction: treated as binary
        // without being loaded (`read_blob_opt` returns no bytes for them).
        let is_binary = ours_chunked
            || theirs_chunked
            || ours_bytes.as_deref().is_some_and(contains_nul_byte)
            || theirs_bytes.as_deref().is_some_and(contains_nul_byte);

        // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- validated by worktree_path
        let dest = crate::checkout::worktree_path(workdir, Path::new(path_str))?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create dirs for {}", path_str))?;
        }

        // (stage-0 oid, stage-0 content) written to the workdir/index for this path.
        let (stage0_oid, stage0_len) = if is_binary {
            // Binary conflict: write ONE side (ours, falling back to theirs)
            // unmodified. The conflict is still flagged via the stage1/2/3
            // entries below; the user resolves by picking a side.
            let Some(side_oid) = conflict
                .ours
                .as_ref()
                .or(conflict.theirs.as_ref())
                .map(|s| s.oid)
            else {
                anyhow::bail!(
                    "Binary conflict at {} has neither ours nor theirs content",
                    path_str
                );
            };
            let len = odb
                .read_to_file(&side_oid, &dest)
                .await
                .with_context(|| format!("Failed to write conflict file {}", path_str))?;
            (side_oid, len as usize)
        } else {
            // Text conflict: inline markers as before.
            let mut marker = Vec::new();
            marker.extend_from_slice(b"<<<<<<< ours\n");
            if let Some(ref ob) = ours_bytes {
                marker.extend_from_slice(ob);
                if !ob.ends_with(b"\n") {
                    marker.push(b'\n');
                }
            }
            marker.extend_from_slice(b"=======\n");
            if let Some(ref tb) = theirs_bytes {
                marker.extend_from_slice(tb);
                if !tb.ends_with(b"\n") {
                    marker.push(b'\n');
                }
            }
            marker.extend_from_slice(b">>>>>>> theirs\n");

            std::fs::write(&dest, &marker)
                .with_context(|| format!("Failed to write conflict file {}", path_str))?;

            let conflict_oid = odb.write(ObjectType::Blob, &marker).await?;
            (conflict_oid, marker.len())
        };

        // Stage the workdir content at stage 0
        let index_entry = IndexEntry::new(
            // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- index entry only, no fs access; writes go through worktree_path
            std::path::PathBuf::from(path_str),
            stage0_oid,
            0o100644,
            stage0_len as u64,
            None,
        );
        index.add_entry(index_entry);

        // WT-9: flag the path as awaiting acknowledgement. Must follow
        // `add_entry`, which clears the flag — staging is the user's
        // acknowledgement, and we have just staged provisional content on
        // their behalf rather than resolved anything.
        //
        // This is the only conflict signal that works for binary files. They
        // never receive `<<<<<<<` markers (inlining would corrupt them), so
        // any caller inspecting file *content* sees a clean tree and wrongly
        // concludes the conflict was resolved.
        // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- index entry only, no fs access; writes go through worktree_path
        index.mark_unresolved(std::path::PathBuf::from(path_str));
    }

    // --- Write MERGE_HEAD, MERGE_MSG, ORIG_HEAD ---
    std::fs::write(takewhale_dir.join("MERGE_HEAD"), theirs_tip.to_hex())
        .context("Failed to write MERGE_HEAD")?;
    std::fs::write(takewhale_dir.join("MERGE_MSG"), format!("{message}\n"))
        .context("Failed to write MERGE_MSG")?;
    std::fs::write(takewhale_dir.join("ORIG_HEAD"), orig_head.to_hex())
        .context("Failed to write ORIG_HEAD")?;

    Ok(())
}

/// Remove the files `apply_merge_to_workdir` leaves behind (`MERGE_HEAD`,
/// `MERGE_MSG`, `MERGE_MODE`, `ORIG_HEAD`). Every way out of a conflicted
/// merge, revert, cherry-pick or rebase calls this, because they all share
/// that writer. Returns how many files were removed; missing files are fine.
pub fn clear_merge_state(storage_path: &Path) -> Result<usize> {
    let mut removed = 0;
    for name in ["MERGE_HEAD", "MERGE_MSG", "MERGE_MODE", "ORIG_HEAD"] {
        match std::fs::remove_file(storage_path.join(name)) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("Failed to remove {name}")),
        }
    }
    Ok(removed)
}

/// The tree a stopped operation's `--continue` commits: `base` (the tree the
/// operation stopped on, normally HEAD's) with the index applied on top —
/// staged deletions removed, staged entries added or replaced. Never the
/// index alone: after a skip or a refused step the index can be empty, and
/// that committed a tree with no files.
///
/// Refuses a result with no files while `base` has some.
pub async fn tree_with_index(odb: &ObjectDatabase, base: &Oid, index: &Index) -> Result<Oid> {
    let base_tree = Tree::read(odb, base).await?;
    let mut tree = base_tree.clone();
    for path in index.deleted_paths() {
        tree.remove_entry(&path.to_string_lossy().replace('\\', "/"));
    }
    for entry in index.entries() {
        let path = entry.path.to_string_lossy().replace('\\', "/");
        if crate::is_stage_debris_key(&path) {
            continue;
        }
        let mode = crate::FileMode::from_u32(entry.mode).unwrap_or(crate::FileMode::Regular);
        tree.add_entry(crate::TreeEntry::new(path, mode, entry.oid));
    }
    if tree.is_empty() && !base_tree.is_empty() {
        anyhow::bail!(
            "Refusing to commit a version with no files: nothing is staged on top of the \
             current one. Nothing was changed."
        );
    }
    tree.write(odb).await
}

/// Stage `tree` as changes on top of `base`: entries that differ are added,
/// paths `base` has and `tree` lacks are staged as deleted. The inverse of
/// [`tree_with_index`] (used by the `--no-commit` paths).
pub fn stage_tree(index: &mut Index, base: &Tree, tree: &Tree) {
    for (path, entry) in &tree.entries {
        if base.entries.get(path).map(|b| b.oid) != Some(entry.oid) {
            index.add_entry(IndexEntry::new(
                std::path::PathBuf::from(path),
                entry.oid,
                entry.mode.as_u32(),
                0,
                None,
            ));
        }
    }
    for path in base.entries.keys() {
        if !tree.entries.contains_key(path) {
            index.mark_deleted(std::path::PathBuf::from(path));
        }
    }
}

/// Heuristic binary detector: a NUL byte anywhere in the content means it's
/// not safe to inline as text (mirrors the common git/diff convention).
fn contains_nul_byte(bytes: &[u8]) -> bool {
    bytes.contains(&0)
}

/// Helper: read a blob from ODB by OID. Returns `(None, false)` if the OID is
/// absent and `(None, true)` for a chunked blob, which is never loaded whole.
async fn read_blob_opt(
    odb: &Arc<ObjectDatabase>,
    oid: Option<Oid>,
) -> Result<(Option<Vec<u8>>, bool)> {
    match oid {
        None => Ok((None, false)),
        Some(o) => {
            if odb.is_large_blob(&o).await? {
                return Ok((None, true));
            }
            let data = odb
                .read(&o)
                .await
                .with_context(|| format!("Failed to read blob {}", o))?;
            Ok((Some(data), false))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Commit, FileMode, Signature, Tree, TreeEntry};
    use chrono::Utc;
    use takewhale_storage::mock::MockBackend;

    fn create_test_odb() -> Arc<ObjectDatabase> {
        let storage = Arc::new(MockBackend::new());
        Arc::new(ObjectDatabase::new(storage, 100))
    }

    fn create_signature() -> Signature {
        Signature {
            name: "Test User".to_string(),
            email: "test@example.com".to_string(),
            timestamp: Utc::now(),
        }
    }

    async fn create_tree(odb: &Arc<ObjectDatabase>, entries: Vec<(&str, &[u8])>) -> Oid {
        let mut tree = Tree::new();
        for (name, content) in entries {
            let oid = Oid::hash(content);
            let entry = TreeEntry::new(name.to_string(), FileMode::Regular, oid);
            tree.add_entry(entry);
        }
        tree.write(odb).await.unwrap()
    }

    async fn create_commit(
        odb: &Arc<ObjectDatabase>,
        tree: Oid,
        parents: Vec<Oid>,
        message: &str,
    ) -> Oid {
        let commit = Commit {
            tree,
            parents,
            author: create_signature(),
            committer: create_signature(),
            message: message.to_string(),
        };
        commit.write(odb).await.unwrap()
    }

    #[tokio::test]
    async fn test_merge_same_commit() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        let tree = create_tree(&odb, vec![("file.txt", b"content")]).await;
        let commit = create_commit(&odb, tree, vec![], "Initial").await;

        let result = engine
            .merge(&commit, &commit, MergeStrategy::Recursive)
            .await
            .unwrap();

        assert!(result.success);
        assert_eq!(result.tree_oid, Some(tree));
        assert_eq!(result.conflicts.len(), 0);
    }

    #[tokio::test]
    async fn test_fast_forward_merge() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Create base commit
        let tree1 = create_tree(&odb, vec![("file.txt", b"v1")]).await;
        let commit1 = create_commit(&odb, tree1, vec![], "Base").await;

        // Create descendant commit
        let tree2 = create_tree(&odb, vec![("file.txt", b"v2")]).await;
        let commit2 = create_commit(&odb, tree2, vec![commit1], "Update").await;

        let result = engine
            .merge(&commit1, &commit2, MergeStrategy::Recursive)
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.is_fast_forward());
        assert_eq!(result.tree_oid, Some(tree2));
        assert_eq!(result.conflicts.len(), 0);
    }

    #[tokio::test]
    async fn test_clean_merge_no_conflicts() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Base commit
        let base_tree =
            create_tree(&odb, vec![("file1.txt", b"base1"), ("file2.txt", b"base2")]).await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // Ours: modify file1
        let ours_tree =
            create_tree(&odb, vec![("file1.txt", b"ours1"), ("file2.txt", b"base2")]).await;
        let ours_commit = create_commit(&odb, ours_tree, vec![base_commit], "Ours").await;

        // Theirs: modify file2
        let theirs_tree = create_tree(
            &odb,
            vec![("file1.txt", b"base1"), ("file2.txt", b"theirs2")],
        )
        .await;
        let theirs_commit = create_commit(&odb, theirs_tree, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Recursive)
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.tree_oid.is_some());
        assert_eq!(result.conflicts.len(), 0);

        // Verify merged tree has both changes
        let merged_tree = Tree::read(&odb, &result.tree_oid.unwrap()).await.unwrap();
        assert_eq!(merged_tree.entries.len(), 2);
        assert_eq!(
            merged_tree.entries.get("file1.txt").unwrap().oid,
            Oid::hash(b"ours1")
        );
        assert_eq!(
            merged_tree.entries.get("file2.txt").unwrap().oid,
            Oid::hash(b"theirs2")
        );
    }

    #[tokio::test]
    async fn test_merge_with_conflict() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Base commit
        let base_tree = create_tree(&odb, vec![("file.txt", b"base")]).await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // Ours: modify file
        let ours_tree = create_tree(&odb, vec![("file.txt", b"ours")]).await;
        let ours_commit = create_commit(&odb, ours_tree, vec![base_commit], "Ours").await;

        // Theirs: modify file differently
        let theirs_tree = create_tree(&odb, vec![("file.txt", b"theirs")]).await;
        let theirs_commit = create_commit(&odb, theirs_tree, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Recursive)
            .await
            .unwrap();

        assert!(!result.success);
        assert!(result.tree_oid.is_none());
        assert_eq!(result.conflicts.len(), 1);
        assert_eq!(result.conflicts[0].path, "file.txt");
    }

    #[tokio::test]
    async fn test_merge_strategy_ours() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Base commit
        let base_tree = create_tree(&odb, vec![("file.txt", b"base")]).await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // Ours: modify file
        let ours_tree = create_tree(&odb, vec![("file.txt", b"ours")]).await;
        let ours_commit = create_commit(&odb, ours_tree, vec![base_commit], "Ours").await;

        // Theirs: modify file differently
        let theirs_tree = create_tree(&odb, vec![("file.txt", b"theirs")]).await;
        let theirs_commit = create_commit(&odb, theirs_tree, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Ours)
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.tree_oid.is_some());
        assert_eq!(result.conflicts.len(), 0);

        // Verify we got our version
        let merged_tree = Tree::read(&odb, &result.tree_oid.unwrap()).await.unwrap();
        assert_eq!(
            merged_tree.entries.get("file.txt").unwrap().oid,
            Oid::hash(b"ours")
        );
    }

    #[tokio::test]
    async fn test_merge_strategy_theirs() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Base commit
        let base_tree = create_tree(&odb, vec![("file.txt", b"base")]).await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // Ours: modify file
        let ours_tree = create_tree(&odb, vec![("file.txt", b"ours")]).await;
        let ours_commit = create_commit(&odb, ours_tree, vec![base_commit], "Ours").await;

        // Theirs: modify file differently
        let theirs_tree = create_tree(&odb, vec![("file.txt", b"theirs")]).await;
        let theirs_commit = create_commit(&odb, theirs_tree, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Theirs)
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.tree_oid.is_some());
        assert_eq!(result.conflicts.len(), 0);

        // Verify we got their version
        let merged_tree = Tree::read(&odb, &result.tree_oid.unwrap()).await.unwrap();
        assert_eq!(
            merged_tree.entries.get("file.txt").unwrap().oid,
            Oid::hash(b"theirs")
        );
    }

    #[tokio::test]
    async fn test_merge_with_additions() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Base commit
        let base_tree = create_tree(&odb, vec![("base.txt", b"base")]).await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // Ours: add file1
        let ours_tree = create_tree(&odb, vec![("base.txt", b"base"), ("ours.txt", b"ours")]).await;
        let ours_commit = create_commit(&odb, ours_tree, vec![base_commit], "Ours").await;

        // Theirs: add file2
        let theirs_tree =
            create_tree(&odb, vec![("base.txt", b"base"), ("theirs.txt", b"theirs")]).await;
        let theirs_commit = create_commit(&odb, theirs_tree, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Recursive)
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.tree_oid.is_some());
        assert_eq!(result.conflicts.len(), 0);

        // Verify merged tree has all files
        let merged_tree = Tree::read(&odb, &result.tree_oid.unwrap()).await.unwrap();
        assert_eq!(merged_tree.entries.len(), 3);
        assert!(merged_tree.entries.contains_key("base.txt"));
        assert!(merged_tree.entries.contains_key("ours.txt"));
        assert!(merged_tree.entries.contains_key("theirs.txt"));
    }

    #[tokio::test]
    async fn test_merge_with_deletions() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Base commit with two files
        let base_tree = create_tree(
            &odb,
            vec![("file1.txt", b"content1"), ("file2.txt", b"content2")],
        )
        .await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // Ours: delete file1
        let ours_tree = create_tree(&odb, vec![("file2.txt", b"content2")]).await;
        let ours_commit = create_commit(&odb, ours_tree, vec![base_commit], "Ours").await;

        // Theirs: delete file2
        let theirs_tree = create_tree(&odb, vec![("file1.txt", b"content1")]).await;
        let theirs_commit = create_commit(&odb, theirs_tree, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Recursive)
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.tree_oid.is_some());
        assert_eq!(result.conflicts.len(), 0);

        // Verify merged tree has no files (both deleted)
        let merged_tree = Tree::read(&odb, &result.tree_oid.unwrap()).await.unwrap();
        assert_eq!(merged_tree.entries.len(), 0);
    }

    #[tokio::test]
    async fn test_merge_same_addition() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Base commit
        let base_tree = create_tree(&odb, vec![("base.txt", b"base")]).await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // Both add same file with same content
        let same_tree = create_tree(&odb, vec![("base.txt", b"base"), ("new.txt", b"same")]).await;
        let ours_commit = create_commit(&odb, same_tree, vec![base_commit], "Ours").await;
        let theirs_commit = create_commit(&odb, same_tree, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Recursive)
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.tree_oid.is_some());
        assert_eq!(result.conflicts.len(), 0);
    }

    #[tokio::test]
    async fn test_can_fast_forward() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        let tree1 = create_tree(&odb, vec![("file.txt", b"v1")]).await;
        let commit1 = create_commit(&odb, tree1, vec![], "Base").await;

        let tree2 = create_tree(&odb, vec![("file.txt", b"v2")]).await;
        let commit2 = create_commit(&odb, tree2, vec![commit1], "Update").await;

        // Can fast-forward from commit1 to commit2
        assert!(engine.can_fast_forward(&commit1, &commit2).await.unwrap());

        // Cannot fast-forward from commit2 to commit1
        assert!(!engine.can_fast_forward(&commit2, &commit1).await.unwrap());

        // Can "fast-forward" from commit to itself
        assert!(engine.can_fast_forward(&commit1, &commit1).await.unwrap());
    }

    #[tokio::test]
    async fn test_complex_merge_scenario() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        // Base: 3 files
        let base_tree = create_tree(
            &odb,
            vec![
                ("file1.txt", b"base1"),
                ("file2.txt", b"base2"),
                ("file3.txt", b"base3"),
            ],
        )
        .await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // Ours: modify file1, delete file2, add file4
        let ours_tree = create_tree(
            &odb,
            vec![
                ("file1.txt", b"ours1"),
                ("file3.txt", b"base3"),
                ("file4.txt", b"ours4"),
            ],
        )
        .await;
        let ours_commit = create_commit(&odb, ours_tree, vec![base_commit], "Ours").await;

        // Theirs: modify file3, delete file1, add file5
        let theirs_tree = create_tree(
            &odb,
            vec![
                ("file2.txt", b"base2"),
                ("file3.txt", b"theirs3"),
                ("file5.txt", b"theirs5"),
            ],
        )
        .await;
        let theirs_commit = create_commit(&odb, theirs_tree, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Theirs)
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.tree_oid.is_some());

        let merged_tree = Tree::read(&odb, &result.tree_oid.unwrap()).await.unwrap();

        // With Theirs strategy:
        // file1: we modified, they deleted - they win (deleted)
        assert!(!merged_tree.entries.contains_key("file1.txt"));

        // file2: we deleted, they kept - they win (kept)
        assert!(merged_tree.entries.contains_key("file2.txt"));
        assert_eq!(
            merged_tree.entries.get("file2.txt").unwrap().oid,
            Oid::hash(b"base2")
        );

        // file3: they modified, we kept - they win (modified)
        assert_eq!(
            merged_tree.entries.get("file3.txt").unwrap().oid,
            Oid::hash(b"theirs3")
        );

        // file4: we added, they didn't - included
        assert!(merged_tree.entries.contains_key("file4.txt"));

        // file5: they added, we didn't - included
        assert!(merged_tree.entries.contains_key("file5.txt"));
    }

    /// QA-002: a conflicted merge must stage only the stage-0 path per
    /// conflicting file — no `::stage1`/`::stage2`/`::stage3` debris keys,
    /// which have zero readers and previously poisoned the index/tree,
    /// crashing a later `branch switch` on Windows (colon paths, os error
    /// 123).
    #[tokio::test]
    async fn test_apply_merge_to_workdir_no_stage_debris() {
        let odb = create_test_odb();
        let engine = MergeEngine::new(Arc::clone(&odb));

        let base_tree = create_tree(&odb, vec![("file.txt", b"base")]).await;
        let base_commit = create_commit(&odb, base_tree, vec![], "Base").await;

        // `apply_merge_to_workdir` reads each conflict side's blob content,
        // so (unlike the tree-only tests above) the blobs must actually be
        // written to the ODB, not just hashed into the tree entry.
        odb.write(ObjectType::Blob, b"base").await.unwrap();
        odb.write(ObjectType::Blob, b"ours").await.unwrap();
        odb.write(ObjectType::Blob, b"theirs").await.unwrap();

        let ours_tree_oid = create_tree(&odb, vec![("file.txt", b"ours")]).await;
        let ours_commit = create_commit(&odb, ours_tree_oid, vec![base_commit], "Ours").await;

        let theirs_tree_oid = create_tree(&odb, vec![("file.txt", b"theirs")]).await;
        let theirs_commit = create_commit(&odb, theirs_tree_oid, vec![base_commit], "Theirs").await;

        let result = engine
            .merge(&ours_commit, &theirs_commit, MergeStrategy::Recursive)
            .await
            .unwrap();
        assert!(!result.success);
        assert_eq!(result.conflicts.len(), 1);

        let ours_tree = Tree::read(&odb, &ours_tree_oid).await.unwrap();

        let workdir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(workdir.path().join(".takewhale")).unwrap();
        let mut index = Index::new();

        apply_merge_to_workdir(
            &result,
            &ours_tree,
            &odb,
            workdir.path(),
            &mut index,
            theirs_commit,
            ours_commit,
            "Merge branch 'theirs'",
        )
        .await
        .unwrap();

        let paths: Vec<String> = index
            .entries()
            .map(|e| e.path.to_string_lossy().to_string())
            .collect();
        assert_eq!(paths, vec!["file.txt".to_string()]);
        assert!(!paths.iter().any(|p| crate::is_stage_debris_key(p)));
    }

    /// B1: `--continue` commits base + index, and never a tree with no files
    /// while the base has some.
    #[tokio::test]
    async fn tree_with_index_keeps_base_and_refuses_empty() {
        let odb = create_test_odb();
        let base = create_tree(&odb, vec![("a.txt", b"a"), ("b.txt", b"b")]).await;

        let mut index = Index::new();
        index.add_entry(IndexEntry::new(
            std::path::PathBuf::from("b.txt"),
            Oid::hash(b"b2"),
            FileMode::Regular.as_u32(),
            0,
            None,
        ));
        let tree = Tree::read(&odb, &tree_with_index(&odb, &base, &index).await.unwrap())
            .await
            .unwrap();
        assert_eq!(
            tree.entries.get("a.txt").map(|e| e.oid),
            Some(Oid::hash(b"a"))
        );
        assert_eq!(
            tree.entries.get("b.txt").map(|e| e.oid),
            Some(Oid::hash(b"b2"))
        );

        let mut index = Index::new();
        index.mark_deleted(std::path::PathBuf::from("a.txt"));
        index.mark_deleted(std::path::PathBuf::from("b.txt"));
        assert!(
            tree_with_index(&odb, &base, &index).await.is_err(),
            "a tree with no files was accepted"
        );
    }
}
