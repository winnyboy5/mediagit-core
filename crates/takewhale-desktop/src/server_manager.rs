// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Owns the local `takewhale-server`s: setup, start, stop, health, log, add, remove, discovery.
//!
//! Only the process lifecycle lives here. Everything a server *does* (users, keys,
//! repositories) is administered through the bundled CLI, so the app never speaks HTTP
//! beyond `GET /healthz`. A server binds `127.0.0.1` unless the person turns on the
//! network setting; authentication is always on for a server this app sets up, and the
//! admin password travels on stdin only.
//!
//! The list of servers (at most [`MAX_SERVERS`]) lives in `<app data>/servers.json`:
//! `[{id, name, folder}]`. Each folder holds `takewhale-server.toml`, `desktop.json` (port and
//! network flag), `server.log`, and, by default, `repos/` and `auth/`.

use std::collections::HashSet;
use std::fs::File;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::engine::{EngineError, Secret};

/// Override for the app data folder (tests, the real-app e2e): the list and the default
/// server folders live under it instead of the real app data.
pub const SERVER_DIR_ENV: &str = "TAKEWHALE_DESKTOP_SERVER_DIR";
/// Override for the server binary path (tests, dev against another build).
pub const SERVER_PATH_ENV: &str = "TAKEWHALE_DESKTOP_SERVER";

/// Most servers a new setup or adopt may bring the list to. A longer list that was saved
/// under an older limit is never cut; it just takes no new server.
pub const MAX_SERVERS: usize = 3;
/// Longest server name, in characters.
const NAME_MAX: usize = 40;
/// How long a started server has to answer `/healthz`.
const HEALTH_BUDGET: Duration = Duration::from_secs(3);
/// How long the server gets to exit after its stdin closes, before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(10);
/// Log file size past which the next start begins a fresh one.
const LOG_MAX_BYTES: u64 = 1 << 20;
/// Most of the log ever read back for display (the last lines only).
const LOG_READ_MAX: u64 = 256 << 10;
/// Total time discovery may take.
const DISCOVER_BUDGET: Duration = Duration::from_secs(1);
/// Loopback ports discovery probes: the CLI default range and the common alternative.
const DISCOVER_PORTS: [std::ops::RangeInclusive<u16>; 2] = [3000..=3099, 8080..=8099];
/// The lock file a server holds on its repos dir and auth dir (`instance_lock.rs`).
const LOCK_FILE: &str = ".takewhale-server.lock";
/// The owner note a server writes beside its lock.
const OWNER_FILE: &str = ".takewhale-server.owner";

fn err(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::Cli {
        code: code.into(),
        message: message.into(),
        details: None,
    }
}

fn io(e: &std::io::Error) -> EngineError {
    err("io", e.to_string())
}

/// What the Server view shows for one local server.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LocalStatus {
    /// Short id the other commands take.
    pub id: String,
    /// Name the person gave it.
    pub name: String,
    /// `not_set_up`, `stopped`, `running` (started by this app) or `elsewhere`
    /// (something already answers on the port; this app did not start it).
    pub state: &'static str,
    /// Base URL clients use, when running.
    pub url: Option<String>,
    /// Port the server listens on, once set up.
    pub port: Option<u16>,
    /// Process id, only for a server this app started.
    pub pid: Option<u32>,
    /// Folder holding the server config, repos and auth store.
    pub data_dir: String,
    /// File capturing the server's stdout and stderr.
    pub log_path: String,
    /// Listening on the network instead of this computer only.
    pub lan: bool,
}

/// What the remove dialog shows.
#[derive(Debug, Clone, Serialize)]
pub struct LocalInfo {
    /// Server id.
    pub id: String,
    /// Server name.
    pub name: String,
    /// Server folder.
    pub folder: String,
    /// `filesystem`, `s3`, `gcs` or `azure`; `unknown` when the config cannot be read.
    pub storage: String,
    /// Repositories under the repos dir.
    pub repo_count: usize,
    /// Bytes under the server folder.
    pub size_bytes: u64,
    /// Data folders outside the server folder; remove never deletes these.
    pub outside: Vec<String>,
}

/// What a remove did.
#[derive(Debug, Clone, Serialize)]
pub struct Removed {
    /// The server folder is gone.
    pub deleted: bool,
    /// Names left in the folder (files the app did not make), when it was kept.
    pub kept: Vec<String>,
    /// Data folders outside the server folder, not deleted.
    pub outside: Vec<String>,
}

/// A server answering on this computer that is not in the list.
#[derive(Debug, Clone, Serialize)]
pub struct Found {
    /// Loopback port.
    pub port: u16,
    /// Base URL to add it by.
    pub url: String,
    /// Version it reported.
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
    port: u16,
    #[serde(default)]
    lan: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    name: String,
    folder: PathBuf,
}

struct Running {
    child: Child,
    pid: u32,
}

/// One listed server: the per-folder lifecycle.
struct LocalServer {
    entry: Entry,
    running: Mutex<Option<Running>>,
    /// Held for a whole `start` and `remove`, so overlapping calls cannot both act.
    starting: Mutex<()>,
    /// Set by `remove` under `starting`: a start that waited for it must not spawn.
    removed: AtomicBool,
}

/// The local servers this app may own.
pub struct ServerManager {
    app_data: PathBuf,
    /// Explicit server binary (tests); else [`ServerManager::locate_bin`].
    bin: Option<PathBuf>,
    /// The list. Held across the limit check, name check, folder check and the list write.
    servers: Mutex<Vec<Arc<LocalServer>>>,
    /// An unreadable `servers.json` that could not be moved aside: never saved over.
    list_blocked: Option<PathBuf>,
}

impl ServerManager {
    /// `app_data` is the app data dir. [`SERVER_DIR_ENV`] replaces it.
    pub fn new(app_data: PathBuf) -> Self {
        Self::build(app_data, None)
    }

    /// Use `bin` as the server instead of looking for the bundled one.
    pub fn with_bin(app_data: PathBuf, bin: PathBuf) -> Self {
        Self::build(app_data, Some(bin))
    }

    fn build(app_data: PathBuf, bin: Option<PathBuf>) -> Self {
        let app_data = std::env::var_os(SERVER_DIR_ENV).map_or(app_data, PathBuf::from);
        let (entries, list_blocked) = load_list(&app_data);
        let servers = entries
            .into_iter()
            .map(|entry| Arc::new(LocalServer::new(entry)))
            .collect();
        Self {
            app_data,
            bin,
            servers: Mutex::new(servers),
            list_blocked,
        }
    }

