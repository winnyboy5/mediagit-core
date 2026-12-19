// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Lifecycle of the local servers against `examples/fake_server.rs` (built by `cargo test`).

#![allow(clippy::unwrap_used)]

use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use takewhale_desktop::engine::{EngineError, Secret};
use takewhale_desktop::server_manager::{LocalStatus, ServerManager, StorageOpts};

const PW: &str = "fake-admin horse battery 42";

fn fake_bin() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let name = format!("fake_server{}", std::env::consts::EXE_SUFFIX);
    exe.ancestors()
        .skip(1)
        .take(2)
        .map(|d| d.join("examples").join(&name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} not built: run `cargo test -p takewhale-desktop`"))
}

/// A manager whose app data is `<tmp>/app`.
fn manager(tmp: &Path) -> ServerManager {
    ServerManager::with_bin(tmp.join("app"), fake_bin())
}

fn pw() -> Secret {
    Secret::new(PW.into()).unwrap()
}

async fn add(m: &ServerManager, name: &str) -> LocalStatus {
    m.setup(name, None, "root", "root@example.com", &pw(), None)
        .await
        .unwrap()
}

fn code<T>(r: Result<T, EngineError>) -> String {
    r.err().map(|e| e.code().to_owned()).unwrap_or_default()
}

fn get_healthz(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    s.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    s.write_all(b"GET /healthz HTTP/1.0\r\n\r\n").unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out.starts_with("HTTP/1.1 200")
}

/// A free port inside the discovery ranges, 3000-3099 or 8080-8099; each call gets another.
fn free_range_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let ports: Vec<u16> = (8080..8100).rev().chain((3000..3100).rev()).collect();
    loop {
        let i = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let p = *ports.get(i).expect("a free port in the discovery range");
        if TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
}

/// A server folder like `takewhale-server init` leaves it, with its server on `port`.
fn cli_made_folder(dir: &Path, port: u16) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("takewhale-server.toml"),
        format!("port = {port}\nrepos_dir = './repos'\nenable_auth = true\n"),
    )
    .unwrap();
}

/// Take the lock a running server holds on `dir`, from outside the app.
fn hold_lock(dir: &Path) -> File {
    std::fs::create_dir_all(dir).unwrap();
    let f = File::options()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join(".takewhale-server.lock"))
        .unwrap();
    f.try_lock().unwrap();
    f
}

fn kill(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}

#[tokio::test]
async fn setup_sends_the_password_on_stdin_only() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    assert!(m.list().await.is_empty());
    let st = add(&m, "Studio").await;
    let cfg = Path::new(&st.data_dir).join("takewhale-server.toml");
    let cfg = cfg.to_str().unwrap();
    let argv = std::fs::read_to_string(format!("{cfg}.initargs")).unwrap();
    assert!(!argv.contains(PW), "password in argv");
    assert!(argv.contains("--admin-password-stdin") && argv.contains("--enable-auth"));
    assert!(argv.contains("127.0.0.1"));
    assert_eq!(std::fs::read_to_string(format!("{cfg}.stdin")).unwrap(), PW);
    assert_eq!(
        std::fs::read_to_string(format!("{cfg}.envleak")).unwrap(),
        "false",
        "password in the child's environment"
    );
    assert_eq!((st.state, st.name.as_str()), ("stopped", "Studio"));
    assert_eq!(m.list().await.len(), 1);
}

#[tokio::test]
async fn two_servers_run_side_by_side_on_their_own_ports() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let a = add(&m, "One").await;
    let b = add(&m, "Two").await;
    assert_ne!(a.id, b.id);
    assert_ne!(a.data_dir, b.data_dir);
    assert_ne!(a.port, b.port, "two servers were given one port");
    let (ua, ub) = (m.start(&a.id).await.unwrap(), m.start(&b.id).await.unwrap());
    assert_eq!((ua.state, ub.state), ("running", "running"));
    assert!(get_healthz(ua.port.unwrap()) && get_healthz(ub.port.unwrap()));
    assert!(m.any_running().await);
    m.stop(&a.id).await.unwrap();
    assert!(!get_healthz(ua.port.unwrap()) && get_healthz(ub.port.unwrap()));
    m.stop_all_owned().await;
}

#[tokio::test]
async fn the_fourth_server_is_refused_and_names_must_differ() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    for i in 0..2 {
        add(&m, &format!("S{i}")).await;
    }
    let dup = m.setup("s1", None, "root", "r@e.com", &pw(), None).await;
    assert_eq!(code(dup), "name_taken");
    add(&m, "S2").await;
    let fourth = m.setup("S3", None, "root", "r@e.com", &pw(), None).await;
    assert_eq!(code(fourth), "limit");
    assert_eq!(m.list().await.len(), 3);
}

