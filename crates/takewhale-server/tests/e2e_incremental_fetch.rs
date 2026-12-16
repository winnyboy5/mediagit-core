// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! End-to-end tests verifying that pack negotiation actually ships a delta.
//!
//! The whole point of the `have` plumbing is that the server stops walking
//! at objects the client already has. These tests drive the protocol
//! directly via `ProtocolClient::download_pack_streaming` rather than
//! through the CLI, so the assertions stay tight on the server's pack
//! contents rather than on CLI output.

use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::net::TcpListener;

use takewhale_protocol::ProtocolClient;
use takewhale_storage::{LocalBackend, StorageBackend};
use takewhale_versioning::{
    Commit, FileMode, ObjectDatabase, ObjectType, Oid, Ref, RefDatabase, Signature, Tree, TreeEntry,
};

async fn start_test_server(repos_dir: PathBuf) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{}", addr);

    let state = Arc::new(takewhale_server::AppState::new(repos_dir.clone()));
    let app = takewhale_server::create_router(state);
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // Give the server a moment to bind before the first request
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

    (base_url, handle)
}

async fn open_odb(takewhale_dir: &std::path::Path) -> ObjectDatabase {
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalBackend::new(takewhale_dir).await.unwrap());
    ObjectDatabase::new(storage, 100)
}

