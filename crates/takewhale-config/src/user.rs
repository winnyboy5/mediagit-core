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

/// The user config holds two short strings; anything bigger is not one.
pub const MAX_USER_CONFIG_BYTES: u64 = 64 * 1024;

/// Repo config files are a few KiB; anything over this is not one.
pub const MAX_CONFIG_FILE_BYTES: u64 = 1024 * 1024;

/// Read a small config file with a bound. Only a regular file is read (a
/// FIFO would block every command that reads it); a file over `limit` bytes
/// is an `InvalidData` error rather than loaded whole. A config switched off
/// by linking it to `/dev/null` reads as empty. A missing file is
/// `NotFound`, as from `std::fs`.
pub fn read_bounded(path: &Path, limit: u64) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    // Open first and judge the opened handle (#188): a check on the path and
    // a later open could see two different files. Non-blocking, so opening a
    // FIFO returns at once instead of waiting for a writer.
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut opts, libc::O_NONBLOCK);
    let file = match opts.open(path) {
        Ok(f) => f,
        // Windows will not open a folder; report it as the not-a-file case.
        Err(e)
            if e.kind() != ErrorKind::NotFound
                && std::fs::metadata(path).is_ok_and(|m| !m.is_file()) =>
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "not a regular file (a FIFO, device or folder); replace it with a regular file",
            ));
        }
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        if std::fs::canonicalize(path).is_ok_and(|p| p == Path::new("/dev/null")) {
            return Ok(String::new());
        }
        return Err(Error::new(
            ErrorKind::InvalidData,
            "not a regular file (a FIFO, device or folder); replace it with a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    // Check the size before decoding: a cut at `limit + 1` can split a
    // multi-byte character.
    if bytes.len() as u64 > limit {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!("larger than {limit} bytes"),
        ));
    }
    String::from_utf8(bytes).map_err(|e| Error::new(ErrorKind::InvalidData, e))
}

fn load_author_from(path: &Path) -> AuthorConfig {
    #[derive(serde::Deserialize, Default)]
    struct File {
        #[serde(default)]
        author: AuthorConfig,
    }
    let text = match read_bounded(path, MAX_USER_CONFIG_BYTES) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return AuthorConfig::default(),
        Err(e) => {
            tracing::warn!("ignoring {}: {e}", path.display());
            return AuthorConfig::default();
        }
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

    // The file is read on every commit, so it is read with a bound: an
    // oversized file is ignored rather than loaded whole.
    #[test]
    fn an_oversized_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        let mut text = String::from("[author]\nname = \"A\"\nemail = \"a@x.io\"\n");
        text.push_str(&"# padding\n".repeat(MAX_USER_CONFIG_BYTES as usize / 10 + 1));
        std::fs::write(&p, text).unwrap();
        assert_eq!(load_author_from(&p), AuthorConfig::default());
        assert!(read_bounded(&p, MAX_USER_CONFIG_BYTES).is_err());
    }

    // A FIFO (or any non-file) in its place must not block every commit.
    #[cfg(unix)]
    #[test]
    fn a_fifo_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        let ok = std::process::Command::new("mkfifo")
            .arg(&p)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return; // no mkfifo here
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(load_author_from(&p));
        });
        let got = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("reading a FIFO blocked");
        assert_eq!(got, AuthorConfig::default());
    }

    // Re-review #128: the regular-file check follows symlinks, so a config
    // kept elsewhere (a dotfiles repo) and linked in is still read, while a
    // link to a device such as /dev/zero is refused.
    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_regular_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles.toml");
        std::fs::write(&real, "[author]\nname = \"A\"\nemail = \"a@x.io\"\n").unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(load_author_from(&link).name.as_deref(), Some("A"));
        let dev = dir.path().join("dev.toml");
        std::os::unix::fs::symlink("/dev/zero", &dev).unwrap();
        assert!(read_bounded(&dev, MAX_USER_CONFIG_BYTES).is_err());
    }

    // A config switched off by linking it to /dev/null reads as empty, with
    // no warning on every command.
    #[cfg(unix)]
    #[test]
    fn a_link_to_dev_null_reads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink("/dev/null", &link).unwrap();
        assert_eq!(read_bounded(&link, MAX_USER_CONFIG_BYTES).unwrap(), "");
    }

    // Re-review #128: an oversized file is reported as oversized, even when
    // the cut at `limit + 1` falls inside a multi-byte character (it was
    // reported as "stream did not contain valid UTF-8").
    #[test]
    fn an_oversized_file_reports_its_size_not_a_utf8_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        let limit = 16;
        // 2 + 2*n bytes: the cut at limit + 1 = 17 splits an `é`.
        std::fs::write(&p, format!("##{}", "é".repeat(20))).unwrap();
        let e = read_bounded(&p, limit).unwrap_err();
        assert!(e.to_string().contains("larger than"), "{e}");
    }
}
