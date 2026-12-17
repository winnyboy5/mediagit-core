//! Reading chunks that live only inside cloud packs, for the server ODB (#112).
//!
//! A default push stores a large file's chunks inside cloud packs
//! (`packs/<pack_oid>`) and records where each one sits in `pack_index` and
//! the pack's JSONL manifest. The server's `ObjectDatabase` only knows loose
//! chunks and its own local packs, so on its own it reports such a file as
//! broken. [`CloudPackChunkSource`] is the bridge: the ODB asks it for a chunk
//! only after its own reads fail, and checks the bytes it returns against the
//! chunk id before using them.
//!
//! The source also keeps the pack entries it found **corrupt** (the bytes were
//! read in full and did not decompress to the claimed id), so a caller that is
//! allowed to evict can drop exactly those entries. An entry it could not
//! check (a failed range read, a panicked or cancelled decompress) is never
//! recorded: "I could not verify this" must never be collapsed into "this is
//! corrupt" (see [`super::ChunkVerification`]).

use std::sync::{Arc, Mutex};

use takewhale_compression::{Compressor, SmartCompressor};
use takewhale_storage::StorageBackend;
use takewhale_versioning::{ChunkSource, Oid};

use crate::state::{AppState, PackLoc};

/// Size of the `[type:1][size:4]` header in front of every pack entry.
const PACK_ENTRY_HEADER: u64 = 5;

pub(crate) struct CloudPackChunkSource {
    state: Arc<AppState>,
    repo: String,
    storage: Arc<dyn StorageBackend>,
    compressor: Arc<SmartCompressor>,
    corrupt: Mutex<Vec<(String, PackLoc)>>,
}

impl CloudPackChunkSource {
    pub(crate) fn new(
        state: Arc<AppState>,
        repo: String,
        storage: Arc<dyn StorageBackend>,
        compressor: Arc<SmartCompressor>,
    ) -> Self {
        Self {
            state,
            repo,
            storage,
            compressor,
            corrupt: Mutex::new(Vec::new()),
        }
    }

    /// Pack entries this source read in full and found corrupt, as
    /// `(chunk id hex, location)`. Never includes an entry it failed to read.
    pub(crate) fn corrupt_entries(&self) -> Vec<(String, PackLoc)> {
        self.corrupt
            .lock()
            .map(|v| v.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone())
    }

    fn record_corrupt(&self, id_hex: String, loc: PackLoc) {
        let mut guard = self
            .corrupt
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !guard.iter().any(|(id, _)| *id == id_hex) {
            guard.push((id_hex, loc));
        }
    }
}

#[async_trait::async_trait]
impl ChunkSource for CloudPackChunkSource {
    async fn fetch_full_chunk(&self, id: &Oid) -> anyhow::Result<Option<Vec<u8>>> {
        let id_hex = id.to_hex();
        let loc = {
            let idx = self.state.pack_index.read().await;
            idx.get(&self.repo).and_then(|m| m.get(&id_hex)).cloned()
        };
        let Some(loc) = loc else {
            return Ok(None);
        };

        if (loc.length as u64) < PACK_ENTRY_HEADER {
            // The index entry itself cannot describe a real chunk.
            self.record_corrupt(id_hex.clone(), loc.clone());
            anyhow::bail!(
                "pack entry for chunk {id_hex} in pack {} is shorter than its header",
                loc.pack_oid
            );
        }

        let compressed = self
            .storage
            .get_range(
                &format!("packs/{}", loc.pack_oid),
                loc.offset + PACK_ENTRY_HEADER,
                loc.length as u64 - PACK_ENTRY_HEADER,
            )
            .await
            .map_err(|e| {
                // A read failure says nothing about the bytes: not recorded.
                anyhow::anyhow!(
                    "could not read chunk {id_hex} from pack {}: {e}",
                    loc.pack_oid
                )
            })?;

        // Some cloud SDKs return fewer bytes than asked without an error. A
        // short read says nothing about what the pack holds, so it is an
        // error but never "corrupt" (the same rule as `Unreadable` for pack
        // entries in `handlers::repo`).
        let expected = loc.length as u64 - PACK_ENTRY_HEADER;
        if compressed.len() as u64 != expected {
            anyhow::bail!(
                "short read for chunk {id_hex} in pack {}: got {} of {expected} bytes",
                loc.pack_oid,
                compressed.len()
            );
        }

        let compressor = Arc::clone(&self.compressor);
        let joined = tokio::task::spawn_blocking(move || compressor.decompress(&compressed)).await;
        // Same three-way rule as `super::classify_chunk_verification`, kept
        // here only because that function drops the decompressed bytes.
        match joined {
            Ok(Ok(data)) if blake3::hash(&data).to_hex().as_str() == id_hex => Ok(Some(data)),
            Ok(Ok(_)) | Ok(Err(_)) => {
                self.record_corrupt(id_hex.clone(), loc.clone());
                anyhow::bail!(
                    "chunk {id_hex} in pack {} does not match its id",
                    loc.pack_oid
                )
            }
            Err(join_err) => anyhow::bail!("could not check chunk {id_hex}: {join_err}"),
        }
    }
}
