// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! One place that turns a failed command into a code, a plain sentence and
//! the raw chain.
//!
//! Typed errors from the protocol client ([`HttpError`], `reqwest::Error`) and
//! common OS errors (`io::Error`) map to a stable `code` plus one short
//! sentence with a next action. Errors that already carry their own code
//! ([`crate::output::CodedError`], needs-input) are left alone. Everything
//! shown goes through [`crate::output::scrub`], so no URL credential, token or
//! query string reaches a person.

use takewhale_protocol::http_error::{HttpError, HttpErrorKind};

/// What `main` prints for a failed command.
#[derive(Debug, PartialEq, Eq)]
pub struct Friendly {
    pub code: &'static str,
    /// Plain sentence plus one next action. Safe to show.
    pub message: String,
    /// The full `{:#}` chain, scrubbed. For a "Details" fold.
    pub details: String,
    /// The message names the locked or denied file, so `details` only adds OS
    /// error codes and can stay behind `--verbose`.
    pub names_file: bool,
}

/// OS-level problems with a code of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Os {
    Refused,
    TimedOut,
    Denied,
    InUse,
    Exists,
    DiskFull,
}

fn os_problem(e: &std::io::Error) -> Option<Os> {
    use std::io::ErrorKind as K;
    // Windows sharing (32) and lock (33) violations have no stable ErrorKind.
    #[cfg(windows)]
    if matches!(e.raw_os_error(), Some(32 | 33)) {
        return Some(Os::InUse);
    }
    match e.kind() {
        K::ConnectionRefused => Some(Os::Refused),
        K::TimedOut => Some(Os::TimedOut),
        K::PermissionDenied => Some(Os::Denied),
        K::ResourceBusy | K::ExecutableFileBusy => Some(Os::InUse),
        K::AlreadyExists => Some(Os::Exists),
        K::StorageFull => Some(Os::DiskFull),
        _ => None,
    }
}

fn os_friendly(p: Os) -> (&'static str, &'static str) {
    match p {
        Os::Refused => (
            "server_unreachable",
            "Cannot reach the server. Check the address and that the server is running, then try again.",
        ),
        Os::TimedOut => (
            "server_timeout",
            "The server did not answer in time. Check your connection and try again.",
        ),
        Os::Denied => (
            "permission_denied",
            "Access to a file or folder was denied. It may be open in another program or read-only. Close that program or check its permissions, then try again.",
        ),
        Os::InUse => (
            "file_in_use",
            "A file is in use by another program. Close that program, then try again.",
        ),
        Os::Exists => (
            "already_exists",
            "A file or folder with that name already exists. Choose another name or remove it first.",
        ),
        Os::DiskFull => (
            "disk_full",
            "The disk is full. Free some space, then try again.",
        ),
    }
}

/// Code and sentence for a status the server answered with. `reason` is the
/// server's own text (400/409), used when it sent one.
pub fn http_friendly(h: &HttpError) -> (&'static str, String) {
    let reason = h.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    match h.kind {
        HttpErrorKind::Unauthorized => (
            "not_signed_in",
            match reason {
                // e.g. "Invalid credentials" from a login attempt.
                Some(r) => format!("{}. Sign in and try again (takewhale auth login <server>).", r.trim_end_matches('.')),
                None => "You are not signed in, or your sign-in expired. Sign in and try again (takewhale auth login <server>).".into(),
            },
        ),
        HttpErrorKind::Forbidden => (
            "no_access",
            "This account cannot do that here. Ask a server admin to give it access.".into(),
        ),
        HttpErrorKind::NotFound => (
            "remote_not_found",
            "The server does not have that. Check the repository name and the server address.".into(),
        ),
        HttpErrorKind::Conflict => (
            "conflict",
            match reason {
                Some(r) => r.to_owned(),
                None => "That conflicts with what is already on the server. Refresh and try again.".into(),
            },
        ),
        HttpErrorKind::BadRequest => (
            "request_rejected",
            match reason {
                Some(r) => r.to_owned(),
                None => "The server refused the request. Check what you entered and try again.".into(),
            },
        ),
        HttpErrorKind::Server => (
            "server_error",
            match reason {
                Some(r) => format!("The server hit a problem: {r}. Try again in a moment; if it keeps happening, tell the server admin."),
                None => "The server hit a problem. Try again in a moment; if it keeps happening, tell the server admin.".into(),
            },
        ),
        HttpErrorKind::Other => (
            "request_failed",
            "The server could not complete the request. Try again in a moment.".into(),
        ),
    }
}

/// `host:port` of the URL a failed request used, without credentials or query.
fn target(e: &reqwest::Error) -> Option<String> {
    let u = e.url()?;
    let host = u.host_str()?;
    Some(match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    })
}

