// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Typed commands for the History, Inspector, Branches, Locks, Sync, Merge, Compare,
//! Stash and undo views.
//!
//! Each command builds its argv here (never forwarded from the webview),
//! validates every user-controlled piece, and runs the CLI through the
//! [`Engine`]. Mutating commands go through the per-repo write queue; reads
//! run concurrently. Only transfers register for cancellation.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tauri::Manager;
use tauri::ipc::Channel;
use tokio::sync::Mutex as AsyncMutex;

use super::{Ops, Throttle, clone_source_ok, plain_arg, repo_path, repo_relative};
use crate::engine::{Engine, EngineError, Progress, Secret};

/// One mutating operation per repository at a time; reads are not queued.
#[derive(Default)]
pub struct RepoQueues(Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>);

impl RepoQueues {
    fn lane(&self, repo: &Path) -> Arc<AsyncMutex<()>> {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(m.entry(repo.to_path_buf()).or_default())
    }

    /// Run `work` once every earlier write on `repo` has finished.
    pub async fn write<T>(&self, repo: &Path, work: impl Future<Output = T>) -> T {
        let _turn = self.lane(repo).lock_owned().await;
        work.await
    }
}

fn invalid(what: &str, value: &str) -> EngineError {
    EngineError::InvalidArgument(format!("bad {what}: {value:?}"))
}

/// Parent of every per-process preview dir; the asset protocol scope allows `<this>/**`.
pub fn preview_root() -> PathBuf {
    std::env::temp_dir().join("takewhale-desktop-preview")
}

/// Directory for extracted blobs: one per process, so a second app instance
/// never wipes the first one's previews.
pub fn preview_dir() -> PathBuf {
    preview_root().join(std::process::id().to_string())
}

/// Delete preview dirs under `root` not modified for `max_age` (left behind by
/// crashed runs). Best effort; this process's own dir is never touched.
pub fn sweep_stale_previews(root: &Path, max_age: std::time::Duration) {
    let own = std::process::id().to_string();
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= max_age);
        if stale && e.file_name().to_string_lossy() != own {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

// ---------------------------------------------------------------------------
// argv builders (pure, unit-tested)
// ---------------------------------------------------------------------------

/// A revision the UI may pass: `HEAD` or a hex object id.
fn rev_ok(rev: &str) -> Result<(), EngineError> {
    let hex = (4..=64).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit());
    if rev == "HEAD" || hex {
        Ok(())
    } else {
        Err(invalid("revision", rev))
    }
}

/// CON, PRN, AUX, NUL, COM1-9, LPT1-9: any case, with or without an extension.
fn is_windows_device_name(part: &str) -> bool {
    // Windows strips trailing spaces, so "CON " is CON.
    let stem = part
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        })
}

/// Branch and remote names: no flags, spaces, control characters or git-reserved punctuation.
fn ref_name_ok(what: &str, name: &str) -> Result<(), EngineError> {
    plain_arg(what, name)?;
    let bad = name.len() > 255
        || name.starts_with('/')
        || name.ends_with('/')
        || name.ends_with('.')
        || name.ends_with(".lock")
        || name.contains("..")
        || name.contains("@{")
        || name.contains("//")
        || name.split('/').any(is_windows_device_name)
        || name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c));
    if bad {
        Err(invalid(what, name))
    } else {
        Ok(())
    }
}

fn show_argv(rev: &str, tree: bool) -> Result<Vec<String>, EngineError> {
    rev_ok(rev)?;
    let mut argv = vec!["show".to_owned(), rev.to_owned()];
    if tree {
        argv.push("--tree".into());
    }
    Ok(argv)
}

fn extract_argv(
    repo: &Path,
    rev: &str,
    path: &str,
    out: &Path,
) -> Result<Vec<String>, EngineError> {
    rev_ok(rev)?;
    let rel = repo_relative(repo, path)?;
    Ok(vec![
        "show".into(),
        format!("{rev}:{rel}"),
        "--output".into(),
        out.to_string_lossy().into_owned(),
    ])
}

fn inside_preview(p: &Path) -> bool {
    p.starts_with(preview_dir()) && !p.components().any(|c| matches!(c, Component::ParentDir))
}

/// A file `media info` may read: repo-relative, or an already-extracted blob.
fn media_target(repo: &Path, path: &str) -> Result<String, EngineError> {
    if Path::new(path).is_absolute() {
        plain_arg("path", path)?;
        return if inside_preview(Path::new(path)) {
            Ok(path.to_owned())
        } else {
            Err(invalid("path", path))
        };
    }
    repo_relative(repo, path)
}

fn media_info_argv(repo: &Path, path: &str) -> Result<Vec<String>, EngineError> {
    Ok(vec![
        "media".into(),
        "info".into(),
        "--".into(),
        media_target(repo, path)?,
    ])
}

fn ls_files_argv(repo: &Path, paths: &[String], ignored: bool) -> Result<Vec<String>, EngineError> {
    let mut argv = vec!["ls-files".to_owned()];
    if ignored {
        argv.push("--ignored".into());
    }
    argv.push("--".into());
    for p in paths {
        argv.push(repo_relative(repo, p)?);
    }
    Ok(argv)
}

fn lock_create_argv(repo: &Path, path: &str) -> Result<Vec<String>, EngineError> {
    Ok(vec![
        "lock".into(),
        "create".into(),
        "--".into(),
        repo_relative(repo, path)?,
    ])
}

fn lock_unlock_argv(lock_id: &str, force: bool) -> Result<Vec<String>, EngineError> {
    plain_arg("lock id", lock_id)?;
    let mut argv = vec![
        "lock".to_owned(),
        "unlock".into(),
        format!("--id={lock_id}"),
    ];
    if force {
        argv.push("--force".into());
    }
    Ok(argv)
}

fn remote_add_argv(name: &str, url: &str) -> Result<Vec<String>, EngineError> {
    ref_name_ok("remote name", name)?;
    if !clone_source_ok(url) {
        return Err(invalid("remote address", url));
    }
    Ok(vec![
        "remote".into(),
        "add".into(),
        "--".into(),
        name.into(),
        url.into(),
    ])
}

fn remote_remove_argv(name: &str) -> Result<Vec<String>, EngineError> {
    ref_name_ok("remote name", name)?;
    Ok(vec![
        "remote".into(),
        "remove".into(),
        "--".into(),
        name.into(),
    ])
}

/// `merge --continue` or `merge --abort`.
fn merge_control_argv(action: &str) -> Result<Vec<String>, EngineError> {
    match action {
        "continue" | "abort" => Ok(vec!["merge".into(), format!("--{action}")]),
        _ => Err(invalid("merge action", action)),
    }
}

/// Refuse `out` when writing it would land outside `repo`: the file itself is a link, or a
/// folder on the way is a symlink / junction pointing elsewhere. (`repo_relative` only checks
/// the spelling of the path; the CLI's `File::create` follows links.)
fn stays_in_repo(repo: &Path, out: &Path) -> Result<(), EngineError> {
    let escapes = || invalid("path", &out.to_string_lossy());
    if std::fs::symlink_metadata(out).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(escapes());
    }
    // The nearest folder that exists is where the file would really be created.
    let Some(dir) = out.ancestors().skip(1).find(|d| d.is_dir()) else {
        return Err(escapes());
    };
    match dunce::canonicalize(dir) {
        Ok(real) if real.starts_with(repo) => Ok(()),
        _ => Err(escapes()),
    }
}

/// `show <rev>:<path> --output <repo>/<path>`: put a file as it was at `rev` into the
/// working folder. Returns the repo-relative path too, for the follow-up `add`.
fn file_at_argv(repo: &Path, rev: &str, path: &str) -> Result<(String, Vec<String>), EngineError> {
    rev_ok(rev)?;
    let rel = repo_relative(repo, path)?;
    if rel == "." {
        return Err(invalid("path", path));
    }
    let out = repo.join(&rel);
    stays_in_repo(repo, &out)?;
    let argv = vec![
        "show".into(),
        format!("{rev}:{rel}"),
        "--output".into(),
        out.to_string_lossy().into_owned(),
    ];
    Ok((rel, argv))
}

/// Resolve one conflicted file: take our or their version of it, then stage it. Both sides
/// are commits named by the status `operation` (during a rebase `HEAD` is not "ours").
fn merge_resolve_argvs(
    repo: &Path,
    path: &str,
    side: &str,
    ours: &str,
    theirs: &str,
) -> Result<[Vec<String>; 2], EngineError> {
    let rev = match side {
        "ours" => ours,
        "theirs" => theirs,
        _ => return Err(invalid("side", side)),
    };
    let (rel, show) = file_at_argv(repo, rev, path)?;
    Ok([show, vec!["add".into(), "--".into(), rel]])
}

