// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

// Regression test for BUG-V10-MERGE-PARTIAL
// When merge produces conflicts, workdir must get conflict markers + clean additions staged.

use mediagit_storage::mock::MockBackend;
use mediagit_versioning::{
    Conflict, ConflictSide, ConflictType, FileMode, Index, MergeResult, MergeStrategy,
    ObjectDatabase, ObjectType, Oid, Tree, TreeEntry, apply_merge_to_workdir,
};
use std::sync::Arc;
use tempfile::TempDir;

fn create_test_odb() -> Arc<ObjectDatabase> {
    let storage = Arc::new(MockBackend::new());
    Arc::new(ObjectDatabase::new(storage, 100))
}

async fn write_blob(odb: &Arc<ObjectDatabase>, content: &[u8]) -> Oid {
    odb.write(ObjectType::Blob, content).await.unwrap()
}

async fn create_tree_with_entries(
    odb: &Arc<ObjectDatabase>,
    entries: Vec<(&str, &[u8])>,
) -> (Tree, Oid) {
    let mut tree = Tree::new();
    for (name, content) in entries {
        let oid = write_blob(odb, content).await;
        let entry = TreeEntry::new(name.to_string(), FileMode::Regular, oid);
        tree.add_entry(entry);
    }
    let oid = tree.write(odb).await.unwrap();
    (tree, oid)
}

#[tokio::test]
async fn merge_conflict_writes_markers_and_stages_clean_paths() {
    let odb = create_test_odb();
    let tmpdir = TempDir::new().unwrap();
    let workdir = tmpdir.path();

    // Create .mediagit directory
    let mediagit_dir = workdir.join(".mediagit");
    std::fs::create_dir_all(&mediagit_dir).unwrap();

    // Base tree: README.md (3 lines) + shared.txt
    let base_readme = b"line1\nbase-line2\nline3\n";
    let base_shared = b"shared content\n";
    let (base_tree, _) = create_tree_with_entries(
        &odb,
        vec![("README.md", base_readme), ("shared.txt", base_shared)],
    )
    .await;

    // Ours tree: README.md line2 changed + a-only.txt added
    let ours_readme = b"line1\nours-line2\nline3\n";
    let ours_aonly = b"a-only content\n";
    let (ours_tree, _) = create_tree_with_entries(
        &odb,
        vec![
            ("README.md", ours_readme),
            ("shared.txt", base_shared),
            ("a-only.txt", ours_aonly),
        ],
    )
    .await;

    // Theirs tree: README.md line2 changed differently + b-only.txt added
    let theirs_readme = b"line1\ntheirs-line2\nline3\n";
    let theirs_bonly = b"b-only content\n";
    let (theirs_tree, _) = create_tree_with_entries(
        &odb,
        vec![
            ("README.md", theirs_readme),
            ("shared.txt", base_shared),
            ("b-only.txt", theirs_bonly),
        ],
    )
    .await;

    // Build conflict entry for README.md
    let base_readme_oid = base_tree.entries.get("README.md").unwrap().oid;
    let ours_readme_oid = ours_tree.entries.get("README.md").unwrap().oid;
    let theirs_readme_oid = theirs_tree.entries.get("README.md").unwrap().oid;

    let conflict = Conflict {
        path: "README.md".to_string(),
        conflict_type: ConflictType::ModifyModify,
        base: Some(ConflictSide {
            oid: base_readme_oid,
            mode: 0o100644,
        }),
        ours: Some(ConflictSide {
            oid: ours_readme_oid,
            mode: 0o100644,
        }),
        theirs: Some(ConflictSide {
            oid: theirs_readme_oid,
            mode: 0o100644,
        }),
    };

    let theirs_tip = Oid::hash(b"theirs-tip-sentinel");
    let orig_head = Oid::hash(b"orig-head-sentinel");

    // The three-way result of the paths that did not conflict.
    let (clean_tree, _) = create_tree_with_entries(
        &odb,
        vec![
            ("shared.txt", base_shared),
            ("a-only.txt", ours_aonly),
            ("b-only.txt", theirs_bonly),
        ],
    )
    .await;

    let merge_result = MergeResult {
        tree_oid: None,
        conflicts: vec![conflict],
        success: false,
        fast_forward: None,
        strategy: MergeStrategy::Recursive,
        clean_tree: Some(clean_tree),
    };

    let mut index = Index::new();

    apply_merge_to_workdir(
        &merge_result,
        &ours_tree,
        &odb,
        workdir,
        &mut index,
        theirs_tip,
        orig_head,
        "Merge branch 'theirs'",
    )
    .await
    .unwrap();

    // (a) README.md has conflict markers
    let readme_content = std::fs::read_to_string(workdir.join("README.md")).unwrap();
    assert!(
        readme_content.contains("<<<<<<< ours"),
        "Missing <<<<<<< ours marker"
    );
    assert!(readme_content.contains("======="), "Missing ======= marker");
    assert!(
        readme_content.contains(">>>>>>> theirs"),
        "Missing >>>>>>> theirs marker"
    );
    assert!(
        readme_content.contains("ours-line2"),
        "Missing ours version of line2"
    );
    assert!(
        readme_content.contains("theirs-line2"),
        "Missing theirs version of line2"
    );

    // (b) b-only.txt written. a-only.txt is ours, so already on disk in real
    // use: the writer leaves it alone.
    assert!(
        !workdir.join("a-only.txt").exists(),
        "a-only.txt is unchanged from ours"
    );
    assert!(
        workdir.join("b-only.txt").exists(),
        "b-only.txt not in workdir"
    );

    // Only the change on top of ours is staged: b-only.txt. a-only.txt is
    // already ours (a continue commits ours with the index on top).
    let a_only_staged = index
        .entries()
        .any(|e| e.path.to_string_lossy() == "a-only.txt");
    let b_only_staged = index
        .entries()
        .any(|e| e.path.to_string_lossy() == "b-only.txt");
    assert!(!a_only_staged, "a-only.txt is unchanged from ours");
    assert!(b_only_staged, "b-only.txt not staged in index");

    // (c) MERGE_HEAD written with theirs_tip OID
    let merge_head_path = mediagit_dir.join("MERGE_HEAD");
    assert!(merge_head_path.exists(), "MERGE_HEAD not written");
    let merge_head_content = std::fs::read_to_string(&merge_head_path).unwrap();
    assert_eq!(
        merge_head_content.trim(),
        theirs_tip.to_hex(),
        "MERGE_HEAD content mismatch"
    );

    // (d) MERGE_MSG and ORIG_HEAD exist
    assert!(
        mediagit_dir.join("MERGE_MSG").exists(),
        "MERGE_MSG not written"
    );
    assert!(
        mediagit_dir.join("ORIG_HEAD").exists(),
        "ORIG_HEAD not written"
    );

    let orig_head_content = std::fs::read_to_string(mediagit_dir.join("ORIG_HEAD")).unwrap();
    assert_eq!(
        orig_head_content.trim(),
        orig_head.to_hex(),
        "ORIG_HEAD content mismatch"
    );
}