    fn server_bin(&self) -> Result<PathBuf, EngineError> {
        self.bin.clone().map_or_else(Self::locate_bin, Ok)
    }

    /// Find the server: [`SERVER_PATH_ENV`], else next to the running exe (see `Engine::locate`).
    pub fn locate_bin() -> Result<PathBuf, EngineError> {
        if let Some(p) = std::env::var_os(SERVER_PATH_ENV) {
            let p = PathBuf::from(p);
            return if p.is_file() {
                Ok(p)
            } else {
                Err(err("server_not_found", p.display().to_string()))
            };
        }
        let exe = std::env::current_exe().map_err(|e| err("server_not_found", e.to_string()))?;
        let name = format!("takewhale-server{}", std::env::consts::EXE_SUFFIX);
        exe.ancestors()
            .skip(1)
            .take(2)
            .map(|dir| dir.join(&name))
            .find(|p| p.is_file())
            .ok_or_else(|| {
                err(
                    "server_not_found",
                    format!("{name} beside {}", exe.display()),
                )
            })
    }

    async fn get(&self, id: &str) -> Result<Arc<LocalServer>, EngineError> {
        self.servers
            .lock()
            .await
            .iter()
            .find(|s| s.entry.id == id)
            .cloned()
            .ok_or_else(|| err("not_found", "no such server"))
    }

    /// Every listed server with its state.
    pub async fn list(&self) -> Vec<LocalStatus> {
        let all: Vec<_> = self.servers.lock().await.clone();
        let mut out = Vec::with_capacity(all.len());
        for s in all {
            out.push(s.status().await);
        }
        out
    }

    /// One server's state.
    pub async fn status(&self, id: &str) -> Result<LocalStatus, EngineError> {
        Ok(self.get(id).await?.status().await)
    }

    /// Reserve a list slot for `name` and `dir` (checks and the list write are one step).
    /// `port` is written to `desktop.json` here so a parallel setup cannot pick it.
    async fn reserve(
        &self,
        name: &str,
        dir: impl FnOnce(&str) -> Result<PathBuf, EngineError>,
        saved: impl FnOnce(&HashSet<u16>) -> Result<Saved, EngineError>,
    ) -> Result<Arc<LocalServer>, EngineError> {
        self.list_writable()?;
        let mut list = self.servers.lock().await;
        if list.len() >= MAX_SERVERS {
            return Err(err(
                "limit",
                format!("at most {MAX_SERVERS} local servers; remove one first"),
            ));
        }
        let lower = name.to_lowercase();
        if list.iter().any(|s| s.entry.name.to_lowercase() == lower) {
            return Err(err("name_taken", "another server already has that name"));
        }
        let id = new_id(|id| list.iter().any(|s| s.entry.id == id));
        let folder = dir(&id)?;
        if overlaps(
            &owned_paths(&folder),
            list.iter().map(|s| s.entry.folder.as_path()),
        ) {
            return Err(err(
                "already_listed",
                "that folder, or a data folder in its config, is already used by a listed server",
            ));
        }
        let ports: HashSet<u16> = list
            .iter()
            .filter_map(|s| s.saved())
            .map(|s| s.port)
            .collect();
        write_saved(&folder, &saved(&ports)?)?;
        let server = Arc::new(LocalServer::new(Entry {
            id,
            name: name.to_owned(),
            folder,
        }));
        list.push(Arc::clone(&server));
        if let Err(e) = write_list(&self.app_data, &list) {
            list.pop();
            return Err(e);
        }
        Ok(server)
    }

    /// Refuse to save over a list file that could not be read or moved aside.
    fn list_writable(&self) -> Result<(), EngineError> {
        self.list_blocked.as_ref().map_or(Ok(()), |p| {
            Err(err(
                "list_unreadable",
                format!(
                    "The server list file could not be read or moved aside: {}",
                    p.display()
                ),
            ))
        })
    }

    async fn drop_entry(&self, id: &str) -> Result<(), EngineError> {
        self.list_writable()?;
        let mut list = self.servers.lock().await;
        let before = list.clone();
        list.retain(|s| s.entry.id != id);
        write_list(&self.app_data, &list).inspect_err(|_| *list = before)
    }

    /// Create a server: write its config and first admin. The password is one line on the
    /// server's stdin, never argv or env. `folder` defaults to `<app data>/servers/<id>`.
    pub async fn setup(
        &self,
        name: &str,
        folder: Option<&str>,
        username: &str,
        email: &str,
        password: &Secret,
        storage: Option<&StorageOpts>,
    ) -> Result<LocalStatus, EngineError> {
        let name = clean_name(name)?;
        for (what, v) in [("username", username), ("email", email)] {
            if v.is_empty() || v.starts_with('-') || v.chars().any(char::is_control) {
                return Err(EngineError::InvalidArgument(format!("bad {what}")));
            }
        }
        let (storage_argv, storage_lines) =
            storage.map_or_else(|| Ok((vec![], vec![])), StorageOpts::to_args)?;
        let bin = self.server_bin()?;
        let server = self
            .reserve(
                &name,
                |id| {
                    let dir = match folder {
                        Some(f) => {
                            let d = PathBuf::from(f);
                            check_server_folder(&d, &self.app_data)?;
                            d
                        }
                        None => self.app_data.join("servers").join(id),
                    };
                    std::fs::create_dir_all(&dir).map_err(|e| io(&e))?;
                    let dir = canon(&dir);
                    if dir.join("takewhale-server.toml").exists() {
                        return Err(err(
                            "already_set_up",
                            "that folder already holds a server; add it instead",
                        ));
                    }
                    Ok(dir)
                },
                |listed| {
                    Ok(Saved {
                        port: free_port(listed)?,
                        lan: false,
                    })
                },
            )
            .await?;
        let _starting = server.starting.lock().await;
        if server.removed.load(Ordering::SeqCst) {
            return Err(err("not_found", "no such server"));
        }
        match server
            .init(
                &bin,
                username,
                email,
                password,
                &storage_argv,
                &storage_lines,
            )
            .await
        {
            Ok(()) => Ok(server.status().await),
            Err(e) => {
                let _ = self.drop_entry(&server.entry.id).await;
                let _ = std::fs::remove_file(server.config_path());
                let _ = std::fs::remove_file(server.saved_path());
                Err(e)
            }
        }
    }