/// Map `err` to a friendly code and sentence, or `None` when nothing in the
/// chain is recognised (errors that carry their own code have nothing mappable in them).
pub fn friendly(err: &anyhow::Error) -> Option<Friendly> {
    // Errors that carry their own code (needs-input, CodedError) keep it.
    if crate::output::error_code(err) != "error" {
        return None;
    }
    let (code, message) = err.chain().find_map(|c| {
        if let Some(h) = c.downcast_ref::<HttpError>() {
            return Some(http_friendly(h));
        }
        if let Some(r) = c.downcast_ref::<reqwest::Error>() {
            let at = target(r).map(|t| format!(" at {t}")).unwrap_or_default();
            return match takewhale_protocol::http_error::classify_transport(r) {
                takewhale_protocol::http_error::TransportKind::Unreachable => Some((
                    "server_unreachable",
                    format!("Cannot reach the server{at}. Check the address and your network, then try again."),
                )),
                takewhale_protocol::http_error::TransportKind::TimedOut => Some((
                    "server_timeout",
                    format!("The server{at} did not answer in time. Check your connection and try again."),
                )),
                takewhale_protocol::http_error::TransportKind::Other => None,
            };
        }
        if let Some(io) = c.downcast_ref::<std::io::Error>() {
            return os_problem(io).map(|p| {
                let (code, text) = os_friendly(p);
                // Name the file when a context line of the chain carries its path (R-12).
                let text = match (p, file_name_in_chain(err)) {
                    (Os::InUse | Os::Denied, Some(n)) => text.replacen('.', &format!(" ({n})."), 1),
                    _ => text.to_owned(),
                };
                (code, text)
            });
        }
        None
    })?;
    let names_file =
        matches!(code, "file_in_use" | "permission_denied") && file_name_in_chain(err).is_some();
    Some(Friendly {
        code,
        message: crate::output::scrub(&message),
        details: scrubbed_chain(err),
        names_file,
    })
}

/// File name of the first absolute path any message in the chain mentions
/// (`Failed to read file: C:/repo/b.txt: ...`, `Failed to rename C:/repo/b.txt.mgtmp to ...`).
/// The path ends at `: `, ` to ` or ` (`; a `.mgtmp` temp suffix is dropped.
fn file_name_in_chain(err: &anyhow::Error) -> Option<String> {
    err.chain().find_map(|c| file_name_in(&c.to_string()))
}

fn file_name_in(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let start = (0..b.len()).find(|&i| {
        let boundary = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        let drive = i + 2 < b.len()
            && b[i].is_ascii_alphabetic()
            && b[i + 1] == b':'
            && (b[i + 2] == b'\\' || b[i + 2] == b'/');
        let unix = b[i] == b'/' && (i == 0 || b[i - 1] == b' ');
        boundary && (drive || unix)
    })?;
    let rest = &s[start..];
    let from = if rest.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        1
    };
    // Paths may contain " (" and " to " (`shot (2).psd`, `Back to School\`): cut only at
    // the retry note and at a rename's " to " that starts the second path.
    let tail = &rest[from..];
    let to_path = tail.match_indices(" to ").map(|(i, _)| i).find(|&i| {
        let n = tail.as_bytes();
        let j = i + 4;
        n.get(j) == Some(&b'/')
            || (n.get(j).is_some_and(u8::is_ascii_alphabetic) && n.get(j + 1) == Some(&b':'))
    });
    let end = [tail.find(": "), tail.find(" (first attempt"), to_path]
        .into_iter()
        .flatten()
        .min()
        .map_or(rest.len(), |i| i + from);
    let path = rest[..end].trim_end_matches(".mgtmp");
    let name = path.rsplit(['\\', '/']).next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The full `{:#}` chain with URL credentials, query strings and fragments removed.