/// A list written when the limit was 5: five servers, each folder with its saved port.
fn write_five_server_list(tmp: &Path) -> Vec<u16> {
    let app = tmp.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let ports: Vec<u16> = (0..5).map(|_| free_range_port()).collect();
    let mut entries = Vec::new();
    for (i, port) in ports.iter().enumerate() {
        let dir = tmp.join(format!("old{i}"));
        cli_made_folder(&dir, *port);
        std::fs::write(dir.join("desktop.json"), format!(r#"{{"port":{port}}}"#)).unwrap();
        entries.push(
            serde_json::json!({"id": format!("old{i}"), "name": format!("Old {i}"), "folder": dir}),
        );
    }
    std::fs::write(
        app.join("servers.json"),
        serde_json::to_vec(&entries).unwrap(),
    )
    .unwrap();
    ports
}

#[tokio::test]
async fn a_list_of_five_still_loads_and_starts_but_nothing_new_is_set_up() {
    let tmp = tempfile::tempdir().unwrap();
    write_five_server_list(tmp.path());
    let m = manager(tmp.path());
    let list = m.list().await;
    assert_eq!(list.len(), 5, "the longer list was cut");
    for s in &list {
        let up = m.start(&s.id).await.unwrap();
        assert_eq!(up.state, "running", "{}", s.name);
    }
    m.stop_all_owned().await;
    let more = m.setup("New", None, "root", "r@e.com", &pw(), None).await;
    assert_eq!(code(more), "limit");
    assert_eq!(m.list().await.len(), 5);
}

#[tokio::test]
async fn a_port_change_after_remove_is_not_found_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let a = add(&m, "One").await;
    let saved = Path::new(&a.data_dir).join("desktop.json");
    let before = std::fs::read_to_string(&saved).unwrap();
    m.remove(&a.id, false, "").await.unwrap();
    assert_eq!(
        code(m.set_port(&a.id, free_range_port()).await),
        "not_found"
    );
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), before);
    assert!(!Path::new(&a.data_dir).join("desktop.json.tmp").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_port_and_remove_racing_never_deadlock() {
    let tmp = tempfile::tempdir().unwrap();
    let m = std::sync::Arc::new(manager(tmp.path()));
    for i in 0..6 {
        let st = add(&m, &format!("R{i}")).await;
        let (m1, m2) = (std::sync::Arc::clone(&m), std::sync::Arc::clone(&m));
        let (id1, id2) = (st.id.clone(), st.id);
        let port = free_range_port();
        let both = async move {
            let a = tokio::spawn(async move { m1.set_port(&id1, port).await });
            let b = tokio::spawn(async move { m2.remove(&id2, false, "").await });
            let _ = (a.await, b.await);
        };
        tokio::time::timeout(Duration::from_secs(10), both)
            .await
            .unwrap_or_else(|_| panic!("deadlock on round {i}"));
    }
}

#[tokio::test]
async fn the_port_changes_only_while_stopped_and_to_a_free_unlisted_port() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let a = add(&m, "One").await;
    let b = add(&m, "Two").await;
    let want = free_range_port();

    assert_eq!(code(m.set_port("nope", want).await), "not_found");
    assert_eq!(
        code(m.set_port(&a.id, b.port.unwrap()).await),
        "port_taken",
        "another listed server's port"
    );
    let busy = TcpListener::bind(("127.0.0.1", free_range_port())).unwrap();
    let busy_port = busy.local_addr().unwrap().port();
    assert_eq!(code(m.set_port(&a.id, busy_port).await), "port_in_use");
    drop(busy);
    assert_eq!(code(m.set_port(&a.id, 0).await), "invalid_argument");

    let st = m.set_port(&a.id, want).await.unwrap();
    assert_eq!((st.port, st.state), (Some(want), "stopped"));
    let saved = std::fs::read_to_string(Path::new(&a.data_dir).join("desktop.json")).unwrap();
    assert!(saved.contains(&format!("\"port\":{want}")), "{saved}");
    assert_eq!(m.status(&a.id).await.unwrap().port, Some(want));

    let up = m.start(&a.id).await.unwrap();
    assert_eq!(up.port, Some(want), "the server listens on the new port");
    assert_eq!(code(m.set_port(&a.id, free_range_port()).await), "running");
    m.stop_all_owned().await;
}

#[tokio::test]
async fn names_are_one_to_forty_plain_characters() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    for name in ["", "   ", &"x".repeat(41), "a\nb"] {
        let r = m.setup(name, None, "root", "r@e.com", &pw(), None).await;
        assert_eq!(code(r), "invalid_argument", "{name:?}");
    }
    assert!(m.list().await.is_empty());
}

#[tokio::test]
async fn parallel_setups_stop_at_three() {
    let tmp = tempfile::tempdir().unwrap();
    let m = std::sync::Arc::new(manager(tmp.path()));
    let mut set = tokio::task::JoinSet::new();
    for i in 0..8 {
        let m = std::sync::Arc::clone(&m);
        set.spawn(async move {
            m.setup(&format!("P{i}"), None, "root", "r@e.com", &pw(), None)
                .await
        });
    }
    let (mut ok, mut limited) = (0, 0);
    while let Some(r) = set.join_next().await {
        match r.unwrap() {
            Ok(_) => ok += 1,
            Err(e) if e.code() == "limit" => limited += 1,
            Err(e) => panic!("{e}"),
        }
    }
    assert_eq!((ok, limited), (3, 5));
    let mut ports: Vec<_> = m.list().await.iter().map(|s| s.port).collect();
    assert_eq!(ports.len(), 3);
    ports.sort_unstable();
    ports.dedup();
    assert_eq!(ports.len(), 3, "two servers share a port");
}