    /// List a server folder made elsewhere (for example by `takewhale-server init`).
    pub async fn adopt(&self, folder: &str, name: &str) -> Result<LocalStatus, EngineError> {
        let name = clean_name(name)?;
        let dir = PathBuf::from(folder);
        if !dir.join("takewhale-server.toml").is_file() {
            return Err(err(
                "not_server_folder",
                "that folder has no takewhale-server.toml",
            ));
        }
        check_server_folder(&dir, &self.app_data)?;
        let dir = canon(&dir);
        let cfg = read_cfg(&dir)?;
        let server = self
            .reserve(
                &name,
                |_| Ok(dir.clone()),
                |_| {
                    Ok(Saved {
                        port: cfg.port,
                        lan: cfg.lan,
                    })
                },
            )
            .await?;
        Ok(server.status().await)
    }

    /// Start a server and wait for it to answer `/healthz`.
    pub async fn start(&self, id: &str) -> Result<LocalStatus, EngineError> {
        let bin = self.server_bin();
        self.get(id).await?.start(bin).await
    }

    /// Stop the server this app started. Never touches one it did not start.
    pub async fn stop(&self, id: &str) -> Result<LocalStatus, EngineError> {
        self.get(id).await?.stop().await
    }

    /// Listen on the network (`true`) or this computer only. Only while stopped.
    pub async fn set_lan(&self, id: &str, lan: bool) -> Result<LocalStatus, EngineError> {
        self.get(id).await?.set_lan(lan).await
    }

    /// Move a stopped server to another port: not one a listed server has, not one in use.
    pub async fn set_port(&self, id: &str, port: u16) -> Result<LocalStatus, EngineError> {
        if port == 0 {
            return Err(EngineError::InvalidArgument("bad port".into()));
        }
        let srv = self.get(id).await?;
        // Lock order everywhere: `starting`, then the list (as `remove` and `start`).
        let _starting = srv.starting.lock().await;
        if srv.removed.load(Ordering::SeqCst) {
            return Err(err("not_found", "no such server"));
        }
        // The list stays locked to the write: two calls cannot take the same port.
        let list = self.servers.lock().await;
        if matches!(srv.status().await.state, "running" | "elsewhere") {
            return Err(err("running", "stop the server before changing this"));
        }
        if list
            .iter()
            .any(|s| s.entry.id != id && s.saved().is_some_and(|v| v.port == port))
        {
            return Err(err("port_taken", "another server already uses that port"));
        }
        srv.set_port(port).await
    }

    /// The last `n` lines a server printed.
    pub async fn log_tail(&self, id: &str, n: usize) -> Result<String, EngineError> {
        Ok(self.get(id).await?.log_tail(n))
    }

    /// Whether this app has any server child to stop.
    pub async fn any_running(&self) -> bool {
        let all: Vec<_> = self.servers.lock().await.clone();
        for s in all {
            if s.running.lock().await.is_some() {
                return true;
            }
        }
        false
    }

    /// For app exit: stop every server this app started, in parallel.
    pub async fn stop_all_owned(&self) {
        let all: Vec<_> = self.servers.lock().await.clone();
        let mut set = tokio::task::JoinSet::new();
        for s in all {
            set.spawn(async move { s.stop_owned().await });
        }
        while set.join_next().await.is_some() {}
    }

    /// What the remove dialog shows. Never fails on an unreadable config.
    pub async fn info(&self, id: &str) -> Result<LocalInfo, EngineError> {
        let s = self.get(id).await?;
        let folder = &s.entry.folder;
        let cfg = read_cfg(folder).ok();
        let repo_count = cfg.as_ref().map_or(0, |c| {
            std::fs::read_dir(&c.repos).map_or(0, |d| {
                d.flatten()
                    .filter(|e| {
                        // ponytail: top level only; nested repo names count once
                        e.file_type().is_ok_and(|t| t.is_dir())
                            && !e.file_name().to_string_lossy().starts_with('.')
                    })
                    .count()
            })
        });
        Ok(LocalInfo {
            id: s.entry.id.clone(),
            name: s.entry.name.clone(),
            folder: folder.display().to_string(),
            storage: cfg.as_ref().map_or("unknown".into(), |c| c.storage.clone()),
            repo_count,
            size_bytes: dir_size(folder),
            outside: cfg.map(|c| outside_dirs(folder, &c)).unwrap_or_default(),
        })
    }

    /// Take a server out of the list, and with `delete_data` delete its folder too.
    ///
    /// Refuses while the server runs: the app's own child, something answering on the port,
    /// or a held instance lock in its repos or auth dir (a lock that cannot be tested counts
    /// as held). The locks and the `starting` mutex stay held to the end. Deleting needs
    /// `confirm_name` to equal the name, a folder passing [`check_delete_folder`], and removes
    /// only the names this app and the server make; anything else keeps the folder.
    pub async fn remove(
        &self,
        id: &str,
        delete_data: bool,
        confirm_name: &str,
    ) -> Result<Removed, EngineError> {
        let srv = self.get(id).await?;
        if delete_data && confirm_name != srv.entry.name {
            return Err(EngineError::InvalidArgument(
                "the typed name does not match".into(),
            ));
        }
        let _starting = srv.starting.lock().await;
        if matches!(srv.status().await.state, "running" | "elsewhere") {
            return Err(err("running", "stop the server first"));
        }
        let folder = srv.entry.folder.clone();
        let cfg = if delete_data {
            check_delete_folder(&folder, &self.app_data, home_dir().as_deref())?;
            Some(read_cfg(&folder)?)
        } else {
            read_cfg(&folder).ok()
        };
        let locks = match &cfg {
            Some(c) => Locks::take(&c.lock_dirs())?,
            None => Locks::default(),
        };
        if delete_data {
            let others: Vec<PathBuf> = self
                .servers
                .lock()
                .await
                .iter()
                .filter(|s| s.entry.id != id)
                .map(|s| s.entry.folder.clone())
                .collect();
            let mut mine = vec![folder.clone()];
            mine.extend(cfg.iter().flat_map(Cfg::data_dirs));
            if overlaps(&mine, others.iter().map(PathBuf::as_path)) {
                return Err(err(
                    "unsafe_folder",
                    "another listed server lives inside this one's folders",
                ));
            }
        }
        self.drop_entry(id).await?;
        srv.removed.store(true, Ordering::SeqCst);
        let Some(cfg) = cfg.filter(|_| delete_data) else {
            locks.release();
            return Ok(Removed {
                deleted: false,
                kept: vec![],
                outside: vec![],
            });
        };
        let mut outside = outside_dirs(&folder, &cfg);
        let mut inside: Vec<PathBuf> = cfg
            .data_dirs()
            .into_iter()
            .filter(|d| is_inside(&folder, d))
            .collect();
        for d in ["repos", "auth"].map(|n| folder.join(n)) {
            if !d.is_dir() || inside.contains(&d) {
                continue;
            }
            // A link is never emptied; only a real folder inside this one is.
            if std::fs::symlink_metadata(&d).is_ok_and(|m| m.file_type().is_symlink())
                || !is_inside(&folder, &canon(&d))
            {
                outside.push(d.display().to_string());
            } else {
                inside.push(d);
            }
        }
        for d in &inside {
            empty_dir(d)?;
        }
        for n in [
            "takewhale-server.toml",
            "desktop.json",
            "server.log",
            "server.log.1",
        ] {
            let _ = std::fs::remove_file(folder.join(n));
        }
        locks.release_and_unlink();
        for d in &inside {
            for n in [LOCK_FILE, OWNER_FILE] {
                let _ = std::fs::remove_file(d.join(n));
            }
            let _ = std::fs::remove_dir(d);
        }
        let deleted = std::fs::remove_dir(&folder).is_ok();
        let kept = if deleted { vec![] } else { names_in(&folder) };
        Ok(Removed {
            deleted,
            kept,
            outside,
        })
    }

