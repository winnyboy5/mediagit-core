// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #154 (1/4): the server leaves large media out of a history download when
//! the client asks for the `large` filter.
//!
//! "Large" keeps the meaning it already has in the object database
//! (`ObjectDatabase::is_large_blob`): a blob stored in chunks (a manifest) or
//! as a sized difference (`deltas/<oid>.meta` with `:size:`). A filtered pack
//! carries every commit, tree and small blob, and none of those large blobs
//! unless the client named one as a want. An unfiltered download is exactly
//! what it was before.

use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::net::TcpListener;

use takewhale_protocol::ProtocolClient;
use takewhale_storage::{LocalBackend, StorageBackend};
use takewhale_versioning::{
    ChunkStrategy, Commit, FileMode, ObjectDatabase, ObjectType, Oid, Ref, RefDatabase, Signature,
    Tree, TreeEntry,
};

async fn start_test_server(repos_dir: PathBuf) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{}", addr);

    let state = Arc::new(takewhale_server::AppState::new(repos_dir));
    let app = takewhale_server::create_router(state);
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    (base_url, handle)
}

/// Storage as the server reads it: namespaced by the repo directory name,
/// with `repo_id` in config.toml and the layout marker written while empty
/// (same set-up as `e2e_incremental_fetch.rs::open_server_odb`).
async fn open_server_storage(repo_root: &std::path::Path) -> Arc<dyn StorageBackend> {
    let takewhale_dir = repo_root.join(".takewhale");
    let inner: Arc<dyn StorageBackend> = Arc::new(LocalBackend::new(&takewhale_dir).await.unwrap());
    let ns = takewhale_storage::sanitize_namespace(
        &repo_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    let namespaced = takewhale_storage::NamespacedBackend::new(inner, ns).unwrap();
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
    takewhale_storage::check_or_write_layout_marker(
        &namespaced,
        takewhale_config::CURRENT_LAYOUT_VERSION,
        &repo_id,
    )
    .await
    .unwrap();
    Arc::new(namespaced)
}

async fn open_client_odb(dir: &std::path::Path) -> ObjectDatabase {
    let takewhale_dir = dir.join(".takewhale");
    tokio::fs::create_dir_all(takewhale_dir.join("objects"))
        .await
        .unwrap();
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalBackend::new(&takewhale_dir).await.unwrap());
    ObjectDatabase::new(storage, 100)
}

/// Deterministic bytes that don't compress away.
fn varied(len: usize, seed: u8) -> Vec<u8> {
    let mut x: u32 = 0x9E37_79B9 ^ u32::from(seed);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x & 0xFF) as u8
        })
        .collect()
}

/// A served repo with one commit whose tree holds:
/// - `small.txt`: an ordinary blob,
/// - `a.bin`: a blob stored in chunks (manifest),
/// - `b.bin`: a blob stored as a sized difference against `a.bin`.
struct Fixture {
    _temp: TempDir,
    repo: PathBuf,
    _server: tokio::task::JoinHandle<()>,
    base_url: String,
    commit: Oid,
    tree: Oid,
    small: Oid,
    chunked: Oid,
    sized_delta: Oid,
}

async fn fixture() -> Fixture {
    let temp = TempDir::new().unwrap();
    let repos = temp.path().join("repos");
    let repo = repos.join("partial-repo");
    let takewhale_dir = repo.join(".takewhale");
    tokio::fs::create_dir_all(takewhale_dir.join("objects"))
        .await
        .unwrap();
    tokio::fs::create_dir_all(takewhale_dir.join("refs/heads"))
        .await
        .unwrap();

    let storage = open_server_storage(&repo).await;
    let odb = ObjectDatabase::with_optimizations(
        storage,
        100,
        Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
        false,
        0,
    );

    let small = odb.write(ObjectType::Blob, b"small text").await.unwrap();
    let a = varied(2 * 1024 * 1024, 1);
    let mut b = a.clone();
    let tail = b.len() - 4096;
    b[tail..].fill(7);
    let chunked = odb
        .write_chunked(ObjectType::Blob, &a, "a.bin")
        .await
        .unwrap();
    let sized_delta = odb
        .write_chunked(ObjectType::Blob, &b, "b.bin")
        .await
        .unwrap();
    let stored = odb
        .store_chunked_as_prefix_delta(&sized_delta, &chunked, 1, u64::MAX)
        .await
        .unwrap();
    assert!(stored.is_some(), "fixture: b.bin must become a sized delta");
    assert!(odb.is_chunked(&chunked).await.unwrap());
    assert!(!odb.is_chunked(&sized_delta).await.unwrap());
    assert!(odb.is_large_blob(&sized_delta).await.unwrap());

    let mut tree = Tree::new();
    tree.add_entry(TreeEntry::new(
        "small.txt".to_string(),
        FileMode::Regular,
        small,
    ));
    tree.add_entry(TreeEntry::new(
        "a.bin".to_string(),
        FileMode::Regular,
        chunked,
    ));
    tree.add_entry(TreeEntry::new(
        "b.bin".to_string(),
        FileMode::Regular,
        sized_delta,
    ));
    let tree_oid = tree.write(&odb).await.unwrap();
    let author = Signature::now("Test".to_string(), "t@e".to_string());
    let commit = Commit::new(tree_oid, author.clone(), author, "msg".to_string());
    let commit_oid = commit.write(&odb).await.unwrap();
    RefDatabase::new(takewhale_dir.clone())
        .write(&Ref::new_direct("refs/heads/main".to_string(), commit_oid))
        .await
        .unwrap();

    let (base_url, server) = start_test_server(repos).await;
    Fixture {
        _temp: temp,
        repo,
        _server: server,
        base_url: format!("{}/partial-repo", base_url),
        commit: commit_oid,
        tree: tree_oid,
        small,
        chunked,
        sized_delta,
    }
}

