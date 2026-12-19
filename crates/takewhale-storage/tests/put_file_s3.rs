// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #122: `put_file` on S3-compatible stores (S3, R2, MinIO) sends a file
//! from disk: a small file as one PutObject, a large one as a multipart
//! upload that is aborted if a part fails.

use takewhale_storage::StorageBackend;
use takewhale_storage::minio::{MinIOBackend, MinIOConfig};

mod s3_stub;
use s3_stub::{Flavor, Seen, stub, stub_s3};

async fn backend(endpoint: String) -> MinIOBackend {
    let _ = rustls::crypto::ring::default_provider().install_default();
    MinIOBackend::with_config(MinIOConfig {
        endpoint,
        bucket: "b".to_string(),
        access_key: "ak".to_string(),
        secret_key: "sk".to_string(),
        part_size: 64 * 1024,
        max_concurrent_parts: 2,
        max_retries: 1,
        initial_retry_delay_ms: 1,
        ..Default::default()
    })
    .await
    .unwrap()
}

fn file_of(dir: &tempfile::TempDir, len: usize) -> std::path::PathBuf {
    let path = dir.path().join("f");
    std::fs::write(
        &path,
        (0..len).map(|i| (i % 251) as u8).collect::<Vec<u8>>(),
    )
    .unwrap();
    path
}

#[tokio::test]
async fn small_file_goes_up_as_one_put_object() {
    let (endpoint, seen) = stub_s3(false).await;
    let b = backend(endpoint).await;
    let dir = tempfile::TempDir::new().unwrap();
    let path = file_of(&dir, 1000);
    seen.lock().unwrap().clear();
    b.put_file("packs/small.pack", &path).await.unwrap();
    // The backend warms its connection pool with HEAD bucket in the background.
    let seen: Vec<_> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|s| !s.line.starts_with("HEAD"))
        .cloned()
        .collect();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(
        seen[0].line.starts_with("PUT /b/packs/small.pack"),
        "{seen:?}"
    );
    assert!(!seen[0].line.contains("partNumber"), "{seen:?}");
    assert_eq!(seen[0].body, 1000);
}

#[tokio::test]
async fn large_file_is_sent_in_parts_and_completed() {
    let (endpoint, seen) = stub_s3(false).await;
    let b = backend(endpoint).await;
    let dir = tempfile::TempDir::new().unwrap();
    // 3 full parts and a short last one.
    let path = file_of(&dir, 3 * 64 * 1024 + 10);
    seen.lock().unwrap().clear();
    b.put_file("packs/big.pack", &path).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    let mut parts: Vec<u64> = seen
        .iter()
        .filter(|s| s.line.contains("partNumber"))
        .map(|s| s.body)
        .collect();
    parts.sort_unstable();
    assert_eq!(parts, vec![10, 65536, 65536, 65536], "{seen:?}");
    assert_eq!(
        seen.iter()
            .filter(|s| s.line.starts_with("POST") && s.line.contains("uploadId"))
            .count(),
        1
    );
    assert!(
        !seen.iter().any(|s| s.line.starts_with("DELETE")),
        "no abort on success"
    );
}

/// A part that keeps failing aborts the upload, so its parts do not stay in
/// the bucket, and the error reaches the caller.
#[tokio::test]
async fn failed_part_aborts_the_multipart_upload() {
    let (endpoint, seen) = stub_s3(true).await;
    let b = backend(endpoint).await;
    let dir = tempfile::TempDir::new().unwrap();
    let path = file_of(&dir, 3 * 64 * 1024);
    seen.lock().unwrap().clear();
    let err = b.put_file("packs/bad.pack", &path).await.unwrap_err();
    assert!(format!("{err:#}").contains("part"), "{err:#}");
    let seen = seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|s| s.line.starts_with("DELETE") && s.line.contains("uploadId")),
        "upload aborted: {seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|s| s.line.starts_with("POST") && s.line.contains("uploadId")),
        "never completed: {seen:?}"
    );
}

/// The in-memory multipart path shares the upload routine with put_file;
/// it still sends every byte in part-sized pieces and completes once.
#[tokio::test]
async fn large_in_memory_put_is_sent_in_parts() {
    let (endpoint, seen) = stub_s3(false).await;
    let b = backend(endpoint).await;
    let data: Vec<u8> = (0..2 * 64 * 1024 + 7).map(|i| (i % 13) as u8).collect();
    seen.lock().unwrap().clear();
    b.put("packs/mem.pack", &data).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    let mut parts: Vec<u64> = seen
        .iter()
        .filter(|s| s.line.contains("partNumber"))
        .map(|s| s.body)
        .collect();
    parts.sort_unstable();
    assert_eq!(parts, vec![7, 65536, 65536], "{seen:?}");
    assert_eq!(
        seen.iter()
            .filter(|s| s.line.starts_with("POST") && s.line.contains("uploadId"))
            .count(),
        1
    );
}