    /// Servers answering on this computer (ports 3000-3099, 8080-8099) that are not listed.
    pub async fn discover(&self) -> Vec<Found> {
        let listed: HashSet<u16> = self
            .servers
            .lock()
            .await
            .iter()
            .filter_map(|s| s.saved())
            .map(|s| s.port)
            .collect();
        let mut set = tokio::task::JoinSet::new();
        for port in DISCOVER_PORTS.iter().cloned().flatten() {
            if !listed.contains(&port) {
                set.spawn(probe_takewhale(port));
            }
        }
        let deadline = tokio::time::Instant::now() + DISCOVER_BUDGET;
        let mut found = Vec::new();
        while let Ok(Some(r)) = tokio::time::timeout_at(deadline, set.join_next()).await {
            if let Ok(Some(f)) = r {
                found.push(f);
            }
        }
        found.sort_by_key(|f| f.port);
        found
    }
}

impl LocalServer {
    fn new(entry: Entry) -> Self {
        Self {
            entry,
            running: Mutex::new(None),
            starting: Mutex::new(()),
            removed: AtomicBool::new(false),
        }
    }

    fn config_path(&self) -> PathBuf {
        self.entry.folder.join("takewhale-server.toml")
    }
    fn saved_path(&self) -> PathBuf {
        self.entry.folder.join("desktop.json")
    }
    fn log_path(&self) -> PathBuf {
        self.entry.folder.join("server.log")
    }