/// `stash save [--message=..] [--include-untracked]` for everything, or
/// `stash push [..] -- <paths>` to set aside only those files and leave the rest alone.
fn stash_save_argv(
    repo: &Path,
    message: Option<&str>,
    include_untracked: bool,
    paths: &[String],
) -> Result<Vec<String>, EngineError> {
    let mut argv = vec![
        "stash".to_owned(),
        if paths.is_empty() { "save" } else { "push" }.into(),
    ];
    if let Some(m) = message.map(str::trim).filter(|m| !m.is_empty()) {
        if m.contains('\0') {
            return Err(invalid("stash message", m));
        }
        argv.push(format!("--message={m}"));
    }
    if include_untracked {
        argv.push("--include-untracked".into());
    }
    if !paths.is_empty() {
        argv.push("--".into());
        for p in paths {
            argv.push(repo_relative(repo, p)?);
        }
    }
    Ok(argv)
}

/// `stash <show|apply|pop|drop> <index>`.
fn stash_entry_argv(sub: &str, index: u32) -> Result<Vec<String>, EngineError> {
    if !matches!(sub, "show" | "apply" | "pop" | "drop") {
        return Err(invalid("stash action", sub));
    }
    Ok(vec!["stash".into(), sub.into(), index.to_string()])
}

/// `stash apply|pop [--index] [--force] <index>`. `--force` overwrites uncommitted changes
/// that differ from the stash, so it is refused unless `confirmed`.
fn stash_restore_argv(
    sub: &str,
    index: u32,
    restore_index: bool,
    force: bool,
    confirmed: bool,
) -> Result<Vec<String>, EngineError> {
    if !matches!(sub, "apply" | "pop") {
        return Err(invalid("stash action", sub));
    }
    let mut argv = vec!["stash".to_owned(), sub.into()];
    if restore_index {
        argv.push("--index".into());
    }
    if force {
        if !confirmed {
            return Err(invalid("overwrite changes", "not confirmed"));
        }
        argv.push("--force".into());
    }
    argv.push(index.to_string());
    Ok(argv)
}

/// `stash clear --force`: the UI has already asked, and under `--machine` the CLI's own
/// confirmation would fail `needs_input`.
fn stash_clear_argv() -> Vec<String> {
    vec!["stash".into(), "clear".into(), "--force".into()]
}

/// `reset --soft|--mixed|--hard -- <rev>`. The mode is always spelled out.
fn reset_argv(mode: &str, rev: &str, confirmed: bool) -> Result<Vec<String>, EngineError> {
    rev_ok(rev)?;
    if !matches!(mode, "soft" | "mixed" | "hard") {
        return Err(invalid("reset mode", mode));
    }
    if mode == "hard" && !confirmed {
        return Err(invalid("reset --hard", "needs the person's confirmation"));
    }
    Ok(vec![
        "reset".into(),
        format!("--{mode}"),
        "--".into(),
        rev.into(),
    ])
}

/// What a new tag carries besides its name. `tagger`, `email` and `message` make an
/// annotated tag; the first two mean nothing without a message.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TagOptions {
    pub commit: Option<String>,
    pub message: Option<String>,
    pub tagger: Option<String>,
    pub email: Option<String>,
    /// Replace an existing tag of this name. Refused unless `confirmed` too.
    pub force: bool,
    /// The person has been told the old tag is lost and agreed.
    pub confirmed: bool,
}

/// One printable line, no flag lookalikes: a tagger name or a list filter.
fn line_ok(what: &str, v: &str) -> Result<(), EngineError> {
    if v.is_empty() || v.len() > 200 || v.starts_with('-') || v.chars().any(char::is_control) {
        return Err(invalid(what, v));
    }
    Ok(())
}

/// `tag create [-a --message=<m> --tagger=<n> --email=<e>] [--force] -- <name> [<commit>]`.
fn tag_create_argv(name: &str, o: &TagOptions) -> Result<Vec<String>, EngineError> {
    ref_name_ok("tag name", name)?;
    let mut argv = vec!["tag".to_owned(), "create".into()];
    fn blank(s: &Option<String>) -> Option<&str> {
        s.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    if let Some(m) = blank(&o.message) {
        if m.contains('\0') {
            return Err(invalid("tag message", m));
        }
        argv.extend(["--annotated".into(), format!("--message={m}")]);
        if let Some(t) = blank(&o.tagger) {
            line_ok("tagger name", t)?;
            argv.push(format!("--tagger={t}"));
        }
        if let Some(e) = blank(&o.email) {
            line_ok("tagger email", e)?;
            if e.split_whitespace().count() != 1 || !e.contains('@') {
                return Err(invalid("tagger email", e));
            }
            argv.push(format!("--email={e}"));
        }
    } else if blank(&o.tagger).is_some() || blank(&o.email).is_some() {
        return Err(invalid("tagger", "a note is needed for an annotated tag"));
    }
    if o.force {
        if !o.confirmed {
            return Err(invalid("replace tag", "not confirmed"));
        }
        argv.push("--force".into());
    }
    argv.extend(["--".into(), name.into()]);
    if let Some(c) = o.commit.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        rev_ok(c)?;
        argv.push(c.into());
    }
    Ok(argv)
}

/// `tag list [-- <glob>]`.
fn tag_list_argv(pattern: Option<&str>) -> Result<Vec<String>, EngineError> {
    let mut argv = vec!["tag".to_owned(), "list".into()];
    if let Some(p) = pattern.map(str::trim).filter(|p| !p.is_empty()) {
        line_ok("tag filter", p)?;
        argv.extend(["--".into(), p.into()]);
    }
    Ok(argv)
}

/// `tag delete --force -- <name>`: the dialog has asked, and `--force` skips the CLI's own question.
fn tag_delete_argv(name: &str) -> Result<Vec<String>, EngineError> {
    ref_name_ok("tag name", name)?;
    Ok(vec![
        "tag".into(),
        "delete".into(),
        "--force".into(),
        "--".into(),
        name.into(),
    ])
}

/// `tag show|verify -- <name>`.
fn tag_inspect_argv(sub: &str, name: &str) -> Result<Vec<String>, EngineError> {
    if !matches!(sub, "show" | "verify") {
        return Err(invalid("tag action", sub));
    }
    ref_name_ok("tag name", name)?;
    Ok(vec!["tag".into(), sub.into(), "--".into(), name.into()])
}

fn revert_control_argv(action: &str) -> Result<Vec<String>, EngineError> {
    match action {
        "continue" | "abort" | "skip" => Ok(vec!["revert".into(), format!("--{action}")]),
        _ => Err(invalid("revert action", action)),
    }
}

/// A full http(s) URL, or a path relative to the repository root (no `..`).
fn remote_path_ok(p: &str) -> bool {
    if plain_arg("remote path", p).is_err() || p.chars().any(char::is_control) {
        return false;
    }
    if p.starts_with("http://") || p.starts_with("https://") {
        return clone_source_ok(p);
    }
    !Path::new(p).is_absolute()
        && !p.contains('\\')
        && p.split('/').all(|s| !s.is_empty() && s != "..")
}

/// `download [--ref=<r>] --output=<file> -- <remote path>`.
fn download_argv(
    remote_path: &str,
    git_ref: Option<&str>,
    output: &str,
) -> Result<Vec<String>, EngineError> {
    if !remote_path_ok(remote_path) {
        return Err(invalid("remote path", remote_path));
    }
    crate::abs_dest(output)?;
    let mut argv = vec!["download".to_owned()];
    if let Some(r) = git_ref {
        ref_name_ok("ref", r)?;
        argv.push(format!("--ref={r}"));
    }
    argv.push(format!("--output={output}"));
    argv.extend(["--".into(), remote_path.into()]);
    Ok(argv)
}

/// `remote ls-tree [--ref=<r>] -- <remote> [<dir>]`: one folder level of a remote repository.
fn ls_tree_argv(
    remote: &str,
    dir: Option<&str>,
    git_ref: Option<&str>,
) -> Result<Vec<String>, EngineError> {
    ref_name_ok("remote name", remote)?;
    let mut argv = vec!["remote".to_owned(), "ls-tree".into()];
    if let Some(r) = git_ref {
        ref_name_ok("ref", r)?;
        argv.push(format!("--ref={r}"));
    }
    argv.extend(["--".into(), remote.into()]);
    if let Some(d) = dir.filter(|d| !d.is_empty()) {
        if !remote_path_ok(d) || d.starts_with("http") {
            return Err(invalid("folder", d));
        }
        argv.push(d.into());
    }
    Ok(argv)
}

