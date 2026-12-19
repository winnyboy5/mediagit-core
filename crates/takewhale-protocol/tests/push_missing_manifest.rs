// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! A chunked version whose manifest is missing locally must stop the push.
//! Before, it logged a warning and went on, so the ref was updated while the
//! blob was missing on the remote.

use std::sync::Arc;
use takewhale_protocol::ProtocolClient;
use takewhale_storage::LocalBackend;
use takewhale_versioning::{ObjectDatabase, Oid};

#[tokio::test]
async fn missing_manifest_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let odb = ObjectDatabase::with_optimizations(
        Arc::new(LocalBackend::new(dir.path()).await.unwrap()),
        10,
        None,
        false,
        0,
    );
    // Nothing listens here: a push that got past the manifest check would fail
    // differently, so the message below names the manifest.
    let client = ProtocolClient::new("http://127.0.0.1:1");
    for n in [1usize, 4] {
        let oids: Vec<Oid> = (0..n).map(|i| Oid::hash(&[i as u8])).collect();
        let err = client
            .upload_chunked_objects(&odb, &oids, |_, _| {})
            .await
            .expect_err("a missing manifest must not be Ok");
        assert!(
            format!("{err:#}").contains("No manifest found"),
            "{n} oids: {err:#}"
        );
    }
}
