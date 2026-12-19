// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #154 part 3 (and the open point from #131): `GET /objects/pack` was sent
//! once. A pack request id is used once, so a gateway error (502) on the GET
//! failed the whole clone or fetch. The client now starts the pair over:
//! a new `POST /objects/want`, then the GET again.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use takewhale_storage::mock::MockBackend;
use takewhale_versioning::{ObjectDatabase, ObjectType, StreamingPackWriter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn read_request(sock: &mut tokio::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match sock.read(&mut tmp).await {
            Ok(n) if n > 0 => buf.extend_from_slice(&tmp[..n]),
            _ => break,
        }
    }
    let head = String::from_utf8_lossy(&buf).to_string();
    let len = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let body_start = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map_or(buf.len(), |p| p + 4);
    let mut have = buf.len() - body_start;
    while have < len {
        match sock.read(&mut tmp).await {
            Ok(n) if n > 0 => have += n,
            _ => break,
        }
    }
    head
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_pack_get_starts_over_with_a_new_want() {
    takewhale_protocol::ensure_crypto_provider();
    let data = b"one blob in the pack".to_vec();
    let oid = ObjectDatabase::new(Arc::new(MockBackend::new()), 10)
        .write(ObjectType::Blob, &data)
        .await
        .unwrap();
    let mut pack = Vec::new();
    let tmp = tempfile::tempdir().unwrap();
    let mut w = StreamingPackWriter::new(&mut pack, 1, tmp.path())
        .await
        .unwrap();
    w.write_object(oid, ObjectType::Blob, &data).await.unwrap();
    w.finalize().await.unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (wants, gets) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (w2, g2) = (Arc::clone(&wants), Arc::clone(&gets));
    let server = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let head = read_request(&mut sock).await;
            let reply: Vec<u8> = if head.starts_with("POST /objects/want") {
                let n = w2.fetch_add(1, Ordering::SeqCst);
                let body = format!("{{\"request_id\":\"r{n}\"}}");
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            } else if head.starts_with("GET /objects/pack") {
                if g2.fetch_add(1, Ordering::SeqCst) == 0 {
                    b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .to_vec()
                } else {
                    let mut r = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        pack.len()
                    )
                    .into_bytes();
                    r.extend_from_slice(&pack);
                    r
                }
            } else {
                b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec()
            };
            let _ = sock.write_all(&reply).await;
            let _ = sock.shutdown().await;
        }
    });

    let odb = ObjectDatabase::new(Arc::new(MockBackend::new()), 10);
    let out = takewhale_protocol::ProtocolClient::new(base)
        .download_pack_streaming(&odb, vec![oid.to_hex()], vec![])
        .await;
    server.abort();
    out.expect("a 502 on the pack GET must be retried with a new want");
    assert_eq!(odb.read(&oid).await.unwrap(), data);
    assert_eq!(wants.load(Ordering::SeqCst), 2, "the want is sent again");
    assert_eq!(gets.load(Ordering::SeqCst), 2);
}