/// Stable cache file name for an extracted blob: hash of rev + path, extension kept
/// so the webview and `media info` can tell the type.
fn preview_name(rev: &str, path: &str) -> String {
    let mut h = DefaultHasher::new();
    rev.hash(&mut h);
    path.hash(&mut h);
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.len() <= 12 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_default();
    format!("{:016x}{ext}", h.finish())
}

// ---------------------------------------------------------------------------
// runners
// ---------------------------------------------------------------------------

fn as_args(argv: &[String]) -> Vec<&str> {
    argv.iter().map(String::as_str).collect()
}

async fn read(engine: &Engine, repo: &Path, argv: &[String]) -> Result<Value, EngineError> {
    engine.run(Some(repo), &as_args(argv), |_| {}).await
}

async fn write(
    engine: &Engine,
    queues: &RepoQueues,
    repo: &Path,
    argv: &[String],
) -> Result<Value, EngineError> {
    let result = queues.write(repo, read(engine, repo, argv)).await;
    gc_if_due(engine, queues, repo);
    result
}

/// The command said auto-gc is due: run `gc --auto` on the repo's write
/// queue after it, in the background, so the save that asked returns at once
/// and the next write waits its turn (BUG-040).
fn gc_if_due(engine: &Engine, queues: &RepoQueues, repo: &Path) {
    if !engine.take_gc_due(repo) {
        return;
    }
    let lane = queues.lane(repo);
    let engine = engine.clone();
    let repo = repo.to_path_buf();
    tauri::async_runtime::spawn(async move {
        let _turn = lane.lock_owned().await;
        if let Err(e) = engine.run(Some(&repo), &["gc", "--auto"], |_| {}).await {
            log::warn!("auto-gc in {} failed: {e}", repo.display());
        }
    });
}

/// A queued write that streams progress. `cancellable` ops register under
/// `op_id`; `cancel_op` then drops the run, which kills the child.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn stream(
    engine: &Engine,
    ops: &Ops,
    queues: &RepoQueues,
    repo: &Path,
    argv: &[String],
    op_id: &str,
    cancellable: bool,
    channel: &Channel<Progress>,
) -> Result<Value, EngineError> {
    stream_with(
        engine,
        ops,
        queues,
        repo,
        argv,
        &[],
        op_id,
        cancellable,
        channel,
    )
    .await
}

/// [`stream`] for a command that may be asked for secrets (passed on its stdin).
#[allow(clippy::too_many_arguments)]
async fn stream_with(
    engine: &Engine,
    ops: &Ops,
    queues: &RepoQueues,
    repo: &Path,
    argv: &[String],
    secrets: &[Secret],
    op_id: &str,
    cancellable: bool,
    channel: &Channel<Progress>,
) -> Result<Value, EngineError> {
    let mut throttle = Throttle::new(Duration::from_millis(100));
    let args = as_args(argv);
    let run = queues.write(
        repo,
        engine.run_with(Some(repo), &args, secrets, |p| {
            if throttle.allow(p.id, p.done, Instant::now()) {
                // A closed channel means the window went away; nobody to tell.
                let _ = channel.send(p);
            }
        }),
    );
    if !cancellable {
        let result = run.await;
        gc_if_due(engine, queues, repo);
        return result;
    }
    let cancel = ops.register(op_id);
    let result = tokio::select! {
        r = run => r,
        () = cancel.notified() => Err(EngineError::Cli { code: "cancelled".into(), message: "Cancelled".into(), details: None }),
    };
    ops.finish(op_id);
    gc_if_due(engine, queues, repo);
    result
}

// ---------------------------------------------------------------------------
// commands
// ---------------------------------------------------------------------------

/// Only a folder that holds a `.takewhale` directory is a repository worth exposing.
fn require_repo(dir: &Path) -> Result<(), EngineError> {
    if dir.join(".takewhale").is_dir() {
        Ok(())
    } else {
        Err(invalid("repository", &dir.to_string_lossy()))
    }
}

/// Allow the webview to load files under an opened repository (previews), but never
/// its `.takewhale` store. Tauri scopes cannot shrink (a forbid is permanent), so a
/// previously opened repo stays allowed for the session.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // tauri injects AppHandle by value
pub fn repo_allow(
    app: tauri::AppHandle,
    watcher: tauri::State<'_, crate::watcher::RepoWatcher>,
    repo: String,
) -> Result<(), EngineError> {
    let repo = repo_path(&repo)?;
    require_repo(&repo)?;
    let scope = app.asset_protocol_scope();
    let spawn = |e: tauri::Error| EngineError::Spawn(e.to_string());
    scope
        .forbid_directory(repo.join(".takewhale"), true)
        .map_err(spawn)?;
    scope.allow_directory(&repo, true).map_err(spawn)?;
    // The UI re-reads status on `repo-changed`. A repo that cannot be watched
    // (limits, network drive) still works: the UI also refreshes on focus.
    let handle = app.clone();
    if let Err(e) = watcher.watch(&repo, crate::watcher::DEBOUNCE, move || {
        let _ = tauri::Emitter::emit(&handle, "repo-changed", ());
    }) {
        log::warn!("cannot watch {}: {e}", repo.display());
    }
    Ok(())
}

/// The repository the app last had open, kept in `<app data>/last-repo.json`.
/// WebView2 does not flush localStorage when the app is killed, so the UI's
/// own copy can reopen an older repository after a crash (R-03). A plain
/// file write survives a killed process.
fn last_repo_file(app: &tauri::AppHandle) -> Result<PathBuf, EngineError> {
    let dir = match std::env::var_os(STATE_DIR_ENV) {
        Some(d) => PathBuf::from(d),
        None => app
            .path()
            .app_data_dir()
            .map_err(|e| EngineError::Spawn(e.to_string()))?,
    };
    Ok(dir.join("last-repo.json"))
}

/// Override for the folder that holds `last-repo.json` (the real-app e2e,
/// so test runs neither share it nor touch the user's own app data).
pub const STATE_DIR_ENV: &str = "TAKEWHALE_DESKTOP_STATE_DIR";

fn read_last_repo(file: &Path) -> Option<String> {
    let v: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    v.get("path")?.as_str().map(str::to_owned)
}

/// Write to a temp file, then rename: a kill mid-write leaves the old file.
fn write_last_repo(file: &Path, repo: Option<&str>) -> std::io::Result<()> {
    let Some(repo) = repo else {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::json!({ "path": repo }).to_string())?;
    std::fs::rename(&tmp, file)
}

/// The last open repository, or `None` (never opened, closed, or unreadable).
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // tauri injects AppHandle by value
pub fn last_repo_get(app: tauri::AppHandle) -> Option<String> {
    read_last_repo(&last_repo_file(&app).ok()?)
}

/// Remember `repo` as the last open repository; `None` forgets it.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // tauri injects AppHandle by value
pub fn last_repo_set(app: tauri::AppHandle, repo: Option<String>) -> Result<(), EngineError> {
    if let Some(r) = &repo {
        repo_path(r)?;
    }
    write_last_repo(&last_repo_file(&app)?, repo.as_deref())
        .map_err(|e| EngineError::Spawn(e.to_string()))
}

/// Commit list page (`log`), newest first, plus all refs.
#[tauri::command]
pub async fn repo_log(
    engine: tauri::State<'_, Engine>,
    repo: String,
    skip: u32,
    max: u32,
    all: bool,
    path: Option<String>,
    filter: Option<views_b::LogFilter>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let filter = filter.unwrap_or_default();
    read(
        &engine,
        &repo,
        &views_b::log_argv(skip, max, all, path.as_deref(), &filter, &repo)?,
    )
    .await
}

/// One commit with its changed files; `tree` adds the full file list at that commit.
#[tauri::command]
pub async fn repo_show(
    engine: tauri::State<'_, Engine>,
    repo: String,
    rev: String,
    tree: bool,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(&engine, &repo, &show_argv(&rev, tree)?).await
}

/// Where an extracted blob lives and how big it is.
#[derive(Serialize)]
pub struct Extracted {
    path: String,
    size: u64,
}

static PART_SEQ: AtomicU64 = AtomicU64::new(0);

