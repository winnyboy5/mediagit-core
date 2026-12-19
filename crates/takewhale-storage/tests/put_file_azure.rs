// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #122: Azure `put_file` size edges. An empty or one-block file is one Put
//! Blob; one byte past a block is staged as blocks and committed once.
#![cfg(feature = "azure")]

use takewhale_storage::AzureBackend;
use takewhale_storage::StorageBackend;

mod s3_stub;
use s3_stub::{Flavor, Seen, stub};

const STUB_CONN: &str = "DefaultEndpointsProtocol=http;AccountName=devstoreaccount1;\
    AccountKey=Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==;";
const BLOCK: usize = 4 * 1024 * 1024;

#[tokio::test]
async fn azure_put_file_size_edges() {
    for len in [0usize, 1000, BLOCK, BLOCK + 1] {
        let (endpoint, seen) = stub(Flavor::Azure).await;
        let port = endpoint.rsplit(':').next().unwrap().to_string();
        let backend = AzureBackend::with_connection_string(
            "c",
            format!("{STUB_CONN}BlobEndpoint=http://127.0.0.1:{port}/devstoreaccount1;"),
        )
        .await
        .unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("f");
        std::fs::write(&path, vec![7u8; len]).unwrap();
        seen.lock().unwrap().clear();
        backend.put_file("packs/e.pack", &path).await.unwrap();
        let puts: Vec<Seen> = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.line.starts_with("PUT"))
            .cloned()
            .collect();
        let blocks: Vec<&Seen> = puts
            .iter()
            .filter(|s| s.line.contains("comp=block&"))
            .collect();
        let lists = puts
            .iter()
            .filter(|s| s.line.contains("comp=blocklist"))
            .count();
        if len <= BLOCK {
            assert_eq!(puts.len(), 1, "len {len}: one Put Blob: {puts:?}");
            assert!(blocks.is_empty() && lists == 0, "len {len}: {puts:?}");
            assert_eq!(puts[0].body, len as u64, "len {len}: {puts:?}");
        } else {
            let mut sizes: Vec<u64> = blocks.iter().map(|s| s.body).collect();
            sizes.sort_unstable();
            assert_eq!(sizes, vec![1, BLOCK as u64], "len {len}: {puts:?}");
            assert_eq!(lists, 1, "len {len}: committed once: {puts:?}");
        }
    }
}
