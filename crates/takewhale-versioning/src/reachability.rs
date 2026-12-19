// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Object-graph reachability walker.
//!
//! Computes the set of OIDs reachable from a set of root commits, walking
//! commits → trees → tags → blobs. Supports a `stop_at` cutoff set: any OID in
//! `stop_at` is neither visited nor recursed into, which is exactly what the
//! pack-negotiation path needs ("collect everything reachable from `want`
//! that is not already reachable from `have`").
//!
//! Unknown or unreadable OIDs are skipped silently — callers often feed in
//! stale haves from clients and must not fail the whole walk on one bad OID.

use crate::{Commit, ObjectDatabase, Oid, Tag, Tree};
use std::collections::{HashMap, HashSet, VecDeque};

/// Walk the full object closure reachable from `roots`, stopping at any OID
/// present in `stop_at`.
///
/// Returns the set of visited OIDs (not including anything in `stop_at`).
/// Traverses commits → (parents, tree), trees → (entries), and tags →
/// (target). Blobs are leaf nodes. Chunked blobs are detected via
/// [`ObjectDatabase::read_unless_large`] and added to the result without reading
/// their data — matching the existing pack-walker behavior in
/// `takewhale-server`.
///
/// # Sniff order (Commit, Tree, Tag, else blob leaf)
///
/// Object bytes carry no self-describing type tag, so each candidate type is
/// tried by attempting a postcard deserialize and checking whether it
/// succeeds. postcard's `from_bytes` requires the *entire* input to be
/// consumed, so an accidental cross-type "successful" parse would need an
/// exact structural and byte-count match between two different types — already
/// an accepted, vanishingly small risk in the pre-existing Commit/Tree
/// ordering. Tag is tried last, after Commit and Tree, for two reasons: (1)
/// it preserves today's behavior for the two hot-path types unchanged, and
/// (2) if a collision were ever to occur, resolving in favor of Commit/Tree
/// over Tag is the safer default (those are integrity-critical for the
/// entire history graph; a tag is leaf metadata pointing *at* history).
///
/// # Leniency
///
/// OIDs that cannot be read from the ODB are skipped silently. This is
/// intentional: the server receives `have` OIDs from remote clients and must
/// tolerate stale or unknown values without erroring the entire fetch.
pub async fn walk_reachable<I>(
    odb: &ObjectDatabase,
    roots: I,
    stop_at: &HashSet<Oid>,
) -> anyhow::Result<HashSet<Oid>>
where
    I: IntoIterator<Item = Oid>,
{
    let mut visited: HashSet<Oid> = HashSet::new();
    let mut queue: VecDeque<Oid> = VecDeque::new();

    for oid in roots {
        if stop_at.contains(&oid) || !visited.insert(oid) {
            continue;
        }
        queue.push_back(oid);
    }

    while let Some(oid) = queue.pop_front() {
        // Lenient read: unknown OIDs (stale haves, corrupted state) are
        // simply not expanded. They remain in `visited` so the caller sees
        // they were "reached".
        //
        // This leniency is correct **only** because every caller of this
        // function walks the *have* side, where a client may legitimately
        // name objects that do not exist. The want side must not share it:
        // skipping an unreadable object there drops it and its whole subtree
        // from the pack while still answering 200, which manufactured silent
        // partial clones (see `collect_objects_bfs`, which now hard-errors).
        // If a want-side caller is ever added here, it needs a strict mode.
        //
        // Large blobs (chunked, or a sized `deltas/` difference) are leaves
        // that are never reassembled; `read_unless_large` answers that with
        // the same probes a plain `read` makes, so ordinary objects cost no
        // extra request.
        let data = match odb.read_unless_large(&oid).await {
            Ok(Some(data)) => data,
            Ok(None) | Err(_) => continue,
        };

        // Try commit, then tree, then tag, then fall through as blob (leaf).
        if let Ok(commit) = Commit::deserialize(&data) {
            enqueue(commit.tree, stop_at, &mut visited, &mut queue);
            for parent in commit.parents {
                enqueue(parent, stop_at, &mut visited, &mut queue);
            }
            continue;
        }

        if let Ok(tree) = Tree::deserialize(&data) {
            for entry in tree.iter() {
                enqueue(entry.oid, stop_at, &mut visited, &mut queue);
            }
            continue;
        }

        if let Ok(tag) = Tag::deserialize(&data) {
            enqueue(tag.target, stop_at, &mut visited, &mut queue);
            continue;
        }

        // Blob: leaf node, already inserted when enqueued.
    }

    Ok(visited)
}