/// Write `<rev>:<path>` to the preview dir (cached by rev + path). Progress is the
/// bytes on disk so far against `expected`, the size the tree reported.
#[tauri::command]
pub async fn repo_extract(
    engine: tauri::State<'_, Engine>,
    repo: String,
    rev: String,
    path: String,
    expected: Option<u64>,
    on_progress: Channel<Progress>,
) -> Result<Extracted, EngineError> {
    let repo = repo_path(&repo)?;
    let dir = preview_dir();
    let dest = dir.join(preview_name(&rev, &path));
    let cached = |p: &Path| {
        std::fs::metadata(p)
            .ok()
            .filter(|m| m.len() > 0 || expected == Some(0))
    };
    if let Some(m) = cached(&dest).filter(|m| expected.is_none_or(|e| e == m.len())) {
        return Ok(Extracted {
            path: dest.to_string_lossy().into_owned(),
            size: m.len(),
        });
    }
    std::fs::create_dir_all(&dir).map_err(|e| EngineError::Spawn(e.to_string()))?;
    // Written under a private name and renamed on success: a killed run must not
    // leave something the cache check would accept.
    let part = dir.join(format!(
        "{}.{}.part",
        std::process::id(),
        PART_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let argv = extract_argv(&repo, &rev, &path, &part)?;
    let name = path.rsplit('/').next().unwrap_or(&path).to_owned();

    let args = as_args(&argv);
    let run = engine.run(Some(&repo), &args, |_| {});
    tokio::pin!(run);
    let mut tick = tokio::time::interval(Duration::from_millis(150));
    let result = loop {
        tokio::select! {
            r = &mut run => break r,
            _ = tick.tick() => {
                if let Ok(m) = std::fs::metadata(&part) {
                    let _ = on_progress.send(Progress { id: 0, msg: format!("Extracting {name}"), pos: m.len(), len: expected, unit: "bytes".into(), done: false });
                }
            }
        }
    };
    let finished = result.and_then(|_| {
        std::fs::rename(&part, &dest).map_err(|e| EngineError::Spawn(e.to_string()))?;
        std::fs::metadata(&dest).map_err(|e| EngineError::Spawn(e.to_string()))
    });
    let m = match finished {
        Ok(m) => m,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    let _ = on_progress.send(Progress {
        id: 0,
        msg: format!("Extracting {name}"),
        pos: m.len(),
        len: Some(m.len()),
        unit: "bytes".into(),
        done: true,
    });
    Ok(Extracted {
        path: dest.to_string_lossy().into_owned(),
        size: m.len(),
    })
}

/// Media metadata for a working file or an extracted blob.
#[tauri::command]
pub async fn media_info(
    engine: tauri::State<'_, Engine>,
    repo: String,
    path: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(&engine, &repo, &media_info_argv(&repo, &path)?).await
}

/// Every file in the working folder with its status (`ls-files`).
#[tauri::command]
pub async fn repo_ls_files(
    engine: tauri::State<'_, Engine>,
    repo: String,
    paths: Option<Vec<String>>,
    ignored: Option<bool>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = ls_files_argv(&repo, &paths.unwrap_or_default(), ignored == Some(true))?;
    read(&engine, &repo, &argv).await
}

/// Local branches with ahead/behind; `remote` lists the remote-tracking ones instead.
#[tauri::command]
pub async fn branch_list(
    engine: tauri::State<'_, Engine>,
    repo: String,
    remote: Option<bool>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let mut argv = vec!["branch".to_owned(), "list".into()];
    if remote == Some(true) {
        argv.push("--remote".into());
    }
    read(&engine, &repo, &argv).await
}

/// Create a branch at HEAD, or at `opts.start_point`.
#[tauri::command]
pub async fn branch_create(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    name: String,
    opts: Option<views_b::BranchCreateOpts>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_b::branch_create_argv(&name, &opts.unwrap_or_default())?;
    write(&engine, &queues, &repo, &argv).await
}

/// Switch the working tree to a branch; streams files-written progress.
#[tauri::command]
pub async fn branch_switch(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    name: String,
    opts: Option<views_b::BranchSwitchOpts>,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_b::branch_switch_argv(&name, &opts.unwrap_or_default())?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        "",
        false,
        &on_progress,
    )
    .await
}

/// Delete a branch; `opts.force` also removes unmerged work, `opts.remote` forgets a
/// remote-tracking branch.
#[tauri::command]
pub async fn branch_delete(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    name: String,
    opts: Option<views_b::BranchDeleteOpts>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_b::branch_delete_argv(&name, &opts.unwrap_or_default())?;
    write(&engine, &queues, &repo, &argv).await
}

/// Rename a branch; `force` replaces a branch that already has the new name.
#[tauri::command]
pub async fn branch_rename(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    from: String,
    to: String,
    force: Option<bool>,
    confirmed: Option<bool>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_b::branch_rename_argv(
        &from,
        &to,
        force.unwrap_or(false),
        confirmed.unwrap_or(false),
    )?;
    write(&engine, &queues, &repo, &argv).await
}

/// Tags with the commit each points at.
#[tauri::command]
pub async fn tag_list(
    engine: tauri::State<'_, Engine>,
    repo: String,
    pattern: Option<String>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(&engine, &repo, &tag_list_argv(pattern.as_deref())?).await
}

/// One tag's details: message, tagger, date, whether it is signed.
#[tauri::command]
pub async fn tag_show(
    engine: tauri::State<'_, Engine>,
    repo: String,
    name: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(&engine, &repo, &tag_inspect_argv("show", &name)?).await
}

/// Check a tag's signature (an unsigned tag reports `signed: false`).
#[tauri::command]
pub async fn tag_verify(
    engine: tauri::State<'_, Engine>,
    repo: String,
    name: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(&engine, &repo, &tag_inspect_argv("verify", &name)?).await
}

/// Name a version. `options.commit` defaults to HEAD; a message makes the tag annotated.
#[tauri::command]
pub async fn tag_create(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    name: String,
    options: TagOptions,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = tag_create_argv(&name, &options)?;
    write(&engine, &queues, &repo, &argv).await
}

/// Remove a tag name; the version it named stays.
#[tauri::command]
pub async fn tag_delete(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    name: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    write(&engine, &queues, &repo, &tag_delete_argv(&name)?).await
}

/// All file locks on the default remote.
#[tauri::command]
pub async fn lock_list(
    engine: tauri::State<'_, Engine>,
    repo: String,
    remote: Option<String>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_a::with_lock_flags(
        vec!["lock".to_owned(), "list".into()],
        None,
        remote.as_deref(),
    )?;
    read(&engine, &repo, &argv).await
}

/// Lock one file.
#[tauri::command]
pub async fn lock_create(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    path: String,
    owner: Option<String>,
    remote: Option<String>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_a::with_lock_flags(
        lock_create_argv(&repo, &path)?,
        owner.as_deref(),
        remote.as_deref(),
    )?;
    write(&engine, &queues, &repo, &argv).await
}

/// Release a lock by id; `force` releases someone else's.
#[tauri::command]
pub async fn lock_unlock(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    lock_id: String,
    force: bool,
    remote: Option<String>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv =
        views_a::with_lock_flags(lock_unlock_argv(&lock_id, force)?, None, remote.as_deref())?;
    write(&engine, &queues, &repo, &argv).await
}

/// Configured remotes.
#[tauri::command]
pub async fn remote_list(
    engine: tauri::State<'_, Engine>,
    repo: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(&engine, &repo, &["remote".to_owned(), "list".into()]).await
}

/// Remove a remote; returns the resulting remote set.
#[tauri::command]
pub async fn remote_remove(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    name: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    write(&engine, &queues, &repo, &remote_remove_argv(&name)?).await
}

/// Download new work from a remote without changing files (`fetch`); cancellable.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn repo_fetch(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    remote: Option<String>,
    opts: Option<views_a::FetchOpts>,
    op_id: String,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_a::fetch_argv(remote.as_deref(), &opts.unwrap_or_default())?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        &op_id,
        true,
        &on_progress,
    )
    .await
}

/// Get the latest work from a remote and apply it (`pull`); cancellable. A killed pull
/// is safe to retry since issues 93 and 95 (kill-safety gate G3).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn repo_pull(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    remote: Option<String>,
    opts: Option<views_a::PullOpts>,
    op_id: String,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_a::pull_argv(remote.as_deref(), &opts.unwrap_or_default())?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        &op_id,
        true,
        &on_progress,
    )
    .await
}

/// Send local work to a remote (`push`); cancellable.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn repo_push(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    remote: Option<String>,
    opts: Option<views_a::PushOpts>,
    op_id: String,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_a::push_argv(remote.as_deref(), &opts.unwrap_or_default())?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        &op_id,
        true,
        &on_progress,
    )
    .await
}

// ---------------------------------------------------------------------------
// W2: merge, compare, stash, undo, download
// ---------------------------------------------------------------------------