#[tokio::test]
async fn adopting_a_cli_made_folder_lists_it_and_starts_it() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let dir = tmp.path().join("cli-server");
    let port = free_range_port();
    cli_made_folder(&dir, port);
    let st = m.adopt(dir.to_str().unwrap(), "From CLI").await.unwrap();
    assert_eq!((st.state, st.port), ("stopped", Some(port)));
    assert!(dir.join("desktop.json").is_file());
    let up = m.start(&st.id).await.unwrap();
    assert!(get_healthz(up.port.unwrap()));
    m.stop(&st.id).await.unwrap();
    // A folder with no server config is not adopted.
    let plain = tmp.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    assert_eq!(
        code(m.adopt(plain.to_str().unwrap(), "Plain").await),
        "not_server_folder"
    );
}

#[tokio::test]
async fn the_same_folder_is_not_adopted_twice() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let dir = tmp.path().join("cli-server");
    cli_made_folder(&dir, free_range_port());
    m.adopt(dir.to_str().unwrap(), "One").await.unwrap();
    let again = dir.join(".").join("");
    assert_eq!(
        code(m.adopt(again.to_str().unwrap(), "Two").await),
        "already_listed"
    );
    // A folder app-made servers already use is listed too.
    let made = add(&m, "Made").await;
    assert_eq!(
        code(m.adopt(&made.data_dir, "Three").await),
        "already_listed"
    );
    assert_eq!(m.list().await.len(), 2);
}

#[tokio::test]
async fn an_adopted_relative_repos_dir_resolves_in_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let dir = tmp.path().join("cli-server");
    cli_made_folder(&dir, free_range_port());
    let st = m.adopt(dir.to_str().unwrap(), "Rel").await.unwrap();
    m.start(&st.id).await.unwrap();
    let cwd = std::fs::read_to_string(dir.join("takewhale-server.toml.cwd")).unwrap();
    assert_eq!(
        dunce_eq(&cwd),
        dunce_eq(&st.data_dir),
        "the server did not start in its folder"
    );
    m.stop_all_owned().await;
}

fn dunce_eq(p: &str) -> String {
    std::fs::canonicalize(p)
        .unwrap()
        .display()
        .to_string()
        .trim_start_matches(r"\\?\")
        .to_lowercase()
}

#[tokio::test]
async fn start_serves_healthz_and_stop_ends_it() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    assert_eq!(code(m.start("nope").await), "not_found");
    let st = add(&m, "Solo").await;
    let dir = PathBuf::from(&st.data_dir);
    let up = m.start(&st.id).await.unwrap();
    assert_eq!(up.state, "running");
    let port = up.port.unwrap();
    assert_eq!(up.url.unwrap(), format!("http://127.0.0.1:{port}"));
    assert!(up.pid.is_some() && get_healthz(port));
    let serve = std::fs::read_to_string(dir.join("takewhale-server.toml.serveargs")).unwrap();
    assert!(serve.contains("127.0.0.1") && !serve.contains("0.0.0.0"));
    assert!(m.log_tail(&st.id, 5).await.unwrap().contains("listening"));
    let down = m.stop(&st.id).await.unwrap();
    assert_eq!(down.state, "stopped");
    // Stop closed stdin and the server left on its own: no kill was needed.
    assert!(
        dir.join("takewhale-server.toml.graceful").is_file(),
        "the server did not exit on stdin EOF"
    );
    let serve_args = std::fs::read_to_string(dir.join("takewhale-server.toml.serveargs")).unwrap();
    assert!(serve_args.contains("--exit-on-stdin-eof"));
    assert!(!get_healthz(port), "the server is still answering");
}

#[tokio::test]
async fn overlapping_starts_leave_exactly_one_child() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = add(&m, "Solo").await;
    let (a, b) = tokio::join!(m.start(&st.id), m.start(&st.id));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!((a.state, b.state), ("running", "running"));
    assert_eq!(a.pid, b.pid, "a second start spawned its own server");
    m.stop(&st.id).await.unwrap();
}

/// A server that prints its refusal but is slow to exit still gets the plain sentence.
#[tokio::test]
async fn a_slow_refusal_shows_the_plain_sentence() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = add(&m, "Solo").await;
    std::fs::write(
        Path::new(&st.data_dir).join("takewhale-server.toml"),
        "mode=slow-refusal\n",
    )
    .unwrap();
    let e = m.start(&st.id).await.unwrap_err();
    assert_eq!(e.code(), "start_failed");
    assert!(
        e.to_string().contains("The connection string is not valid"),
        "{e}"
    );
}

#[tokio::test]
async fn a_server_that_never_answers_times_out_and_is_killed() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = add(&m, "Solo").await;
    std::fs::write(
        Path::new(&st.data_dir).join("takewhale-server.toml"),
        "mode=slow\n",
    )
    .unwrap();
    let t = Instant::now();
    let e = m.start(&st.id).await.unwrap_err();
    assert_eq!(e.code(), "health_timeout");
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert_eq!(m.status(&st.id).await.unwrap().state, "stopped");
}