#[tokio::test]
async fn refs_advertise_partial_capability() {
    let f = fixture().await;
    let refs = ProtocolClient::new(f.base_url.clone())
        .get_refs()
        .await
        .unwrap();
    assert!(
        refs.capabilities
            .iter()
            .any(|c| c == takewhale_protocol::CAPABILITY_PARTIAL),
        "capabilities: {:?}",
        refs.capabilities
    );
}

#[tokio::test]
async fn filtered_pack_leaves_out_large_blobs() {
    let f = fixture().await;
    let client_dir = TempDir::new().unwrap();
    let odb = open_client_odb(client_dir.path()).await;

    let chunked = ProtocolClient::new(f.base_url.clone())
        .download_pack_streaming_filtered(
            &odb,
            vec![f.commit.to_hex()],
            vec![],
            Some(takewhale_protocol::FILTER_LARGE),
        )
        .await
        .expect("filtered download");

    assert!(
        chunked.is_empty(),
        "a filtered pack must not ask for any chunked blob: {chunked:?}"
    );
    assert!(odb.exists(&f.commit).await.unwrap(), "commit");
    assert!(odb.exists(&f.tree).await.unwrap(), "tree");
    assert!(odb.exists(&f.small).await.unwrap(), "small blob");
    assert!(
        !odb.exists(&f.chunked).await.unwrap(),
        "chunked blob must be left out"
    );
    assert!(
        !odb.exists(&f.sized_delta).await.unwrap(),
        "sized-delta blob must be left out"
    );
}

#[tokio::test]
async fn filtered_pack_sends_a_large_blob_named_as_a_want() {
    let f = fixture().await;
    let client_dir = TempDir::new().unwrap();
    let odb = open_client_odb(client_dir.path()).await;

    let chunked = ProtocolClient::new(f.base_url.clone())
        .download_pack_streaming_filtered(
            &odb,
            vec![f.chunked.to_hex(), f.sized_delta.to_hex()],
            vec![],
            Some(takewhale_protocol::FILTER_LARGE),
        )
        .await
        .expect("filtered download of named blobs");

    assert_eq!(chunked, vec![f.chunked], "chunked want goes in the header");
    assert_eq!(
        odb.read(&f.sized_delta).await.unwrap().len(),
        2 * 1024 * 1024,
        "sized-delta want comes in the pack"
    );
}

#[tokio::test]
async fn unfiltered_pack_is_unchanged() {
    let f = fixture().await;
    let client_dir = TempDir::new().unwrap();
    let odb = open_client_odb(client_dir.path()).await;

    let chunked = ProtocolClient::new(f.base_url.clone())
        .download_pack_streaming(&odb, vec![f.commit.to_hex()], vec![])
        .await
        .expect("unfiltered download");

    assert_eq!(chunked, vec![f.chunked]);
    for oid in [f.commit, f.tree, f.small, f.sized_delta] {
        assert!(odb.exists(&oid).await.unwrap(), "missing {oid}");
    }
}