/// `(partNumber, body bytes)` of every UploadPart, by part number.
fn parts_by_number(seen: &[Seen]) -> Vec<(u32, u64)> {
    let mut parts: Vec<(u32, u64)> = seen
        .iter()
        .filter(|s| s.line.starts_with("PUT") && s.line.contains("partNumber="))
        .map(|s| {
            let n = s.line.split("partNumber=").nth(1).unwrap();
            let n: String = n.chars().take_while(|c| c.is_ascii_digit()).collect();
            (n.parse().unwrap(), s.body)
        })
        .collect();
    parts.sort_unstable();
    parts
}

fn completes(seen: &[Seen]) -> Vec<Seen> {
    seen.iter()
        .filter(|s| s.line.starts_with("POST") && s.line.contains("uploadId"))
        .cloned()
        .collect()
}

/// Part numbers start at 1 and follow the file: the short tail is the last
/// number, not just one of the sizes.
#[tokio::test]
async fn part_numbers_follow_file_order() {
    let (endpoint, seen) = stub_s3(false).await;
    let b = backend(endpoint).await;
    let dir = tempfile::TempDir::new().unwrap();
    let path = file_of(&dir, 3 * 64 * 1024 + 10);
    seen.lock().unwrap().clear();
    b.put_file("packs/order.pack", &path).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        parts_by_number(&seen),
        vec![(1, 65536), (2, 65536), (3, 65536), (4, 10)],
        "{seen:?}"
    );
    let c = completes(&seen);
    assert_eq!(c.len(), 1, "{seen:?}");
    assert!(!c[0].if_none_match, "put_file is not write-once: {seen:?}");
}

/// Size edges: an empty file and a file of exactly one part go up as one
/// PutObject; one byte more is a two-part upload.
#[tokio::test]
async fn size_edges_pick_the_right_upload() {
    for (len, want_parts) in [
        (0usize, vec![]),
        (64 * 1024, vec![]),
        (64 * 1024 + 1, vec![(1u32, 65536u64), (2, 1)]),
    ] {
        let (endpoint, seen) = stub_s3(false).await;
        let b = backend(endpoint).await;
        let dir = tempfile::TempDir::new().unwrap();
        let path = file_of(&dir, len);
        seen.lock().unwrap().clear();
        b.put_file("packs/edge.pack", &path).await.unwrap();
        let seen: Vec<Seen> = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| !s.line.starts_with("HEAD"))
            .cloned()
            .collect();
        assert_eq!(parts_by_number(&seen), want_parts, "len {len}: {seen:?}");
        if want_parts.is_empty() {
            assert_eq!(seen.len(), 1, "len {len}: one PutObject: {seen:?}");
            assert!(
                seen[0].line.starts_with("PUT /b/packs/edge.pack"),
                "{seen:?}"
            );
            assert_eq!(seen[0].body, len as u64, "len {len}: {seen:?}");
        } else {
            assert_eq!(completes(&seen).len(), 1, "len {len}: {seen:?}");
        }
    }
}

/// A write-once multipart put sends If-None-Match on the complete; a 412
/// there is AlreadyThere, and the unused parts are aborted.
#[tokio::test]
async fn write_once_multipart_conflict_is_already_there_and_aborts() {
    let (endpoint, seen) = stub(Flavor::S3CompleteConflict).await;
    let b = backend(endpoint).await;
    let data: Vec<u8> = (0..2 * 64 * 1024 + 7).map(|i| (i % 13) as u8).collect();
    seen.lock().unwrap().clear();
    let outcome = b.put_new("packs/once.pack", &data).await.unwrap();
    assert_eq!(outcome, takewhale_storage::PutOutcome::AlreadyThere);
    let seen = seen.lock().unwrap().clone();
    let c = completes(&seen);
    assert_eq!(c.len(), 1, "{seen:?}");
    assert!(c[0].if_none_match, "complete is conditional: {seen:?}");
    assert!(
        seen.iter()
            .any(|s| s.line.starts_with("DELETE") && s.line.contains("uploadId")),
        "unused parts aborted: {seen:?}"
    );
}