/// The log is appended to across runs: an earlier run's sentence is never this run's reason.
#[tokio::test]
async fn an_earlier_runs_refusal_is_not_reported_again() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = add(&m, "Solo").await;
    let dir = PathBuf::from(&st.data_dir);
    let old = "Error: The server could not start (Azure): The connection string is not valid.\n";
    std::fs::write(dir.join("server.log"), old).unwrap();
    std::fs::write(dir.join("takewhale-server.toml"), "mode=exit\n").unwrap();
    let e = m.start(&st.id).await.unwrap_err();
    assert_eq!(e.code(), "start_failed");
    assert!(!e.to_string().contains("connection string"), "{e}");
    assert!(e.to_string().contains("boom"), "{e}");
}

#[tokio::test]
async fn a_server_that_exits_reports_its_log() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = add(&m, "Solo").await;
    std::fs::write(
        Path::new(&st.data_dir).join("takewhale-server.toml"),
        "mode=exit\n",
    )
    .unwrap();
    let e = m.start(&st.id).await.unwrap_err();
    assert_eq!(e.code(), "start_failed");
    assert!(e.to_string().contains("boom"), "{e}");
}

#[tokio::test]
async fn a_busy_port_is_reported_not_taken() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = add(&m, "Solo").await;
    let _held = TcpListener::bind(("127.0.0.1", st.port.unwrap())).unwrap();
    assert_eq!(code(m.start(&st.id).await), "port_in_use");
}

#[tokio::test]
async fn a_server_this_app_did_not_start_is_never_started_twice_or_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let first = manager(tmp.path());
    let st = add(&first, "Solo").await;
    let port = first.start(&st.id).await.unwrap().port.unwrap();

    // A second manager over the same app data stands in for another app instance.
    let second = manager(tmp.path());
    assert_eq!(second.status(&st.id).await.unwrap().state, "elsewhere");
    assert_eq!(code(second.start(&st.id).await), "already_running");
    assert_eq!(code(second.stop(&st.id).await), "not_owned");
    second.stop_all_owned().await;
    assert!(get_healthz(port), "a non-owner stopped the server");

    first.stop_all_owned().await;
    assert!(!get_healthz(port));
    assert_eq!(code(first.stop(&st.id).await), "not_owned");
}

#[tokio::test]
async fn exit_stops_every_server_the_app_started() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let a = add(&m, "One").await;
    let b = add(&m, "Two").await;
    let pa = m.start(&a.id).await.unwrap().port.unwrap();
    let pb = m.start(&b.id).await.unwrap().port.unwrap();
    assert!(m.any_running().await);
    m.stop_all_owned().await;
    assert!(!m.any_running().await);
    assert!(!get_healthz(pa) && !get_healthz(pb));
}

#[tokio::test]
async fn network_access_is_opt_in_and_only_while_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = add(&m, "Solo").await;
    assert!(!st.lan);
    assert!(m.set_lan(&st.id, true).await.unwrap().lan);
    m.start(&st.id).await.unwrap();
    assert_eq!(code(m.set_lan(&st.id, false).await), "running");
    let serve =
        std::fs::read_to_string(Path::new(&st.data_dir).join("takewhale-server.toml.serveargs"))
            .unwrap();
    assert!(serve.contains("0.0.0.0"));
    m.stop(&st.id).await.unwrap();
}

#[tokio::test]
async fn setup_failure_leaves_no_entry_and_no_config_behind() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let e = m
        .setup("Bad", None, "-bad", "a@b.c", &pw(), None)
        .await
        .unwrap_err();
    assert!(matches!(e, EngineError::InvalidArgument(_)));
    assert!(m.list().await.is_empty());
    assert!(Secret::new(String::new()).is_err());
}

fn s3_opts() -> StorageOpts {
    StorageOpts {
        kind: "s3".into(),
        bucket: Some("media".into()),
        endpoint: Some("http://127.0.0.1:9000".into()),
        access_key_id: Some("AKIAFAKE".into()),
        secret_access_key: Some("s3cret/key=1".into()),
        ..Default::default()
    }
}

#[tokio::test]
async fn setup_passes_storage_flags_in_argv_and_secrets_on_stdin_only() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = m
        .setup(
            "Cloud",
            None,
            "root",
            "root@example.com",
            &pw(),
            Some(&s3_opts()),
        )
        .await
        .unwrap();
    let cfg = Path::new(&st.data_dir).join("takewhale-server.toml");
    let cfg = cfg.to_str().unwrap();
    let argv = std::fs::read_to_string(format!("{cfg}.initargs")).unwrap();
    for want in [
        "--storage=s3",
        "--storage-bucket=media",
        "--storage-endpoint=http://127.0.0.1:9000",
        "--storage-secret-stdin",
    ] {
        assert!(argv.contains(want), "{want} missing from {argv}");
    }
    assert!(
        !argv.contains("s3cret") && !argv.contains("AKIAFAKE"),
        "secret in argv"
    );
    assert_eq!(std::fs::read_to_string(format!("{cfg}.stdin")).unwrap(), PW);
    let secrets = std::fs::read_to_string(format!("{cfg}.secrets")).unwrap();
    assert!(
        secrets.contains("access-key-id=AKIAFAKE")
            && secrets.contains("secret-access-key=s3cret/key=1")
    );
}

