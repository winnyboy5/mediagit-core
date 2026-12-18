// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #122 on S3-compatible stores (S3, R2, MinIO): `put_file` must send a file
//! from disk in bounded pieces, so repack's peak memory does not grow with
//! the pack. Counting allocator, so one test per file. The HTTP stub keeps
//! only byte counts, never bodies, so it adds no memory of its own.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use takewhale_storage::StorageBackend;
use takewhale_storage::minio::{MinIOBackend, MinIOConfig};
use tokio::io::AsyncWriteExt;

mod s3_stub;
use s3_stub::{Seen, stub_s3};

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let now = CUR.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(now, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CUR.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            let now = if new >= l.size() {
                CUR.fetch_add(new - l.size(), Relaxed) + (new - l.size())
            } else {
                CUR.fetch_sub(l.size() - new, Relaxed) - (l.size() - new)
            };
            PEAK.fetch_max(now, Relaxed);
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

const MIB: usize = 1024 * 1024;
/// File size: 48 MiB.
const FILE: usize = 48 * MIB;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s3_put_file_peak_heap_is_flat_in_file_size() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (endpoint, seen) = stub_s3(false).await;
    let backend = MinIOBackend::with_config(MinIOConfig {
        endpoint,
        bucket: "b".to_string(),
        access_key: "ak".to_string(),
        secret_key: "sk".to_string(),
        part_size: MIB as u64,
        max_concurrent_parts: 2,
        max_retries: 1,
        initial_retry_delay_ms: 1,
        ..Default::default()
    })
    .await
    .unwrap();

    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("pack");
    {
        let mut f = tokio::fs::File::create(&path).await.unwrap();
        let mut x: u64 = 0x2545_F491_4F6C_DD1D;
        let mut block = vec![0u8; MIB];
        for _ in 0..FILE / MIB {
            for b in block.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = (x >> 24) as u8;
            }
            f.write_all(&block).await.unwrap();
        }
        f.sync_all().await.unwrap();
    }
    seen.lock().unwrap().clear();

    let before = CUR.load(Relaxed);
    PEAK.store(before, Relaxed);
    backend.put_file("packs/p.pack", &path).await.unwrap();
    let peak = PEAK.load(Relaxed) - before;
    eprintln!(
        "S3 put_file 48 MiB peak_extra={:.1} MiB",
        peak as f64 / MIB as f64
    );

    let seen = seen.lock().unwrap().clone();
    let parts: Vec<&Seen> = seen
        .iter()
        .filter(|s| s.line.starts_with("PUT") && s.line.contains("partNumber"))
        .collect();
    let sent: u64 = parts.iter().map(|s| s.body).sum();
    assert_eq!(parts.len(), FILE / MIB, "one part per MiB: {seen:?}");
    assert_eq!(sent, FILE as u64, "every byte sent once");
    assert_eq!(
        seen.iter()
            .filter(|s| s.line.starts_with("POST") && s.line.contains("uploadId"))
            .count(),
        1,
        "completed once"
    );
    assert!(
        peak < 12 * MIB,
        "put_file peak {:.1} MiB for a 48 MiB file",
        peak as f64 / MIB as f64
    );
}
