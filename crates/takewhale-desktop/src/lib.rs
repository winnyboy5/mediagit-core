// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Takewhale desktop app: a Tauri shell whose commands run the `takewhale` CLI.

mod commands;
pub mod engine;
pub mod server_manager;
mod watcher;

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use commands::RepoQueues;
use engine::{Engine, EngineError, Progress};
use serde_json::Value;
use tauri::Manager;
use tauri::ipc::Channel;
use tokio::sync::Notify;

/// How long exit waits for cancelled transfers to wind down.
const EXIT_GRACE: Duration = Duration::from_secs(3);

/// Reject anything but an existing absolute directory before it reaches argv.
/// Returns the canonical path so every spelling of a repo shares one write lane.
fn repo_path(repo: &str) -> Result<PathBuf, EngineError> {
    let p = PathBuf::from(repo);
    if p.is_absolute()
        && p.is_dir()
        && let Ok(canon) = dunce::canonicalize(&p)
    {
        Ok(canon)
    } else {
        Err(EngineError::InvalidArgument(format!(
            "not a directory: {repo}"
        )))
    }
}

/// Reject strings that could be read as a flag or smuggle a NUL.
fn plain_arg(what: &str, s: &str) -> Result<(), EngineError> {
    if s.is_empty() || s.starts_with('-') || s.contains('\0') {
        return Err(EngineError::InvalidArgument(format!("bad {what}: {s:?}")));
    }
    Ok(())
}

/// Make `path` relative to `repo`: refuses flags, `..`, and absolute paths
/// outside the repo. Returns a forward-slash path.
fn repo_relative(repo: &Path, path: &str) -> Result<String, EngineError> {
    plain_arg("path", path)?;
    let p = Path::new(path);
    let rel = if p.is_absolute() {
        // `repo` is canonical; the caller may have built `path` from another spelling.
        let canon = dunce::canonicalize(p).ok();
        canon
            .as_deref()
            .and_then(|c| c.strip_prefix(repo).ok())
            .or_else(|| p.strip_prefix(repo).ok())
            .map(Path::to_path_buf)
            .ok_or_else(|| EngineError::InvalidArgument(format!("outside repository: {path}")))?
    } else {
        p.to_path_buf()
    };
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return Err(EngineError::InvalidArgument(format!("bad path: {path}"))),
        }
    }
    Ok(if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    })
}

/// `add -- <paths>`; the `--` keeps every path positional.
fn add_argv(repo: &Path, paths: &[String]) -> Result<Vec<String>, EngineError> {
    if paths.is_empty() {
        return Err(EngineError::InvalidArgument("no paths to add".into()));
    }
    let mut argv = vec!["add".to_owned(), "--".to_owned()];
    for p in paths {
        argv.push(repo_relative(repo, p)?);
    }
    Ok(argv)
}

/// `commit --message=<msg>`: one element, so a message starting with `-`
/// is still a value, never a flag.
fn commit_argv(message: &str) -> Result<Vec<String>, EngineError> {
    if message.trim().is_empty() || message.contains('\0') {
        return Err(EngineError::InvalidArgument("empty commit message".into()));
    }
    Ok(vec!["commit".into(), format!("--message={message}")])
}

fn abs_dest(dest: &str) -> Result<(), EngineError> {
    plain_arg("destination", dest)?;
    if Path::new(dest).is_absolute() {
        Ok(())
    } else {
        Err(EngineError::InvalidArgument(format!(
            "not an absolute path: {dest}"
        )))
    }
}

/// `init -- <path>` for a new repository folder (may not exist yet).
fn init_argv(path: &str) -> Result<Vec<String>, EngineError> {
    abs_dest(path)?;
    Ok(vec!["init".into(), "--".into(), path.into()])
}

/// http(s) URL with a host, or an existing absolute local path.
fn clone_source_ok(url: &str) -> bool {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) || url.starts_with('-') {
        return false;
    }
    if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        return rest
            .split('/')
            .next()
            .is_some_and(|h| !h.is_empty() && !h.starts_with('@'));
    }
    let p = Path::new(url);
    p.is_absolute() && p.exists()
}

/// `clone -- <url> <dest>`.
fn clone_argv(url: &str, dest: &str) -> Result<Vec<String>, EngineError> {
    if !clone_source_ok(url) {
        return Err(EngineError::InvalidArgument(format!(
            "not a clone source: {url}"
        )));
    }
    abs_dest(dest)?;
    Ok(vec!["clone".into(), "--".into(), url.into(), dest.into()])
}