#[tokio::test]
async fn bad_storage_options_are_refused_before_anything_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    for opts in [
        StorageOpts {
            kind: "ftp".into(),
            ..Default::default()
        },
        StorageOpts {
            bucket: Some("a\nb".into()),
            ..s3_opts()
        },
        StorageOpts {
            secret_access_key: Some("x\ny=z".into()),
            ..s3_opts()
        },
    ] {
        let e = m
            .setup("Bad", None, "root", "root@example.com", &pw(), Some(&opts))
            .await
            .unwrap_err();
        assert!(matches!(e, EngineError::InvalidArgument(_)), "{e:?}");
    }
    assert!(m.list().await.is_empty());
}

#[tokio::test]
async fn storage_test_reports_ok_and_denied() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    assert_eq!(m.storage_test(&s3_opts()).await.unwrap()["ok"], true);
    let denied = StorageOpts {
        access_key_id: Some("bad-key".into()),
        ..s3_opts()
    };
    let v = m.storage_test(&denied).await.unwrap();
    assert_eq!(
        (v["ok"].clone(), v["error"].clone()),
        (false.into(), "denied".into())
    );
    let fs = StorageOpts {
        kind: "filesystem".into(),
        ..Default::default()
    };
    assert!(matches!(
        m.storage_test(&fs).await,
        Err(EngineError::InvalidArgument(_))
    ));
}

// -- the list file ----------------------------------------------------------

#[tokio::test]
async fn the_list_survives_a_restart_and_the_old_single_server_seeds_it_once() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    // The old layout: a server in <app>/server, its folder remembered elsewhere.
    let old = tmp.path().join("old-srv");
    cli_made_folder(&old, 4999);
    std::fs::write(old.join("desktop.json"), r#"{"port":4999}"#).unwrap();
    std::fs::create_dir_all(&app).unwrap();
    let loc = app.join("server-location.json");
    std::fs::write(&loc, serde_json::json!({ "path": old }).to_string()).unwrap();

    let m = ServerManager::with_bin(app.clone(), fake_bin());
    let l = m.list().await;
    assert_eq!(l.len(), 1);
    assert_eq!(
        (l[0].name.as_str(), l[0].port),
        ("Local server", Some(4999))
    );
    assert!(!loc.exists(), "server-location.json was kept");

    let extra = m
        .adopt(&tmp.path().join("nope").display().to_string(), "X")
        .await;
    assert_eq!(code(extra), "not_server_folder");
    let again = ServerManager::with_bin(app, fake_bin());
    assert_eq!(again.list().await.len(), 1);
}

// -- remove -----------------------------------------------------------------

/// A set-up server with a repo's worth of data under `repos/` and `auth/`.
async fn with_data(m: &ServerManager, name: &str) -> LocalStatus {
    let st = add(m, name).await;
    let dir = PathBuf::from(&st.data_dir);
    // The fake server leaves notes beside its config; a real one does not.
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        if e.file_name()
            .to_string_lossy()
            .starts_with("takewhale-server.toml.")
        {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
    std::fs::create_dir_all(dir.join("repos").join("media")).unwrap();
    std::fs::write(dir.join("repos").join("media").join("obj"), b"data").unwrap();
    std::fs::create_dir_all(dir.join("auth")).unwrap();
    std::fs::write(dir.join("auth").join("users.json"), b"{}").unwrap();
    st
}

#[tokio::test]
async fn remove_refuses_a_running_server() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Busy").await;
    m.start(&st.id).await.unwrap();
    assert_eq!(code(m.remove(&st.id, false, "").await), "running");
    assert_eq!(code(m.remove(&st.id, true, "Busy").await), "running");
    assert_eq!(m.list().await.len(), 1);
    assert!(Path::new(&st.data_dir).join("repos").is_dir());
    m.stop(&st.id).await.unwrap();
}

#[tokio::test]
async fn remove_refuses_a_server_running_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Other").await;
    let other = manager(tmp.path());
    other.start(&st.id).await.unwrap();
    assert_eq!(m.status(&st.id).await.unwrap().state, "elsewhere");
    assert_eq!(code(m.remove(&st.id, true, "Other").await), "running");
    other.stop_all_owned().await;
}

#[tokio::test]
async fn remove_with_a_wrong_name_deletes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Keep").await;
    for typed in ["", "keep", "Keep "] {
        assert_eq!(
            code(m.remove(&st.id, true, typed).await),
            "invalid_argument",
            "{typed:?}"
        );
    }
    assert_eq!(m.list().await.len(), 1);
    let dir = PathBuf::from(&st.data_dir);
    assert!(dir.join("takewhale-server.toml").is_file() && dir.join("repos/media/obj").is_file());
}

