// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! BUG-032: the server enforces `force_with_lease` as an atomic
//! compare-and-swap on `old_oid` (including "expect absent").

use std::sync::Arc;
use tempfile::TempDir;
use tokio::net::TcpListener;

use takewhale_protocol::{ProtocolClient, RefUpdate, RefUpdateRequest};
use takewhale_versioning::{Oid, Ref, RefDatabase};

async fn start(repos: std::path::PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = takewhale_server::create_router(Arc::new(takewhale_server::AppState::new(repos)));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    base
}

fn lease(old: Option<Oid>, new: Oid) -> RefUpdateRequest {
    RefUpdateRequest {
        updates: vec![RefUpdate {
            name: "refs/heads/main".to_string(),
            old_oid: old.map(|o| o.to_hex()),
            new_oid: new.to_hex(),
            delete: false,
        }],
        force: false,
        force_with_lease: true,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_leases_with_same_expected_value_exactly_one_wins() {
    let repos = TempDir::new().unwrap();
    let tw = repos.path().join("r").join(".takewhale");
    tokio::fs::create_dir_all(tw.join("refs/heads"))
        .await
        .unwrap();
    let base = start(repos.path().to_path_buf()).await;

    for round in 0..5u8 {
        let start_oid = Oid::hash(&[round, 0]);
        RefDatabase::new(&tw)
            .write(&Ref::new_direct("refs/heads/main".into(), start_oid))
            .await
            .unwrap();
        let mut tasks = Vec::new();
        for i in 1..=8u8 {
            let client = ProtocolClient::new(format!("{base}/r"));
            let req = lease(Some(start_oid), Oid::hash(&[round, i]));
            tasks.push(tokio::spawn(async move { client.update_refs(req).await }));
        }
        let mut wins = 0;
        for t in tasks {
            if t.await.unwrap().unwrap().success {
                wins += 1;
            }
        }
        assert_eq!(wins, 1, "round {round}: exactly one lease may win");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lease_expecting_absent_is_refused_when_branch_exists_and_vice_versa() {
    let repos = TempDir::new().unwrap();
    let tw = repos.path().join("r").join(".takewhale");
    tokio::fs::create_dir_all(tw.join("refs/heads"))
        .await
        .unwrap();
    let base = start(repos.path().to_path_buf()).await;
    let client = ProtocolClient::new(format!("{base}/r"));
    let (a, b) = (Oid::hash(b"a"), Oid::hash(b"b"));

    // Absent branch, lease expects a: refused (someone deleted it).
    assert!(!client.update_refs(lease(Some(a), b)).await.unwrap().success);
    // Absent branch, lease expects absent: created.
    assert!(client.update_refs(lease(None, a)).await.unwrap().success);
    // Branch exists, lease expects absent: refused.
    assert!(!client.update_refs(lease(None, b)).await.unwrap().success);
    let tip = RefDatabase::new(&tw).read("refs/heads/main").await.unwrap();
    assert_eq!(tip.oid, Some(a));
}

fn set(name: &str, old: Option<Oid>, new: Oid, delete: bool) -> RefUpdate {
    RefUpdate {
        name: name.to_string(),
        old_oid: old.map(|o| o.to_hex()),
        new_oid: new.to_hex(),
        delete,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_invalid_ref_leaves_the_others_unwritten() {
    let repos = TempDir::new().unwrap();
    let tw = repos.path().join("r").join(".takewhale");
    tokio::fs::create_dir_all(tw.join("refs/heads"))
        .await
        .unwrap();
    let refdb = RefDatabase::new(&tw);
    let base = start(repos.path().to_path_buf()).await;
    let client = ProtocolClient::new(format!("{base}/r"));
    let (a, b) = (Oid::hash(b"a"), Oid::hash(b"b"));
    refdb
        .write(&Ref::new_direct("refs/heads/main".into(), a))
        .await
        .unwrap();
    refdb
        .write(&Ref::new_symbolic("HEAD".into(), "refs/heads/main".into()))
        .await
        .unwrap();

    for (force, lease) in [(false, false), (true, false), (false, true)] {
        // Ref 1 valid, ref 2 invalid for a non-stale reason.
        let missing = set("refs/heads/ghost", None, b, true);
        let head = set("refs/heads/main", Some(a), b, true);
        for bad in [missing, head] {
            let req = RefUpdateRequest {
                updates: vec![set("refs/heads/fresh", None, a, false), bad.clone()],
                force,
                force_with_lease: lease,
            };
            let resp = client.update_refs(req).await.unwrap();
            assert!(!resp.success);
            assert!(
                resp.results.iter().all(|r| !r.success),
                "{:?}",
                resp.results
            );
            assert!(
                resp.results[0]
                    .error
                    .as_deref()
                    .unwrap()
                    .starts_with("not applied"),
                "{:?}",
                resp.results
            );
            assert!(resp.results[1].error.is_some());
            assert!(
                refdb.read("refs/heads/fresh").await.is_err(),
                "ref 1 must not be written (force={force} lease={lease} bad={})",
                bad.name
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn storage_error_in_write_phase_reports_applied_per_ref() {
    let repos = TempDir::new().unwrap();
    let tw = repos.path().join("r").join(".takewhale");
    // refs/heads/blocked is a directory, so writing that ref fails.
    tokio::fs::create_dir_all(tw.join("refs/heads/blocked"))
        .await
        .unwrap();
    let base = start(repos.path().to_path_buf()).await;
    let client = ProtocolClient::new(format!("{base}/r"));
    let a = Oid::hash(b"a");
    let req = RefUpdateRequest {
        updates: vec![
            set("refs/heads/one", None, a, false),
            set("refs/heads/blocked", None, a, false),
        ],
        force: true,
        force_with_lease: false,
    };
    let resp = client.update_refs(req).await.unwrap();
    assert!(!resp.success);
    assert!(resp.results[0].success && resp.results[0].ref_name == "refs/heads/one");
    assert!(!resp.results[1].success && resp.results[1].error.is_some());
}