/// Chunked blobs must never be reassembled in RAM by merge: clean paths stream
/// to disk and a chunked conflict is treated as binary without being loaded.
/// `read()` bumps a cache hit-or-miss counter on every call, so a zero delta
/// proves the whole-object path was not taken.
#[tokio::test]
async fn merge_of_chunked_blobs_does_not_use_whole_object_read() {
    use mediagit_versioning::ChunkStrategy;

    let odb = Arc::new(ObjectDatabase::with_optimizations(
        Arc::new(MockBackend::new()),
        100,
        Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
        false,
        0,
    ));
    let tmpdir = TempDir::new().unwrap();
    let workdir = tmpdir.path();
    std::fs::create_dir_all(workdir.join(".mediagit")).unwrap();

    let mk = |seed: usize| -> Vec<u8> {
        (0..2 * 1024 * 1024)
            .map(|i| ((i * seed) % 251) as u8)
            .collect()
    };
    let (ours_data, theirs_data, clean_data) = (mk(3), mk(5), mk(7));
    let mut oids = Vec::new();
    for (data, name) in [
        (&ours_data, "c.bin"),
        (&theirs_data, "c.bin"),
        (&clean_data, "clean.bin"),
    ] {
        let oid = odb
            .write_chunked(ObjectType::Blob, data, name)
            .await
            .unwrap();
        assert!(odb.is_chunked(&oid).await.unwrap(), "fixture must chunk");
        oids.push(oid);
    }

    let mut ours_tree = Tree::new();
    ours_tree.add_entry(TreeEntry::new("c.bin".into(), FileMode::Regular, oids[0]));
    let mut clean_tree = Tree::new();
    clean_tree.add_entry(TreeEntry::new(
        "clean.bin".into(),
        FileMode::Regular,
        oids[2],
    ));

    let side = |oid| ConflictSide {
        oid,
        mode: 0o100644,
    };
    let merge_result = MergeResult {
        tree_oid: None,
        conflicts: vec![Conflict {
            path: "c.bin".to_string(),
            conflict_type: ConflictType::ModifyModify,
            base: None,
            ours: Some(side(oids[0])),
            theirs: Some(side(oids[1])),
        }],
        success: false,
        fast_forward: None,
        strategy: MergeStrategy::Recursive,
        clean_tree: Some(clean_tree),
    };

    let before = odb.metrics().await;
    let mut index = Index::new();
    apply_merge_to_workdir(
        &merge_result,
        &ours_tree,
        &odb,
        workdir,
        &mut index,
        Oid::hash(b"theirs-tip"),
        Oid::hash(b"orig-head"),
        "Merge branch 'theirs'",
    )
    .await
    .unwrap();
    let after = odb.metrics().await;

    assert_eq!(
        (after.cache_hits - before.cache_hits) + (after.cache_misses - before.cache_misses),
        0,
        "merge called odb.read() on a chunked blob"
    );
    assert_eq!(
        std::fs::read(workdir.join("clean.bin")).unwrap(),
        clean_data
    );
    // Binary conflict: ours written verbatim, no text markers.
    assert_eq!(std::fs::read(workdir.join("c.bin")).unwrap(), ours_data);
}

