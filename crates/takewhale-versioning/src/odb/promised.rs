// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #154: reading objects a partial clone knows about but has not downloaded.
//!
//! A partial clone holds every commit, tree and small file, but a large file
//! (chunked, or a sized delta) only once it is needed. The CLI installs an
//! [`ObjectFetcher`] in such a repository; the read paths ask it only when an
//! object is plainly absent, never when one is present but corrupt.

use super::{ObjectDatabase, ObjectFetcher};
use crate::Oid;
use std::sync::Arc;

/// Ids sent to the fetcher per request by [`ObjectDatabase::prefetch`].
pub const PREFETCH_BATCH: usize = 100;

static PROCESS_FETCHER: std::sync::OnceLock<Arc<dyn ObjectFetcher>> = std::sync::OnceLock::new();

/// Install `fetcher` for every store this process builds from now on (#154).
///
/// The CLI calls it once, only inside a partial clone, the way it installs the
/// at-rest key; a store then gets it without each of its many call sites
/// passing it. The server never calls it. A second call is refused.
pub fn set_process_fetcher(fetcher: Arc<dyn ObjectFetcher>) -> anyhow::Result<()> {
    PROCESS_FETCHER
        .set(fetcher)
        .map_err(|_| anyhow::anyhow!("a partial clone fetcher is already installed"))
}

pub(super) fn process_fetcher() -> Option<Arc<dyn ObjectFetcher>> {
    PROCESS_FETCHER.get().cloned()
}

impl ObjectDatabase {
    /// This store with `fetcher` as the source of promised objects.
    pub fn with_fetcher(mut self, fetcher: Arc<dyn ObjectFetcher>) -> Self {
        self.fetcher = Some(fetcher);
        self
    }

    /// The same store (shared caches and storage) that never fetches.
    pub fn without_fetcher(&self) -> Self {
        let mut odb = self.clone();
        odb.fetcher = None;
        odb
    }

    /// Fetch every id in `oids` that this store lacks, [`PREFETCH_BATCH`] at
    /// a time, so writing many promised files costs a few requests, not one
    /// each. Without a fetcher it does nothing. Holds only ids in memory.
    pub async fn prefetch(&self, oids: &[Oid]) -> anyhow::Result<()> {
        let Some(fetcher) = &self.fetcher else {
            return Ok(());
        };
        let mut seen = std::collections::HashSet::with_capacity(oids.len());
        let mut absent = Vec::new();
        for oid in oids {
            if seen.insert(*oid) && !self.exists(oid).await? {
                absent.push(*oid);
            }
        }
        for batch in absent.chunks(PREFETCH_BATCH) {
            fetcher.fetch(&self.without_fetcher(), batch).await?;
        }
        if !absent.is_empty() {
            self.refresh_pack_locator().await?;
        }
        let mut still = 0usize;
        for oid in &absent {
            if !self.exists(oid).await? {
                still += 1;
            }
        }
        if still > 0 {
            anyhow::bail!(
                "{still} of {} promised objects could not be fetched from the remote",
                absent.len()
            );
        }
        Ok(())
    }

    /// In a partial clone, fetch `oid` when this store does not hold it. An
    /// object that is present (even corrupt) is never fetched: a bad copy
    /// stays an error instead of being papered over.
    pub(crate) async fn fetch_if_absent(&self, oid: &Oid) -> anyhow::Result<()> {
        let Some(fetcher) = &self.fetcher else {
            return Ok(());
        };
        if self.exists(oid).await? {
            return Ok(());
        }
        fetcher
            .fetch(&self.without_fetcher(), std::slice::from_ref(oid))
            .await?;
        // A fetch may bring the object inside a pack; the pack index loaded by
        // the failed probe above would not know it yet.
        self.refresh_pack_locator().await?;
        if !self.exists(oid).await? {
            anyhow::bail!(
                "object {oid} is promised by the remote but could not be fetched; \
                 check the connection and run `takewhale fetch`"
            );
        }
        Ok(())
    }

    /// Whether a partial clone's fetcher is installed.
    pub(crate) fn has_fetcher(&self) -> bool {
        self.fetcher.is_some()
    }