    fn saved(&self) -> Option<Saved> {
        let text = std::fs::read_to_string(self.saved_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Current state. Reaps a server that exited on its own.
    async fn status(&self) -> LocalStatus {
        let mut guard = self.running.lock().await;
        if let Some(r) = guard.as_mut()
            && !matches!(r.child.try_wait(), Ok(None))
        {
            *guard = None;
        }
        let saved = self.saved();
        let port = saved.as_ref().map(|s| s.port);
        let pid = guard.as_ref().map(|r| r.pid);
        let state = if pid.is_some() {
            "running"
        } else if saved.is_none() || !self.config_path().is_file() {
            "not_set_up"
        } else if healthy(port.unwrap_or(0)).await {
            "elsewhere"
        } else {
            "stopped"
        };
        LocalStatus {
            id: self.entry.id.clone(),
            name: self.entry.name.clone(),
            state,
            url: port
                .filter(|_| state != "not_set_up")
                .map(|p| format!("http://127.0.0.1:{p}")),
            port,
            pid,
            data_dir: self.entry.folder.display().to_string(),
            log_path: self.log_path().display().to_string(),
            lan: saved.is_some_and(|s| s.lan),
        }
    }

    /// Run `takewhale-server init` in the folder (port is already in `desktop.json`).
    async fn init(
        &self,
        bin: &Path,
        username: &str,
        email: &str,
        password: &Secret,
        storage_argv: &[String],
        storage_lines: &[String],
    ) -> Result<(), EngineError> {
        let port = self.saved().map_or(0, |s| s.port);
        let mut cmd = Command::new(bin);
        cmd.arg("init")
            .args([
                "--non-interactive",
                "--enable-auth",
                "--admin-password-stdin",
            ])
            .arg("--config")
            .arg(self.config_path())
            .args(["--host", "127.0.0.1", "--port"])
            .arg(port.to_string())
            .arg("--data-dir")
            .arg(self.entry.folder.join("repos"))
            .args(["--admin-username", username, "--admin-email", email])
            .args(storage_argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        hide_window(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| EngineError::Spawn(e.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            // A closed pipe means init died early; its exit status says why.
            let _ = stdin.write_all(password.as_bytes()).await;
            let _ = stdin.write_all(b"\n").await;
            // Storage credentials follow the password line, as `name=value` lines.
            for line in storage_lines {
                let _ = stdin.write_all(line.as_bytes()).await;
                let _ = stdin.write_all(b"\n").await;
            }
        }
        let out = child
            .wait_with_output()
            .await
            .map_err(|e| EngineError::Spawn(e.to_string()))?;
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stderr);
            return Err(err("setup_failed", last_lines(&text, 5)));
        }
        Ok(())
    }

    async fn start(&self, bin: Result<PathBuf, EngineError>) -> Result<LocalStatus, EngineError> {
        let _starting = self.starting.lock().await;
        if self.removed.load(Ordering::SeqCst) {
            return Err(err("not_found", "no such server"));
        }
        let status = self.status().await;
        match status.state {
            "not_set_up" => return Err(err("needs_setup", "set up the local server first")),
            "running" => return Ok(status),
            "elsewhere" => {
                return Err(err(
                    "already_running",
                    format!(
                        "a server is already answering on port {}; this app did not start it",
                        status.port.unwrap_or(0)
                    ),
                ));
            }
            _ => {}
        }
        let saved = self
            .saved()
            .ok_or_else(|| err("needs_setup", "set up the local server first"))?;
        let host = if saved.lan { "0.0.0.0" } else { "127.0.0.1" };
        // A port held by something that is not a Takewhale server.
        if TcpListener::bind((host, saved.port)).await.is_err() {
            return Err(err(
                "port_in_use",
                format!("port {} is used by another program", saved.port),
            ));
        }
        let bin = bin?;
        let log = self.open_log()?;
        let log_err = log.try_clone().map_err(|e| io(&e))?;
        // The log is append-only across runs: only what this start writes counts.
        let log_from = log.metadata().map(|m| m.len()).unwrap_or(0);
        let mut cmd = Command::new(bin);
        cmd.arg("--config")
            .arg(self.config_path())
            // The server exits when this pipe closes: that is how stop (and an app crash) ends it.
            .arg("--exit-on-stdin-eof")
            .args(["--host", host, "--port"])
            .arg(saved.port.to_string())
            // A relative `repos_dir` in the config resolves against the server folder.
            .current_dir(&self.entry.folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err))
            .kill_on_drop(true);
        hide_window(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| EngineError::Spawn(e.to_string()))?;
        let pid = child.id().unwrap_or(0);

        let deadline = Instant::now() + HEALTH_BUDGET;
        loop {
            if let Ok(Some(code)) = child.try_wait() {
                let tail = last_lines(&self.log_since(log_from), 5);
                return Err(EngineError::Cli {
                    code: "start_failed".into(),
                    message: start_failure_message(&tail)
                        .unwrap_or_else(|| format!("the server exited ({code}): {tail}")),
                    details: Some(tail.clone()),
                });
            }
            if healthy(saved.port).await {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill().await;
                let tail = last_lines(&self.log_since(log_from), 5);
                if let Some(reason) = start_failure_message(&tail) {
                    return Err(EngineError::Cli {
                        code: "start_failed".into(),
                        message: reason,
                        details: Some(tail),
                    });
                }
                return Err(err(
                    "health_timeout",
                    format!(
                        "the server did not answer within {} seconds: {tail}",
                        HEALTH_BUDGET.as_secs()
                    ),
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        *self.running.lock().await = Some(Running { child, pid });
        Ok(self.status().await)
    }

    async fn stop(&self) -> Result<LocalStatus, EngineError> {
        let taken = self.running.lock().await.take();
        let Some(mut r) = taken else {
            return Err(err(
                "not_owned",
                "this app did not start a local server, so it will not stop one",
            ));
        };
        terminate(&mut r).await;
        Ok(self.status().await)
    }

    async fn stop_owned(&self) {
        if let Some(mut r) = self.running.lock().await.take() {
            terminate(&mut r).await;
        }
    }

    async fn set_lan(&self, lan: bool) -> Result<LocalStatus, EngineError> {
        if self.running.lock().await.is_some() {
            return Err(err("running", "stop the server before changing this"));
        }
        let mut saved = self
            .saved()
            .ok_or_else(|| err("needs_setup", "set up the local server first"))?;
        saved.lan = lan;
        write_saved(&self.entry.folder, &saved)?;
        Ok(self.status().await)
    }

    async fn set_port(&self, port: u16) -> Result<LocalStatus, EngineError> {
        let mut saved = self
            .saved()
            .ok_or_else(|| err("needs_setup", "set up the local server first"))?;
        let host = if saved.lan { "0.0.0.0" } else { "127.0.0.1" };
        // Same check `start` makes: something that is not this server holds the port.
        if TcpListener::bind((host, port)).await.is_err() {
            return Err(err(
                "port_in_use",
                format!("port {port} is used by another program"),
            ));
        }
        saved.port = port;
        write_saved(&self.entry.folder, &saved)?;
        Ok(self.status().await)
    }

    fn log_tail(&self, n: usize) -> String {
        last_lines(&self.log_since(0), n)
    }

    /// What the server printed after byte `from` of its log.
    fn log_since(&self, from: u64) -> String {
        read_log_from(&self.log_path(), from)
    }

    fn open_log(&self) -> Result<File, EngineError> {
        let path = self.log_path();
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| io(&e))
    }
}

// -- the list file ------------------------------------------------------------

/// The list from `servers.json`. First start after the one-server layout: that server
/// (`server-location.json`'s folder, else `<app data>/server`) becomes the one entry.
fn load_list(app_data: &Path) -> (Vec<Entry>, Option<PathBuf>) {
    let file = app_data.join("servers.json");
    if let Ok(text) = std::fs::read_to_string(&file) {
        return match serde_json::from_str(&text) {
            Ok(list) => (list, None),
            Err(e) => {
                // Never overwrite what cannot be read: keep it for the person to look at.
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let bad = app_data.join(format!("servers.json.bad-{ts}"));
                log::warn!(
                    "servers.json is unreadable ({e}); moving it to {}",
                    bad.display()
                );
                let blocked = std::fs::rename(&file, bad).err().map(|_| file);
                (vec![], blocked)
            }
        };
    }
    let loc = app_data.join("server-location.json");
    let folder = std::fs::read_to_string(&loc)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["path"].as_str().map(PathBuf::from))
        .unwrap_or_else(|| app_data.join("server"));
    let _ = std::fs::remove_file(loc);
    if !folder.join("takewhale-server.toml").is_file() {
        return (vec![], None);
    }
    let entries = vec![Entry {
        id: new_id(|_| false),
        name: "Local server".into(),
        folder: canon(&folder),
    }];
    let _ = write_list_entries(app_data, &entries);
    (entries, None)
}

fn write_list(app_data: &Path, list: &[Arc<LocalServer>]) -> Result<(), EngineError> {
    let entries: Vec<&Entry> = list.iter().map(|s| &s.entry).collect();
    write_list_entries(app_data, &entries)
}

/// Write temp, then rename over the list.
fn write_list_entries<E: Serialize>(app_data: &Path, entries: &E) -> Result<(), EngineError> {
    std::fs::create_dir_all(app_data).map_err(|e| io(&e))?;
    let tmp = app_data.join("servers.json.tmp");
    let json = serde_json::to_vec_pretty(entries).map_err(|e| err("io", e.to_string()))?;
    std::fs::write(&tmp, json).map_err(|e| io(&e))?;
    std::fs::rename(&tmp, app_data.join("servers.json")).map_err(|e| io(&e))
}

fn write_saved(folder: &Path, saved: &Saved) -> Result<(), EngineError> {
    let json = serde_json::to_vec(saved).map_err(|e| err("io", e.to_string()))?;
    let tmp = folder.join("desktop.json.tmp");
    std::fs::write(&tmp, json).map_err(|e| io(&e))?;
    std::fs::rename(&tmp, folder.join("desktop.json")).map_err(|e| io(&e))
}

/// Short random hex id for which `taken` is false.
fn new_id(taken: impl Fn(&str) -> bool) -> String {
    use std::hash::{BuildHasher, RandomState};
    loop {
        let n = RandomState::new().hash_one(std::time::SystemTime::now());
        let id = format!("{:08x}", n & 0xffff_ffff);
        if !taken(&id) {
            return id;
        }
    }
}

/// 1-40 plain characters.
fn clean_name(name: &str) -> Result<String, EngineError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_MAX || name.chars().any(char::is_control) {
        return Err(EngineError::InvalidArgument(format!(
            "the name must be 1 to {NAME_MAX} characters"
        )));
    }
    Ok(name.to_owned())
}

// -- the server's config ------------------------------------------------------

/// What this app reads from `takewhale-server.toml`.
struct Cfg {
    port: u16,
    lan: bool,
    /// Resolved against the server folder, canonical when it exists.
    repos: PathBuf,
    auth: PathBuf,
    auth_on: bool,
    storage: String,
}

impl Cfg {
    /// The one place `repos_dir` and the auth dir are resolved.
    fn data_dirs(&self) -> Vec<PathBuf> {
        let mut v = vec![self.repos.clone()];
        if self.auth != self.repos {
            v.push(self.auth.clone());
        }
        v
    }

    /// The dirs a server locks: the auth dir only when auth is on, as `main.rs` does.
    fn lock_dirs(&self) -> Vec<PathBuf> {
        let mut v = vec![self.repos.clone()];
        if self.auth_on && self.auth != self.repos {
            v.push(self.auth.clone());
        }
        v
    }
}

fn read_cfg(folder: &Path) -> Result<Cfg, EngineError> {
    let bad = |m: &str| err("not_server_folder", m);
    let text = std::fs::read_to_string(folder.join("takewhale-server.toml"))
        .map_err(|_| bad("that folder has no takewhale-server.toml"))?;
    let t: toml::Table = text
        .parse()
        .map_err(|_| bad("the server config in that folder cannot be read"))?;
    let port = t
        .get("port")
        .and_then(toml::Value::as_integer)
        .map_or(Ok(3000), u16::try_from)
        .map_err(|_| bad("the server config has a bad port"))?;
    let host = t
        .get("host")
        .and_then(toml::Value::as_str)
        .unwrap_or("127.0.0.1");
    let path = |k: &str| t.get(k).and_then(toml::Value::as_str).map(PathBuf::from);
    let repos = canon(&folder.join(path("repos_dir").unwrap_or_else(|| "./repos".into())));
    let auth = path("auth_store_dir").map_or_else(
        || {
            repos
                .parent()
                .map_or_else(|| folder.join("auth"), |p| p.join("auth"))
        },
        |p| folder.join(p),
    );
    Ok(Cfg {
        port,
        lan: !matches!(host, "127.0.0.1" | "localhost" | "::1"),
        repos,
        auth: canon(&auth),
        auth_on: t
            .get("enable_auth")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false),
        storage: t
            .get("default_storage")
            .and_then(|s| s.get("backend"))
            .and_then(toml::Value::as_str)
            .unwrap_or("filesystem")
            .to_owned(),
    })
}

/// Canonical when the path exists, else cleaned of `.` and `..` without touching the disk.
fn canon(p: &Path) -> PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|_| {
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                c => out.push(c),
            }
        }
        out
    })
}

