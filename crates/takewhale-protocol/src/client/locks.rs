// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::*;

// ============================================================================
// File-locking client (B4) — mirrors the server's HTTP surface over
// `crate::locks` (see `crates/takewhale-server/src/handlers/locks.rs`).
// ============================================================================

/// Information about a lock, returned by `create_lock` and `list_locks`.
/// Field names mirror the server's `LockResponse` DTO exactly.
#[derive(serde::Deserialize, Debug, Clone)]
pub struct LockInfo {
    pub lock_id: String,
    pub path: String,
    pub owner: String,
    pub created_at: u64,
}

impl ProtocolClient {
    /// POST /:repo/locks — acquire a lock on `path`.
    ///
    /// `owner` is required when talking to a no-auth server (it has no
    /// other identity to attribute the lock to); an authenticated server
    /// derives the owner from the token instead and ignores this field.
    ///
    /// On 409 (already locked), returns an error naming the current owner
    /// and lock id so the caller doesn't need to re-parse anything.
    pub async fn create_lock(&self, path: &str, owner: Option<String>) -> Result<LockInfo> {
        #[derive(serde::Serialize)]
        struct Req<'a> {
            path: &'a str,
            owner: Option<String>,
        }
        #[derive(serde::Deserialize)]
        struct Conflict {
            #[allow(dead_code)]
            error: String,
            owner: String,
            lock_id: String,
        }

        let url = format!("{}/locks", self.base_url);
        // not retried: allocates a lock_id, a repeat gets 409.
        let resp = crate::client::send_control("POST /locks", crate::client::Retry::Never, || {
            // `owner` is cloned, not moved: the closure is `Fn` and gets
            // re-invoked per 429 retry, so moving it out compiles only once.
            self.client
                .post(&url)
                .json(&Req {
                    path,
                    owner: owner.clone(),
                })
                .send()
        })
        .await
        .context("Failed to POST /locks")?;

        if resp.status().as_u16() == 409 {
            let conflict: Conflict = resp
                .json()
                .await
                .context("Failed to parse lock conflict response")?;
            anyhow::bail!(
                "'{}' is already locked by {} (lock {})",
                path,
                conflict.owner,
                conflict.lock_id
            );
        }
        if !resp.status().is_success() {
            return Err(crate::http_error::fail("POST", "/locks", resp).await);
        }
        resp.json::<LockInfo>()
            .await
            .context("Failed to parse lock response")
    }

    /// GET /:repo/locks — list active locks (server sorts by path).
    pub async fn list_locks(&self) -> Result<Vec<LockInfo>> {
        #[derive(serde::Deserialize)]
        struct Resp {
            locks: Vec<LockInfo>,
        }

        let url = format!("{}/locks", self.base_url);
        let resp = crate::client::send_control("GET /locks", crate::client::Retry::Safe, || {
            self.client.get(&url).send()
        })
        .await
        .context("Failed to GET /locks")?;
        if !resp.status().is_success() {
            return Err(crate::http_error::fail("GET", "/locks", resp).await);
        }
        Ok(resp
            .json::<Resp>()
            .await
            .context("Failed to parse /locks response")?
            .locks)
    }

    /// DELETE /:repo/locks/:lock_id?force=1 — release a lock.
    ///
    /// `force` requires `repo:admin` on the server and bypasses the owner
    /// check. `owner` names who is releasing the lock; a no-auth server
    /// compares it with the lock's recorded owner (an authenticated server
    /// uses the credential and ignores it).
    pub async fn delete_lock(&self, lock_id: &str, force: bool, owner: Option<&str>) -> Result<()> {
        let url = format!("{}/locks/{}", self.base_url, lock_id);
        let mut req = self.client.delete(&url);
        if force {
            req = req.query(&[("force", "1")]);
        }
        if let Some(owner) = owner {
            req = req.query(&[("owner", owner)]);
        }
        let resp = req
            .send()
            .await
            .context("Failed to DELETE /locks/:lock_id")?;
        if !resp.status().is_success() {
            return Err(
                crate::http_error::fail("DELETE", &format!("/locks/{}", lock_id), resp).await,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_info_deserializes_server_response_shape() {
        let json = r#"{"lock_id":"abc123","path":"assets/foo.psd","owner":"alice","created_at":1700000000}"#;
        let info: LockInfo = serde_json::from_str(json).unwrap();
        assert_eq!(info.lock_id, "abc123");
        assert_eq!(info.path, "assets/foo.psd");
        assert_eq!(info.owner, "alice");
        assert_eq!(info.created_at, 1700000000);
    }

    #[test]
    fn list_locks_response_shape_parses() {
        #[derive(serde::Deserialize)]
        struct Resp {
            locks: Vec<LockInfo>,
        }
        let json = r#"{"locks":[{"lock_id":"a","path":"p1","owner":"bob","created_at":1},{"lock_id":"b","path":"p2","owner":"carol","created_at":2}]}"#;
        let resp: Resp = serde_json::from_str(json).unwrap();
        assert_eq!(resp.locks.len(), 2);
        assert_eq!(resp.locks[1].owner, "carol");
        assert_eq!(resp.locks[1].path, "p2");
    }
}
