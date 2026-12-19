// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! T5: the temp store a push re-chunks into never holds plaintext of an
//! encrypted repository, and is gone once the push drops it.
//!
//! Its own test binary: the process key is a set-once global. The unkeyed half
//! runs first in the same test, so the scan is proven able to find plaintext.

use std::path::Path;
use std::sync::Arc;
use takewhale_protocol::{ProtocolClient, Rechunk};
use takewhale_storage::LocalBackend;
use takewhale_versioning::{ChunkStrategy, ObjectDatabase, ObjectType};

fn random(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn files(dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    rd.flatten()
        .flat_map(|e| {
            let p = e.path();
            if p.is_dir() { files(&p) } else { vec![p] }
        })
        .collect()
}

/// Does any file under `dir` hold a 64-byte window of `data` (every 64 KiB)?
fn holds_plaintext(dir: &Path, data: &[u8]) -> bool {
    let windows: Vec<&[u8]> = data.windows(64).step_by(1 << 16).collect();
    // The held `.lock` cannot be read on Windows, and holds nothing.
    files(dir)
        .iter()
        .filter(|f| !f.ends_with(".lock"))
        .any(|f| {
            let bytes = std::fs::read(f).unwrap();
            windows.iter().any(|w| bytes.windows(64).any(|b| b == *w))
        })
}

async fn rechunk_once(data: &[u8]) -> (tempfile::TempDir, takewhale_protocol::Rechunked) {
    let src_dir = tempfile::tempdir().unwrap();
    let backend = LocalBackend::new(src_dir.path()).await.unwrap();
    let src = ObjectDatabase::with_optimizations(Arc::new(backend), 10, None, false, 0);
    let oid = src.write(ObjectType::Blob, data).await.unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let client = ProtocolClient::new("http://127.0.0.1:1").with_rechunk(Rechunk {
        tmp_root: tmp.path().join("tmp"),
        strategy: ChunkStrategy::MediaAware,
        delta_enabled: false,
        cdc_seed: 7,
    });
    let cfg = Rechunk {
        tmp_root: tmp.path().join("tmp"),
        strategy: ChunkStrategy::MediaAware,
        delta_enabled: false,
        cdc_seed: 7,
    };
    let r = client
        .rechunk_converted(&src, &cfg, &[oid], &[])
        .await
        .unwrap();
    assert_eq!(r.oids, [oid], "the version was re-chunked");
    (tmp, r)
}

#[tokio::test(flavor = "multi_thread")]
async fn rechunk_temp_store_is_sealed_when_keyed_and_removed_after() {
    let data = random(3, 6 * 1024 * 1024);

    // Control, unkeyed: the temp store holds the data (the scan can find it).
    let (tmp, r) = rechunk_once(&data).await;
    assert!(
        holds_plaintext(r.dir(), &data),
        "unkeyed: the scan must see the data, or it proves nothing"
    );
    let dir = r.dir().to_path_buf();
    drop(r);
    assert!(!dir.exists(), "the temp store is removed on drop");
    assert!(files(&tmp.path().join("tmp")).is_empty());

    // Keyed: no 64-byte window of the file is on disk.
    let key = takewhale_security::encryption::EncryptionKey::from_bytes(vec![9u8; 32]).unwrap();
    takewhale_compression::set_process_key(&std::env::temp_dir(), key).unwrap();
    let (tmp, r) = rechunk_once(&data).await;
    assert!(!files(r.dir()).is_empty(), "chunks were written");
    assert!(
        !holds_plaintext(r.dir(), &data),
        "keyed: plaintext reached the temp store"
    );
    drop(r);
    assert!(files(&tmp.path().join("tmp")).is_empty(), "removed after");
}