/// Start a merge; streams checkout progress. A conflict is a normal result
/// (`status: "conflict"`, with the paths), not an error.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn repo_merge(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    branch: String,
    strategy: String,
    opts: Option<views_b::MergeOpts>,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_b::merge_argv(&branch, &strategy, &opts.unwrap_or_default())?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        "",
        false,
        &on_progress,
    )
    .await
}

/// Finish (`continue`) or give up on (`abort`) the merge in progress.
#[tauri::command]
pub async fn repo_merge_control(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    action: String,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = merge_control_argv(&action)?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        "",
        false,
        &on_progress,
    )
    .await
}

/// Resolve one conflicted file with our version (`ours`) or `theirs`; both sides are commit ids, and stage it.
#[tauri::command]
pub async fn merge_resolve(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    path: String,
    side: String,
    ours: String,
    theirs: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let [show, add] = merge_resolve_argvs(&repo, &path, &side, &ours, &theirs)?;
    queues
        .write(&repo, async {
            read(&engine, &repo, &show).await?;
            read(&engine, &repo, &add).await
        })
        .await
}

/// Changed files between two versions, or the working folder against HEAD when both are absent.
#[tauri::command]
pub async fn repo_diff(
    engine: tauri::State<'_, Engine>,
    repo: String,
    from: Option<String>,
    to: Option<String>,
    cached: Option<bool>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_b::diff_argv(from.as_deref(), to.as_deref(), cached.unwrap_or(false))?;
    read(&engine, &repo, &argv).await
}

/// Line-by-line changes of one file for Compare (`diff --patch -- <path>`).
#[tauri::command]
pub async fn repo_diff_file(
    engine: tauri::State<'_, Engine>,
    repo: String,
    from: Option<String>,
    to: Option<String>,
    cached: Option<bool>,
    path: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_b::diff_file_argv(
        &repo,
        from.as_deref(),
        to.as_deref(),
        cached.unwrap_or(false),
        &path,
    )?;
    read(&engine, &repo, &argv).await
}

/// All stash entries, newest first.
#[tauri::command]
pub async fn stash_list(
    engine: tauri::State<'_, Engine>,
    repo: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(&engine, &repo, &["stash".to_owned(), "list".into()]).await
}

/// One stash entry.
#[tauri::command]
pub async fn stash_show(
    engine: tauri::State<'_, Engine>,
    repo: String,
    index: u32,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(&engine, &repo, &stash_entry_argv("show", index)?).await
}

/// Park the unsaved changes; streams progress.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn stash_save(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    message: Option<String>,
    include_untracked: bool,
    paths: Vec<String>,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = stash_save_argv(&repo, message.as_deref(), include_untracked, &paths)?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        "",
        false,
        &on_progress,
    )
    .await
}

/// Bring a stash back, keeping the entry; streams files-written progress.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn stash_apply(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    index: u32,
    restore_index: bool,
    force: bool,
    confirmed: bool,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = stash_restore_argv("apply", index, restore_index, force, confirmed)?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        "",
        false,
        &on_progress,
    )
    .await
}

/// Bring a stash back and remove the entry.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn stash_pop(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    index: u32,
    restore_index: bool,
    force: bool,
    confirmed: bool,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = stash_restore_argv("pop", index, restore_index, force, confirmed)?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        "",
        false,
        &on_progress,
    )
    .await
}

/// Throw one stash entry away.
#[tauri::command]
pub async fn stash_drop(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    index: u32,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    write(&engine, &queues, &repo, &stash_entry_argv("drop", index)?).await
}

/// Throw every stash entry away.
#[tauri::command]
pub async fn stash_clear(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    write(&engine, &queues, &repo, &stash_clear_argv()).await
}

/// Move HEAD to `rev`, keeping files (`soft`: staged too; `mixed`: unstaged). Never touches
/// working files; `reset --hard` is its own command.
#[tauri::command]
pub async fn repo_reset(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    rev: String,
    mode: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    if mode == "hard" {
        return Err(invalid("reset mode", &mode));
    }
    write(&engine, &queues, &repo, &reset_argv(&mode, &rev, false)?).await
}

/// Move HEAD to `rev` and overwrite the working folder with it. Unsaved work is lost.
#[tauri::command]
pub async fn repo_reset_hard(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    rev: String,
    confirmed: bool,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = reset_argv("hard", &rev, confirmed)?;
    stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        "",
        false,
        &on_progress,
    )
    .await
}

/// Undo a version by adding a new one that reverses it.
#[tauri::command]
pub async fn repo_revert(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    revs: Vec<String>,
    opts: Option<views_b::RevertOpts>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_b::revert_argv(&revs, &opts.unwrap_or_default())?;
    write(&engine, &queues, &repo, &argv).await
}

/// `continue`, `abort` or `skip` a revert that stopped on a conflict.
#[tauri::command]
pub async fn repo_revert_control(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    action: String,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    write(&engine, &queues, &repo, &revert_control_argv(&action)?).await
}

/// Overwrite one working file with its content at `rev`. The file's unsaved
/// edits are lost, so the person must have confirmed (`confirmed`).
#[tauri::command]
pub async fn repo_restore_file(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    rev: String,
    path: String,
    confirmed: bool,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = views_a::restore_argv(&repo, &[path], Some(&rev), false, confirmed)?;
    write(&engine, &queues, &repo, &argv).await
}

/// Download one file from the remote without cloning; cancellable.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn repo_download(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    repo: String,
    remote_path: String,
    git_ref: Option<String>,
    output: String,
    op_id: String,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = download_argv(&remote_path, git_ref.as_deref(), &output)?;
    // A download does not touch the repository, so it must not wait behind (or block)
    // its writes: a private lane per call.
    stream(
        &engine,
        &ops,
        &RepoQueues::default(),
        &repo,
        &argv,
        &op_id,
        true,
        &on_progress,
    )
    .await
}

/// One folder level of a remote repository at a ref (the server default when absent).
#[tauri::command]
pub async fn remote_ls_tree(
    engine: tauri::State<'_, Engine>,
    repo: String,
    remote: String,
    dir: Option<String>,
    git_ref: Option<String>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    read(
        &engine,
        &repo,
        &ls_tree_argv(&remote, dir.as_deref(), git_ref.as_deref())?,
    )
    .await
}

/// Cache key of a remote preview: the repository and the ref it was asked at. Only a full
/// commit id names fixed content; a branch (or no ref, the server default) moves, so those
/// get a key no other call shares and are fetched again every time.
fn remote_preview_key(repo: &Path, git_ref: Option<&str>) -> String {
    match git_ref {
        Some(r) if matches!(r.len(), 40 | 64) && r.bytes().all(|b| b.is_ascii_hexdigit()) => {
            format!("remote:{}:{r}", repo.display())
        }
        _ => format!(
            "remote:{}:fresh:{}:{}",
            repo.display(),
            std::process::id(),
            PART_SEQ.fetch_add(1, Ordering::Relaxed)
        ),
    }
}