/// Forwards at most one update per bar per interval; the final update
/// (`done`) always passes so a bar never gets stuck below 100%.
struct Throttle {
    every: Duration,
    last: HashMap<u64, Instant>,
}

impl Throttle {
    fn new(every: Duration) -> Self {
        Self {
            every,
            last: HashMap::new(),
        }
    }

    fn allow(&mut self, id: u64, done: bool, now: Instant) -> bool {
        let due = self
            .last
            .get(&id)
            .is_none_or(|t| now.duration_since(*t) >= self.every);
        if due || done {
            self.last.insert(id, now);
        }
        due || done
    }
}

#[derive(Default)]
struct OpsState {
    running: HashMap<String, Arc<Notify>>,
    /// Cancels that arrived before their op registered; honoured at `register`.
    early: HashSet<String>,
}

/// Running cancellable operations, by frontend-chosen op id.
#[derive(Default)]
struct Ops(Mutex<OpsState>);

impl Ops {
    fn register(&self, id: &str) -> Arc<Notify> {
        let n = Arc::new(Notify::new());
        if let Ok(mut s) = self.0.lock() {
            if s.early.remove(id) {
                n.notify_one(); // stores a permit: `notified()` fires at once
            }
            s.running.insert(id.to_owned(), Arc::clone(&n));
        }
        n
    }

    fn finish(&self, id: &str) {
        if let Ok(mut s) = self.0.lock() {
            s.running.remove(id);
            s.early.remove(id);
        }
    }

    /// True when `id` was running; otherwise the cancel is remembered for its `register`.
    fn cancel(&self, id: &str) -> bool {
        let Ok(mut s) = self.0.lock() else {
            return false;
        };
        if let Some(n) = s.running.get(id) {
            n.notify_one();
            true
        } else {
            s.early.insert(id.to_owned());
            false
        }
    }

    fn cancel_all(&self) {
        if let Ok(s) = self.0.lock() {
            s.running.values().for_each(|n| n.notify_one());
        }
    }

    fn is_idle(&self) -> bool {
        self.0.lock().is_ok_and(|s| s.running.is_empty())
    }

    async fn idle(&self) {
        while !self.is_idle() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// CLI version + contract, checked by the frontend at startup.
#[tauri::command]
async fn engine_info(engine: tauri::State<'_, Engine>) -> Result<Value, EngineError> {
    engine.run(None, &["version"], |_| {}).await
}

/// Working-copy status (`takewhale status`).
#[tauri::command]
async fn repo_status(engine: tauri::State<'_, Engine>, repo: String) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    engine.run(Some(&repo), &["status"], |_| {}).await
}

/// Stage files (`takewhale add`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn repo_add(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    paths: Vec<String>,
    opts: Option<commands::views_a::AddOpts>,
    op_id: String,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let mut argv = add_argv(&repo, &paths)?;
    argv.splice(
        1..1,
        commands::views_a::add_flags(&opts.unwrap_or_default()),
    );
    commands::stream(
        &engine,
        &ops,
        &queues,
        &repo,
        &argv,
        &op_id,
        // `add` writes the index once, atomically, at its end: stopping it
        // mid-way leaves what was staged before untouched. No id, no cancel.
        !op_id.is_empty(),
        &on_progress,
    )
    .await
}

/// Save a version (`takewhale commit`).
#[tauri::command]
async fn repo_commit(
    engine: tauri::State<'_, Engine>,
    queues: tauri::State<'_, RepoQueues>,
    repo: String,
    message: String,
    opts: Option<commands::views_a::CommitOpts>,
) -> Result<Value, EngineError> {
    let repo = repo_path(&repo)?;
    let argv = commands::views_a::commit_argv(&repo, &message, &opts.unwrap_or_default())?;
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    queues
        .write(&repo, engine.run(Some(&repo), &args, |_| {}))
        .await
}

/// New repository (`takewhale init`).
#[tauri::command]
async fn repo_init(
    engine: tauri::State<'_, Engine>,
    path: String,
    initial_branch: Option<String>,
) -> Result<Value, EngineError> {
    let argv = commands::views_a::with_branch(
        init_argv(&path)?,
        1,
        "initial-branch",
        initial_branch.as_deref(),
    )?;
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    engine.run(None, &args, |_| {}).await
}

/// Clone with streamed progress; `op_id` lets `cancel_op` stop it.
#[tauri::command]
async fn repo_clone(
    engine: tauri::State<'_, Engine>,
    ops: tauri::State<'_, Ops>,
    url: String,
    dest: String,
    branch: Option<String>,
    op_id: String,
    on_progress: Channel<Progress>,
) -> Result<Value, EngineError> {
    let argv =
        commands::views_a::with_branch(clone_argv(&url, &dest)?, 1, "branch", branch.as_deref())?;
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    let cancel = ops.register(&op_id);
    let mut throttle = Throttle::new(Duration::from_millis(100));
    let run = engine.run(None, &args, |p| {
        if throttle.allow(p.id, p.done, Instant::now()) {
            // A closed channel means the window went away; nobody to tell.
            let _ = on_progress.send(p);
        }
    });
    // Dropping `run` kills the child (`kill_on_drop`); kill-safety is gate G3.
    let result = tokio::select! {
        r = run => r,
        () = cancel.notified() => Err(EngineError::Cli {
            code: "cancelled".into(),
            message: "Cancelled".into(),
            details: None,
        }),
    };
    ops.finish(&op_id);
    result
}

/// Stop a running cancellable operation.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // tauri injects State by value
fn cancel_op(ops: tauri::State<'_, Ops>, op_id: String) -> bool {
    ops.cancel(&op_id)
}

/// Send panics to the log file before the default hook prints them. Call after
/// the log plugin has installed its logger (its setup runs before ours).
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("panic: {info}");
        log::logger().flush();
        previous(info);
    }));
}