/// Like `open_odb`, but for repos that will be *served* by `start_test_server`:
/// the production server wraps its storage backend in `NamespacedBackend`
/// (layout v2), namespaced by the sanitized repo-directory basename (these
/// test repos carry no config.toml, so the server falls back to that
/// default — see `takewhale-server/src/handlers/mod.rs::resolve_repo_namespace`).
/// Seeding data through a *raw* `LocalBackend` here would write objects at a
/// different physical path than the server later reads them from.
async fn open_server_odb(repo_root: &std::path::Path) -> ObjectDatabase {
    let takewhale_dir = repo_root.join(".takewhale");
    let inner: Arc<dyn StorageBackend> = Arc::new(LocalBackend::new(&takewhale_dir).await.unwrap());
    let ns = takewhale_storage::sanitize_namespace(
        &repo_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    let namespaced = takewhale_storage::NamespacedBackend::new(inner, ns).unwrap();
    // Namespace-collision guard (M2): persist repo_id via config.toml before
    // the marker, so the server's later `build_storage_backend` resolves the
    // same repo_id instead of generating a different one and hard-erroring.
    // Reuse an existing repo_id if already present (this helper may be
    // called more than once against the same repo_root).
    let mut config = takewhale_config::Config::load(repo_root).await.unwrap();
    let repo_id = match &config.repo_id {
        Some(id) if !id.trim().is_empty() => id.clone(),
        _ => {
            let id = takewhale_storage::generate_repo_id();
            config.repo_id = Some(id.clone());
            config.save(repo_root).unwrap();
            id
        }
    };
    // Write the LAYOUT marker while the store is still empty — see
    // `e2e_push_pull.rs::open_storage` for why this is required.
    takewhale_storage::check_or_write_layout_marker(
        &namespaced,
        takewhale_config::CURRENT_LAYOUT_VERSION,
        &repo_id,
    )
    .await
    .unwrap();
    let storage: Arc<dyn StorageBackend> = Arc::new(namespaced);
    ObjectDatabase::new(storage, 100)
}

/// Create a commit with a new blob and single-file tree on top of `parent`.
/// Returns `(commit_oid, tree_oid, blob_oid)`.
async fn commit_with_file(
    odb: &ObjectDatabase,
    content: &[u8],
    filename: &str,
    parent: Option<Oid>,
) -> (Oid, Oid, Oid) {
    let blob_oid = odb.write(ObjectType::Blob, content).await.unwrap();
    let mut tree = Tree::new();
    tree.add_entry(TreeEntry::new(
        filename.to_string(),
        FileMode::Regular,
        blob_oid,
    ));
    let tree_oid = tree.write(odb).await.unwrap();

    let author = Signature::now("Test".to_string(), "t@e".to_string());
    let mut commit = Commit::new(tree_oid, author.clone(), author, "msg".to_string());
    if let Some(p) = parent {
        commit.parents.push(p);
    }
    let commit_oid = commit.write(odb).await.unwrap();
    (commit_oid, tree_oid, blob_oid)
}

/// End-to-end: second fetch with a valid `have` must ship only the delta
/// and not the whole history, and a fetch where `have` already covers `want`
/// must ship nothing at all.
///
/// This is the regression test for the bug where the server was ignoring the
/// `have` field and always sending a full pack.
#[tokio::test]
async fn incremental_fetch_sends_only_delta() {
    // ---------- set up a server repo with a single commit C1 ----------
    let server_temp = TempDir::new().unwrap();
    let server_repos = server_temp.path().join("repos");
    let server_repo = server_repos.join("delta-repo");
    let server_takewhale = server_repo.join(".takewhale");
    tokio::fs::create_dir_all(server_takewhale.join("objects"))
        .await
        .unwrap();
    tokio::fs::create_dir_all(server_takewhale.join("refs/heads"))
        .await
        .unwrap();

    let server_odb = open_server_odb(&server_repo).await;
    let (c1, t1, b1) = commit_with_file(&server_odb, b"v1", "a.txt", None).await;

    let refdb = RefDatabase::new(server_takewhale.clone());
    refdb
        .write(&Ref::new_direct("refs/heads/main".to_string(), c1))
        .await
        .unwrap();

    let (base_url, _server_handle) = start_test_server(server_repos.clone()).await;
    let client = ProtocolClient::new(format!("{}/delta-repo", base_url));

    // ---------- 1. Cold fetch (have=[]): must receive {C1, T1, B1} ----------
    let cold_temp = TempDir::new().unwrap();
    let cold_takewhale = cold_temp.path().join(".takewhale");
    tokio::fs::create_dir_all(cold_takewhale.join("objects"))
        .await
        .unwrap();
    let cold_odb = open_odb(&cold_takewhale).await;

    client
        .download_pack_streaming(&cold_odb, vec![c1.to_hex()], vec![])
        .await
        .expect("cold fetch");

    assert!(cold_odb.read(&c1).await.is_ok(), "cold fetch missing c1");
    assert!(cold_odb.read(&t1).await.is_ok(), "cold fetch missing t1");
    assert!(cold_odb.read(&b1).await.is_ok(), "cold fetch missing b1");

    // ---------- extend server history with C2 on top of C1 ----------
    let (c2, t2, b2) = commit_with_file(&server_odb, b"v2", "b.txt", Some(c1)).await;
    refdb
        .write(&Ref::new_direct("refs/heads/main".to_string(), c2))
        .await
        .unwrap();

    // ---------- 2. Incremental fetch (have=[C1]): must ONLY add C2/T2/B2 ----------
    // Use a FRESH ODB so we can directly count which objects were written.
    let delta_temp = TempDir::new().unwrap();
    let delta_takewhale = delta_temp.path().join(".takewhale");
    tokio::fs::create_dir_all(delta_takewhale.join("objects"))
        .await
        .unwrap();
    let delta_odb = open_odb(&delta_takewhale).await;

    client
        .download_pack_streaming(&delta_odb, vec![c2.to_hex()], vec![c1.to_hex()])
        .await
        .expect("incremental fetch");

    // The pack must contain C2/T2/B2 (client needs them to reconstruct C2)...
    assert!(delta_odb.read(&c2).await.is_ok(), "delta fetch missing c2");
    assert!(delta_odb.read(&t2).await.is_ok(), "delta fetch missing t2");
    assert!(delta_odb.read(&b2).await.is_ok(), "delta fetch missing b2");

    // ...and MUST NOT contain C1/T1/B1 — that's the whole point of negotiation.
    assert!(
        delta_odb.read(&c1).await.is_err(),
        "delta fetch wrongly included c1 (have cutoff failed)"
    );
    assert!(
        delta_odb.read(&t1).await.is_err(),
        "delta fetch wrongly included t1 (have cutoff failed)"
    );
    assert!(
        delta_odb.read(&b1).await.is_err(),
        "delta fetch wrongly included b1 (have cutoff failed)"
    );

    // ---------- 3. Up-to-date fetch (have=[C2], want=[C2]) ships nothing ----------
    let noop_temp = TempDir::new().unwrap();
    let noop_takewhale = noop_temp.path().join(".takewhale");
    tokio::fs::create_dir_all(noop_takewhale.join("objects"))
        .await
        .unwrap();
    let noop_odb = open_odb(&noop_takewhale).await;

    client
        .download_pack_streaming(&noop_odb, vec![c2.to_hex()], vec![c2.to_hex()])
        .await
        .expect("no-op fetch must not error");

    assert!(
        noop_odb.read(&c2).await.is_err(),
        "up-to-date fetch wrongly re-sent c2"
    );
    assert!(
        noop_odb.read(&c1).await.is_err(),
        "up-to-date fetch wrongly re-sent c1"
    );
}

/// Stale / unknown `have` OIDs must be tolerated: the walker skips them
/// silently and the fetch still succeeds. This protects against corrupted
/// local state or clients racing with server-side GC.
#[tokio::test]
async fn unknown_have_oids_do_not_break_fetch() {
    let server_temp = TempDir::new().unwrap();
    let server_repos = server_temp.path().join("repos");
    let server_repo = server_repos.join("unknown-have-repo");
    let server_takewhale = server_repo.join(".takewhale");
    tokio::fs::create_dir_all(server_takewhale.join("objects"))
        .await
        .unwrap();
    tokio::fs::create_dir_all(server_takewhale.join("refs/heads"))
        .await
        .unwrap();

    let server_odb = open_server_odb(&server_repo).await;
    let (c1, _t1, _b1) = commit_with_file(&server_odb, b"v1", "a.txt", None).await;
    RefDatabase::new(server_takewhale.clone())
        .write(&Ref::new_direct("refs/heads/main".to_string(), c1))
        .await
        .unwrap();

    let (base_url, _server_handle) = start_test_server(server_repos.clone()).await;
    let client = ProtocolClient::new(format!("{}/unknown-have-repo", base_url));

    let fresh_temp = TempDir::new().unwrap();
    let fresh_takewhale = fresh_temp.path().join(".takewhale");
    tokio::fs::create_dir_all(fresh_takewhale.join("objects"))
        .await
        .unwrap();
    let fresh_odb = open_odb(&fresh_takewhale).await;

    // Fabricate a have OID the server has never seen.
    let stale = Oid::hash(b"nonexistent-have-from-stale-client");

    client
        .download_pack_streaming(&fresh_odb, vec![c1.to_hex()], vec![stale.to_hex()])
        .await
        .expect("stale have must not break fetch");

    assert!(
        fresh_odb.read(&c1).await.is_ok(),
        "fetch with stale have must still deliver wanted objects"
    );
}