#[tokio::test]
async fn remove_from_the_list_keeps_the_files_and_the_folder_can_come_back() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Gone").await;
    let out = m.remove(&st.id, false, "").await.unwrap();
    assert!(!out.deleted);
    assert!(m.list().await.is_empty());
    let dir = PathBuf::from(&st.data_dir);
    assert!(dir.join("repos/media/obj").is_file());
    let back = m.adopt(&st.data_dir, "Back").await.unwrap();
    assert_eq!(back.name, "Back");
}

#[tokio::test]
async fn remove_with_delete_removes_the_folder_and_the_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Gone").await;
    let other = add(&m, "Stays").await;
    let out = m.remove(&st.id, true, "Gone").await.unwrap();
    assert!(out.deleted && out.kept.is_empty(), "{out:?}");
    assert!(!Path::new(&st.data_dir).exists(), "folder left behind");
    let l = m.list().await;
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].id, other.id);
    assert!(
        Path::new(&other.data_dir)
            .join("takewhale-server.toml")
            .is_file()
    );
}

#[tokio::test]
async fn unknown_files_survive_a_delete_and_are_named() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Mixed").await;
    let dir = PathBuf::from(&st.data_dir);
    std::fs::write(dir.join("notes.txt"), b"mine").unwrap();
    let out = m.remove(&st.id, true, "Mixed").await.unwrap();
    assert!(!out.deleted);
    assert_eq!(out.kept, ["notes.txt"]);
    assert!(dir.join("notes.txt").is_file());
    assert!(!dir.join("repos").exists() && !dir.join("takewhale-server.toml").exists());
    assert!(m.list().await.is_empty());
}

#[tokio::test]
async fn remove_refuses_a_folder_without_a_server_config() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    std::fs::create_dir_all(&app).unwrap();
    let precious = tmp.path().join("precious");
    std::fs::create_dir(&precious).unwrap();
    std::fs::write(precious.join("photo.psd"), b"x").unwrap();
    // A list edited by hand.
    std::fs::write(
        app.join("servers.json"),
        serde_json::json!([{ "id": "abc12345", "name": "Hand", "folder": precious }]).to_string(),
    )
    .unwrap();
    let m = ServerManager::with_bin(app, fake_bin());
    assert_eq!(
        code(m.remove("abc12345", true, "Hand").await),
        "not_server_folder"
    );
    assert!(precious.join("photo.psd").is_file());
}

#[tokio::test]
async fn remove_refuses_the_app_data_folder_and_drive_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    cli_made_folder(&app, 4998);
    std::fs::write(
        app.join("servers.json"),
        serde_json::json!([{ "id": "abc12345", "name": "Hand", "folder": app }]).to_string(),
    )
    .unwrap();
    let m = ServerManager::with_bin(app.clone(), fake_bin());
    assert_eq!(
        code(m.remove("abc12345", true, "Hand").await),
        "unsafe_folder"
    );
    assert!(app.join("takewhale-server.toml").is_file());
}

#[cfg(windows)]
#[tokio::test]
async fn remove_refuses_a_junction_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    std::fs::create_dir_all(&app).unwrap();
    let real = tmp.path().join("real");
    cli_made_folder(&real, 4997);
    let link = tmp.path().join("link");
    let made = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&real)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(made.success(), "mklink /J failed");
    std::fs::write(
        app.join("servers.json"),
        serde_json::json!([{ "id": "abc12345", "name": "Link", "folder": link }]).to_string(),
    )
    .unwrap();
    let m = ServerManager::with_bin(app, fake_bin());
    assert_eq!(
        code(m.remove("abc12345", true, "Link").await),
        "unsafe_folder"
    );
    assert!(real.join("takewhale-server.toml").is_file());
    // Take the junction down without touching what it points at.
    std::fs::remove_dir(&link).unwrap();
}

#[tokio::test]
async fn a_server_outside_the_app_holding_the_lock_blocks_remove() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Locked").await;
    let held = hold_lock(&Path::new(&st.data_dir).join("repos"));
    assert_eq!(code(m.remove(&st.id, false, "").await), "running");
    assert_eq!(code(m.remove(&st.id, true, "Locked").await), "running");
    assert_eq!(m.list().await.len(), 1);
    drop(held);
    // The auth store's lock counts too.
    let held = hold_lock(&Path::new(&st.data_dir).join("auth"));
    assert_eq!(code(m.remove(&st.id, true, "Locked").await), "running");
    drop(held);
    assert!(m.remove(&st.id, true, "Locked").await.unwrap().deleted);
}

#[tokio::test]
async fn a_lock_that_cannot_be_tested_counts_as_held() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Odd").await;
    // A directory where the lock file should be: it cannot be opened or locked.
    std::fs::create_dir(
        Path::new(&st.data_dir)
            .join("repos")
            .join(".takewhale-server.lock"),
    )
    .unwrap();
    assert_eq!(code(m.remove(&st.id, true, "Odd").await), "running");
    assert!(Path::new(&st.data_dir).join("repos/media/obj").is_file());
}