/// One folder is, or holds, the other.
fn nested(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// A server's folder plus the data dirs its config names (when readable).
fn owned_paths(folder: &Path) -> Vec<PathBuf> {
    let mut v = vec![folder.to_path_buf()];
    if let Ok(c) = read_cfg(folder) {
        v.extend(c.data_dirs());
    }
    v
}

/// Any of `mine` is, holds or sits in a folder or data dir of `others`.
fn overlaps<'a>(mine: &[PathBuf], others: impl IntoIterator<Item = &'a Path>) -> bool {
    others
        .into_iter()
        .flat_map(owned_paths)
        .any(|o| mine.iter().any(|m| nested(&o, m)))
}

/// `d` is under `folder`, and not the folder itself.
fn is_inside(folder: &Path, d: &Path) -> bool {
    d != folder && d.starts_with(folder)
}

fn outside_dirs(folder: &Path, cfg: &Cfg) -> Vec<String> {
    cfg.data_dirs()
        .into_iter()
        .filter(|d| d.exists() && !is_inside(folder, d))
        .map(|d| d.display().to_string())
        .collect()
}

// -- remove helpers -----------------------------------------------------------

/// Instance locks taken on a server's data dirs, so no start slips in during a remove.
#[derive(Default)]
struct Locks(Vec<(PathBuf, File)>);

impl Locks {
    /// Lock every existing dir; any held or untestable lock refuses `running`.
    fn take(dirs: &[PathBuf]) -> Result<Self, EngineError> {
        let mut held = Self::default();
        for d in dirs.iter().filter(|d| d.is_dir()) {
            let path = d.join(LOCK_FILE);
            let file = File::options()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .open(&path)
                .ok()
                .filter(|f| f.try_lock().is_ok());
            let Some(file) = file else {
                held.release();
                return Err(err(
                    "running",
                    "a server is using this folder; stop it first",
                ));
            };
            held.0.push((path, file));
        }
        Ok(held)
    }

    /// Release the locks; the lock files stay.
    fn release(self) {
        drop(self);
    }

