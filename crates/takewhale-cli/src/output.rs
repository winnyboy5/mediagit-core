// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Shared output formatting utilities for CLI commands.
//!
//! This module provides consistent, colored output formatting with emoji indicators
//! for all Takewhale CLI commands. It ensures a unified user experience across the
//! entire application.
//!
//! # Examples
//!
//! ```rust,ignore
//! use takewhale_cli::output;
//!
//! // Success message
//! output::success("Repository initialized successfully");
//!
//! // Error message
//! output::error("Failed to read configuration file");
//!
//! // Info message
//! output::info("Analyzing repository structure...");
//!
//! // Detail line (key-value pair)
//! output::detail("Branch", "main");
//! output::detail("Commits", "42");
//! ```

use console::style;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};

/// Version of the `--machine` stdout envelope. Bump only on incompatible change.
pub const MACHINE_CONTRACT_VERSION: u32 = 1;

static MACHINE_MODE: AtomicBool = AtomicBool::new(false);

pub fn set_machine_mode(on: bool) {
    MACHINE_MODE.store(on, Ordering::Relaxed);
}

/// `--machine`: stdout carries exactly one JSON envelope, human output is silent.
pub fn machine_mode() -> bool {
    MACHINE_MODE.load(Ordering::Relaxed)
}

/// A prompt was reached in machine mode: the caller (a GUI) must collect the
/// input itself and re-run the command with it supplied.
#[derive(Debug)]
pub struct NeedsInput(pub String);

impl std::fmt::Display for NeedsInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "input required: {}", self.0)
    }
}

impl std::error::Error for NeedsInput {}

/// Call before any interactive prompt; errors with `NeedsInput` in machine mode.
pub fn ensure_interactive(what: &str) -> anyhow::Result<()> {
    if machine_mode() {
        return Err(NeedsInput(what.to_string()).into());
    }
    Ok(())
}

/// A y/N prompt can run: dialoguer reads stdin and draws on stderr, so both
/// must be terminals. Checking stdin alone lets a console-stdin run with
/// redirected output reach dialoguer, which fails with a bare "not a terminal".
pub fn can_prompt() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

static SECRET_STDIN: AtomicBool = AtomicBool::new(false);

/// `--secret-stdin` (requires `--machine`): secret prompts read one line each
/// from stdin instead of failing with `needs_input`.
pub fn set_secret_stdin(on: bool) {
    SECRET_STDIN.store(on, Ordering::Relaxed);
}

/// `--secret-stdin` was given: the caller is supplying a passphrase.
pub fn secret_stdin() -> bool {
    SECRET_STDIN.load(Ordering::Relaxed)
}

/// The only way a secret (passphrase, password, recovery code) enters the
/// process in machine mode: never argv, never env. With `--secret-stdin`,
/// reads exactly one line from stdin (trailing newline stripped) into a
/// zeroizing buffer; without it, `Ok(None)` so the caller falls through to
/// its prompt, which fails with `needs_input` in machine mode.
pub fn read_secret_line(
    what: &str,
) -> anyhow::Result<Option<takewhale_security::Zeroizing<String>>> {
    use std::io::BufRead;
    if !SECRET_STDIN.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let mut line = takewhale_security::Zeroizing::new(String::new());
    let n = std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| CodedError::new("invalid_args", format!("reading {what} from stdin: {e}")))?;
    if n == 0 {
        return Err(CodedError::new(
            "invalid_args",
            format!("--secret-stdin given but stdin was empty ({what})"),
        )
        .into());
    }
    while line.ends_with(['\n', '\r']) {
        line.pop();
    }
    Ok(Some(line))
}

/// An error that carries its own envelope code (e.g. `invalid_args`).
#[derive(Debug)]
pub struct CodedError {
    pub code: &'static str,
    pub message: String,
}

impl CodedError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CodedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodedError {}

