// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #154: where a partial clone's promised files come from.
//!
//! A partial clone (`.takewhale/partial`) holds every commit, tree and small
//! file, but a large file only once something needs it. [`arm`] installs a
//! [`RemoteFetcher`] for the process, the way the at-rest key is armed, so
//! every object store the command builds can fetch a promised file from the
//! remote the clone came from. Outside a partial clone it does nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use takewhale_versioning::{ObjectDatabase, ObjectFetcher, Oid};

/// Fetches promised objects from one remote of one repository.
pub struct RemoteFetcher {
    repo_root: PathBuf,
    remote: String,
}

impl RemoteFetcher {
    pub fn new(repo_root: &Path, remote: &str) -> Self {
        Self {
            repo_root: repo_root.to_path_buf(),
            remote: remote.to_string(),
        }
    }
}

#[async_trait::async_trait]
impl ObjectFetcher for RemoteFetcher {
    async fn fetch(&self, odb: &ObjectDatabase, oids: &[Oid]) -> anyhow::Result<()> {
        let config = takewhale_config::Config::load(&self.repo_root).await?;
        let url = config.resolve_remote_url(&self.remote).map_err(|e| {
            anyhow::anyhow!(
                "this partial clone needs remote '{}' to download large files: {e}",
                self.remote
            )
        })?;
        let (credentials, source) =
            crate::repo::resolve_credentials_tiered(&self.repo_root, &config, &self.remote);
        let concurrency = config.performance.download_concurrency;
        tracing::debug!(count = oids.len(), remote = %self.remote, "fetching promised objects");
        // Hold chunks.lock shared like every other chunk writer, so a `gc` in
        // another shell cannot sweep a reused chunk before its manifest lands.
        let _chunks = crate::chunks_lock::shared(&self.repo_root).await?;
        let mut joined = download(&url, credentials, concurrency, odb, oids).await;
        // As clone and fetch do: a stored credential may have expired, so on a
        // 401 forget it and try once more with the next tier.
        if let Err(e) = &joined
            && crate::repo::invalidate_on_unauthorized(&config, &self.remote, source, e)
        {
            let credentials =
                crate::repo::resolve_credentials(&self.repo_root, &config, &self.remote);
            joined = download(&url, credentials, concurrency, odb, oids).await;
        }
        joined.map_err(|e| {
            anyhow::anyhow!(
                "could not download {} large file(s) from remote '{}' ({url}): {e:#}. \
                 This is a partial clone, so large files are downloaded when needed; \
                 check the connection and try again",
                oids.len(),
                self.remote
            )
        })
    }
}

/// One download of `oids` into `odb`.
///
/// The chunked download's future cannot be proven Send (its progress callback
/// has a higher-ranked `&str` argument), and the fetcher's future must be. So it
/// runs on a blocking thread with its own small runtime, as the mmap chunker
/// already does; only owned values cross over.
async fn download(
    url: &str,
    credentials: takewhale_protocol::Credentials,
    concurrency: Option<usize>,
    odb: &ObjectDatabase,
    oids: &[Oid],
) -> anyhow::Result<()> {
    let mut client =
        takewhale_protocol::ProtocolClient::new(url.to_string()).with_credentials(credentials);
    if let Some(n) = concurrency {
        client = client.with_concurrent_downloads(n);
    }
    let (task_odb, task_oids) = (odb.clone(), oids.to_vec());
    tokio::task::spawn_blocking(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(anyhow::Error::from)?
            .block_on(client.fetch_missing_objects(&task_odb, &task_oids))
    })
    .await
    .map_err(|e| anyhow::anyhow!("the download task failed: {e}"))?
}

/// Install the fetcher for this process when `repo_root` is a partial clone.
pub fn arm(repo_root: &Path) -> anyhow::Result<()> {
    let Some(partial) = takewhale_versioning::partial::load(repo_root) else {
        return Ok(());
    };
    takewhale_versioning::set_process_fetcher(Arc::new(RemoteFetcher::new(
        repo_root,
        &partial.remote,
    )))
}
