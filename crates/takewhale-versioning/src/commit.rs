// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Commit object representing snapshots in version control
//!
//! A Commit object captures a moment in time with metadata about changes,
//! references to the tree snapshot, and parent commits for history tracking.

use crate::{ObjectType, Oid};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Author or committer information
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    /// Name of the author or committer
    pub name: String,

    /// Email address
    pub email: String,

    /// Timestamp of the signature
    pub timestamp: DateTime<Utc>,
}

impl Signature {
    /// Create a new signature
    ///
    /// # Arguments
    ///
    /// * `name` - Author or committer name
    /// * `email` - Email address
    /// * `timestamp` - When the action occurred (defaults to now if not specified)
    ///
    /// # Examples
    ///
    /// ```
    /// use takewhale_versioning::Signature;
    /// use chrono::Utc;
    ///
    /// let sig = Signature::new(
    ///     "Alice Developer".to_string(),
    ///     "alice@example.com".to_string(),
    ///     Utc::now()
    /// );
    /// assert_eq!(sig.name, "Alice Developer");
    /// ```
    pub fn new(name: String, email: String, timestamp: DateTime<Utc>) -> Self {
        Self {
            name,
            email,
            timestamp,
        }
    }

    /// Create a signature with current timestamp
    pub fn now(name: String, email: String) -> Self {
        Self {
            name,
            email,
            timestamp: Utc::now(),
        }
    }
}

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} <{}> {}",
            self.name,
            self.email,
            self.timestamp.timestamp()
        )
    }
}

/// Commit object representing a snapshot in version control history
///
/// A commit captures:
/// - A snapshot of the repository (tree OID)
/// - Parent commits (for history)
/// - Metadata about the change (author, committer, message, timestamp)
///
/// # Examples
///
/// ```no_run
/// use takewhale_versioning::{Commit, Signature, Oid, ObjectDatabase, ObjectType, Tree};
/// use takewhale_storage::LocalBackend;
/// use chrono::Utc;
/// use std::sync::Arc;
///
/// #[tokio::main]
/// async fn main() -> anyhow::Result<()> {
///     let storage: Arc<dyn takewhale_storage::StorageBackend> =
///         Arc::new(LocalBackend::new("/tmp/odb").await?);
///     let odb = ObjectDatabase::new(storage, 100);
///
///     // Create a tree and write it
///     let tree = Tree::new();
///     let tree_oid = tree.write(&odb).await?;
///
///     // Create a commit
///     let author = Signature::now(
///         "Alice".to_string(),
///         "alice@example.com".to_string()
///     );
///     let mut commit = Commit::new(
///         tree_oid,
///         author.clone(),
///         author,
///         "Initial commit".to_string()
///     );
///
///     // Write commit
///     let commit_oid = commit.write(&odb).await?;
///     println!("Commit OID: {}", commit_oid);
///
///     // Load commit
///     let loaded = Commit::read(&odb, &commit_oid).await?;
///     assert_eq!(loaded.message, "Initial commit");
///
///     Ok(())
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    /// OID of the tree this commit points to
    pub tree: Oid,

    /// OIDs of parent commits
    pub parents: Vec<Oid>,

    /// Author information
    pub author: Signature,

    /// Committer information
    pub committer: Signature,

    /// Commit message
    pub message: String,
}

impl Commit {
    /// Create a new commit
    ///
    /// # Arguments
    ///
    /// * `tree` - OID of the tree snapshot
    /// * `author` - Author signature
    /// * `committer` - Committer signature
    /// * `message` - Commit message
    ///
    /// # Examples
    ///
    /// ```
    /// use takewhale_versioning::{Commit, Signature, Oid};
    /// use chrono::Utc;
    ///
    /// let tree = Oid::hash(b"tree");
    /// let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());
    /// let commit = Commit::new(
    ///     tree,
    ///     sig.clone(),
    ///     sig,
    ///     "Initial commit".to_string()
    /// );
    /// assert_eq!(commit.message, "Initial commit");
    /// assert_eq!(commit.parents.len(), 0);
    /// ```
    pub fn new(tree: Oid, author: Signature, committer: Signature, message: String) -> Self {
        Self {
            tree,
            parents: Vec::new(),
            author,
            committer,
            message,
        }
    }

    /// Create a commit with parents
    pub fn with_parents(
        tree: Oid,
        parents: Vec<Oid>,
        author: Signature,
        committer: Signature,
        message: String,
    ) -> Self {
        Self {
            tree,
            parents,
            author,
            committer,
            message,
        }
    }

    /// Add a parent commit
    ///
    /// Used when building a merge commit or continuing from a previous commit.
    pub fn add_parent(&mut self, parent_oid: Oid) {
        self.parents.push(parent_oid);
    }