/// A remote name the config does not know. Coded so the app can offer "Add remote".
pub fn remote_missing(config_error: String) -> anyhow::Error {
    CodedError::new(
        "remote_missing",
        format!("{config_error}.\n\nAdd it with: takewhale remote add <name> <url>"),
    )
    .into()
}

/// An operation (rebase, cherry-pick) stopped on conflicts. Carries the paths
/// so machine mode can report them; the message is what human mode prints.
#[derive(Debug)]
pub struct ConflictStop {
    pub message: String,
    pub paths: Vec<String>,
    /// The commit being replayed when it stopped.
    pub commit: Option<String>,
}

impl std::fmt::Display for ConflictStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConflictStop {}

/// Envelope error code for a failed command.
pub fn error_code(err: &anyhow::Error) -> &'static str {
    if err.chain().any(|c| c.is::<NeedsInput>()) {
        "needs_input"
    } else if let Some(c) = err.chain().find_map(|c| c.downcast_ref::<CodedError>()) {
        c.code
    } else {
        "error"
    }
}

#[derive(Serialize)]
struct OkEnvelope<'a, T: Serialize> {
    v: u32,
    ok: bool,
    data: &'a T,
    /// Auto-gc is due: the app runs `gc --auto` as its own op next.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    gc_due: bool,
}

static GC_DUE: AtomicBool = AtomicBool::new(false);

/// Machine mode: auto-gc came due, so the next success envelope says so
/// instead of the command scanning the whole repository itself.
pub fn set_gc_due() {
    GC_DUE.store(true, Ordering::Relaxed);
}

#[derive(Serialize)]
struct ErrBody<'a> {
    code: &'a str,
    message: &'a str,
    /// The raw error chain, only when `message` is a rewritten plain sentence.
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<&'a str>,
}

#[derive(Serialize)]
struct ErrEnvelope<'a> {
    v: u32,
    ok: bool,
    error: ErrBody<'a>,
}

/// Print the success envelope as one stdout line.
pub fn emit_ok<T: Serialize>(data: &T) -> anyhow::Result<()> {
    let line = serde_json::to_string(&OkEnvelope {
        v: MACHINE_CONTRACT_VERSION,
        ok: true,
        data,
        gc_due: GC_DUE.load(Ordering::Relaxed),
    })?;
    println!("{line}");
    Ok(())
}

/// Print the failure envelope as one stdout line.
pub fn emit_err(code: &str, message: &str) {
    emit_err_details(code, message, None);
}

/// [`emit_err`] plus the raw chain under `details`.
pub fn emit_err_details(code: &str, message: &str, details: Option<&str>) {
    let line = serde_json::to_string(&ErrEnvelope {
        v: MACHINE_CONTRACT_VERSION,
        ok: false,
        error: ErrBody {
            code,
            message,
            details,
        },
    })
    .expect("error envelope serializes");
    println!("{line}");
}

/// Print a success message with green checkmark emoji.
///
/// # Examples
///
/// ```rust,ignore
/// output::success("Repository initialized successfully");
/// // Output: ✅ Repository initialized successfully
/// ```
pub fn success(msg: &str) {
    if machine_mode() {
        return;
    }
    println!("{} {}", style("✅").green().bold(), msg);
}

/// Print an error message to stderr with red X emoji.
///
/// # Examples
///
/// ```rust,ignore
/// output::error("Failed to connect to remote");
/// // Output (stderr): ❌ Failed to connect to remote
/// ```
pub fn error(msg: &str) {
    if machine_mode() {
        return;
    }
    eprintln!("{} {}", style("❌").red().bold(), msg);
}

/// Print an informational message with cyan info emoji.
///
/// # Examples
///
/// ```rust,ignore
/// output::info("Scanning for media files...");
/// // Output: ℹ️  Scanning for media files...
/// ```
pub fn info(msg: &str) {
    if machine_mode() {
        return;
    }
    println!("{} {}", style("ℹ️").cyan(), msg);
}