#[tokio::test]
async fn unknown_filter_is_refused() {
    let f = fixture().await;
    let http = reqwest::Client::new();
    let url = format!("{}/objects/want", f.base_url);

    let unknown = http
        .post(&url)
        .json(&serde_json::json!({
            "want": [f.commit.to_hex()],
            "have": [],
            "filter": "blob:none"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), reqwest::StatusCode::BAD_REQUEST);

    let known = http
        .post(&url)
        .json(&serde_json::json!({
            "want": [f.commit.to_hex()],
            "have": [],
            "filter": "large"
        }))
        .send()
        .await
        .unwrap();
    assert!(known.status().is_success(), "{}", known.status());

    let none = http
        .post(&url)
        .json(&serde_json::json!({ "want": [f.commit.to_hex()], "have": [] }))
        .send()
        .await
        .unwrap();
    assert!(none.status().is_success(), "{}", none.status());
}

/// Review of commit 1: leaving a large blob out of the pack is not enough;
/// the server must not rebuild it while walking history either. The sized
/// difference's payload is damaged here, so any whole read of `b.bin` fails
/// the walk. A filtered download must still succeed, because it never needs
/// those bytes; an unfiltered one still refuses with the walk's clear
/// "unreadable" answer, as before.
#[tokio::test]
async fn filtered_pack_never_decodes_a_left_out_large_blob() {
    let f = fixture().await;
    let storage = open_server_storage(&f.repo).await;
    let key = format!("deltas/{}", f.sized_delta.to_hex());
    let mut payload = storage.get(&key).await.unwrap();
    let mid = payload.len() / 2;
    payload[mid] ^= 0xFF;
    storage.put(&key, &payload).await.unwrap();

    let client_dir = TempDir::new().unwrap();
    let odb = open_client_odb(client_dir.path()).await;
    let client = ProtocolClient::new(f.base_url.clone());
    let chunked = client
        .download_pack_streaming_filtered(
            &odb,
            vec![f.commit.to_hex()],
            vec![],
            Some(takewhale_protocol::FILTER_LARGE),
        )
        .await
        .expect("a filtered download must not read the left-out blob");
    assert!(chunked.is_empty());
    assert!(odb.exists(&f.small).await.unwrap());
    assert!(!odb.exists(&f.sized_delta).await.unwrap());

    let full_dir = TempDir::new().unwrap();
    let full_odb = open_client_odb(full_dir.path()).await;
    let err = client
        .download_pack_streaming(&full_odb, vec![f.commit.to_hex()], vec![])
        .await
        .expect_err("an unfiltered download still has to read b.bin, and must fail on it");
    assert!(
        format!("{err:#}").contains(&f.sized_delta.to_hex()),
        "the refusal names the damaged object: {err:#}"
    );
}

/// The filter and `have` together: an incremental fetch skips what the
/// client has, and still sends no large blob, old or new.
#[tokio::test]
async fn filtered_incremental_fetch_skips_haves_and_large_blobs() {
    let f = fixture().await;
    let storage = open_server_storage(&f.repo).await;
    let odb = ObjectDatabase::with_optimizations(
        storage,
        100,
        Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
        false,
        0,
    );
    let small2 = odb.write(ObjectType::Blob, b"second small").await.unwrap();
    let c = varied(2 * 1024 * 1024, 3);
    let chunked2 = odb
        .write_chunked(ObjectType::Blob, &c, "c.bin")
        .await
        .unwrap();
    assert!(odb.is_chunked(&chunked2).await.unwrap());
    let mut tree = Tree::new();
    for (name, oid) in [
        ("small.txt", f.small),
        ("small2.txt", small2),
        ("a.bin", f.chunked),
        ("b.bin", f.sized_delta),
        ("c.bin", chunked2),
    ] {
        tree.add_entry(TreeEntry::new(name.to_string(), FileMode::Regular, oid));
    }
    let tree2 = tree.write(&odb).await.unwrap();
    let author = Signature::now("Test".to_string(), "t@e".to_string());
    let mut commit = Commit::new(tree2, author.clone(), author, "two".to_string());
    commit.parents.push(f.commit);
    let commit2 = commit.write(&odb).await.unwrap();

    let client_dir = TempDir::new().unwrap();
    let client_odb = open_client_odb(client_dir.path()).await;
    let chunked = ProtocolClient::new(f.base_url.clone())
        .download_pack_streaming_filtered(
            &client_odb,
            vec![commit2.to_hex()],
            vec![f.commit.to_hex()],
            Some(takewhale_protocol::FILTER_LARGE),
        )
        .await
        .expect("filtered incremental fetch");

    assert!(chunked.is_empty(), "{chunked:?}");
    for oid in [commit2, tree2, small2] {
        assert!(client_odb.exists(&oid).await.unwrap(), "missing new {oid}");
    }
    for oid in [f.commit, f.tree, f.small] {
        assert!(
            !client_odb.exists(&oid).await.unwrap(),
            "sent {oid} the client already has"
        );
    }
    for oid in [f.chunked, f.sized_delta, chunked2] {
        assert!(
            !client_odb.exists(&oid).await.unwrap(),
            "sent large blob {oid}"
        );
    }
}

/// #154 review, round 2: a large blob the client names as a want is read
/// whole for the pack anyway, so the walk reads it too, and damage is
/// refused up front with the object's id, not part-way through the stream.
#[tokio::test]
async fn filtered_pack_refuses_a_damaged_large_want_up_front() {
    let f = fixture().await;
    let storage = open_server_storage(&f.repo).await;
    let key = format!("deltas/{}", f.sized_delta.to_hex());
    let mut payload = storage.get(&key).await.unwrap();
    let mid = payload.len() / 2;
    payload[mid] ^= 0xFF;
    storage.put(&key, &payload).await.unwrap();

    let client_dir = TempDir::new().unwrap();
    let odb = open_client_odb(client_dir.path()).await;
    let err = ProtocolClient::new(f.base_url.clone())
        .download_pack_streaming_filtered(
            &odb,
            vec![f.sized_delta.to_hex()],
            vec![],
            Some(takewhale_protocol::FILTER_LARGE),
        )
        .await
        .expect_err("a damaged want must be refused");
    assert!(
        format!("{err:#}").contains(&f.sized_delta.to_hex()),
        "the refusal names the damaged object: {err:#}"
    );
}
