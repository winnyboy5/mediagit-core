// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
//! `takewhale remote ping <url>`: one GET `<origin>/healthz`, any HTTP answer
//! counts as reachable.

use assert_cmd::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[allow(deprecated)]
fn takewhale() -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("TAKEWHALE_NO_KEYRING", "1")
        .env("TAKEWHALE_NO_AUTO_GC", "1");
    c
}

/// `takewhale --machine remote ping <url>` off the async runtime.
async fn ping(url: &str) -> serde_json::Value {
    let url = url.to_string();
    tokio::task::spawn_blocking(move || {
        let out = takewhale()
            .args(["--machine", "remote", "ping", &url])
            .output()
            .unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "not an envelope ({e}): {}",
                String::from_utf8_lossy(&out.stdout)
            )
        })
    })
    .await
    .unwrap()
}

/// A TCP server that answers every request with `reply` (raw bytes).
async fn raw_server(reply: Vec<u8>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let reply = Arc::new(reply);
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let reply = reply.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(&reply).await;
                let _ = s.shutdown().await;
            });
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_ok_reports_status_and_version() {
    let dir = TempDir::new().unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let state = Arc::new(takewhale_server::AppState::new(dir.path().to_path_buf()));
    let app = takewhale_server::create_router(state);
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    // A path on the address is ignored: the probe asks the origin.
    let env = ping(&format!("{url}/some-repo")).await;
    assert_eq!(env["ok"], true, "{env}");
    assert_eq!(env["data"]["reachable"], true, "{env}");
    assert_eq!(env["data"]["status"], 200, "{env}");
    assert_eq!(
        env["data"]["version"],
        env!("CARGO_PKG_VERSION"),
        "version comes from the takewhale-server body: {env}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_refused_port_is_not_reachable() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    drop(l);
    let env = ping(&url).await;
    assert_eq!(env["ok"], true, "a report, not a failure: {env}");
    assert_eq!(env["data"]["reachable"], false, "{env}");
    assert_eq!(env["data"]["reason"], "refused", "{env}");
    assert!(env["data"]["status"].is_null(), "{env}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_server_that_never_answers_times_out_in_3s() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((s, _)) = l.accept().await {
            held.push(s); // accept, never answer
        }
    });
    let t = Instant::now();
    let env = ping(&url).await;
    let took = t.elapsed();
    assert_eq!(env["data"]["reachable"], false, "{env}");
    assert_eq!(env["data"]["reason"], "timeout", "{env}");
    assert!(
        took >= Duration::from_millis(2500) && took < Duration::from_secs(8),
        "3 s budget, took {took:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_401_is_reachable() {
    let url = raw_server(
        b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec(),
    )
    .await;
    let env = ping(&url).await;
    assert_eq!(env["data"]["reachable"], true, "{env}");
    assert_eq!(env["data"]["status"], 401, "{env}");
    assert!(env["data"]["version"].is_null(), "{env}");
    assert!(env["data"]["reason"].is_null(), "{env}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_reads_at_most_4kib_of_body() {
    // Valid JSON, but the service marker comes after 8 KiB of padding: a
    // reader that honours the 4 KiB cap cannot see it.
    let body = format!(
        r#"{{"pad":"{}","service":"takewhale-server","version":"9.9.9"}}"#,
        "x".repeat(8192)
    );
    let reply = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let url = raw_server(reply.into_bytes()).await;
    let env = ping(&url).await;
    assert_eq!(env["data"]["reachable"], true, "{env}");
    assert_eq!(env["data"]["status"], 200, "{env}");
    assert!(
        env["data"]["version"].is_null(),
        "body past 4 KiB must not be read: {env}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_folder_path_is_invalid_args() {
    for arg in [
        "C:\\work\\repo",
        "/srv/repo",
        "file:///srv/repo",
        "ssh://h/r",
    ] {
        let env = ping(arg).await;
        assert_eq!(env["ok"], false, "{arg}: {env}");
        assert_eq!(env["error"]["code"], "invalid_args", "{arg}: {env}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_never_prints_userinfo() {
    let url = raw_server(
        b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec(),
    )
    .await;
    let with_creds = url.replacen("http://", "http://alice:s3cret@", 1);
    let human = tokio::task::spawn_blocking(move || {
        takewhale()
            .args(["remote", "ping", &with_creds])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&human.stdout),
        String::from_utf8_lossy(&human.stderr)
    );
    assert!(human.status.success(), "{text}");
    assert!(
        !text.contains("s3cret") && !text.contains("alice"),
        "{text}"
    );
    assert!(text.contains("403"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_does_not_follow_a_redirect() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other_url = format!("http://{}", other.local_addr().unwrap());
    let h = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = other.accept().await {
            h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                .await;
        }
    });
    let url = raw_server(
        format!("HTTP/1.1 302 Found\r\nlocation: {other_url}/healthz\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .into_bytes(),
    )
    .await;
    let env = ping(&url).await;
    assert_eq!(env["data"]["reachable"], true, "{env}");
    assert_eq!(env["data"]["status"], 302, "{env}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the redirect target was contacted"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_stops_reading_an_endless_body() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let sent = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(AtomicBool::new(false));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let (s2, c2) = (sent.clone(), closed.clone());
    tokio::spawn(async move {
        let Ok((mut s, _)) = l.accept().await else {
            return;
        };
        let mut buf = [0u8; 2048];
        let _ = s.read(&mut buf).await;
        let head = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n";
        if s.write_all(head).await.is_err() {
            return;
        }
        let block = [b'x'; 1024];
        // Never ends on its own: stops only when the client hangs up.
        while s.write_all(&block).await.is_ok() {
            s2.fetch_add(1024, Ordering::SeqCst);
        }
        c2.store(true, Ordering::SeqCst);
    });
    let env = ping(&url).await;
    assert_eq!(env["data"]["reachable"], true, "{env}");
    assert_eq!(env["data"]["status"], 200, "{env}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(closed.load(Ordering::SeqCst), "the client never hung up");
    let n = sent.load(Ordering::SeqCst);
    assert!(n < 8 << 20, "server wrote {n} bytes before the hang-up");
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_to_loopback_bypasses_a_configured_proxy() {
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let h = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = proxy.accept().await {
            h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                .await;
        }
    });
    let url = raw_server(
        b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec(),
    )
    .await;
    let out = tokio::task::spawn_blocking(move || {
        takewhale()
            .env("HTTP_PROXY", &proxy_url)
            .env("http_proxy", &proxy_url)
            .env("ALL_PROXY", &proxy_url)
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .args(["--machine", "remote", "ping", &url])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let env: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(env["data"]["status"], 401, "{env}");
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the proxy answered for a local server"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_discards_body_bytes_past_the_cap() {
    // Complete JSON of ~4.6 KiB in one write: only valid if more than 4 KiB was kept.
    let body = format!(
        r#"{{"service":"takewhale-server","version":"9.9.9","pad":"{}"}}"#,
        "x".repeat(4500)
    );
    let reply = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let url = raw_server(reply.into_bytes()).await;
    let env = ping(&url).await;
    assert_eq!(env["data"]["reachable"], true, "{env}");
    assert!(env["data"]["version"].is_null(), "kept past 4 KiB: {env}");
}

#[test]
fn remote_list_machine_shows_a_separate_push_url_or_null() {
    let d = TempDir::new().unwrap();
    let run = |args: &[&str]| {
        let out = takewhale()
            .env("TAKEWHALE_AUTHOR_NAME", "T")
            .env("TAKEWHALE_AUTHOR_EMAIL", "t@e.com")
            .arg("--machine")
            .args(args)
            .current_dir(d.path())
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    run(&["init"]);
    run(&["remote", "add", "origin", "http://127.0.0.1:1/a"]);
    run(&["remote", "add", "other", "http://127.0.0.1:1/b"]);
    run(&[
        "remote",
        "set-url",
        "--push",
        "origin",
        "http://127.0.0.1:2/a",
    ]);
    let list = run(&["remote", "list"]);
    let r = list["data"]["remotes"].as_array().unwrap();
    let get = |n: &str| r.iter().find(|x| x["name"] == n).unwrap();
    assert_eq!(get("origin")["url"], "http://127.0.0.1:1/a", "{list}");
    assert_eq!(get("origin")["push_url"], "http://127.0.0.1:2/a", "{list}");
    assert!(get("other")["push_url"].is_null(), "{list}");
}