/// Map each blob version to the next newer version of the same path, for
/// reverse-delta repacking (old version stored as a delta against the next
/// newer one).
///
/// Walks commits from `tips` (commit or tag oids; tags are peeled) and, for
/// every parent-to-child edge, diffs the two trees by path, descending only
/// into subtrees whose oids differ. A path present in both with different
/// blobs yields `parent_blob -> child_blob`; the first insert wins, so the
/// result is a function. Renames are not linked.
///
/// Deterministic: tips are sorted, and each commit's parents are visited in
/// oid order, so one history always yields one map. Every blob reachable in a
/// tip tree is removed as a key, so each tip version stays stored whole.
///
/// Strict, unlike [`walk_reachable`]: an unreadable commit or tree is an
/// error and the caller skips delta repacking rather than guessing.
pub async fn next_newer_versions(
    odb: &ObjectDatabase,
    tips: &[Oid],
) -> anyhow::Result<HashMap<Oid, Oid>> {
    let mut tip_commits: Vec<Oid> = Vec::new();
    for tip in tips {
        tip_commits.extend(peel_to_commit(odb, *tip).await?);
    }
    tip_commits.sort();
    tip_commits.dedup();
    let mut tip_trees: Vec<Oid> = Vec::new();
    for c in &tip_commits {
        tip_trees.push(Commit::read(odb, c).await?.tree);
    }

    let mut map: HashMap<Oid, Oid> = HashMap::new();
    let mut seen: HashSet<Oid> = tip_commits.iter().copied().collect();
    let mut queue: VecDeque<Oid> = tip_commits.into();
    while let Some(oid) = queue.pop_front() {
        let commit = Commit::read(odb, &oid).await?;
        let mut parents = commit.parents.clone();
        parents.sort();
        for parent_oid in parents {
            let parent = Commit::read(odb, &parent_oid).await?;
            diff_trees(odb, parent.tree, commit.tree, &mut map).await?;
            if seen.insert(parent_oid) {
                queue.push_back(parent_oid);
            }
        }
    }

    // Tip versions stay full: drop any key that is a blob in a tip tree.
    let mut tip_blobs: HashSet<Oid> = HashSet::new();
    let mut seen_trees: HashSet<Oid> = HashSet::new();
    let mut stack = tip_trees;
    while let Some(t) = stack.pop() {
        if !seen_trees.insert(t) {
            continue;
        }
        for e in Tree::read(odb, &t).await?.iter() {
            if e.is_tree() {
                stack.push(e.oid);
            } else {
                tip_blobs.insert(e.oid);
            }
        }
    }
    map.retain(|k, _| !tip_blobs.contains(k));
    Ok(map)
}

/// Follow tags to a commit. `None` for a tag whose target is not a commit.
async fn peel_to_commit(odb: &ObjectDatabase, mut oid: Oid) -> anyhow::Result<Option<Oid>> {
    for _ in 0..16 {
        let data = odb.read(&oid).await?;
        if Commit::deserialize(&data).is_ok() {
            return Ok(Some(oid));
        }
        match Tag::deserialize(&data) {
            Ok(tag) => oid = tag.target,
            Err(_) => return Ok(None),
        }
    }
    anyhow::bail!("tag chain too deep at {oid}")
}

/// Record `parent_blob -> child_blob` for every path whose blob changed,
/// descending only into directories whose oids differ.
async fn diff_trees(
    odb: &ObjectDatabase,
    parent: Oid,
    child: Oid,
    map: &mut HashMap<Oid, Oid>,
) -> anyhow::Result<()> {
    let mut pending = vec![(parent, child)];
    while let Some((p, c)) = pending.pop() {
        if p == c {
            continue;
        }
        let (pt, ct) = (Tree::read(odb, &p).await?, Tree::read(odb, &c).await?);
        for (name, pe) in &pt.entries {
            let Some(ce) = ct.entries.get(name) else {
                continue;
            };
            if pe.oid == ce.oid {
                continue;
            }
            match (pe.is_tree(), ce.is_tree()) {
                (true, true) => pending.push((pe.oid, ce.oid)),
                (false, false) => {
                    map.entry(pe.oid).or_insert(ce.oid);
                }
                _ => {}
            }
        }
    }
    Ok(())
}

