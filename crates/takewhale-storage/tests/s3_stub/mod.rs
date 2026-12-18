// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! A minimal S3 HTTP stub for the put_file tests. It keeps only request
//! lines and body byte counts, never bodies, so it adds no memory of its own.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// One request the stub saw: its request line and how many body bytes it
/// carried (decoded length when the SDK used aws-chunked framing).
#[derive(Debug, Clone)]
pub struct Seen {
    pub line: String,
    pub body: u64,
    /// The request carried an `If-None-Match` header.
    pub if_none_match: bool,
    /// For CompleteMultipartUpload: the part numbers in its body, in order.
    pub complete_parts: Vec<u32>,
}

/// Read and discard `n` bytes through a fixed buffer.
async fn discard<R: AsyncReadExt + Unpin>(r: &mut R, mut n: u64) -> std::io::Result<()> {
    let mut buf = [0u8; 16 * 1024];
    while n > 0 {
        let want = (n as usize).min(buf.len());
        let got = r.read(&mut buf[..want]).await?;
        if got == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        n -= got as u64;
    }
    Ok(())
}

/// A minimal S3 stub: HEAD bucket, PutObject, multipart create / part /
/// complete / abort. One request per connection (`Connection: close`).
/// With `fail_parts`, every UploadPart answers 500.
pub async fn stub_s3(fail_parts: bool) -> (String, Arc<Mutex<Vec<Seen>>>) {
    stub(if fail_parts {
        Flavor::S3FailParts
    } else {
        Flavor::S3
    })
    .await
}

/// Which store the stub answers as.
#[derive(Clone, Copy, PartialEq)]
pub enum Flavor {
    S3,
    S3FailParts,
    /// S3, but CompleteMultipartUpload answers 412 PreconditionFailed (the
    /// key already exists under a write-once complete).
    S3CompleteConflict,
    /// S3, but the reply to part 1 is held back so later parts finish first.
    S3SlowFirstPart,
    /// Azure Blob: every PUT (Put Blob, Put Block, Put Block List) answers
    /// 201, anything else answers an empty container listing.
    Azure,
}

/// Start the stub; returns its base URL and the requests it saw.
pub async fn stub(flavor: Flavor) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let fail_parts = flavor == Flavor::S3FailParts;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::<Seen>::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else {
                return;
            };
            let log = log.clone();
            tokio::spawn(async move {
                let mut r = BufReader::new(sock);
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let (mut len, mut decoded, mut chunked) = (0u64, None::<u64>, false);
                let mut if_none_match = false;
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).await.unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                    let h = h.to_ascii_lowercase();
                    if let Some(v) = h.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    } else if let Some(v) = h.strip_prefix("x-amz-decoded-content-length:") {
                        decoded = v.trim().parse().ok();
                    } else if h.starts_with("transfer-encoding:") && h.contains("chunked") {
                        chunked = true;
                    } else if h.starts_with("if-none-match:") {
                        if_none_match = true;
                    }
                }
                let mut body = 0u64;
                let mut complete_parts = Vec::new();
                let is_complete = line.starts_with("POST") && line.contains("uploadId");
                if is_complete && !chunked && len <= 1024 * 1024 {
                    // The Complete body is a small XML list; keep its part numbers.
                    let mut xml = vec![0u8; len as usize];
                    if r.read_exact(&mut xml).await.is_err() {
                        return;
                    }
                    body = len;
                    let xml = String::from_utf8_lossy(&xml);
                    for piece in xml.split("<PartNumber>").skip(1) {
                        if let Some(n) = piece.split('<').next().and_then(|n| n.parse().ok()) {
                            complete_parts.push(n);
                        }
                    }
                } else if chunked {
                    loop {
                        let mut sz = String::new();
                        if r.read_line(&mut sz).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let n = u64::from_str_radix(sz.trim().split(';').next().unwrap_or("0"), 16)
                            .unwrap_or(0);
                        if n == 0 {
                            // trailers until a blank line
                            loop {
                                let mut t = String::new();
                                if r.read_line(&mut t).await.unwrap_or(0) == 0 || t == "\r\n" {
                                    break;
                                }
                            }
                            break;
                        }
                        if discard(&mut r, n + 2).await.is_err() {
                            return;
                        }
                        body += n;
                    }
                } else if discard(&mut r, len).await.is_err() {
                    return;
                } else {
                    body = len;
                }
                let body = decoded.unwrap_or(body);
                let line = line.trim().to_string();
                log.lock().unwrap().push(Seen {
                    line: line.clone(),
                    body,
                    if_none_match,
                    complete_parts,
                });
                if flavor == Flavor::S3SlowFirstPart && line.contains("partNumber=1&") {
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                }
                let (status, extra, xml) = if flavor == Flavor::Azure {
                    if line.starts_with("PUT") {
                        (
                            "201 Created",
                            "ETag: \"e\"\r\nx-ms-request-server-encrypted: true\r\n",
                            "",
                        )
                    } else {
                        (
                            "200 OK",
                            "",
                            "<?xml version=\"1.0\"?><EnumerationResults ContainerName=\"c\"><Prefix/><Marker/><MaxResults>1</MaxResults><Delimiter>/</Delimiter><Blobs/><NextMarker/></EnumerationResults>",
                        )
                    }
                } else if line.starts_with("POST") && line.contains("uploads") {
                    (
                        "200 OK",
                        "",
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><InitiateMultipartUploadResult><Bucket>b</Bucket><Key>k</Key><UploadId>up1</UploadId></InitiateMultipartUploadResult>",
                    )
                } else if flavor == Flavor::S3CompleteConflict
                    && line.starts_with("POST")
                    && line.contains("uploadId")
                {
                    (
                        "412 Precondition Failed",
                        "",
                        "<Error><Code>PreconditionFailed</Code></Error>",
                    )
                } else if line.starts_with("POST") && line.contains("uploadId") {
                    (
                        "200 OK",
                        "",
                        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><CompleteMultipartUploadResult><Bucket>b</Bucket><Key>k</Key><ETag>\"done\"</ETag></CompleteMultipartUploadResult>",
                    )
                } else if fail_parts && line.starts_with("PUT") && line.contains("partNumber") {
                    (
                        "500 Internal Server Error",
                        "",
                        "<Error><Code>InternalError</Code></Error>",
                    )
                } else if line.starts_with("DELETE") {
                    ("204 No Content", "", "")
                } else {
                    ("200 OK", "ETag: \"e\"\r\n", "")
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\n{extra}Content-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
                    xml.len()
                );
                let mut sock = r.into_inner();
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    (endpoint, seen)
}