/// Print a warning message with yellow warning emoji.
///
/// # Examples
///
/// ```rust,ignore
/// output::warning("Large file detected (>100MB)");
/// // Output: ⚠️  Large file detected (>100MB)
/// ```
pub fn warning(msg: &str) {
    if machine_mode() {
        return;
    }
    println!("{} {}", style("⚠️").yellow(), msg);
}

/// Print a detail line with key-value formatting.
///
/// The key is displayed in regular text, and the value is highlighted in cyan.
/// This is useful for displaying configuration details or status information.
///
/// # Examples
///
/// ```rust,ignore
/// output::detail("Repository path", "/home/user/project");
/// output::detail("Initial branch", "main");
/// output::detail("Storage backend", "local");
/// // Output:
/// //   Repository path: /home/user/project
/// //   Initial branch: main
/// //   Storage backend: local
/// ```
pub fn detail(key: &str, value: &str) {
    if machine_mode() {
        return;
    }
    println!("  {}: {}", key, style(value).cyan());
}

/// Print a header message with film emoji (for Takewhale branding).
///
/// # Examples
///
/// ```rust,ignore
/// output::header("Initializing Takewhale repository...");
/// // Output: 🎬 Initializing Takewhale repository...
/// ```
pub fn header(msg: &str) {
    if machine_mode() {
        return;
    }
    println!("{} {}", style("🎬").green().bold(), msg);
}

/// Print a progress indicator message.
///
/// # Examples
///
/// ```rust,ignore
/// output::progress("Compressing media files...");
/// // Output: 🔄 Compressing media files...
/// ```
pub fn progress(msg: &str) {
    if machine_mode() {
        return;
    }
    println!("{} {}", style("🔄").cyan(), msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_output_functions_compile() {
        // Compile-time verification that all output functions exist
        // These don't actually test output, just ensure the API is correct
        let _ = success;
        let _ = error;
        let _ = info;
        let _ = warning;
        let _ = detail;
        let _ = header;
        let _ = progress;
    }

    #[test]
    fn needs_input_maps_to_its_code_even_with_context() {
        let plain = anyhow::anyhow!("boom");
        assert_eq!(error_code(&plain), "error");
        let needs = anyhow::Error::from(NeedsInput("passphrase".into())).context("unlocking");
        assert_eq!(error_code(&needs), "needs_input");
    }
}

/// Error text is printed to a terminal, logs and the desktop app. Drop
/// `user:password@` and any `?query` / `#fragment` (presigned URLs carry their
/// signature there) from every URL in it, and every control character (a
/// server controls part of this text). Newlines stay.
pub fn scrub(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '>' | '<'))
            .unwrap_or(tail.len());
        let url = &tail[..end];
        let (authority, path) = url.split_at(url.find('/').unwrap_or(url.len()));
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        // With no path, the query sits right after the host.
        let host = host.split(['?', '#']).next().unwrap_or(host);
        let path = path.split(['?', '#']).next().unwrap_or(path);
        out.push_str(host);
        out.push_str(path);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect()
}

#[cfg(test)]
mod scrub_tests {
    use super::scrub;

    #[test]
    fn drops_credentials() {
        assert_eq!(
            scrub("error sending request for url (https://bob:s3cret@host:9/r/info)"),
            "error sending request for url (https://host:9/r/info)"
        );
    }

    #[test]
    fn drops_presigned_query_and_fragment() {
        assert_eq!(
            scrub(
                "failed: https://b.s3.example.com/k/o?X-Amz-Signature=abc123&X-Amz-Credential=AKIA#frag now"
            ),
            "failed: https://b.s3.example.com/k/o now"
        );
        assert_eq!(scrub("(https://host:9?token=zzz)"), "(https://host:9)");
    }

    #[test]
    fn drops_control_characters_but_keeps_newlines() {
        assert_eq!(scrub("plain \u{1b}[31mred\nnext"), "plain [31mred\nnext");
        assert_eq!(scrub("no url here"), "no url here");
    }
}