#[inline]
fn enqueue(
    oid: Oid,
    stop_at: &HashSet<Oid>,
    visited: &mut HashSet<Oid>,
    queue: &mut VecDeque<Oid>,
) {
    if stop_at.contains(&oid) {
        return;
    }
    if visited.insert(oid) {
        queue.push_back(oid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileMode, ObjectType, Signature, TreeEntry};
    use std::sync::Arc;
    use takewhale_storage::{LocalBackend, StorageBackend};
    use tempfile::TempDir;

    async fn make_odb() -> (TempDir, ObjectDatabase) {
        let tmp = TempDir::new().unwrap();
        let storage: Arc<dyn StorageBackend> =
            Arc::new(LocalBackend::new(tmp.path()).await.unwrap());
        let odb = ObjectDatabase::new(storage, 100);
        (tmp, odb)
    }

    // Build a tiny linear history: root blob → tree → commit.
    async fn write_commit(
        odb: &ObjectDatabase,
        content: &[u8],
        filename: &str,
        parents: Vec<Oid>,
    ) -> (Oid, Oid, Oid) {
        let blob = odb.write(ObjectType::Blob, content).await.unwrap();
        let mut tree = Tree::new();
        tree.add_entry(TreeEntry::new(
            filename.to_string(),
            FileMode::Regular,
            blob,
        ));
        let tree_oid = tree.write(odb).await.unwrap();
        let author = Signature::now("t".to_string(), "t@e".to_string());
        let mut commit = Commit::new(tree_oid, author.clone(), author, "msg".to_string());
        commit.parents = parents;
        let commit_oid = commit.write(odb).await.unwrap();
        (commit_oid, tree_oid, blob)
    }

    #[tokio::test]
    async fn walks_full_closure_when_stop_empty() {
        let (_tmp, odb) = make_odb().await;
        let (c1, t1, b1) = write_commit(&odb, b"v1", "a.txt", vec![]).await;

        let visited = walk_reachable(&odb, [c1], &HashSet::new()).await.unwrap();
        assert_eq!(visited.len(), 3);
        assert!(visited.contains(&c1));
        assert!(visited.contains(&t1));
        assert!(visited.contains(&b1));
    }

    #[tokio::test]
    async fn stop_at_prunes_subtree() {
        // c2 -> c1 ; walk from c2 with stop={c1} should visit only c2 + t2 + b2.
        let (_tmp, odb) = make_odb().await;
        let (c1, _t1, _b1) = write_commit(&odb, b"v1", "a.txt", vec![]).await;
        let (c2, t2, b2) = write_commit(&odb, b"v2", "b.txt", vec![c1]).await;

        let mut stop = HashSet::new();
        stop.insert(c1);

        let visited = walk_reachable(&odb, [c2], &stop).await.unwrap();
        assert_eq!(visited.len(), 3, "expected c2+t2+b2, got {:?}", visited);
        assert!(visited.contains(&c2));
        assert!(visited.contains(&t2));
        assert!(visited.contains(&b2));
        assert!(!visited.contains(&c1));
    }

    #[tokio::test]
    async fn stop_at_prunes_shared_blob() {
        // Two commits sharing the same blob (by content hash). If the shared
        // blob is in stop_at, it must be excluded from the result set.
        let (_tmp, odb) = make_odb().await;
        let (c1, _t1, b_shared) = write_commit(&odb, b"shared", "a.txt", vec![]).await;

        let mut stop = HashSet::new();
        stop.insert(b_shared);

        let visited = walk_reachable(&odb, [c1], &stop).await.unwrap();
        assert!(!visited.contains(&b_shared));
        assert!(visited.contains(&c1));
    }

    #[tokio::test]
    async fn unknown_root_is_lenient() {
        let (_tmp, odb) = make_odb().await;
        let fake = Oid::hash(b"definitely-not-in-odb");

        let visited = walk_reachable(&odb, [fake], &HashSet::new()).await.unwrap();
        // The fake OID is still marked as visited (we tried); it just has no
        // children to expand. No error is returned — this is the point.
        assert_eq!(visited.len(), 1);
        assert!(visited.contains(&fake));
    }

    #[tokio::test]
    async fn diamond_history_visits_tree_once() {
        // c3 -> c1, c2 -> c1 ; shared tree and blob should appear exactly once.
        let (_tmp, odb) = make_odb().await;
        let (c1, t1, b1) = write_commit(&odb, b"v1", "a.txt", vec![]).await;

        // c2 branches off c1 with a new file (new tree, new blob).
        let (c2, _t2, _b2) = write_commit(&odb, b"v2", "b.txt", vec![c1]).await;

        // c3 is a merge of c1 and c2 — reuses t1's tree (same content), so
        // traversal must dedupe.
        let author = Signature::now("t".to_string(), "t@e".to_string());
        let mut merge_commit = Commit::new(t1, author.clone(), author, "merge".to_string());
        merge_commit.parents = vec![c1, c2];
        let c3 = merge_commit.write(&odb).await.unwrap();

        let visited = walk_reachable(&odb, [c3], &HashSet::new()).await.unwrap();
        // Expected: {c1, c2, c3, t1, t2, b1, b2} = 7 objects, each once.
        assert_eq!(visited.len(), 7, "got {:?}", visited);
        assert!(visited.contains(&c1));
        assert!(visited.contains(&c2));
        assert!(visited.contains(&c3));
        assert!(visited.contains(&t1));
        assert!(visited.contains(&b1));
    }

    #[tokio::test]
    async fn walk_reachable_from_annotated_tag_visits_target_closure() {
        // Regression for the M3-review-flagged gap: walking from a Tag OID
        // must walk THROUGH the tag to its target's full closure, not treat
        // the tag as an opaque blob leaf.
        let (_tmp, odb) = make_odb().await;
        let (c1, t1, b1) = write_commit(&odb, b"v1", "a.txt", vec![]).await;

        let author = Signature::now("t".to_string(), "t@e".to_string());
        let tag = crate::Tag::new(
            c1,
            crate::ObjectType::Commit,
            "v1.0.0".to_string(),
            author,
            "release".to_string(),
        );
        let tag_oid = tag.write(&odb).await.unwrap();

        // Pre-walk sanity: verify the tag round-trips through the ODB. If this
        // fails, the walker would silently treat the tag as a blob leaf (the
        // leniency path), masking the real cause.
        let tag_data = odb
            .read(&tag_oid)
            .await
            .expect("tag must be readable from ODB");
        let tag_rt =
            crate::Tag::deserialize(&tag_data).expect("tag bytes must round-trip through postcard");
        assert_eq!(tag_rt.target, c1, "round-tripped tag must point at c1");

        let visited = walk_reachable(&odb, [tag_oid], &HashSet::new())
            .await
            .unwrap();
        assert_eq!(visited.len(), 4, "expected tag+c1+t1+b1, got {:?}", visited);
        assert!(visited.contains(&tag_oid));
        assert!(visited.contains(&c1));
        assert!(visited.contains(&t1));
        assert!(visited.contains(&b1));
    }

    // ---- next_newer_versions ----

    /// Commit a snapshot of `files` (`"d/x"` puts `x` in subdirectory `d`).
    /// Returns the commit and each file's blob oid, in input order.
    async fn commit_files(
        odb: &ObjectDatabase,
        files: &[(&str, &[u8])],
        parents: Vec<Oid>,
    ) -> (Oid, Vec<Oid>) {
        let mut blobs = Vec::new();
        let mut root = Tree::new();
        let mut dirs: std::collections::BTreeMap<String, Tree> = Default::default();
        for (path, content) in files {
            let blob = odb.write(ObjectType::Blob, content).await.unwrap();
            blobs.push(blob);
            match path.split_once('/') {
                Some((dir, name)) => dirs
                    .entry(dir.to_string())
                    .or_default()
                    .add_entry(TreeEntry::new(name.to_string(), FileMode::Regular, blob)),
                None => root.add_entry(TreeEntry::new(path.to_string(), FileMode::Regular, blob)),
            }
        }
        for (name, tree) in dirs {
            let oid = tree.write(odb).await.unwrap();
            root.add_entry(TreeEntry::new(name, FileMode::Directory, oid));
        }
        let tree_oid = root.write(odb).await.unwrap();
        let author = Signature::now("t".to_string(), "t@e".to_string());
        let mut commit = Commit::new(tree_oid, author.clone(), author, "msg".to_string());
        commit.parents = parents;
        (commit.write(odb).await.unwrap(), blobs)
    }

    #[tokio::test]
    async fn next_newer_linear_chain() {
        let (_tmp, odb) = make_odb().await;
        let (c1, b1) = commit_files(&odb, &[("f", b"v1")], vec![]).await;
        let (c2, b2) = commit_files(&odb, &[("f", b"v2")], vec![c1]).await;
        let (c3, b3) = commit_files(&odb, &[("f", b"v3")], vec![c2]).await;
        let map = next_newer_versions(&odb, &[c3]).await.unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map[&b1[0]], b2[0]);
        assert_eq!(map[&b2[0]], b3[0]);
        assert!(!map.contains_key(&b3[0]), "tip blob must stay full");
    }

    #[tokio::test]
    async fn next_newer_revert_no_cycle() {
        let (_tmp, odb) = make_odb().await;
        let (c1, a) = commit_files(&odb, &[("f", b"A")], vec![]).await;
        let (c2, b) = commit_files(&odb, &[("f", b"B")], vec![c1]).await;
        let (c3, _) = commit_files(&odb, &[("f", b"A")], vec![c2]).await;
        let map = next_newer_versions(&odb, &[c3]).await.unwrap();
        assert_eq!(map.len(), 1);
        assert_eq!(map[&b[0]], a[0]);
        assert!(!map.contains_key(&a[0]), "A is at the tip");
    }

    #[tokio::test]
    async fn next_newer_skips_unchanged_subtree() {
        let (_tmp, odb) = make_odb().await;
        let (c1, b1) = commit_files(&odb, &[("d/x", b"X"), ("f", b"1")], vec![]).await;
        let (c2, b2) = commit_files(&odb, &[("d/x", b"X"), ("f", b"2")], vec![c1]).await;
        let map = next_newer_versions(&odb, &[c2]).await.unwrap();
        assert_eq!(map.len(), 1);
        assert_eq!(map[&b1[1]], b2[1]);
    }

    #[tokio::test]
    async fn next_newer_rename_not_linked() {
        let (_tmp, odb) = make_odb().await;
        let (c1, _) = commit_files(&odb, &[("a", b"one")], vec![]).await;
        let (c2, _) = commit_files(&odb, &[("b", b"two")], vec![c1]).await;
        assert!(next_newer_versions(&odb, &[c2]).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn next_newer_merge_deterministic() {
        let (_tmp, odb) = make_odb().await;
        let (c0, b0) = commit_files(&odb, &[("f", b"0")], vec![]).await;
        let (p1, b1) = commit_files(&odb, &[("f", b"1")], vec![c0]).await;
        let (p2, b2) = commit_files(&odb, &[("f", b"2")], vec![c0]).await;
        let (m_a, b3) = commit_files(&odb, &[("f", b"3")], vec![p1, p2]).await;
        let (m_b, _) = commit_files(&odb, &[("f", b"3")], vec![p2, p1]).await;
        assert_ne!(m_a, m_b, "merges differ only in parent order");
        let a = next_newer_versions(&odb, &[m_a]).await.unwrap();
        let b = next_newer_versions(&odb, &[m_b]).await.unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 3, "0 gets one successor, 1 and 2 go to 3");
        assert_eq!(a[&b1[0]], b3[0]);
        assert_eq!(a[&b2[0]], b3[0]);
        // Parents are visited in oid order, so the smaller parent commit
        // reaches the shared base first and wins.
        let winner = if p1 < p2 { b1[0] } else { b2[0] };
        assert_eq!(a[&b0[0]], winner);
    }

    /// Follow every chain to its end; a repeat means a cycle.
    fn assert_acyclic(map: &HashMap<Oid, Oid>) {
        for start in map.keys() {
            let mut seen = HashSet::from([*start]);
            let mut cur = *start;
            while let Some(next) = map.get(&cur) {
                assert!(seen.insert(*next), "cycle through {next}");
                cur = *next;
            }
        }
    }

    #[tokio::test]
    async fn next_newer_two_branches_reverting_to_same_blobs_has_no_cycle() {
        let (_tmp, odb) = make_odb().await;
        // main: X -> Y -> X, side: Y -> X -> Y (disjoint histories).
        let mut tips = Vec::new();
        for versions in [[b"X", b"Y", b"X"], [b"Y", b"X", b"Y"]] {
            let mut parents = vec![];
            for v in versions {
                let (c, _) = commit_files(&odb, &[("f", v.as_slice())], parents).await;
                parents = vec![c];
            }
            tips.push(parents[0]);
        }
        let map = next_newer_versions(&odb, &tips).await.unwrap();
        assert_acyclic(&map);
        // Each blob is the tip of one branch, so neither may be a key.
        assert!(map.is_empty(), "{map:?}");
    }

    #[tokio::test]
    async fn next_newer_tag_tip_stays_full() {
        let (_tmp, odb) = make_odb().await;
        let (c1, b1) = commit_files(&odb, &[("f", b"v1")], vec![]).await;
        let (c2, b2) = commit_files(&odb, &[("f", b"v2")], vec![c1]).await;
        let (c3, b3) = commit_files(&odb, &[("f", b"v3")], vec![c2]).await;
        let author = Signature::now("t".to_string(), "t@e".to_string());
        let tag = crate::Tag::new(
            c1,
            crate::ObjectType::Commit,
            "v1".to_string(),
            author,
            "release".to_string(),
        );
        let tag_oid = tag.write(&odb).await.unwrap();
        let map = next_newer_versions(&odb, &[c3, tag_oid]).await.unwrap();
        assert!(!map.contains_key(&b1[0]), "the tagged version stays full");
        assert_eq!(map[&b2[0]], b3[0]);
        assert_eq!(map.len(), 1);
    }

    #[tokio::test]
    async fn next_newer_unreadable_commit_errors() {
        let (_tmp, odb) = make_odb().await;
        let missing = Oid::hash(b"no such commit");
        assert!(next_newer_versions(&odb, &[missing]).await.is_err());
        let (c1, _) = commit_files(&odb, &[("f", b"v1")], vec![]).await;
        let (c2, _) = commit_files(&odb, &[("f", b"v2")], vec![missing, c1]).await;
        assert!(
            next_newer_versions(&odb, &[c2]).await.is_err(),
            "missing parent"
        );
    }

    /// A commit whose tree holds a blob stored as a `deltas/` difference, over
    /// a counting store. Returns (commit, converted blob, store).
    async fn converted_blob_commit() -> (
        ObjectDatabase,
        Oid,
        Oid,
        Arc<takewhale_storage::mock::GetCountingBackend>,
    ) {
        use takewhale_storage::mock::{GetCountingBackend, MockBackend};
        let counting = Arc::new(GetCountingBackend::new(Arc::new(MockBackend::new())));
        let odb = ObjectDatabase::with_optimizations(
            counting.clone(),
            100,
            Some(crate::ChunkStrategy::Fixed { size: 256 * 1024 }),
            false,
            0,
        );
        let base: Vec<u8> = (0..1_500_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut target = base.clone();
        target[100..200].fill(3);
        let base_oid = odb
            .write_chunked(ObjectType::Blob, &base, "c.bin")
            .await
            .unwrap();
        let blob = odb
            .write_chunked(ObjectType::Blob, &target, "c.bin")
            .await
            .unwrap();
        odb.store_chunked_as_prefix_delta(&blob, &base_oid, 1, u64::MAX)
            .await
            .unwrap()
            .expect("converted");
        let mut tree = Tree::new();
        tree.add_entry(TreeEntry::new("c.bin".into(), FileMode::Regular, blob));
        let tree_oid = tree.write(&odb).await.unwrap();
        let author = Signature::now("t".to_string(), "t@e".to_string());
        let commit = Commit::new(tree_oid, author.clone(), author, "m".to_string());
        let commit_oid = commit.write(&odb).await.unwrap();
        odb.invalidate_cache(&blob).await;
        counting.reset();
        (odb, commit_oid, blob, counting)
    }

    #[tokio::test]
    async fn walk_reachable_does_not_read_converted_blob() {
        let (odb, commit, blob, counting) = converted_blob_commit().await;
        let visited = walk_reachable(&odb, [commit], &HashSet::new())
            .await
            .unwrap();
        assert!(visited.contains(&blob));
        assert_eq!(counting.gets_of(&format!("deltas/{}", blob.to_hex())), 0);
    }

    /// `gc` regenerates bitmaps through `ReachabilityBitmap::generate`, which
    /// walks with `walk_reachable`.
    #[tokio::test]
    async fn bitmap_regen_does_not_decode_converted() {
        let (odb, commit, blob, counting) = converted_blob_commit().await;
        let bitmap = crate::ReachabilityBitmap::generate(&odb, commit)
            .await
            .unwrap();
        assert!(bitmap.to_oid_set().contains(&blob));
        assert_eq!(counting.gets_of(&format!("deltas/{}", blob.to_hex())), 0);
    }
}