/// Download one remote file into the preview folder (cached by repository + commit id + path;
/// a moving ref is never served from the cache) so the webview can show it; cancellable. Written under a private name and renamed on success.
#[tauri::command]
pub async fn repo_download_preview(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    repo: String,
    remote_path: String,
    git_ref: Option<String>,
    op_id: String,
    on_progress: Channel<Progress>,
) -> Result<Extracted, EngineError> {
    let repo = repo_path(&repo)?;
    let dir = preview_dir();
    let key = remote_preview_key(&repo, git_ref.as_deref());
    let dest = dir.join(preview_name(&key, &remote_path));
    if let Some(m) = std::fs::metadata(&dest).ok().filter(|m| m.len() > 0) {
        return Ok(Extracted {
            path: dest.to_string_lossy().into_owned(),
            size: m.len(),
        });
    }
    std::fs::create_dir_all(&dir).map_err(|e| EngineError::Spawn(e.to_string()))?;
    let part = dir.join(format!(
        "{}.{}.part",
        std::process::id(),
        PART_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let argv = download_argv(&remote_path, git_ref.as_deref(), &part.to_string_lossy())?;
    let result = stream(
        &engine,
        &ops,
        &RepoQueues::default(),
        &repo,
        &argv,
        &op_id,
        true,
        &on_progress,
    )
    .await;
    let finished = result.and_then(|_| {
        std::fs::rename(&part, &dest).map_err(|e| EngineError::Spawn(e.to_string()))?;
        std::fs::metadata(&dest).map_err(|e| EngineError::Spawn(e.to_string()))
    });
    match finished {
        Ok(m) => Ok(Extracted {
            path: dest.to_string_lossy().into_owned(),
            size: m.len(),
        }),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

pub mod admin;
pub mod path_install;
pub mod server_admin;
pub mod views_a;
pub mod views_b;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    /// R-03: the last repo round-trips through a file, `None` forgets it,
    /// and a missing, half-written or foreign file reads as `None`.
    #[test]
    fn last_repo_file_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("app").join("last-repo.json");
        assert_eq!(read_last_repo(&file), None);
        write_last_repo(&file, Some(r"C:\work\hero")).unwrap();
        assert_eq!(read_last_repo(&file).as_deref(), Some(r"C:\work\hero"));
        write_last_repo(&file, Some("/work/other")).unwrap();
        assert_eq!(read_last_repo(&file).as_deref(), Some("/work/other"));
        assert!(!file.with_extension("json.tmp").exists());
        write_last_repo(&file, None).unwrap();
        assert_eq!(read_last_repo(&file), None);
        write_last_repo(&file, None).unwrap(); // already gone: still fine
        std::fs::write(&file, b"{\"path\": 4").unwrap();
        assert_eq!(read_last_repo(&file), None);
    }

    #[allow(clippy::needless_pass_by_value)] // call sites pass temporaries
    fn bad(r: Result<Vec<String>, EngineError>) -> bool {
        matches!(r, Err(EngineError::InvalidArgument(_)))
    }

    #[test]
    fn ls_files_argv_keeps_paths_positional_and_inside_the_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        assert_eq!(ls_files_argv(repo, &[], false).unwrap(), ["ls-files", "--"]);
        assert_eq!(
            ls_files_argv(repo, &["a/b".into()], true).unwrap(),
            ["ls-files", "--ignored", "--", "a/b"]
        );
        assert!(bad(ls_files_argv(repo, &["--machine".into()], false)));
        assert!(bad(ls_files_argv(repo, &["../x".into()], false)));
    }

    #[test]
    fn show_and_extract_only_accept_hex_revisions() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let oid = "0123456789abcdef0123456789abcdef";
        assert_eq!(show_argv(oid, true).unwrap(), ["show", oid, "--tree"]);
        assert_eq!(show_argv("HEAD", false).unwrap(), ["show", "HEAD"]);
        for r in ["--tree", "main", "abc", "HEAD~1", "zz11zz11", "", "a b c d"] {
            assert!(bad(show_argv(r, false)), "{r}");
        }
        let out = tmp.path().join("o.png");
        assert_eq!(
            extract_argv(repo, oid, "a/b.png", &out).unwrap(),
            vec![
                "show".to_owned(),
                format!("{oid}:a/b.png"),
                "--output".into(),
                out.to_string_lossy().into_owned()
            ]
        );
        assert!(bad(extract_argv(repo, "main", "a.png", &out)));
        assert!(bad(extract_argv(repo, oid, "../a.png", &out)));
        assert!(bad(extract_argv(repo, oid, "-x", &out)));
    }

    #[test]
    fn preview_dir_is_a_per_process_child_of_the_root() {
        let d = preview_dir();
        assert_eq!(d.parent().unwrap(), preview_root());
        assert_eq!(
            d.file_name().unwrap().to_string_lossy(),
            std::process::id().to_string()
        );
    }

    #[test]
    fn sweep_removes_only_stale_dirs_and_never_our_own() {
        let root = tempfile::tempdir().unwrap();
        let own = root.path().join(std::process::id().to_string());
        let old = root.path().join("111");
        let fresh = root.path().join("222");
        for d in [&own, &old, &fresh] {
            std::fs::create_dir(d).unwrap();
        }
        let two_days = std::time::SystemTime::now() - Duration::from_secs(2 * 86400);
        for d in [&own, &old] {
            let mut o = std::fs::OpenOptions::new();
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                // Directories open only with FILE_FLAG_BACKUP_SEMANTICS.
                o.write(true).custom_flags(0x0200_0000);
            }
            #[cfg(not(windows))]
            o.read(true);
            o.open(d).unwrap().set_modified(two_days).unwrap();
        }
        sweep_stale_previews(root.path(), Duration::from_secs(86400));
        assert!(own.exists(), "own dir survives even when old");
        assert!(!old.exists(), "stale dir is removed");
        assert!(fresh.exists(), "fresh dir survives");
    }

    #[test]
    fn media_info_reads_repo_files_or_extracted_blobs_only() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        assert_eq!(
            media_info_argv(repo, "a/b.wav").unwrap(),
            ["media", "info", "--", "a/b.wav"]
        );
        let blob = preview_dir().join("0123.png");
        assert!(media_info_argv(repo, blob.to_str().unwrap()).is_ok());
        let sneaky = preview_dir().join("..").join("secret.png");
        assert!(bad(media_info_argv(repo, sneaky.to_str().unwrap())));
        let other = tempfile::tempdir().unwrap();
        assert!(bad(media_info_argv(
            repo,
            other.path().join("x.png").to_str().unwrap()
        )));
        assert!(bad(media_info_argv(repo, "--json")));
    }

    #[test]
    fn lock_and_remote_argv_validate() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        assert_eq!(
            lock_create_argv(repo, "art/hero.psd").unwrap(),
            ["lock", "create", "--", "art/hero.psd"]
        );
        assert!(bad(lock_create_argv(repo, "../x")));
        assert_eq!(
            lock_unlock_argv("abc-1", true).unwrap(),
            ["lock", "unlock", "--id=abc-1", "--force"]
        );
        assert!(bad(lock_unlock_argv("--force", false)));
        assert_eq!(
            remote_add_argv("origin", "https://h.example/r").unwrap(),
            ["remote", "add", "--", "origin", "https://h.example/r"]
        );
        assert!(bad(remote_add_argv("origin", "--upload-pack=x")));
        assert!(bad(remote_add_argv("-o", "https://h.example/r")));
        assert!(bad(remote_add_argv("o k", "https://h.example/r")));
        assert_eq!(
            remote_remove_argv("origin").unwrap(),
            ["remote", "remove", "--", "origin"]
        );
    }

    #[test]
    fn merge_argv_spells_out_strategy_and_guards_the_branch() {
        assert_eq!(
            merge_control_argv("continue").unwrap(),
            ["merge", "--continue"]
        );
        assert_eq!(merge_control_argv("abort").unwrap(), ["merge", "--abort"]);
        assert!(bad(merge_control_argv("--abort")));
        assert!(bad(merge_control_argv("")));
    }

    #[test]
    fn merge_resolve_extracts_one_side_then_stages_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = &crate::repo_path(tmp.path().to_str().unwrap()).unwrap();
        let ours = "fedcba9876543210fedcba9876543210";
        let theirs = "0123456789abcdef0123456789abcdef";
        let out = repo.join("art/hero.psd").to_string_lossy().into_owned();
        let [show, add] = merge_resolve_argvs(repo, "art/hero.psd", "ours", ours, theirs).unwrap();
        // BUG-029: "ours" is the commit the status named, never the literal HEAD.
        assert_eq!(
            show,
            [
                "show",
                format!("{ours}:art/hero.psd").as_str(),
                "--output",
                out.as_str()
            ]
        );
        assert_eq!(add, ["add", "--", "art/hero.psd"]);
        let [show, _] = merge_resolve_argvs(repo, "art/hero.psd", "theirs", ours, theirs).unwrap();
        assert_eq!(show[1], format!("{theirs}:art/hero.psd"));
        assert!(bad_pair(merge_resolve_argvs(
            repo, "../x", "ours", ours, theirs
        )));
        assert!(bad_pair(merge_resolve_argvs(
            repo, "-x", "ours", ours, theirs
        )));
        assert!(bad_pair(merge_resolve_argvs(
            repo, ".", "ours", ours, theirs
        )));
        assert!(bad_pair(merge_resolve_argvs(
            repo, "a.psd", "both", ours, theirs
        )));
        assert!(bad_pair(merge_resolve_argvs(
            repo, "a.psd", "theirs", ours, "main"
        )));
        assert!(bad_pair(merge_resolve_argvs(
            repo, "a.psd", "theirs", ours, ""
        )));
        assert!(bad_pair(merge_resolve_argvs(
            repo, "a.psd", "ours", "", theirs
        )));
    }

    #[allow(clippy::needless_pass_by_value)] // call sites pass temporaries
    fn bad_pair(r: Result<[Vec<String>; 2], EngineError>) -> bool {
        matches!(r, Err(EngineError::InvalidArgument(_)))
    }

    #[test]
    fn stash_argv_keeps_messages_as_values_and_indexes_numeric() {
        let repo = Path::new("/");
        assert_eq!(
            stash_save_argv(repo, None, false, &[]).unwrap(),
            ["stash", "save"]
        );
        assert_eq!(
            stash_save_argv(repo, Some("  WIP --lighting "), true, &[]).unwrap(),
            [
                "stash",
                "save",
                "--message=WIP --lighting",
                "--include-untracked"
            ]
        );
        assert_eq!(
            stash_save_argv(repo, Some("   "), false, &[]).unwrap(),
            ["stash", "save"]
        );
        assert!(bad(stash_save_argv(repo, Some("a\0b"), false, &[])));
        assert_eq!(stash_entry_argv("pop", 2).unwrap(), ["stash", "pop", "2"]);
        for sub in ["show", "apply", "pop", "drop"] {
            assert!(stash_entry_argv(sub, 0).is_ok(), "{sub}");
        }
        assert_eq!(stash_clear_argv(), ["stash", "clear", "--force"]);
        assert!(bad(stash_entry_argv("clear", 0)));
        assert!(bad(stash_entry_argv("--index", 0)));
    }

    #[test]
    fn shelving_selected_files_uses_push_with_repo_relative_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = repo_path(tmp.path().to_str().unwrap()).unwrap();
        std::fs::create_dir(repo.join("art")).unwrap();
        std::fs::write(repo.join("art").join("hero.psd"), b"x").unwrap();
        let inside = repo.join("art").join("hero.psd");
        assert_eq!(
            stash_save_argv(
                &repo,
                Some("only art"),
                true,
                &["notes.txt".into(), inside.to_str().unwrap().into()]
            )
            .unwrap(),
            [
                "stash",
                "push",
                "--message=only art",
                "--include-untracked",
                "--",
                "notes.txt",
                "art/hero.psd"
            ]
        );
        for p in ["--all", "../x", "a/../../x", ""] {
            assert!(
                bad(stash_save_argv(&repo, None, false, &[p.into()])),
                "{p:?}"
            );
        }
        // One bad path poisons the whole call.
        assert!(bad(stash_save_argv(
            &repo,
            None,
            false,
            &["ok".into(), "-x".into()]
        )));
    }

    #[test]
    fn stash_restore_options_and_the_overwrite_guard() {
        assert_eq!(
            stash_restore_argv("apply", 1, false, false, false).unwrap(),
            ["stash", "apply", "1"]
        );
        assert_eq!(
            stash_restore_argv("pop", 0, true, false, false).unwrap(),
            ["stash", "pop", "--index", "0"]
        );
        assert_eq!(
            stash_restore_argv("apply", 2, true, true, true).unwrap(),
            ["stash", "apply", "--index", "--force", "2"]
        );
        // --force destroys uncommitted work: never without the confirmation.
        assert!(bad(stash_restore_argv("pop", 0, false, true, false)));
        // Confirmation alone adds nothing.
        assert_eq!(
            stash_restore_argv("pop", 0, false, false, true).unwrap(),
            ["stash", "pop", "0"]
        );
        assert!(bad(stash_restore_argv("drop", 0, false, false, false)));
    }

    #[test]
    fn reset_always_names_its_mode_and_revert_guards_the_revision() {
        let oid = "0123456789abcdef";
        assert_eq!(
            reset_argv("soft", oid, false).unwrap(),
            ["reset", "--soft", "--", oid]
        );
        assert_eq!(
            reset_argv("mixed", "HEAD", false).unwrap(),
            ["reset", "--mixed", "--", "HEAD"]
        );
        assert_eq!(
            reset_argv("hard", oid, true).unwrap(),
            ["reset", "--hard", "--", oid]
        );
        // `--hard` discards unsaved work: never without the person's yes.
        assert!(bad(reset_argv("hard", oid, false)));
        assert!(bad(reset_argv("", oid, true)));
        assert!(bad(reset_argv("--hard", oid, true)));
        assert!(bad(reset_argv("hard", "main", true)));
        assert!(bad(reset_argv("hard", "--soft", true)));
        for a in ["continue", "abort", "skip"] {
            assert_eq!(
                revert_control_argv(a).unwrap(),
                ["revert", format!("--{a}").as_str()]
            );
        }
        assert!(bad(revert_control_argv("--abort")));
    }

    #[test]
    fn restoring_a_file_writes_it_inside_the_repo_only() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = &crate::repo_path(tmp.path().to_str().unwrap()).unwrap();
        let oid = "0123456789abcdef";
        let (rel, argv) = file_at_argv(repo, oid, "a/b.png").unwrap();
        assert_eq!(rel, "a/b.png");
        assert_eq!(argv[..2], ["show".to_owned(), format!("{oid}:a/b.png")]);
        assert_eq!(argv[2], "--output");
        assert_eq!(argv[3], repo.join("a/b.png").to_string_lossy());
        for p in ["../x", "-x", ".", "a/../../x"] {
            assert!(file_at_argv(repo, oid, p).is_err(), "{p}");
        }
        assert!(file_at_argv(repo, "main", "a.png").is_err());
    }

    #[test]
    fn download_argv_takes_urls_or_repo_relative_paths_only() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("logo.png");
        let out = out.to_str().unwrap();
        assert_eq!(
            download_argv("assets/logo.png", Some("v1.0"), out).unwrap(),
            [
                "download".to_owned(),
                "--ref=v1.0".into(),
                format!("--output={out}"),
                "--".into(),
                "assets/logo.png".into()
            ]
        );
        assert!(download_argv("http://s:3000/proj/assets/logo.png", None, out).is_ok());
        for p in [
            "--output=x",
            "../x",
            "a/../b",
            "/etc/passwd",
            "a//b",
            "a\\b",
            "ftp://h/x",
            "",
            "a\u{7}b",
        ] {
            assert!(bad(download_argv(p, None, out)), "{p:?}");
        }
        assert!(bad(download_argv("a.png", Some("--ref"), out)));
        assert!(bad(download_argv("a.png", Some("a b"), out)));
        assert!(bad(download_argv("a.png", None, "relative.png")));
        assert!(bad(download_argv("a.png", None, "-o")));
    }

    #[test]
    fn tag_argv_guards_names_commits_and_messages() {
        let oid = "0123456789abcdef";
        let none = TagOptions::default();
        let with = |f: &dyn Fn(&mut TagOptions)| {
            let mut o = TagOptions::default();
            f(&mut o);
            o
        };
        assert_eq!(
            tag_create_argv("v1.0", &none).unwrap(),
            ["tag", "create", "--", "v1.0"]
        );
        let note = with(&|o| {
            o.commit = Some(oid.into());
            o.message = Some(" Final ".into());
        });
        assert_eq!(
            tag_create_argv("v1.0", &note).unwrap(),
            [
                "tag",
                "create",
                "--annotated",
                "--message=Final",
                "--",
                "v1.0",
                oid
            ]
        );
        for n in ["--force", "a b", "x..y", ""] {
            assert!(bad(tag_create_argv(n, &none)), "{n:?}");
            assert!(bad(tag_delete_argv(n)), "{n:?}");
        }
        assert!(bad(tag_create_argv(
            "v1",
            &with(&|o| o.commit = Some("main".into()))
        )));
        assert!(bad(tag_create_argv(
            "v1",
            &with(&|o| o.message = Some("a\0b".into()))
        )));
        assert_eq!(
            tag_delete_argv("v1.0").unwrap(),
            ["tag", "delete", "--force", "--", "v1.0"]
        );
    }

    #[test]
    fn tag_tagger_and_email_need_a_note_and_stay_values() {
        let annotated = |t: Option<&str>, e: Option<&str>| TagOptions {
            message: Some("Final".into()),
            tagger: t.map(Into::into),
            email: e.map(Into::into),
            ..TagOptions::default()
        };
        assert_eq!(
            tag_create_argv("v1", &annotated(Some("Mira O"), Some("m@x.io"))).unwrap(),
            [
                "tag",
                "create",
                "--annotated",
                "--message=Final",
                "--tagger=Mira O",
                "--email=m@x.io",
                "--",
                "v1"
            ]
        );
        // No note: a tagger would be silently dropped, so it is refused.
        let lone = TagOptions {
            tagger: Some("Mira".into()),
            ..TagOptions::default()
        };
        assert!(bad(tag_create_argv("v1", &lone)));
        for t in ["--force", "a\nb"] {
            assert!(
                bad(tag_create_argv("v1", &annotated(Some(t), None))),
                "{t:?}"
            );
        }
        for e in ["no-at", "a b@c.d", "--x@y"] {
            assert!(
                bad(tag_create_argv("v1", &annotated(None, Some(e)))),
                "{e:?}"
            );
        }
    }

    #[test]
    fn replacing_a_tag_needs_force_and_confirmation() {
        let o = |force, confirmed| TagOptions {
            force,
            confirmed,
            ..TagOptions::default()
        };
        assert!(bad(tag_create_argv("v1", &o(true, false))));
        assert_eq!(
            tag_create_argv("v1", &o(true, true)).unwrap(),
            ["tag", "create", "--force", "--", "v1"]
        );
        // Confirmation alone changes nothing: the safe default stays without --force.
        assert_eq!(
            tag_create_argv("v1", &o(false, true)).unwrap(),
            ["tag", "create", "--", "v1"]
        );
    }

    #[test]
    fn tag_list_filter_and_inspect_argv() {
        assert_eq!(tag_list_argv(None).unwrap(), ["tag", "list"]);
        assert_eq!(tag_list_argv(Some("  ")).unwrap(), ["tag", "list"]);
        assert_eq!(
            tag_list_argv(Some("v1.*")).unwrap(),
            ["tag", "list", "--", "v1.*"]
        );
        assert!(bad(tag_list_argv(Some("--all"))));
        assert!(bad(tag_list_argv(Some("a\0b"))));
        assert_eq!(
            tag_inspect_argv("verify", "v1").unwrap(),
            ["tag", "verify", "--", "v1"]
        );
        assert!(bad(tag_inspect_argv("delete", "v1")));
        assert!(bad(tag_inspect_argv("show", "--full")));
    }

    #[test]
    fn ls_tree_argv_guards_remote_ref_and_folder() {
        assert_eq!(
            ls_tree_argv("origin", None, None).unwrap(),
            ["remote", "ls-tree", "--", "origin"]
        );
        assert_eq!(
            ls_tree_argv("origin", Some("video/shots"), Some("v0.3")).unwrap(),
            [
                "remote",
                "ls-tree",
                "--ref=v0.3",
                "--",
                "origin",
                "video/shots"
            ]
        );
        assert_eq!(
            ls_tree_argv("origin", Some(""), None).unwrap(),
            ["remote", "ls-tree", "--", "origin"]
        );
        assert!(bad(ls_tree_argv("--all", None, None)));
        assert!(bad(ls_tree_argv("origin", None, Some("--x"))));
        for d in ["../x", "/abs", "-x", "a//b", "a\\b", "http://h/x"] {
            assert!(bad(ls_tree_argv("origin", Some(d), None)), "{d}");
        }
    }

    #[test]
    fn only_folders_with_a_store_may_be_exposed() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            require_repo(tmp.path()),
            Err(EngineError::InvalidArgument(_))
        ));
        std::fs::create_dir(tmp.path().join(".takewhale")).unwrap();
        assert!(require_repo(tmp.path()).is_ok());
    }

    #[test]
    fn preview_names_are_stable_distinct_and_keep_a_safe_extension() {
        let a = preview_name("abcd", "x/hero.PNG");
        assert_eq!(a, preview_name("abcd", "x/hero.PNG"));
        assert_ne!(a, preview_name("abce", "x/hero.PNG"));
        assert_ne!(a, preview_name("abcd", "y/hero.PNG"));
        assert!(a.ends_with(".png"), "{a}");
        assert!(!preview_name("abcd", "x/no_ext").contains('.'));
        assert!(!preview_name("abcd", "x/a.we ird").contains(' '));
    }

    #[test]
    fn restoring_through_a_link_that_leaves_the_repo_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = repo_path(tmp.path().to_str().unwrap()).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = elsewhere.path();
        std::fs::create_dir(repo.join("real")).unwrap();
        let link = repo.join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside, &link).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(outside)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(file_at_argv(&repo, "HEAD", "real/a.psd").is_ok());
        assert!(
            file_at_argv(&repo, "HEAD", "link/a.psd").is_err(),
            "folder is a link out"
        );
        // Restore (History "Restore this file", Changes "Discard") writes and
        // deletes through the same paths: same guard.
        let one = |p: &str| vec![p.to_owned()];
        assert!(views_a::restore_argv(&repo, &one("real/a.psd"), None, true, true).is_ok());
        assert!(
            views_a::restore_argv(&repo, &one("link/a.psd"), None, true, true).is_err(),
            "restore through a link out"
        );
    }

    #[test]
    fn remote_preview_keys_pin_repo_and_commit_and_never_cache_a_moving_ref() {
        let sha = "a".repeat(64);
        let (a, b) = (Path::new("/repos/a"), Path::new("/repos/b"));
        // A commit id is fixed content: shared per repository, never across repositories.
        assert_eq!(
            remote_preview_key(a, Some(&sha)),
            remote_preview_key(a, Some(&sha))
        );
        assert_ne!(
            remote_preview_key(a, Some(&sha)),
            remote_preview_key(b, Some(&sha))
        );
        // A branch, or the server default, can move: each call is fetched afresh.
        for r in [None, Some("main"), Some("abc123")] {
            assert_ne!(remote_preview_key(a, r), remote_preview_key(a, r), "{r:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_write_finishes_dropping_its_work_before_the_lane_is_free() {
        // Stands in for a child process that takes a moment to die when its future is dropped.
        struct SlowDrop(Arc<AtomicBool>);
        impl Drop for SlowDrop {
            fn drop(&mut self) {
                std::thread::sleep(Duration::from_millis(150));
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let q = Arc::new(RepoQueues::default());
        let gone = Arc::new(AtomicBool::new(false));
        let first = tokio::spawn({
            let (q, gone) = (Arc::clone(&q), Arc::clone(&gone));
            async move {
                q.write(Path::new("/r/a"), async {
                    let _slow = SlowDrop(gone);
                    std::future::pending::<()>().await;
                })
                .await;
            }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let second = tokio::spawn({
            let (q, gone) = (Arc::clone(&q), Arc::clone(&gone));
            async move {
                q.write(Path::new("/r/a"), async { gone.load(Ordering::SeqCst) })
                    .await
            }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        first.abort();
        assert!(
            second.await.unwrap(),
            "the next write started while the cancelled one was still dying"
        );
    }

    #[tokio::test]
    async fn writes_to_one_repo_never_overlap_but_other_repos_do() {
        let q = Arc::new(RepoQueues::default());
        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let job = |q: Arc<RepoQueues>,
                   repo: &'static str,
                   live: Arc<AtomicUsize>,
                   peak: Arc<AtomicUsize>| async move {
            q.write(Path::new(repo), async {
                let now = live.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                live.fetch_sub(1, Ordering::SeqCst);
            })
            .await;
        };
        let same: Vec<_> = (0..4)
            .map(|_| {
                tokio::spawn(job(
                    Arc::clone(&q),
                    "/r/a",
                    Arc::clone(&live),
                    Arc::clone(&peak),
                ))
            })
            .collect();
        for h in same {
            h.await.unwrap();
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1, "same repo serializes");

        peak.store(0, Ordering::SeqCst);
        let a = tokio::spawn(job(
            Arc::clone(&q),
            "/r/a",
            Arc::clone(&live),
            Arc::clone(&peak),
        ));
        let b = tokio::spawn(job(
            Arc::clone(&q),
            "/r/b",
            Arc::clone(&live),
            Arc::clone(&peak),
        ));
        a.await.unwrap();
        b.await.unwrap();
        assert_eq!(
            peak.load(Ordering::SeqCst),
            2,
            "different repos run together"
        );
    }

    /// `stream` must forward the CLI's progress events to the window's channel.
    #[tokio::test]
    async fn stream_forwards_add_progress_to_the_channel() {
        let engine = Engine::locate().expect("run `cargo build -p takewhale-cli` first");
        let tmp = tempfile::tempdir().unwrap();
        let init = std::process::Command::new(engine.bin())
            .arg("init")
            .arg(tmp.path())
            .output()
            .unwrap();
        assert!(init.status.success());
        std::fs::write(tmp.path().join("a.bin"), vec![7u8; 4096]).unwrap();
        let sent = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&sent);
        let channel = Channel::<Progress>::new(move |_| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });
        let argv = vec!["add".to_owned(), "--".into(), "a.bin".into()];
        stream(
            &engine,
            &Ops::default(),
            &RepoQueues::default(),
            tmp.path(),
            &argv,
            "",
            false,
            &channel,
        )
        .await
        .unwrap();
        assert!(
            sent.load(std::sync::atomic::Ordering::SeqCst) > 0,
            "no progress reached the channel"
        );
    }
}