    /// Check if this is an initial commit (no parents)
    pub fn is_initial(&self) -> bool {
        self.parents.is_empty()
    }

    /// Check if this is a merge commit (multiple parents)
    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }

    /// Get the first parent (primary parent in merge commits)
    pub fn first_parent(&self) -> Option<&Oid> {
        self.parents.first()
    }

    /// Get parent count
    pub fn parent_count(&self) -> usize {
        self.parents.len()
    }

    /// Get primary parent OID (first parent or None)
    pub fn parent(&self) -> Option<&Oid> {
        self.parents.first()
    }

    /// Serialize commit to bytes
    pub fn serialize(&self) -> anyhow::Result<Vec<u8>> {
        crate::format::serialize(self)
            .map_err(|e| anyhow::anyhow!("Commit serialization failed: {}", e))
    }

    /// Deserialize commit from bytes
    pub fn deserialize(data: &[u8]) -> anyhow::Result<Self> {
        crate::format::deserialize_exact(data)
            .map_err(|e| anyhow::anyhow!("Commit deserialization failed: {}", e))
    }

    /// Write commit to object database and return its OID
    ///
    /// # Arguments
    ///
    /// * `odb` - Object database instance
    ///
    /// # Returns
    ///
    /// The OID of the written commit
    pub async fn write(&self, odb: &crate::ObjectDatabase) -> anyhow::Result<Oid> {
        self.check_case_collisions(odb).await?;
        let data = self.serialize()?;
        odb.write(ObjectType::Commit, &data).await
    }

    /// Refuse a commit whose tree gains a pair of paths that differ only by
    /// letter case compared with its parents' trees (BUG-011). Every
    /// commit writer calls this (or [`Commit::write`]) before moving a ref.
    pub async fn check_case_collisions(&self, odb: &crate::ObjectDatabase) -> anyhow::Result<()> {
        // A tree that is not stored cannot be judged here; the writers store
        // it first, so this only happens for hand-built commits.
        let Ok(tree) = crate::Tree::read(odb, &self.tree).await else {
            return Ok(());
        };
        let pairs = crate::case_only_collisions(tree.entries.keys());
        if pairs.is_empty() {
            return Ok(()); // nothing to compare: no parent is read
        }
        // A pair that ANY parent holds is not new. An unreadable parent
        // (shallow history) counts as holding no pairs.
        let mut parents = Vec::with_capacity(self.parents.len());
        for p in &self.parents {
            if let Ok(c) = Commit::read(odb, p).await
                && let Ok(t) = crate::Tree::read(odb, &c.tree).await
            {
                parents.push(t);
            }
        }
        crate::tree::check_pairs_are_not_new(pairs, &parents)
    }

    /// Read commit from object database by OID
    ///
    /// # Arguments
    ///
    /// * `odb` - Object database instance
    /// * `oid` - Object ID of the commit
    ///
    /// # Returns
    ///
    /// The deserialized commit object
    pub async fn read(odb: &crate::ObjectDatabase, oid: &Oid) -> anyhow::Result<Self> {
        let data = odb.read(oid).await?;
        Self::deserialize(&data)
    }

    /// Get a summary of the commit (first line of message)
    pub fn summary(&self) -> &str {
        self.message.lines().next().unwrap_or("")
    }

    /// Get the full message with empty line handling
    pub fn full_message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Commit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.summary())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn test_signature_creation() {
        let timestamp = Utc::now();
        let sig = Signature::new(
            "Alice".to_string(),
            "alice@example.com".to_string(),
            timestamp,
        );

        assert_eq!(sig.name, "Alice");
        assert_eq!(sig.email, "alice@example.com");
        assert_eq!(sig.timestamp, timestamp);
    }

    #[test]
    fn test_signature_now() {
        let sig = Signature::now("Bob".to_string(), "bob@example.com".to_string());
        assert_eq!(sig.name, "Bob");
        assert_eq!(sig.email, "bob@example.com");
        // Timestamp should be very recent
        let now = Utc::now();
        let diff = (now - sig.timestamp).num_seconds();
        assert!(diff.abs() < 5); // Within 5 seconds
    }

    #[test]
    fn test_signature_display() {
        let timestamp = Utc::now();
        let sig = Signature::new(
            "Alice".to_string(),
            "alice@example.com".to_string(),
            timestamp,
        );
        let display = format!("{}", sig);
        assert!(display.contains("Alice"));
        assert!(display.contains("alice@example.com"));
    }

    #[test]
    fn test_commit_creation() {
        let tree = Oid::hash(b"tree");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());
        let commit = Commit::new(tree, sig.clone(), sig, "Initial commit".to_string());

        assert_eq!(commit.tree, tree);
        assert_eq!(commit.message, "Initial commit");
        assert!(commit.is_initial());
        assert!(!commit.is_merge());
        assert_eq!(commit.parent_count(), 0);
    }

    #[test]
    fn test_commit_with_parent() {
        let tree = Oid::hash(b"tree");
        let parent = Oid::hash(b"parent");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());

        let mut commit = Commit::new(tree, sig.clone(), sig, "Second commit".to_string());
        commit.add_parent(parent);

        assert_eq!(commit.parent_count(), 1);
        assert!(!commit.is_initial());
        assert!(!commit.is_merge());
        assert_eq!(commit.first_parent(), Some(&parent));
        assert_eq!(commit.parent(), Some(&parent));
    }

    #[test]
    fn test_commit_merge() {
        let tree = Oid::hash(b"tree");
        let parent1 = Oid::hash(b"parent1");
        let parent2 = Oid::hash(b"parent2");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());

        let commit = Commit::with_parents(
            tree,
            vec![parent1, parent2],
            sig.clone(),
            sig,
            "Merge commit".to_string(),
        );

        assert_eq!(commit.parent_count(), 2);
        assert!(!commit.is_initial());
        assert!(commit.is_merge());
        assert_eq!(commit.first_parent(), Some(&parent1));
    }

    #[test]
    fn test_commit_summary() {
        let tree = Oid::hash(b"tree");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());

        let commit = Commit::new(
            tree,
            sig.clone(),
            sig,
            "First line\nSecond line\nThird line".to_string(),
        );

        assert_eq!(commit.summary(), "First line");
        assert_eq!(commit.full_message(), "First line\nSecond line\nThird line");
    }

    #[test]
    fn test_commit_serialization() {
        let tree = Oid::hash(b"tree");
        let parent = Oid::hash(b"parent");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());

        let mut commit = Commit::new(tree, sig.clone(), sig, "Test commit".to_string());
        commit.add_parent(parent);

        let serialized = commit.serialize().unwrap();
        let deserialized = Commit::deserialize(&serialized).unwrap();

        assert_eq!(commit, deserialized);
        assert_eq!(deserialized.message, "Test commit");
        assert_eq!(deserialized.parent_count(), 1);
    }

    #[test]
    fn test_commit_display() {
        let tree = Oid::hash(b"tree");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());
        let commit = Commit::new(
            tree,
            sig.clone(),
            sig,
            "Feature: Add support for media".to_string(),
        );

        let display = format!("{}", commit);
        assert_eq!(display, "Feature: Add support for media");
    }

    #[tokio::test]
    async fn test_commit_odb_roundtrip() {
        use std::sync::Arc;
        use takewhale_storage::mock::MockBackend;

        let storage = Arc::new(MockBackend::new());
        let odb = crate::ObjectDatabase::new(storage, 100);

        let tree = Oid::hash(b"tree");
        let parent = Oid::hash(b"parent");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());

        let mut commit = Commit::new(tree, sig.clone(), sig, "Test commit".to_string());
        commit.add_parent(parent);

        // Write commit
        let commit_oid = commit.write(&odb).await.unwrap();

        // Read commit back
        let loaded = Commit::read(&odb, &commit_oid).await.unwrap();
        assert_eq!(commit, loaded);
        assert_eq!(loaded.message, "Test commit");
        assert_eq!(loaded.parent_count(), 1);
    }

    /// BUG-011: a pair counts as already existing when ANY parent holds both
    /// names, so a merge that brings an old pair in from the second parent
    /// succeeds, while a truly new pair is still refused.
    #[tokio::test]
    async fn case_pair_held_by_any_parent_is_not_new() {
        use crate::{FileMode, ObjectType, Tree, TreeEntry};
        use std::sync::Arc;
        use takewhale_storage::mock::MockBackend;

        let odb = crate::ObjectDatabase::new(Arc::new(MockBackend::new()), 100);
        let sig = Signature::now("A".to_string(), "a@example.com".to_string());
        let blob = Oid::hash(b"blob");
        let tree_oid = |names: &[&str]| {
            let mut t = Tree::new();
            for n in names {
                t.add_entry(TreeEntry::new(n.to_string(), FileMode::Regular, blob));
            }
            t.serialize().unwrap()
        };
        let plain = odb
            .write(ObjectType::Tree, &tree_oid(&["readme"]))
            .await
            .unwrap();
        let pair = odb
            .write(ObjectType::Tree, &tree_oid(&["Makefile", "makefile"]))
            .await
            .unwrap();
        let triple = odb
            .write(
                ObjectType::Tree,
                &tree_oid(&["Makefile", "makefile", "MAKEFILE"]),
            )
            .await
            .unwrap();
        let raw = |tree: Oid| {
            let c = Commit::new(tree, sig.clone(), sig.clone(), "c".to_string());
            c.serialize().unwrap()
        };
        let p1 = odb.write(ObjectType::Commit, &raw(plain)).await.unwrap();
        let p2 = odb.write(ObjectType::Commit, &raw(pair)).await.unwrap();

        let merge = |tree: Oid, parents: Vec<Oid>| {
            Commit::with_parents(tree, parents, sig.clone(), sig.clone(), "m".to_string())
        };
        // pair arrives from the second parent: not new
        merge(pair, vec![p1, p2])
            .check_case_collisions(&odb)
            .await
            .unwrap();
        // pair held by no parent: new, refused
        assert!(
            merge(pair, vec![p1])
                .check_case_collisions(&odb)
                .await
                .is_err()
        );
        // a third spelling on top of an existing pair is new
        assert!(
            merge(triple, vec![p1, p2])
                .check_case_collisions(&odb)
                .await
                .is_err()
        );
    }

    #[test]
    fn test_commit_multiline_message() {
        let tree = Oid::hash(b"tree");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());

        let message = "Refactor authentication system\n\nThis refactor improves security by:\n- Using bcrypt for password hashing\n- Implementing rate limiting\n- Adding audit logging";

        let commit = Commit::new(tree, sig.clone(), sig, message.to_string());

        assert_eq!(commit.summary(), "Refactor authentication system");
        assert!(commit.full_message().contains("bcrypt"));
        assert!(commit.full_message().contains("rate limiting"));
    }

    #[test]
    fn test_commit_empty_message() {
        let tree = Oid::hash(b"tree");
        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());
        let commit = Commit::new(tree, sig.clone(), sig, "".to_string());

        assert_eq!(commit.summary(), "");
        assert_eq!(commit.full_message(), "");
    }

    #[tokio::test]
    async fn test_commit_chain() {
        use std::sync::Arc;
        use takewhale_storage::mock::MockBackend;

        let storage = Arc::new(MockBackend::new());
        let odb = crate::ObjectDatabase::new(storage, 100);

        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());

        // Create initial commit
        let tree1 = Oid::hash(b"tree1");
        let commit1 = Commit::new(
            tree1,
            sig.clone(),
            sig.clone(),
            "Initial commit".to_string(),
        );
        let commit1_oid = commit1.write(&odb).await.unwrap();

        // Create second commit with first as parent
        let tree2 = Oid::hash(b"tree2");
        let mut commit2 = Commit::new(tree2, sig.clone(), sig.clone(), "Second commit".to_string());
        commit2.add_parent(commit1_oid);
        let commit2_oid = commit2.write(&odb).await.unwrap();

        // Verify chain
        let loaded1 = Commit::read(&odb, &commit1_oid).await.unwrap();
        let loaded2 = Commit::read(&odb, &commit2_oid).await.unwrap();

        assert!(loaded1.is_initial());
        assert_eq!(loaded2.parent(), Some(&commit1_oid));
        assert_eq!(loaded2.summary(), "Second commit");
    }

    #[tokio::test]
    async fn test_merge_commit() {
        use std::sync::Arc;
        use takewhale_storage::mock::MockBackend;

        let storage = Arc::new(MockBackend::new());
        let odb = crate::ObjectDatabase::new(storage, 100);

        let sig = Signature::now("Alice".to_string(), "alice@example.com".to_string());

        // Create two parent commits
        let tree1 = Oid::hash(b"tree1");
        let commit1 = Commit::new(tree1, sig.clone(), sig.clone(), "Feature A".to_string());
        let commit1_oid = commit1.write(&odb).await.unwrap();

        let tree2 = Oid::hash(b"tree2");
        let commit2 = Commit::new(tree2, sig.clone(), sig.clone(), "Feature B".to_string());
        let commit2_oid = commit2.write(&odb).await.unwrap();

        // Create merge commit
        let tree_merged = Oid::hash(b"tree_merged");
        let merge_commit = Commit::with_parents(
            tree_merged,
            vec![commit1_oid, commit2_oid],
            sig.clone(),
            sig,
            "Merge feature-a and feature-b".to_string(),
        );
        let merge_oid = merge_commit.write(&odb).await.unwrap();

        // Verify merge
        let loaded = Commit::read(&odb, &merge_oid).await.unwrap();
        assert!(loaded.is_merge());
        assert_eq!(loaded.parent_count(), 2);
        assert_eq!(loaded.first_parent(), Some(&commit1_oid));
    }
}
