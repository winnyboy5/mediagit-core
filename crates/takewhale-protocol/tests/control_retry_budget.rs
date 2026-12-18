// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #131 review: `send_control(Retry::Safe)` stops retrying a transport error on
//! `TAKEWHALE_RETRY_BUDGET_SECS`, not only on its attempt cap.
//!
//! Own test binary because it sets a process-global env var.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;

#[tokio::test(flavor = "multi_thread")]
async fn safe_control_get_stops_on_the_wall_clock_budget() {
    // SAFETY: the only test in this binary.
    unsafe { std::env::set_var("TAKEWHALE_RETRY_BUDGET_SECS", "3") };
    takewhale_protocol::ensure_crypto_provider();

    // Reads each request, then closes without answering: every attempt is a
    // transport error ("connection closed before message completed").
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let seen = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&seen);
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match sock.read(&mut tmp).await {
                    Ok(n) if n > 0 => buf.extend_from_slice(&tmp[..n]),
                    _ => break,
                }
            }
            count.fetch_add(1, Ordering::SeqCst);
            drop(sock);
        }
    });

    let started = Instant::now();
    let out = tokio::time::timeout(
        Duration::from_secs(30),
        takewhale_protocol::ProtocolClient::new(base).list_locks(),
    )
    .await
    .expect("GET /locks kept retrying past its 3s budget");
    let took = started.elapsed();
    server.abort();

    assert!(
        out.is_err(),
        "a peer that never answers must surface an error"
    );
    assert!(
        took < Duration::from_secs(10),
        "retrying must stop on TAKEWHALE_RETRY_BUDGET_SECS=3, ran {took:?}"
    );
    assert!(
        seen.load(Ordering::SeqCst) > 2,
        "it must have retried within the budget, saw {}",
        seen.load(Ordering::SeqCst)
    );
}