/// A plain multipart `put` must not be conditional.
#[tokio::test]
async fn plain_multipart_put_is_not_conditional() {
    let (endpoint, seen) = stub_s3(false).await;
    let b = backend(endpoint).await;
    let data: Vec<u8> = (0..2 * 64 * 1024 + 7).map(|i| (i % 13) as u8).collect();
    seen.lock().unwrap().clear();
    b.put("packs/plain.pack", &data).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    let c = completes(&seen);
    assert_eq!(c.len(), 1, "{seen:?}");
    assert!(!c[0].if_none_match, "{seen:?}");
    assert_eq!(
        parts_by_number(&seen),
        vec![(1, 65536), (2, 65536), (3, 7)],
        "{seen:?}"
    );
}

/// S3 and MinIO refuse part numbers above 10,000, so a file bigger than
/// `part_size * 10_000` (78 GiB at the default 8 MiB) must use bigger parts,
/// not fail at part 10,001 after uploading everything before it. Scaled
/// down here: 1-byte parts, a 10,001-byte file.
#[tokio::test]
async fn a_file_over_ten_thousand_parts_stays_within_the_part_limit() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (endpoint, seen) = stub_s3(false).await;
    let b = MinIOBackend::with_config(MinIOConfig {
        endpoint,
        bucket: "b".to_string(),
        access_key: "ak".to_string(),
        secret_key: "sk".to_string(),
        part_size: 1,
        max_concurrent_parts: 16,
        max_retries: 1,
        initial_retry_delay_ms: 1,
        ..Default::default()
    })
    .await
    .unwrap();
    let dir = tempfile::TempDir::new().unwrap();
    let path = file_of(&dir, 10_001);
    seen.lock().unwrap().clear();
    b.put_file("packs/huge.pack", &path).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    let parts = parts_by_number(&seen);
    let highest = parts.last().map(|p| p.0).unwrap_or(0);
    assert!(
        highest <= 10_000,
        "part number {highest} is over S3's limit of 10,000"
    );
    assert_eq!(parts.iter().map(|p| p.1).sum::<u64>(), 10_001);
}

/// A caller that gives up on a put (a timeout or a cancelled push) must not
/// leave part uploads running in the background, retrying on their own.
#[tokio::test]
async fn a_dropped_put_stops_its_part_uploads() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (endpoint, seen) = stub_s3(true).await;
    let b = MinIOBackend::with_config(MinIOConfig {
        endpoint,
        bucket: "b".to_string(),
        access_key: "ak".to_string(),
        secret_key: "sk".to_string(),
        part_size: 64 * 1024,
        max_concurrent_parts: 2,
        max_retries: 1_000,
        initial_retry_delay_ms: 20,
        ..Default::default()
    })
    .await
    .unwrap();
    let dir = tempfile::TempDir::new().unwrap();
    let path = file_of(&dir, 3 * 64 * 1024);
    let part_puts = |seen: &std::sync::Mutex<Vec<Seen>>| {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|s| s.line.contains("partNumber="))
            .count()
    };
    let gave_up = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        b.put_file("packs/cancelled.pack", &path),
    )
    .await;
    assert!(gave_up.is_err(), "the put should still be retrying");
    // Let any request already on the wire land, then count.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let at_cancel = part_puts(&seen);
    assert!(at_cancel > 0);
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(
        part_puts(&seen),
        at_cancel,
        "part uploads kept retrying after the put was dropped"
    );
}

/// Parts can finish out of order; CompleteMultipartUpload must still list
/// them in ascending part number, or S3 rejects it (InvalidPartOrder).
#[tokio::test]
async fn complete_lists_parts_in_order_when_they_finish_out_of_order() {
    let (endpoint, seen) = stub(Flavor::S3SlowFirstPart).await;
    let b = backend(endpoint).await;
    let dir = tempfile::TempDir::new().unwrap();
    let path = file_of(&dir, 3 * 64 * 1024);
    seen.lock().unwrap().clear();
    b.put_file("packs/order.pack", &path).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    let finished: Vec<u32> = parts_by_number(&seen).iter().map(|p| p.0).collect();
    assert_eq!(finished, vec![1, 2, 3], "{seen:?}");
    let complete = seen
        .iter()
        .find(|s| s.line.starts_with("POST") && s.line.contains("uploadId"))
        .expect("a complete request");
    assert_eq!(complete.complete_parts, vec![1, 2, 3]);
}
