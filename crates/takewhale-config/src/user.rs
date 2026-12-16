// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! User-wide config (`~/.takewhaleconfig`, like git's `~/.gitconfig`). It holds
//! only `[author]`, the lowest-precedence source of the commit/merge/tag
//! identity. A single file: a `.takewhale/` dir in HOME would make HOME look like
//! a repository.

use crate::AuthorConfig;
use std::path::{Path, PathBuf};

/// `$HOME`, then `%USERPROFILE%`; only an absolute value counts (a relative or
/// empty HOME must never decide where the file is written).
pub fn user_config_path() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|h| h.is_absolute())
        .map(|h| h.join(".takewhaleconfig"))
}

/// `[author]` from the user-wide config; empty when the file is missing or unreadable.
pub fn load_user_author() -> AuthorConfig {
    user_config_path()
        .map(|p| load_author_from(&p))
        .unwrap_or_default()
}

fn load_author_from(path: &Path) -> AuthorConfig {
    #[derive(serde::Deserialize, Default)]
    struct File {
        #[serde(default)]
        author: AuthorConfig,
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return AuthorConfig::default();
    };
    match toml::from_str::<File>(&text) {
        Ok(f) => f.author,
        Err(e) => {
            tracing::warn!("ignoring {}: {e}", path.display());
            AuthorConfig::default()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn reads_author_and_ignores_missing_or_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        assert_eq!(load_author_from(&p), AuthorConfig::default());
        std::fs::write(&p, "[author]\nname = \"A\"\nemail = \"a@x.io\"\n").unwrap();
        let a = load_author_from(&p);
        assert_eq!(
            (a.name.as_deref(), a.email.as_deref()),
            (Some("A"), Some("a@x.io"))
        );
        std::fs::write(&p, "not = [toml").unwrap();
        assert_eq!(load_author_from(&p), AuthorConfig::default());
    }
}