pub fn scrubbed_chain(err: &anyhow::Error) -> String {
    crate::output::scrub(&format!("{err:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use takewhale_protocol::http_error::http_error;

    fn code_of(e: anyhow::Error) -> Option<&'static str> {
        friendly(&e).map(|f| f.code)
    }

    #[test]
    fn status_maps_to_code() {
        let table = [
            (400, "request_rejected"),
            (401, "not_signed_in"),
            (403, "no_access"),
            (404, "remote_not_found"),
            (409, "conflict"),
            (422, "request_rejected"),
            (500, "server_error"),
            (503, "server_error"),
            (418, "request_failed"),
        ];
        for (status, code) in table {
            let e: anyhow::Error = http_error("GET", "/x", status, "").into();
            assert_eq!(code_of(e.context("outer")), Some(code), "{status}");
        }
    }

    #[test]
    fn server_reason_is_the_sentence_for_400_and_409() {
        let body =
            r#"{"code":"password_too_short","message":"Passwords need at least 8 characters."}"#;
        for status in [400, 409] {
            let e: anyhow::Error = http_error("POST", "/auth/users", status, body).into();
            assert_eq!(
                friendly(&e).unwrap().message,
                "Passwords need at least 8 characters."
            );
        }
    }

    #[test]
    fn a_401_with_a_server_reason_shows_the_reason() {
        let e: anyhow::Error = http_error(
            "POST",
            "/auth/login",
            401,
            r#"{"error":"Invalid credentials"}"#,
        )
        .into();
        let f = friendly(&e).unwrap();
        assert_eq!(f.code, "not_signed_in");
        assert_eq!(
            f.message,
            "Invalid credentials. Sign in and try again (takewhale auth login <server>)."
        );
    }

    #[test]
    fn a_coded_error_with_an_io_source_keeps_its_code() {
        // io::Error::source() is its inner error's source, so hang the CodedError there.
        #[derive(Debug)]
        struct Inner(crate::output::CodedError);
        impl std::fmt::Display for Inner {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "inner")
            }
        }
        impl std::error::Error for Inner {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let io = std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            Inner(crate::output::CodedError::new("invalid_args", "bad")),
        );
        let e = anyhow::Error::new(io);
        assert!(e.chain().any(|c| c.is::<std::io::Error>()));
        assert_eq!(crate::output::error_code(&e), "invalid_args");
        assert!(friendly(&e).is_none());
    }

    #[cfg(windows)]
    const OS_TABLE: &[(i32, &str)] = &[
        (5, "permission_denied"),
        (32, "file_in_use"),
        (33, "file_in_use"),
        (183, "already_exists"),
        (80, "already_exists"),
        (112, "disk_full"),
        (10061, "server_unreachable"),
        (10060, "server_timeout"),
    ];
    #[cfg(unix)]
    const OS_TABLE: &[(i32, &str)] = &[
        (13, "permission_denied"),
        (1, "permission_denied"),
        (16, "file_in_use"),
        (26, "file_in_use"),
        (17, "already_exists"),
        (28, "disk_full"),
        // ECONNREFUSED / ETIMEDOUT differ: Linux 111/110, macOS 61/60.
        #[cfg(target_os = "linux")]
        (111, "server_unreachable"),
        #[cfg(target_os = "linux")]
        (110, "server_timeout"),
        #[cfg(target_os = "macos")]
        (61, "server_unreachable"),
        #[cfg(target_os = "macos")]
        (60, "server_timeout"),
    ];

    #[test]
    fn os_code_maps_to_code_and_sentence() {
        for (raw, code) in OS_TABLE {
            let io = std::io::Error::from_raw_os_error(*raw);
            let e = anyhow::Error::new(io).context("writing the file");
            let f = friendly(&e).unwrap_or_else(|| panic!("os error {raw} not mapped"));
            assert_eq!(f.code, *code, "os error {raw}");
            assert!(
                f.message.ends_with('.') && !f.message.contains("os error"),
                "{}",
                f.message
            );
        }
    }

    #[test]
    fn unknown_and_explicitly_coded_errors_are_left_alone() {
        assert_eq!(code_of(anyhow::anyhow!("something odd")), None);
        let coded = anyhow::Error::new(crate::output::CodedError::new("invalid_args", "bad"));
        assert_eq!(code_of(coded), None);
    }

    #[tokio::test]
    async fn dead_endpoint_is_unreachable_and_leaks_nothing() {
        takewhale_protocol::ensure_crypto_provider();
        let r = reqwest::Client::new()
            .get("http://bob:s3cret@127.0.0.1:1/repo?token=tok123")
            .send()
            .await
            .unwrap_err();
        let f = friendly(&anyhow::Error::new(r).context("Failed to send GET /info/refs")).unwrap();
        assert_eq!(f.code, "server_unreachable");
        assert!(f.message.contains("127.0.0.1:1"), "{}", f.message);
        for text in [&f.message, &f.details] {
            for secret in ["s3cret", "tok123", "bob"] {
                assert!(!text.contains(secret), "{secret} leaked in {text}");
            }
        }
    }

    #[test]
    fn unfriendly_chain_text_drops_the_query() {
        let e = anyhow::anyhow!("PUT https://b.example/k?X-Amz-Signature=abc123 failed");
        let t = scrubbed_chain(&e);
        assert!(t.contains("b.example/k") && !t.contains("abc123"), "{t}");
    }

    #[test]
    fn the_locked_file_is_named_from_the_context_lines() {
        assert_eq!(
            file_name_in(
                r"Failed to read file: D:\work\R-12\b.txt: The process cannot access (os error 32)"
            )
            .as_deref(),
            Some("b.txt")
        );
        assert_eq!(
            file_name_in(
                r"Failed to rename D:\w\b.txt.mgtmp to D:\w\b.txt (first attempt: x; retried)"
            )
            .as_deref(),
            Some("b.txt")
        );
        assert_eq!(
            file_name_in("Failed to read file: /tmp/r/b c.txt: busy").as_deref(),
            Some("b c.txt")
        );
        assert_eq!(file_name_in("no path in this text"), None);
        // Media names with " (" or " to " stay whole.
        assert_eq!(
            file_name_in(r"Failed to read file: D:\proj\shot (2).psd: busy").as_deref(),
            Some("shot (2).psd")
        );
        assert_eq!(
            file_name_in(r"Failed to rename D:\Back to School\b.psd.mgtmp to D:\Back to School\b.psd (first attempt: x)").as_deref(),
            Some("b.psd")
        );
    }

    #[test]
    fn details_keep_the_chain() {
        let e: anyhow::Error = http_error("GET", "/info/refs", 401, "").into();
        let f = friendly(&e.context("fetch failed")).unwrap();
        assert!(f.details.contains("fetch failed") && f.details.contains("401"));
    }
}