    /// Whether this store fetches promised objects (a partial clone). Callers
    /// that only want an object if it is already here check this first.
    pub fn fetches_promised(&self) -> bool {
        self.has_fetcher()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ObjectType;
    use crate::chunking::ChunkStrategy;
    use std::sync::Mutex;
    use takewhale_storage::StorageBackend;
    use takewhale_storage::mock::MockBackend;

    /// Copies every key of a "remote" store into the local one on each fetch,
    /// recording the ids it was asked for.
    struct CopyAll {
        remote: Arc<dyn StorageBackend>,
        local: Arc<dyn StorageBackend>,
        calls: Mutex<Vec<Vec<Oid>>>,
    }

    #[async_trait::async_trait]
    impl ObjectFetcher for CopyAll {
        async fn fetch(&self, _odb: &ObjectDatabase, oids: &[Oid]) -> anyhow::Result<()> {
            self.calls.lock().unwrap().push(oids.to_vec());
            for key in self.remote.list_objects("").await? {
                let data = self.remote.get(&key).await?;
                self.local.put(&key, &data).await?;
            }
            Ok(())
        }
    }

    fn chunked(storage: Arc<dyn StorageBackend>) -> ObjectDatabase {
        ObjectDatabase::with_optimizations(
            storage,
            100,
            Some(ChunkStrategy::Fixed { size: 64 * 1024 }),
            false,
            0,
        )
    }

    /// A remote holding `small` (a plain blob) and `large` (chunked), and an
    /// empty local store that can fetch from it.
    async fn setup() -> (ObjectDatabase, Arc<CopyAll>, Oid, Vec<u8>, Oid, Vec<u8>) {
        let remote: Arc<dyn StorageBackend> = Arc::new(MockBackend::new());
        let remote_odb = chunked(Arc::clone(&remote));
        let small = b"a small promised file".to_vec();
        let small_id = remote_odb.write(ObjectType::Blob, &small).await.unwrap();
        let large: Vec<u8> = (0..2_500_000u32).map(|i| (i % 251) as u8).collect();
        let large_id = remote_odb
            .write_chunked(ObjectType::Blob, &large, "big.bin")
            .await
            .unwrap();
        assert!(remote_odb.is_chunked(&large_id).await.unwrap());
        let local: Arc<dyn StorageBackend> = Arc::new(MockBackend::new());
        let fetcher = Arc::new(CopyAll {
            remote,
            local: Arc::clone(&local),
            calls: Mutex::new(Vec::new()),
        });
        let odb = chunked(local).with_fetcher(fetcher.clone());
        (odb, fetcher, small_id, small, large_id, large)
    }

    fn calls(f: &CopyAll) -> usize {
        f.calls.lock().unwrap().len()
    }

    #[tokio::test]
    async fn a_promised_object_is_fetched_once_on_read() {
        let (odb, f, small_id, small, _, _) = setup().await;
        assert_eq!(odb.read(&small_id).await.unwrap(), small);
        assert_eq!(odb.read(&small_id).await.unwrap(), small);
        assert_eq!(calls(&f), 1, "fetched once, then read locally");
    }

    #[tokio::test]
    async fn a_promised_large_file_is_known_as_large_and_streams() {
        let (odb, f, _, _, large_id, large) = setup().await;
        assert!(odb.is_large_blob(&large_id).await.unwrap());
        assert_eq!(odb.get_object_size(&large_id).await.unwrap(), large.len());
        let mut out = Vec::new();
        odb.stream_object_to(&large_id, &mut out).await.unwrap();
        assert_eq!(out, large);
        assert_eq!(calls(&f), 1);
    }

    #[tokio::test]
    async fn is_chunked_and_size_fetch_a_promised_file_first() {
        let (odb, _, _, _, large_id, large) = setup().await;
        assert!(odb.is_chunked(&large_id).await.unwrap());
        let (odb, _, _, _, large_id, _) = setup().await;
        assert_eq!(odb.get_object_size(&large_id).await.unwrap(), large.len());
    }

    #[tokio::test]
    async fn read_to_file_of_a_promised_large_file_writes_it() {
        let (odb, _, _, _, large_id, large) = setup().await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.bin");
        odb.read_to_file(&large_id, &path).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), large);
    }

    /// The walk that sorts small objects from large ones (`read_unless_large`,
    /// used by gc over remote history) treats an absent object in a partial
    /// clone as a large leaf, the only kind a partial clone leaves out, and
    /// never downloads it. Present objects are read as before.
    #[tokio::test]
    async fn read_unless_large_never_downloads_a_promised_file() {
        let (odb, f, small_id, small, large_id, _) = setup().await;
        assert_eq!(odb.read_unless_large(&large_id).await.unwrap(), None);
        assert_eq!(
            calls(&f),
            0,
            "a promised large file is not fetched to answer None"
        );
        odb.read(&small_id).await.unwrap();
        assert_eq!(odb.read_unless_large(&small_id).await.unwrap(), Some(small));
    }

    /// Review round 1: callers take a missing manifest to mean "small object"
    /// and read it whole, so the manifest lookup must fetch a promised file.
    #[tokio::test]
    async fn get_chunk_manifest_sees_a_promised_large_file() {
        let (odb, _, _, _, large_id, large) = setup().await;
        let m = odb.get_chunk_manifest(&large_id).await.unwrap();
        assert_eq!(m.map(|m| m.total_size), Some(large.len() as u64));
    }

    /// Review round 1: similarity seeding of an absent old version must not
    /// download it (and read it whole) just to sample it.
    #[tokio::test]
    async fn similarity_seeding_does_not_fetch_a_promised_file() {
        let (odb, f, _, _, large_id, _) = setup().await;
        odb.seed_similarity_from_blob(&large_id, "big.bin")
            .await
            .unwrap();
        assert_eq!(calls(&f), 0, "seeding is best-effort and never fetches");
    }

    /// Review round 1: an object that arrives inside a pack is seen after the
    /// fetch, though the pack index was loaded before it.
    #[tokio::test]
    async fn an_object_fetched_into_a_pack_is_seen_after_the_fetch() {
        let remote: Arc<dyn StorageBackend> = Arc::new(MockBackend::new());
        let remote_odb = chunked(Arc::clone(&remote));
        let small = b"this one arrives packed".to_vec();
        let id = remote_odb.write(ObjectType::Blob, &small).await.unwrap();
        remote_odb.repack(1000, true).await.unwrap();
        assert!(
            remote
                .list_objects("")
                .await
                .unwrap()
                .iter()
                .all(|k| *k != id.to_hex())
        );
        let local: Arc<dyn StorageBackend> = Arc::new(MockBackend::new());
        let fetcher = Arc::new(CopyAll {
            remote,
            local: Arc::clone(&local),
            calls: Mutex::new(Vec::new()),
        });
        let odb = chunked(local).with_fetcher(fetcher);
        assert_eq!(odb.read(&id).await.unwrap(), small);
    }

    #[tokio::test]
    async fn a_corrupt_local_object_is_not_sent_to_the_fetcher() {
        let (odb, f, small_id, _, _, _) = setup().await;
        odb.storage
            .put(&small_id.to_hex(), b"not what the id names")
            .await
            .unwrap();
        assert!(odb.read(&small_id).await.is_err());
        assert_eq!(calls(&f), 0, "present but corrupt must stay an error");
    }

    #[tokio::test]
    async fn without_a_fetcher_a_missing_object_is_an_error_as_before() {
        let odb = chunked(Arc::new(MockBackend::new()));
        assert!(odb.read(&Oid::hash(b"nope")).await.is_err());
        assert!(!odb.is_chunked(&Oid::hash(b"nope")).await.unwrap());
    }

    #[tokio::test]
    async fn a_fetch_that_brings_nothing_is_a_clear_error() {
        let local: Arc<dyn StorageBackend> = Arc::new(MockBackend::new());
        let fetcher = Arc::new(CopyAll {
            remote: Arc::new(MockBackend::new()),
            local: Arc::clone(&local),
            calls: Mutex::new(Vec::new()),
        });
        let odb = chunked(local).with_fetcher(fetcher);
        let err = odb.read(&Oid::hash(b"gone")).await.unwrap_err().to_string();
        assert!(err.contains("could not be fetched"), "{err}");
    }

    #[tokio::test]
    async fn prefetch_skips_present_ids_and_batches_the_rest() {
        let (odb, f, small_id, _, _, _) = setup().await;
        odb.read(&small_id).await.unwrap(); // now present
        f.calls.lock().unwrap().clear();
        let mut ids = vec![small_id];
        ids.extend((0..250u32).map(|i| Oid::hash(&i.to_le_bytes())));
        odb.prefetch(&ids).await.unwrap_err(); // the fake cannot bring them
        let sizes: Vec<usize> = f.calls.lock().unwrap().iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![100, 100, 50]);
        assert!(
            f.calls
                .lock()
                .unwrap()
                .iter()
                .all(|b| !b.contains(&small_id))
        );
    }
}