/// Same 3-way binary conflict with a chunked side and with a side stored as a
/// `deltas/` difference: same files, and neither side reads a blob whole.
#[tokio::test]
async fn merge_with_converted_base_matches_chunked() {
    use mediagit_versioning::ChunkStrategy;

    let mk = |seed: usize| -> Vec<u8> {
        (0..2 * 1024 * 1024)
            .map(|i| ((i * seed) % 251) as u8)
            .collect()
    };
    let (ours_data, theirs_data) = (mk(3), mk(5));
    let mut base_data = ours_data.clone();
    base_data[1000..1064].fill(9);

    let mut outputs = Vec::new();
    for convert in [false, true] {
        let storage = Arc::new(MockBackend::new());
        let odb = Arc::new(ObjectDatabase::with_optimizations(
            storage.clone(),
            100,
            Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
            false,
            0,
        ));
        let mut oids = Vec::new();
        for data in [&ours_data, &theirs_data, &base_data] {
            oids.push(
                odb.write_chunked(ObjectType::Blob, data, "c.bin")
                    .await
                    .unwrap(),
            );
        }
        if convert {
            use mediagit_storage::StorageBackend;
            let converted = odb
                .put_sized_prefix_delta_for_test(&oids[0], &theirs_data)
                .await
                .unwrap();
            assert_eq!(converted, oids[1]);
            storage
                .delete(&format!("manifests/{}", oids[1].to_hex()))
                .await
                .unwrap();
            assert!(odb.is_large_blob(&oids[1]).await.unwrap());
            assert!(!odb.is_chunked(&oids[1]).await.unwrap());
        }
        let tmpdir = TempDir::new().unwrap();
        let workdir = tmpdir.path();
        std::fs::create_dir_all(workdir.join(".mediagit")).unwrap();
        let mut ours_tree = Tree::new();
        ours_tree.add_entry(TreeEntry::new("c.bin".into(), FileMode::Regular, oids[0]));
        let side = |oid| ConflictSide {
            oid,
            mode: 0o100644,
        };
        let merge_result = MergeResult {
            tree_oid: None,
            conflicts: vec![Conflict {
                path: "c.bin".to_string(),
                conflict_type: ConflictType::ModifyModify,
                base: Some(side(oids[2])),
                ours: Some(side(oids[0])),
                theirs: Some(side(oids[1])),
            }],
            success: false,
            fast_forward: None,
            strategy: MergeStrategy::Recursive,
            clean_tree: Some(Tree::new()),
        };
        let before = odb.metrics().await;
        let mut index = Index::new();
        apply_merge_to_workdir(
            &merge_result,
            &ours_tree,
            &odb,
            workdir,
            &mut index,
            Oid::hash(b"theirs-tip"),
            Oid::hash(b"orig-head"),
            "Merge branch 'theirs'",
        )
        .await
        .unwrap();
        let after = odb.metrics().await;
        assert_eq!(
            (after.cache_hits - before.cache_hits) + (after.cache_misses - before.cache_misses),
            0,
            "convert={convert}: merge called odb.read() on a large blob"
        );
        let out = std::fs::read(workdir.join("c.bin")).unwrap();
        assert_eq!(Oid::hash(&out), oids[0], "ours written byte-exact");
        outputs.push(out);
    }
    assert_eq!(outputs[0], outputs[1]);
}