/// Build and run the app. A missing CLI is reported by the first command,
/// so the window still opens and can show the error.
pub fn run() {
    // Previews are a per-process cache: start clean, and sweep dirs that
    // crashed runs left behind.
    let _ = std::fs::remove_dir_all(commands::preview_dir());
    commands::sweep_stale_previews(&commands::preview_root(), Duration::from_secs(24 * 3600));
    // No PATH fallback: a missing CLI makes every command fail `cli_not_found`.
    let engine = Engine::locate().unwrap_or_else(|e| match e {
        EngineError::CliNotFound(what) => Engine::missing(what),
        other => Engine::missing(other.to_string()),
    });
    let app = tauri::Builder::default()
        // Registered first, as the plugin requires: a second launch focuses the first window.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
                        file_name: Some("takewhale-desktop".into()),
                    }),
                ])
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .manage(engine)
        .manage(Ops::default())
        .manage(RepoQueues::default())
        .manage(watcher::RepoWatcher::default())
        .setup(|app| {
            install_panic_hook();
            log::info!("Takewhale desktop {} started", env!("CARGO_PKG_VERSION"));
            let app_data = app.path().app_data_dir()?;
            app.manage(server_manager::ServerManager::new(app_data));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            engine_info,
            repo_status,
            repo_add,
            repo_commit,
            repo_init,
            repo_clone,
            cancel_op,
            commands::repo_allow,
            commands::last_repo_get,
            commands::last_repo_set,
            commands::repo_log,
            commands::repo_show,
            commands::repo_extract,
            commands::media_info,
            commands::repo_ls_files,
            commands::branch_list,
            commands::branch_create,
            commands::branch_switch,
            commands::branch_delete,
            commands::branch_rename,
            commands::tag_list,
            commands::tag_create,
            commands::tag_delete,
            commands::tag_show,
            commands::tag_verify,
            commands::lock_list,
            commands::lock_create,
            commands::lock_unlock,
            commands::remote_list,
            commands::views_a::remote_add,
            commands::views_a::remote_rename,
            commands::views_a::remote_set_url,
            commands::views_a::remote_show,
            commands::views_a::repo_unstage,
            commands::views_a::repo_restore,
            commands::remote_remove,
            commands::repo_fetch,
            commands::repo_pull,
            commands::repo_push,
            commands::repo_merge,
            commands::repo_merge_control,
            commands::merge_resolve,
            commands::repo_diff,
            commands::repo_diff_file,
            commands::stash_list,
            commands::stash_show,
            commands::stash_save,
            commands::stash_apply,
            commands::stash_pop,
            commands::stash_drop,
            commands::stash_clear,
            commands::repo_reset,
            commands::repo_reset_hard,
            commands::repo_revert,
            commands::repo_revert_control,
            commands::repo_restore_file,
            commands::repo_download,
            commands::repo_download_preview,
            commands::remote_ls_tree,
            commands::admin::unlock_repo,
            commands::admin::lock_repo,
            commands::admin::repo_stats,
            commands::admin::repo_gc,
            commands::admin::repo_fsck,
            commands::admin::repo_verify,
            commands::admin::auth_login,
            commands::admin::auth_run,
            commands::admin::auth_register,
            commands::admin::auth_passwd,
            commands::admin::key_rotate_master,
            commands::admin::key_status,
            commands::admin::key_init,
            commands::admin::key_recover,
            commands::admin::config_list,
            commands::admin::config_set,
            commands::admin::config_set_global,
            commands::admin::config_list_global,
            commands::path_install::path_status,
            commands::path_install::path_install,
            commands::admin::config_schema,
            commands::admin::config_unset,
            commands::admin::sparse_list,
            commands::admin::sparse_set,
            commands::admin::sparse_disable,
            commands::admin::rebase_start,
            commands::admin::sequencer_control,
            commands::admin::pick_start,
            commands::admin::bisect_start,
            commands::admin::bisect_mark,
            commands::admin::bisect_reset,
            commands::admin::bisect_log,
            commands::admin::bisect_replay,
            commands::views_b::branch_show,
            commands::views_b::branch_protect,
            commands::views_b::reflog_all,
            commands::views_b::reflog_delete,
            commands::views_b::reflog_expire,
            commands::admin::reflog_list,
            commands::server_admin::server_users_list,
            commands::server_admin::server_user_create,
            commands::server_admin::server_user_set_role,
            commands::server_admin::server_user_reset_password,
            commands::server_admin::server_user_disable,
            commands::server_admin::server_user_enable,
            commands::server_admin::server_user_grants,
            commands::server_admin::server_repo_access,
            commands::server_admin::server_grant_set,
            commands::server_admin::server_grant_remove,
            commands::server_admin::server_keys_list,
            commands::server_admin::server_key_create,
            commands::server_admin::server_key_revoke,
            commands::server_admin::server_repos_list,
            commands::server_admin::server_repo_create,
            commands::server_admin::server_repo_delete,
            commands::server_admin::server_local_list,
            commands::server_admin::server_local_setup,
            commands::server_admin::server_local_adopt,
            commands::server_admin::server_local_start,
            commands::server_admin::server_local_stop,
            commands::server_admin::server_local_log,
            commands::server_admin::server_local_set_network,
            commands::server_admin::server_local_set_port,
            commands::server_admin::remote_ping,
            commands::server_admin::server_local_info,
            commands::server_admin::server_local_remove,
            commands::server_admin::server_local_discover,
            commands::server_admin::server_storage_test
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| panic!("failed to start Takewhale desktop: {e}"));
    // Windows leaves children running when their parent exits, and `kill_on_drop`
    // only fires if the runs are dropped: cancel transfers, wait briefly, then exit.
    app.run(|app, event| {
        if let tauri::RunEvent::ExitRequested {
            api, code: None, ..
        } = event
        {
            // Only servers this app started are ever stopped (`stop_all_owned`).
            let server_up = tauri::async_runtime::block_on(
                app.state::<server_manager::ServerManager>().any_running(),
            );
            let ops = app.state::<Ops>();
            if ops.is_idle() && !server_up {
                return;
            }
            api.prevent_exit();
            ops.cancel_all();
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = tokio::time::timeout(EXIT_GRACE, app.state::<Ops>().idle()).await;
                commands::server_admin::stop_on_exit(&app).await;
                app.exit(0);
            });
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[allow(clippy::needless_pass_by_value)] // call sites pass temporaries
    fn bad(r: Result<Vec<String>, EngineError>) -> bool {
        matches!(r, Err(EngineError::InvalidArgument(_)))
    }

    #[test]
    fn repo_path_rejects_relative_missing_and_flags() {
        assert!(repo_path("relative/dir").is_err());
        assert!(repo_path("--machine").is_err());
        assert!(repo_path("-C").is_err());
        let tmp = tempfile::tempdir().unwrap();
        assert!(repo_path(tmp.path().join("missing").to_str().unwrap()).is_err());
        assert_eq!(
            repo_path(tmp.path().to_str().unwrap()).unwrap(),
            dunce::canonicalize(tmp.path()).unwrap()
        );
    }

    #[test]
    fn repo_path_gives_every_spelling_of_a_dir_one_key() {
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let plain = repo_path(tmp.path().to_str().unwrap()).unwrap();
        let dotted = repo_path(sub.join("..").to_str().unwrap()).unwrap();
        let trailing = repo_path(&format!(
            "{}{}",
            tmp.path().display(),
            std::path::MAIN_SEPARATOR
        ))
        .unwrap();
        assert_eq!(plain, dotted);
        assert_eq!(plain, trailing);
    }

    #[test]
    fn repo_relative_accepts_a_noncanonical_spelling_of_an_inside_file() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = repo_path(tmp.path().to_str().unwrap()).unwrap();
        std::fs::create_dir(repo.join("a")).unwrap();
        std::fs::write(repo.join("a").join("f.psd"), b"x").unwrap();
        let spelled = repo.join("a").join("..").join("a").join("f.psd");
        assert_eq!(
            repo_relative(&repo, spelled.to_str().unwrap()).unwrap(),
            "a/f.psd"
        );
    }

    #[test]
    fn add_argv_keeps_paths_relative_and_positional() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let inside = repo.join("a").join("b.psd");
        let argv = add_argv(
            repo,
            &[
                "x/y.exr".into(),
                inside.to_str().unwrap().into(),
                "./z".into(),
            ],
        )
        .unwrap();
        assert_eq!(argv, ["add", "--", "x/y.exr", "a/b.psd", "z"]);
        assert_eq!(add_argv(repo, &[".".into()]).unwrap(), ["add", "--", "."]);
    }

    #[test]
    fn add_argv_rejects_injection() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let outside = tempfile::tempdir().unwrap();
        for p in ["--machine", "-A", "../x", "a/../../x", "", "a\u{0}b"] {
            assert!(bad(add_argv(repo, &[p.into()])), "{p:?}");
        }
        let abs_outside = outside.path().join("f");
        assert!(bad(add_argv(repo, &[abs_outside.to_str().unwrap().into()])));
        assert!(bad(add_argv(repo, &[])));
        // one bad path poisons the whole call
        assert!(bad(add_argv(repo, &["ok".into(), "--force".into()])));
    }

    #[test]
    fn commit_argv_is_one_element_even_for_flaglike_messages() {
        assert_eq!(
            commit_argv("fix --machine").unwrap(),
            ["commit", "--message=fix --machine"]
        );
        assert_eq!(commit_argv("-m").unwrap(), ["commit", "--message=-m"]);
        assert!(bad(commit_argv("   ")));
        assert!(bad(commit_argv("")));
    }

    #[test]
    fn init_and_clone_argv_validate_sources_and_destinations() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap();
        assert_eq!(init_argv(dir).unwrap(), ["init", "--", dir]);
        assert!(bad(init_argv("--bare")));
        assert!(bad(init_argv("relative")));
        assert!(clone_argv("https://h.example/r", dir).is_ok());
        assert!(clone_argv(dir, dir).is_ok());
        for u in [
            "--upload-pack=x",
            "ftp://h/r",
            "https://",
            "http:///x",
            "https://h/ r",
            "relative/path",
            "/no/such/dir/xyz",
        ] {
            assert!(bad(clone_argv(u, dir)), "{u}");
        }
        assert!(bad(clone_argv("https://h/r", "-x")));
        assert!(bad(clone_argv("https://h/r", "rel")));
    }

    #[test]
    fn throttle_limits_each_bar_but_passes_the_final_update() {
        let mut t = Throttle::new(Duration::from_millis(100));
        let t0 = Instant::now();
        assert!(t.allow(1, false, t0));
        assert!(!t.allow(1, false, t0 + Duration::from_millis(50)));
        assert!(
            t.allow(2, false, t0 + Duration::from_millis(50)),
            "bars are independent"
        );
        assert!(t.allow(1, false, t0 + Duration::from_millis(100)));
        assert!(
            t.allow(1, true, t0 + Duration::from_millis(110)),
            "done always passes"
        );
    }

    #[test]
    fn ops_cancel_only_known_ids() {
        let ops = Ops::default();
        assert!(!ops.cancel("nope"));
        let _n = ops.register("a");
        assert!(ops.cancel("a"));
        ops.finish("a");
        assert!(!ops.cancel("a"));
    }

    #[tokio::test]
    async fn a_cancel_that_beats_register_is_not_lost() {
        let ops = Ops::default();
        assert!(!ops.cancel("early"));
        let n = ops.register("early");
        tokio::time::timeout(Duration::from_millis(500), n.notified())
            .await
            .unwrap(); // an early cancel must fire at register
        ops.finish("early");
        // consumed once: a later op reusing the id is not pre-cancelled
        let n = ops.register("early");
        assert!(
            tokio::time::timeout(Duration::from_millis(50), n.notified())
                .await
                .is_err()
        );
    }

    #[test]
    fn cancel_all_wakes_every_running_op() {
        let ops = Ops::default();
        assert!(ops.is_idle());
        let _a = ops.register("a");
        assert!(!ops.is_idle());
        ops.cancel_all();
        ops.finish("a");
        assert!(ops.is_idle());
    }
}