#[tokio::test]
async fn info_counts_repos_and_names_data_outside_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Info").await;
    let i = m.info(&st.id).await.unwrap();
    assert_eq!((i.repo_count, i.storage.as_str()), (1, "filesystem"));
    assert!(i.size_bytes >= 4 && i.outside.is_empty(), "{i:?}");
    // A config whose data lives elsewhere says so.
    let away = tmp.path().join("away");
    std::fs::create_dir(&away).unwrap();
    std::fs::write(
        Path::new(&st.data_dir).join("takewhale-server.toml"),
        format!("port = 4996\nrepos_dir = '{}'\n", away.display()),
    )
    .unwrap();
    let i = m.info(&st.id).await.unwrap();
    assert_eq!(i.outside.len(), 1, "{i:?}");
    std::fs::write(away.join("theirs.bin"), b"x").unwrap();
    let out = m.remove(&st.id, true, "Info").await.unwrap();
    assert!(out.deleted && away.is_dir(), "outside data was deleted");
    assert!(
        away.join("theirs.bin").is_file(),
        "a file outside was deleted"
    );
}

// -- discovery --------------------------------------------------------------

fn spawn_outside(port: u16, dir: &Path) -> Child {
    let cfg = dir.join("outside.toml");
    std::fs::write(&cfg, "mode=ok\n").unwrap();
    let c = Command::new(fake_bin())
        .arg("--config")
        .arg(&cfg)
        .args(["--host", "127.0.0.1", "--port"])
        .arg(port.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while !get_healthz(port) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    c
}

#[tokio::test]
async fn discovery_finds_an_outside_server_and_skips_listed_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let outside = free_range_port();
    let child = spawn_outside(outside, tmp.path());
    let listed_port = free_range_port();
    let dir = tmp.path().join("cli-server");
    cli_made_folder(&dir, listed_port);
    let st = m.adopt(dir.to_str().unwrap(), "Listed").await.unwrap();
    m.start(&st.id).await.unwrap();

    let found = m.discover().await;
    let ports: Vec<u16> = found.iter().map(|f| f.port).collect();
    assert!(ports.contains(&outside), "{ports:?}");
    assert!(!ports.contains(&listed_port), "a listed server was offered");
    assert!(
        found
            .iter()
            .find(|f| f.port == outside)
            .is_some_and(|f| f.url == format!("http://127.0.0.1:{outside}"))
    );
    m.stop_all_owned().await;
    kill(child);
}

#[tokio::test]
async fn discovery_ignores_a_200_that_is_not_takewhale_and_finishes_fast() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let port = free_range_port();
    let plain = TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || {
        for s in plain.incoming().flatten() {
            let mut s = s;
            let mut buf = [0u8; 256];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        }
    });
    // A port that accepts and never answers must not hold discovery up.
    let mute_port = free_range_port();
    let mute = TcpListener::bind(("127.0.0.1", mute_port)).unwrap();
    let t = Instant::now();
    let found = m.discover().await;
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(
        found.iter().all(|f| f.port != port && f.port != mute_port),
        "{found:?}"
    );
    drop(mute);
}

// -- security review fixes ----------------------------------------------------

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let made = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(made.success(), "mklink /J failed");
}

/// Write a hand-edited list of `(id, name, folder)`.
fn write_list(app: &Path, entries: &[(&str, &str, &Path)]) {
    std::fs::create_dir_all(app).unwrap();
    let v: Vec<_> = entries
        .iter()
        .map(|(id, name, folder)| serde_json::json!({ "id": id, "name": name, "folder": folder }))
        .collect();
    std::fs::write(
        app.join("servers.json"),
        serde_json::Value::Array(v).to_string(),
    )
    .unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn delete_never_follows_a_junction_data_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Linked").await;
    let dir = PathBuf::from(&st.data_dir);
    let photos = tmp.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    std::fs::write(photos.join("keep.psd"), b"precious").unwrap();
    std::fs::remove_dir_all(dir.join("repos")).unwrap();
    junction(&dir.join("repos"), &photos);
    let out = m.remove(&st.id, true, "Linked").await.unwrap();
    assert!(photos.join("keep.psd").is_file(), "a junction was emptied");
    assert!(!out.outside.is_empty(), "{out:?}");
    let _ = std::fs::remove_dir(dir.join("repos"));
}

#[tokio::test]
async fn folders_that_contain_one_another_are_not_listed_together() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let outer = tmp.path().join("outer");
    let inner = outer.join("inner");
    cli_made_folder(&inner, free_range_port());
    cli_made_folder(&outer, free_range_port());
    m.adopt(inner.to_str().unwrap(), "Inner").await.unwrap();
    assert_eq!(
        code(m.adopt(outer.to_str().unwrap(), "Outer").await),
        "already_listed"
    );
    let m2 = manager(&tmp.path().join("two"));
    m2.adopt(outer.to_str().unwrap(), "Outer").await.unwrap();
    assert_eq!(
        code(m2.adopt(inner.to_str().unwrap(), "Inner").await),
        "already_listed"
    );
}

