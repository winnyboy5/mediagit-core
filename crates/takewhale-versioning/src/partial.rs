// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #154: the marker that makes a repository a partial clone.
//!
//! `.takewhale/partial` names the remote that promised the large files this
//! clone left out, and the filter it was cloned with. A sidecar file (like
//! `lazy-refs`) because `config.toml` refuses unknown fields. Its presence is
//! the only thing that turns on-demand fetching on, so a full clone never
//! changes behaviour.

use std::path::{Path, PathBuf};

/// The only filter today: leave out large files (chunked or sized deltas).
pub const FILTER_LARGE: &str = "large";

/// What `.takewhale/partial` records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partial {
    /// The remote the promised files come from.
    pub remote: String,
    /// The filter the clone and later fetches send.
    pub filter: String,
    /// The server URL the clone came from (#180): push refuses any other, even
    /// under the same remote name. `None` in a marker written without it.
    pub url: Option<String>,
}

fn file(repo_root: &Path) -> PathBuf {
    repo_root.join(".takewhale").join("partial")
}

/// The marker, or `None` for a full clone (or a marker that can't be read).
pub fn load(repo_root: &Path) -> Option<Partial> {
    let text = std::fs::read_to_string(file(repo_root)).ok()?;
    let mut remote = None;
    let mut filter = None;
    let mut url = None;
    for line in text.lines() {
        match line.split_once(' ') {
            Some(("remote", v)) if !v.trim().is_empty() => remote = Some(v.trim().to_string()),
            Some(("filter", v)) if !v.trim().is_empty() => filter = Some(v.trim().to_string()),
            Some(("url", v)) if !v.trim().is_empty() => url = Some(v.trim().to_string()),
            _ => {}
        }
    }
    Some(Partial {
        remote: remote?,
        filter: filter?,
        url,
    })
}

/// Whether this repository is a partial clone.
pub fn is_partial(repo_root: &Path) -> bool {
    load(repo_root).is_some()
}

/// Forget the partial-clone setting: used when a clone is resumed without
/// `--partial`, so a marker from the interrupted attempt does not linger.
pub fn remove(repo_root: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(file(repo_root)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Record the repository as a partial clone (atomically, so a crash never
/// leaves half a marker).
pub fn save(repo_root: &Path, partial: &Partial) -> anyhow::Result<()> {
    for v in [&partial.remote, &partial.filter]
        .into_iter()
        .chain(partial.url.as_ref())
    {
        anyhow::ensure!(
            !v.is_empty() && !v.contains(char::is_whitespace),
            "invalid partial clone setting {v:?}"
        );
    }
    let mut text = format!("remote {}\nfilter {}\n", partial.remote, partial.filter);
    if let Some(url) = &partial.url {
        text.push_str(&format!("url {url}\n"));
    }
    Ok(crate::atomic_write::write_atomic(
        &file(repo_root),
        text.as_bytes(),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".takewhale")).unwrap();
        assert!(!is_partial(dir.path()));
        let p = Partial {
            remote: "origin".into(),
            filter: FILTER_LARGE.into(),
            url: Some("https://example.test/repo".into()),
        };
        save(dir.path(), &p).unwrap();
        assert_eq!(load(dir.path()), Some(p));
        assert!(is_partial(dir.path()));
    }

    #[test]
    fn an_incomplete_marker_is_not_a_partial_clone() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".takewhale")).unwrap();
        std::fs::write(dir.path().join(".takewhale/partial"), "remote origin\n").unwrap();
        assert_eq!(load(dir.path()), None);
    }
}
