//! #115: `GET /{repo}/files/{path}` must serve a file whose chunks live only
//! in a cloud pack that the server knows through `pack_index` (registered by
//! `POST /{repo}/packs/complete`), not as loose chunks or a pack its own
//! object database can parse. Covers a full chunk in the pack and a delta
//! target whose base is in the pack.

use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::net::TcpListener;

use takewhale_compression::{Compressor, SmartCompressor};
use takewhale_storage::{LocalBackend, StorageBackend};
use takewhale_versioning::chunking::{ChunkManifest, ChunkRef, ChunkType};
use takewhale_versioning::{
    Commit, DeltaEncoder, FileMode, ObjectDatabase, Oid, Ref, RefDatabase, Signature, Tree,
    TreeEntry,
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

    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    (base_url, handle)
}

/// Mirrors `e2e_nested_path_browse.rs::open_server_odb`: the production
/// server wraps storage in `NamespacedBackend` (layout v2), so seeding must
/// go through the same wrap or the server reads from a different physical
/// path than the test writes to.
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

#[tokio::test]
async fn browse_download_serves_chunks_known_only_through_the_pack_index() {
    let server_temp = TempDir::new().unwrap();
    let server_repos = server_temp.path().join("repos");
    let server_repo = server_repos.join("p115");
    let server_takewhale = server_repo.join(".takewhale");
    tokio::fs::create_dir_all(server_takewhale.join("objects"))
        .await
        .unwrap();
    tokio::fs::create_dir_all(server_takewhale.join("refs/heads"))
        .await
        .unwrap();
    let storage = open_server_storage(&server_repo).await;
    let odb = ObjectDatabase::with_smart_compression(storage.clone(), 100);

    // Chunk A: only inside a cloud pack, laid out as pack entries
    // ([type:1][size:4] header + compressed bytes), as a push leaves it.
    let a = b"chunk A lives only in a cloud pack. ".repeat(128);
    let a_id = Oid::hash(&a);
    let mut pack = vec![0u8; 5];
    pack.extend(SmartCompressor::new().compress(&a).unwrap());
    let a_len = pack.len() as u32;
    let pack_oid = "ab".repeat(32);
    storage
        .put(&format!("packs/{pack_oid}"), &pack)
        .await
        .unwrap();

    // Chunk B: a loose delta whose base (A) is only in the pack.
    let b = [a.as_slice(), b" plus a tail for chunk B".as_slice()].concat();
    let b_id = Oid::hash(&b);
    let delta = SmartCompressor::new()
        .compress(&DeltaEncoder::encode(&a, &b).to_bytes())
        .unwrap();
    odb.write_chunk_delta_over_base(&b_id, &a_id, &delta, a.clone())
        .await
        .unwrap();

    let manifest = ChunkManifest {
        chunks: vec![
            ChunkRef {
                id: a_id,
                offset: 0,
                size: a.len(),
                chunk_type: ChunkType::Generic,
                codec_hint: Default::default(),
            },
            ChunkRef {
                id: b_id,
                offset: a.len() as u64,
                size: b.len(),
                chunk_type: ChunkType::Generic,
                codec_hint: Default::default(),
            },
        ],
        total_size: (a.len() + b.len()) as u64,
        filename: Some("scene.bin".to_string()),
    };
    let expected = [a.as_slice(), b.as_slice()].concat();
    let blob_oid = Oid::hash(&expected);
    odb.put_manifest(&blob_oid, &manifest).await.unwrap();
    let mut tree = Tree::new();
    tree.add_entry(TreeEntry::new(
        "scene.bin".to_string(),
        FileMode::Regular,
        blob_oid,
    ));
    let tree_oid = tree.write(&odb).await.unwrap();
    let who = Signature::now("Test".to_string(), "t@e".to_string());
    let commit_oid = Commit::new(tree_oid, who.clone(), who, "add".to_string())
        .write(&odb)
        .await
        .unwrap();
    RefDatabase::new(server_takewhale.clone())
        .write(&Ref::new_direct("refs/heads/main".to_string(), commit_oid))
        .await
        .unwrap();

    let (base_url, _handle) = start_test_server(server_repos.clone()).await;
    takewhale_protocol::ensure_crypto_provider();
    let client = reqwest::Client::new();
    let done = client
        .post(format!("{base_url}/p115/packs/complete"))
        .json(&serde_json::json!({
            "pack_oid": pack_oid,
            "manifest": [{"chunk_oid": a_id.to_hex(), "offset": 0, "length": a_len}],
        }))
        .send()
        .await
        .unwrap();
    assert!(
        done.status().is_success(),
        "complete_pack: {}",
        done.status()
    );

    let resp = client
        .get(format!("{base_url}/p115/files/scene.bin?ref=main"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body = resp
        .bytes()
        .await
        .expect("the download must stream to completion");
    assert_eq!(
        &body[..],
        &expected[..],
        "browse download must return the exact bytes"
    );

    // Cold start: a fresh server (as after a restart) has an empty pack_index
    // and must load it from the manifests on disk before streaming.
    let (cold_url, _cold) = start_test_server(server_repos).await;
    let body = client
        .get(format!("{cold_url}/p115/files/scene.bin?ref=main"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .expect("the cold-start download must stream to completion");
    assert_eq!(
        &body[..],
        &expected[..],
        "cold-start download must return the exact bytes"
    );
}