    /// Release the locks, then delete their files (a delete is emptying the folder anyway).
    fn release_and_unlink(self) {
        for (path, file) in self.0 {
            drop(file);
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Why `folder` may not be deleted: not a plain folder, too broad, or not a server folder.
fn check_delete_folder(
    folder: &Path,
    app_data: &Path,
    home: Option<&Path>,
) -> Result<(), EngineError> {
    let unsafe_dir = |m: &str| err("unsafe_folder", m);
    let meta = std::fs::symlink_metadata(folder)
        .map_err(|_| err("not_server_folder", "the folder is gone"))?;
    if meta.file_type().is_symlink() || canon(folder) != *folder {
        return Err(unsafe_dir(
            "that folder is a link, so it will not be deleted",
        ));
    }
    let home = home.map(canon);
    if folder.parent().is_none()
        || canon(app_data).starts_with(folder)
        || home.is_some_and(|h| h.starts_with(folder))
    {
        return Err(unsafe_dir("that folder is too broad to delete"));
    }
    if folder.ancestors().any(|a| a.join(".takewhale").is_dir()) {
        return Err(unsafe_dir("that folder is inside a repository"));
    }
    if !folder.join("takewhale-server.toml").is_file() {
        return Err(err(
            "not_server_folder",
            "that folder has no takewhale-server.toml",
        ));
    }
    Ok(())
}

/// `%USERPROFILE%`, then `$HOME`. Only an absolute value counts, so a relative
/// HOME can never make the "too broad to delete" guard compare against the wrong folder.
fn home_dir() -> Option<PathBuf> {
    home_from(|k| std::env::var_os(k))
}

fn home_from(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    ["USERPROFILE", "HOME"]
        .into_iter()
        .filter_map(get)
        .map(PathBuf::from)
        .find(|p| p.is_absolute())
}

/// Delete everything in `dir` except the lock files this app holds.
fn empty_dir(dir: &Path) -> Result<(), EngineError> {
    for e in std::fs::read_dir(dir).map_err(|e| io(&e))?.flatten() {
        let name = e.file_name();
        if name == LOCK_FILE || name == OWNER_FILE {
            continue;
        }
        let p = e.path();
        let gone = if e.file_type().is_ok_and(|t| t.is_dir()) {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p).or_else(|_| std::fs::remove_dir(&p))
        };
        gone.map_err(|e| io(&e))?;
    }
    Ok(())
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Bytes under `p`, not following links.
fn dir_size(p: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(p)
            .map(|d| d.flatten().map(|e| dir_size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

/// The plain sentence the server prints when it refuses to start
/// (`takewhale_server::handlers::START_FAILED_PREFIX`), found in its log tail.
fn start_failure_message(log: &str) -> Option<String> {
    let at = log.rfind("The server could not start")?;
    log[at..].lines().next().map(|l| l.trim().to_string())
}

/// The log from byte `from`, at most its last `LOG_READ_MAX` bytes: the log
/// only rotates at server start, so a server left running can grow it without
/// bound, and every caller wants only its last lines.
fn read_log_from(path: &std::path::Path, from: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = from.min(len).max(len.saturating_sub(LOG_READ_MAX));
    let mut bytes = Vec::new();
    if f.seek(SeekFrom::Start(start)).is_ok() {
        let _ = f.take(len - start).read_to_end(&mut bytes);
    }
    // Cut short: drop the partial first line.
    if start > from
        && let Some(nl) = bytes.iter().position(|&b| b == b'\n')
    {
        bytes.drain(..=nl);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[allow(unused_variables)] // only Windows needs the flag
fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}

/// An unused loopback port that no listed server has.
fn free_port(listed: &HashSet<u16>) -> Result<u16, EngineError> {
    for _ in 0..50 {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| io(&e))?;
        let port = l.local_addr().map_err(|e| io(&e))?.port();
        if !listed.contains(&port) {
            return Ok(port);
        }
    }
    Err(err("io", "no free port"))
}

/// `GET /healthz` on loopback answers 200.
async fn healthy(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let probe = async {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await
            .ok()?;
        let mut buf = [0u8; 12];
        s.read_exact(&mut buf).await.ok()?;
        // "HTTP/1.x 200"
        Some(buf.starts_with(b"HTTP/1.") && &buf[9..12] == b"200")
    };
    tokio::time::timeout(Duration::from_millis(500), probe)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// `GET /healthz` on loopback answers 200 with `{"service":"takewhale-server"}`: at most 4 KiB read.
async fn probe_takewhale(port: u16) -> Option<Found> {
    let probe = async {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await
            .ok()?;
        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 1024];
        while buf.len() < 4096 {
            match s.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let at = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
        if !(buf.starts_with(b"HTTP/1.") && buf.get(9..12) == Some(b"200")) {
            return None;
        }
        let v: serde_json::Value = serde_json::from_slice(&buf[at + 4..]).ok()?;
        (v["service"] == "takewhale-server").then(|| Found {
            port,
            url: format!("http://127.0.0.1:{port}"),
            version: v["version"].as_str().map(str::to_owned),
        })
    };
    tokio::time::timeout(DISCOVER_BUDGET, probe)
        .await
        .ok()
        .flatten()
}

/// Close the server's stdin (it exits on EOF), then kill it if it has not exited within [`STOP_GRACE`].
async fn terminate(r: &mut Running) {
    drop(r.child.stdin.take());
    if tokio::time::timeout(STOP_GRACE, r.child.wait())
        .await
        .is_err()
    {
        let _ = r.child.kill().await;
        let _ = r.child.wait().await;
    }
}

/// Why `dir` cannot be the server folder; creates it when it is fine.
fn check_server_folder(dir: &Path, app_data: &Path) -> Result<(), EngineError> {
    let bad = |m: &str| EngineError::InvalidArgument(m.into());
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(bad("the server folder must be an absolute path"));
    }
    if app_data.starts_with(dir) {
        return Err(bad("that folder contains the app's own data"));
    }
    if dir.ancestors().any(|a| a.join(".takewhale").is_dir()) {
        return Err(bad("that folder is inside a repository"));
    }
    if dir.exists() && !dir.is_dir() {
        return Err(bad("that path is not a folder"));
    }
    let is_server = dir.join("takewhale-server.toml").is_file();
    let empty = std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none());
    if dir.exists() && !is_server && !empty {
        return Err(err(
            "not_empty",
            "that folder is not empty and is not a server folder",
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| err("not_writable", e.to_string()))?;
    let probe = dir.join(".write-test");
    std::fs::write(&probe, b"").map_err(|e| err("not_writable", e.to_string()))?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

/// Where the server keeps repository data. Secrets travel on stdin, never argv.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(missing_docs)] // field names are the documentation
pub struct StorageOpts {
    /// `filesystem` (default), `s3`, `gcs` or `azure`.
    pub kind: String,
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub endpoint: Option<String>,
    pub prefix: Option<String>,
    pub container: Option<String>,
    pub account: Option<String>,
    pub project: Option<String>,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
    pub account_key: Option<String>,
    pub connection_string: Option<String>,
    pub credentials_path: Option<String>,
}

impl StorageOpts {
    /// `(argv, stdin lines)` for `takewhale-server init|storage-test`. Empty for the filesystem default.
    fn to_args(&self) -> Result<(Vec<String>, Vec<String>), EngineError> {
        if !["filesystem", "s3", "gcs", "azure"].contains(&self.kind.as_str()) {
            return Err(EngineError::InvalidArgument("unknown storage kind".into()));
        }
        if self.kind == "filesystem" {
            return Ok((vec![], vec![]));
        }
        let clean = |what: &str, v: &Option<String>| -> Result<Option<String>, EngineError> {
            match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) if s.chars().any(char::is_control) => {
                    Err(EngineError::InvalidArgument(format!("bad {what}")))
                }
                s => Ok(s.map(str::to_owned)),
            }
        };
        let mut argv = vec![format!("--storage={}", self.kind)];
        for (flag, v) in [
            ("bucket", &self.bucket),
            ("region", &self.region),
            ("endpoint", &self.endpoint),
            ("prefix", &self.prefix),
            ("container", &self.container),
            ("account", &self.account),
            ("project", &self.project),
        ] {
            if let Some(v) = clean(flag, v)? {
                argv.push(format!("--storage-{flag}={v}"));
            }
        }
        let mut lines = vec![];
        for (name, v) in [
            ("access-key-id", &self.access_key_id),
            ("secret-access-key", &self.secret_access_key),
            ("account-key", &self.account_key),
            ("connection-string", &self.connection_string),
            ("credentials-path", &self.credentials_path),
        ] {
            if let Some(v) = clean(name, v)? {
                lines.push(format!("{name}={v}"));
            }
        }
        if !lines.is_empty() {
            argv.push("--storage-secret-stdin".into());
        }
        Ok((argv, lines))
    }
}

impl ServerManager {
    /// Check the storage credentials: the server writes, reads and deletes a probe object.
    /// Returns `{ok, error?}`.
    pub async fn storage_test(&self, opts: &StorageOpts) -> Result<serde_json::Value, EngineError> {
        let (argv, lines) = opts.to_args()?;
        if argv.is_empty() {
            return Err(EngineError::InvalidArgument(
                "pick S3, Google Cloud or Azure storage to test".into(),
            ));
        }
        let mut cmd = Command::new(self.server_bin()?);
        cmd.arg("storage-test")
            .args(argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        hide_window(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| EngineError::Spawn(e.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(lines.join("\n").as_bytes()).await;
        }
        let out = tokio::time::timeout(STORAGE_TEST_BUDGET, child.wait_with_output())
            .await
            .map_err(|_| err("storage_test_timeout", "the storage did not answer in time"))?
            .map_err(|e| EngineError::Spawn(e.to_string()))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        serde_json::from_str(stdout.lines().last().unwrap_or_default()).map_err(|_| {
            err(
                "storage_test_failed",
                last_lines(&String::from_utf8_lossy(&out.stderr), 5),
            )
        })
    }
}

/// How long `storage_test` may take (cloud retries are slow to give up).
const STORAGE_TEST_BUDGET: Duration = Duration::from_secs(120);

#[cfg(test)]
mod start_failure_tests {
    use super::{LOG_READ_MAX, last_lines, read_log_from, start_failure_message};

    #[test]
    #[allow(clippy::unwrap_used)]
    fn log_read_is_bounded_and_keeps_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let line = "x".repeat(99) + "\n";
        std::fs::write(&path, line.repeat(10_000) + "last line\n").unwrap();
        let all = read_log_from(&path, 0);
        assert!(all.len() as u64 <= LOG_READ_MAX);
        assert_eq!(last_lines(&all, 1), "last line");
        let len = std::fs::metadata(&path).unwrap().len();
        assert_eq!(read_log_from(&path, len - 10), "last line\n");
        assert_eq!(read_log_from(&path, len + 5), "");
        assert_eq!(read_log_from(&dir.path().join("none.log"), 0), "");
    }

    #[test]
    fn plain_sentence_is_taken_from_the_log_tail() {
        let log = "INFO x
ERROR Startup probe failed
Error: The server could not start (Amazon S3): The storage server refused the access key or secret key.
";
        assert_eq!(
            start_failure_message(log).as_deref(),
            Some(
                "The server could not start (Amazon S3): The storage server refused the access key or secret key."
            )
        );
        assert_eq!(start_failure_message("INFO nothing"), None);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod delete_check_tests {
    use super::{check_delete_folder, home_from};

    /// #157: a relative or empty home must never feed the "too broad" guard.
    #[test]
    fn home_lookup_skips_relative_and_empty_values() {
        use std::collections::HashMap;
        use std::ffi::OsString;
        let abs = std::env::temp_dir();
        let other = abs.join("other");
        let home = |pairs: &[(&str, &std::path::Path)], rel: &[(&str, &str)]| {
            let mut m: HashMap<String, OsString> = HashMap::new();
            for (k, v) in pairs {
                m.insert((*k).into(), (*v).into());
            }
            for (k, v) in rel {
                m.insert((*k).into(), (*v).into());
            }
            home_from(|k| m.get(k).cloned())
        };
        assert_eq!(
            home(&[("HOME", &abs)], &[("USERPROFILE", "rel")]),
            Some(abs.clone())
        );
        assert_eq!(
            home(&[("HOME", &abs)], &[("USERPROFILE", "")]),
            Some(abs.clone())
        );
        assert_eq!(home(&[], &[]), None);
        assert_eq!(
            home(&[("USERPROFILE", &abs), ("HOME", &other)], &[]),
            Some(abs)
        );
    }

    fn server_folder(p: &std::path::Path) {
        std::fs::create_dir_all(p).unwrap();
        std::fs::write(
            p.join("takewhale-server.toml"),
            "port = 1
",
        )
        .unwrap();
    }

    #[test]
    fn the_home_folder_and_its_parents_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("me");
        server_folder(&home);
        let app = tmp.path().join("app");
        for f in [home.clone(), tmp.path().to_path_buf()] {
            let e = check_delete_folder(&dunce::canonicalize(&f).unwrap(), &app, Some(&home));
            assert_eq!(e.unwrap_err().code(), "unsafe_folder", "{f:?}");
        }
        server_folder(&tmp.path().join("other"));
        let ok = dunce::canonicalize(tmp.path().join("other")).unwrap();
        assert!(check_delete_folder(&ok, &app, Some(&home)).is_ok());
    }

    #[test]
    fn a_drive_root_is_refused_on_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().ancestors().last().unwrap();
        let e = check_delete_folder(root, &tmp.path().join("app"), None);
        assert_eq!(e.unwrap_err().code(), "unsafe_folder");
    }

    #[test]
    fn a_folder_inside_a_repository_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("repo").join(".takewhale")).unwrap();
        let srv = tmp.path().join("repo").join("srv");
        server_folder(&srv);
        let srv = dunce::canonicalize(srv).unwrap();
        let e = check_delete_folder(&srv, &tmp.path().join("app"), None);
        assert_eq!(e.unwrap_err().code(), "unsafe_folder");
    }
}