#[tokio::test]
async fn delete_refuses_when_another_listed_server_lives_inside() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let a = tmp.path().join("a");
    cli_made_folder(&a, 4990);
    let b = a.join("sub");
    cli_made_folder(&b, 4991);
    write_list(&app, &[("aaaa1111", "A", &a), ("bbbb2222", "B", &b)]);
    let m = ServerManager::with_bin(app.clone(), fake_bin());
    assert_eq!(code(m.remove("aaaa1111", true, "A").await), "unsafe_folder");
    assert!(b.join("takewhale-server.toml").is_file());

    // Inside a data dir that lives outside the folder.
    let shared = tmp.path().join("shared");
    let c = tmp.path().join("c");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::create_dir_all(&c).unwrap();
    std::fs::write(
        c.join("takewhale-server.toml"),
        format!("port = 4992\nrepos_dir = '{}'\n", shared.display()),
    )
    .unwrap();
    let d = shared.join("d");
    cli_made_folder(&d, 4993);
    write_list(&app, &[("cccc3333", "C", &c), ("dddd4444", "D", &d)]);
    let m = ServerManager::with_bin(app, fake_bin());
    assert_eq!(code(m.remove("cccc3333", true, "C").await), "unsafe_folder");
    assert!(d.join("takewhale-server.toml").is_file());
}

/// Another server whose `repos_dir` points into this one's data: deleting
/// this one's data would empty that server's repositories.
#[tokio::test]
async fn delete_refuses_when_another_server_keeps_its_data_in_this_one() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let a = tmp.path().join("a");
    cli_made_folder(&a, 4994);
    std::fs::create_dir_all(a.join("repos").join("photos")).unwrap();
    let b = tmp.path().join("b");
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(
        b.join("takewhale-server.toml"),
        format!("port = 4995\nrepos_dir = '{}'\n", a.join("repos").display()),
    )
    .unwrap();
    write_list(&app, &[("aaaa1111", "A", &a), ("bbbb2222", "B", &b)]);
    let m = ServerManager::with_bin(app, fake_bin());
    assert_eq!(code(m.remove("aaaa1111", true, "A").await), "unsafe_folder");
    assert!(a.join("repos").join("photos").is_dir());
}

#[tokio::test]
async fn a_folder_whose_data_is_another_servers_is_not_adopted() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let a = tmp.path().join("a");
    cli_made_folder(&a, free_range_port());
    m.adopt(a.to_str().unwrap(), "A").await.unwrap();
    let b = tmp.path().join("b");
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(
        b.join("takewhale-server.toml"),
        format!(
            "port = {}\nrepos_dir = '{}'\n",
            free_range_port(),
            a.join("repos").display()
        ),
    )
    .unwrap();
    assert_eq!(
        code(m.adopt(b.to_str().unwrap(), "B").await),
        "already_listed"
    );
}

#[tokio::test]
async fn a_start_racing_a_remove_never_leaves_an_unlisted_server() {
    for remove_first in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let m = manager(tmp.path());
        let st = add(&m, "Race").await;
        let (r, s) = if remove_first {
            tokio::join!(m.remove(&st.id, false, ""), m.start(&st.id))
        } else {
            let (s, r) = tokio::join!(m.start(&st.id), m.remove(&st.id, false, ""));
            (r, s)
        };
        if r.is_ok() {
            assert_eq!(code(s), "not_found", "start outlived the remove");
            assert!(!m.any_running().await, "an unlisted server is running");
        } else {
            assert_eq!(code(r), "running");
        }
        m.stop_all_owned().await;
    }
}

#[tokio::test]
async fn remove_from_the_list_leaves_lock_files_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let m = manager(tmp.path());
    let st = with_data(&m, "Quiet").await;
    let lock = Path::new(&st.data_dir)
        .join("repos")
        .join(".takewhale-server.lock");
    std::fs::write(&lock, b"").unwrap();
    m.remove(&st.id, false, "").await.unwrap();
    assert!(lock.is_file(), "the lock file was unlinked");
}

#[tokio::test]
async fn an_unreadable_list_is_set_aside_not_overwritten() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("servers.json"), "{ not json").unwrap();
    let m = ServerManager::with_bin(app.clone(), fake_bin());
    assert!(m.list().await.is_empty());
    let kept: Vec<_> = std::fs::read_dir(&app)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("servers.json.bad-"))
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(
        std::fs::read_to_string(app.join(&kept[0])).unwrap(),
        "{ not json"
    );
}

#[tokio::test]
async fn a_drive_root_is_never_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let root = tmp.path().ancestors().last().unwrap().to_path_buf();
    write_list(&app, &[("rrrr1111", "Root", &root)]);
    let m = ServerManager::with_bin(app, fake_bin());
    assert_eq!(
        code(m.remove("rrrr1111", true, "Root").await),
        "unsafe_folder"
    );
}

#[tokio::test]
async fn a_hand_edited_path_with_dot_dot_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    std::fs::create_dir_all(tmp.path().join("x")).unwrap();
    let srv = tmp.path().join("srv");
    cli_made_folder(&srv, 4994);
    let sneaky = tmp.path().join("x").join("..").join("srv");
    write_list(&app, &[("ssss1111", "Sneaky", &sneaky)]);
    let m = ServerManager::with_bin(app, fake_bin());
    assert_eq!(
        code(m.remove("ssss1111", true, "Sneaky").await),
        "unsafe_folder"
    );
    assert!(srv.join("takewhale-server.toml").is_file());
}
