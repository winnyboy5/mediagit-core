// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Integration tests for the H3 admin surface: GET/DELETE /auth/users,
//! POST/DELETE /auth/users/{id}/grants, GET/DELETE /auth/keys.
//!
//! Every route is gated on the flat `user:manage` permission (Admin role
//! only) — each gets a 403-for-Write-role and 401-unauthenticated check,
//! plus a happy-path exercise of the actual behavior.

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use std::sync::Arc;
use takewhale_security::auth::{ApiKeyAuth, JwtAuth};
use takewhale_server::{AppState, create_router};
use tempfile::TempDir;
use tower::util::ServiceExt;

/// Admin/write JWTs plus the live `AppState` so tests can inspect store
/// state directly (e.g. `state.grants.get(...)`) alongside HTTP calls.
/// AU-2: the accounts these tokens name must actually exist.
///
/// Permissions are now re-derived from the live user store on every request
/// rather than trusted from the token, so a token naming an unregistered user
/// is rejected as `401` — correctly, since that is indistinguishable from a
/// token for a deleted account. These helpers previously minted tokens out of
/// thin air, which no longer reflects how authentication works.
async fn test_state_with_tokens() -> (Arc<AppState>, String, String) {
    // The TempDir used to be dropped as this function returned, leaving
    // `repos_dir` pointing at a deleted directory. That went unnoticed while
    // nothing here touched the filesystem; AU-6's referential checks do, so
    // the fixture now keeps a real directory and a real repository in it.
    let repos_dir = TempDir::new().unwrap().keep();
    std::fs::create_dir_all(repos_dir.join("repoA")).unwrap();
    let api_key_auth = Arc::new(ApiKeyAuth::new());
    let jwt_secret = "test-secret-key-for-admin-tests";

    let state = Arc::new(AppState::new_with_auth(repos_dir, jwt_secret, api_key_auth));

    for (id, role) in [
        ("admin-user", takewhale_security::auth::user::Role::Admin),
        ("write-user", takewhale_security::auth::user::Role::Write),
        // Grants now require the subject to exist (AU-6).
        ("target-user", takewhale_security::auth::user::Role::Read),
    ] {
        let user = takewhale_security::auth::User::new(
            id.to_string(),
            id.to_string(),
            format!("{id}@example.com"),
            role,
        );
        state
            .auth_service()
            .unwrap()
            .credentials_store
            .register_user(user, "render farm quiet hum")
            .await
            .unwrap();
    }

    let jwt_auth = JwtAuth::new(jwt_secret);
    let admin_token = jwt_auth
        .generate_token(
            "admin-user",
            vec![
                "repo:read".to_string(),
                "repo:write".to_string(),
                "repo:admin".to_string(),
                "user:manage".to_string(),
            ],
        )
        .unwrap();
    let write_token = jwt_auth
        .generate_token(
            "write-user",
            vec!["repo:read".to_string(), "repo:write".to_string()],
        )
        .unwrap();

    (state, admin_token, write_token)
}

fn get(uri: &str, token: Option<&str>) -> Request<Body> {
    let mut b = Request::builder().uri(uri).method("GET");
    if let Some(t) = token {
        b = b.header("Authorization", format!("Bearer {}", t));
    }
    b.body(Body::empty()).unwrap()
}

fn delete_req(uri: &str, token: Option<&str>, body: Option<&str>) -> Request<Body> {
    let mut b = Request::builder().uri(uri).method("DELETE");
    if let Some(t) = token {
        b = b.header("Authorization", format!("Bearer {}", t));
    }
    let body = match body {
        Some(json) => {
            b = b.header("Content-Type", "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    b.body(body).unwrap()
}

fn post_json(uri: &str, token: Option<&str>, body: &str) -> Request<Body> {
    let mut b = Request::builder()
        .uri(uri)
        .method("POST")
        .header("Content-Type", "application/json");
    if let Some(t) = token {
        b = b.header("Authorization", format!("Bearer {}", t));
    }
    b.body(Body::from(body.to_string())).unwrap()
}

fn patch_json(uri: &str, token: Option<&str>, body: &str) -> Request<Body> {
    let mut b = Request::builder()
        .uri(uri)
        .method("PATCH")
        .header("Content-Type", "application/json");
    if let Some(t) = token {
        b = b.header("Authorization", format!("Bearer {}", t));
    }
    b.body(Body::from(body.to_string())).unwrap()
}

/// Register a real user (with a role) in the live credentials store, distinct
/// from the loose JWT tokens `test_state_with_tokens` mints — needed for any
/// test whose handler looks the target user up by ID (role changes,
/// password changes, key-owner permission lookups, last-admin counting).
async fn register_role_user(
    state: &Arc<AppState>,
    id: &str,
    username: &str,
    role: takewhale_security::auth::user::Role,
) {
    let user = takewhale_security::auth::User::new(
        id.to_string(),
        username.to_string(),
        format!("{username}@example.com"),
        role,
    );
    state
        .auth_service()
        .unwrap()
        .credentials_store
        .register_user(user, "render farm quiet hum")
        .await
        .unwrap();
}

// ---- 401 unauthenticated ----

#[tokio::test]
async fn list_users_401_unauthenticated() {
    let (state, _admin, _write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app.oneshot(get("/auth/users", None)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn delete_user_401_unauthenticated() {
    let (state, _admin, _write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app
        .oneshot(delete_req("/auth/users/someone", None, None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn upsert_grant_401_unauthenticated() {
    let (state, _admin, _write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app
        .oneshot(post_json(
            "/auth/users/someone/grants",
            None,
            r#"{"repo":"repoA","level":"write"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn list_keys_401_unauthenticated() {
    let (state, _admin, _write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app.oneshot(get("/auth/keys", None)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn revoke_key_401_unauthenticated() {
    let (state, _admin, _write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app
        .oneshot(delete_req("/auth/keys/ak_someid", None, None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

// ---- 403 for a Write-role (non-admin) user ----

#[tokio::test]
async fn list_users_403_for_write_role() {
    let (state, _admin, write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app.oneshot(get("/auth/users", Some(&write))).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn delete_user_403_for_write_role() {
    let (state, _admin, write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app
        .oneshot(delete_req("/auth/users/someone", Some(&write), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn upsert_grant_403_for_write_role() {
    let (state, _admin, write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app
        .oneshot(post_json(
            "/auth/users/someone/grants",
            Some(&write),
            r#"{"repo":"repoA","level":"write"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn list_keys_403_for_write_role() {
    let (state, _admin, write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app.oneshot(get("/auth/keys", Some(&write))).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn revoke_key_403_for_write_role() {
    let (state, _admin, write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app
        .oneshot(delete_req("/auth/keys/ak_someid", Some(&write), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

// ---- happy paths ----

#[tokio::test]
async fn grant_upsert_then_removed() {
    let (state, admin, _write) = test_state_with_tokens().await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .clone()
        .oneshot(post_json(
            "/auth/users/target-user/grants",
            Some(&admin),
            r#"{"repo":"repoA","level":"write"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        state.grants.get("target-user", "repoA"),
        Some(takewhale_security::auth::GrantLevel::Write)
    );

    let resp = app
        .oneshot(delete_req(
            "/auth/users/target-user/grants",
            Some(&admin),
            Some(r#"{"repo":"repoA"}"#),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert_eq!(state.grants.get("target-user", "repoA"), None);
}

#[tokio::test]
async fn delete_user_cascades_grants() {
    let (state, admin, _write) = test_state_with_tokens().await;

    let user = takewhale_security::auth::User::new(
        "victim".to_string(),
        "victim".to_string(),
        "victim@example.com".to_string(),
        takewhale_security::auth::user::Role::Write,
    );
    state
        .auth_service()
        .unwrap()
        .credentials_store
        .register_user(user, "render farm quiet hum")
        .await
        .unwrap();
    state
        .grants
        .grant(
            "victim",
            "repoA",
            takewhale_security::auth::GrantLevel::Read,
        )
        .await
        .unwrap();
    assert_eq!(
        state.grants.get("victim", "repoA"),
        Some(takewhale_security::auth::GrantLevel::Read)
    );

    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(delete_req("/auth/users/victim", Some(&admin), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    assert!(
        state
            .auth_service()
            .unwrap()
            .credentials_store
            .get_user("victim")
            .await
            .is_err()
    );
    assert_eq!(state.grants.get("victim", "repoA"), None);
}

#[tokio::test]
async fn list_users_returns_id_username_role_no_secrets() {
    let (state, admin, _write) = test_state_with_tokens().await;

    let user = takewhale_security::auth::User::new(
        "u1".to_string(),
        "alice".to_string(),
        "alice@example.com".to_string(),
        takewhale_security::auth::user::Role::Read,
    );
    state
        .auth_service()
        .unwrap()
        .credentials_store
        .register_user(user, "render farm quiet hum")
        .await
        .unwrap();

    let app = create_router(Arc::clone(&state));
    let resp = app.oneshot(get("/auth/users", Some(&admin))).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let arr = body.as_array().unwrap();
    // AU-2: the shared helper now registers `admin-user` and `write-user`
    // because their tokens must name real accounts. Assert on the user this
    // test added rather than on the total.
    let alice = arr
        .iter()
        .find(|u| u["id"] == "u1")
        .expect("alice should be listed");
    assert_eq!(alice["username"], "alice");
    assert_eq!(alice["role"], "Read");
    // Never leak a password hash or any credential material.
    assert!(arr[0].get("password_hash").is_none());
    assert!(arr[0].get("email").is_none());
}

#[tokio::test]
async fn revoke_key_removes_auth() {
    let (state, admin, _write) = test_state_with_tokens().await;

    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let auth_layer = state.auth().unwrap();
    let (plaintext_key, api_key) = auth_layer
        .api_key_auth()
        .generate_key(
            "keyed-user".to_string(),
            "test-key".to_string(),
            vec!["repo:read".to_string()],
        )
        .await
        .unwrap();

    // AU-2: an API key is only honoured while its owner exists, so the owner
    // has to be a real account for the pre-revocation request to succeed.
    state
        .auth_service()
        .unwrap()
        .credentials_store
        .register_user(
            takewhale_security::auth::User::new(
                "keyed-user".to_string(),
                "keyed-user".to_string(),
                "keyed@example.com".to_string(),
                takewhale_security::auth::user::Role::Read,
            ),
            "render farm quiet hum",
        )
        .await
        .unwrap();

    let app = create_router(Arc::clone(&state));

    // Key works before revocation.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/test-repo/info/refs")
                .header("X-API-Key", plaintext_key.clone())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Admin revokes it.
    let resp = app
        .clone()
        .oneshot(delete_req(
            &format!("/auth/keys/{}", api_key.id),
            Some(&admin),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // Key no longer authenticates.
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/test-repo/info/refs")
                .header("X-API-Key", plaintext_key)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn list_keys_returns_metadata_only() {
    let (state, admin, _write) = test_state_with_tokens().await;

    let auth_layer = state.auth().unwrap();
    auth_layer
        .api_key_auth()
        .generate_key(
            "keyed-user".to_string(),
            "my-key".to_string(),
            vec!["repo:read".to_string()],
        )
        .await
        .unwrap();

    let app = create_router(Arc::clone(&state));
    let resp = app.oneshot(get("/auth/keys", Some(&admin))).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let arr = body.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["name"], "my-key");
    assert_eq!(arr[0]["user_id"], "keyed-user");
    assert!(arr[0]["id"].is_string());
    assert!(arr[0].get("key_hash").is_none());
}

// ---- POST /auth/keys: self-service minting cannot escalate ----

#[tokio::test]
async fn create_key_permission_intersection_cannot_escalate() {
    let (state, _admin, write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "write-user",
        "writer",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/keys",
            Some(&write),
            r#"{"name":"escalate","permissions":["repo:admin","user:manage"]}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let perms = body["permissions"].as_array().unwrap();
    assert!(
        perms.is_empty(),
        "Write user must not be able to mint a repo:admin/user:manage key, got {:?}",
        perms
    );
    assert!(body["key"].is_string());
}

#[tokio::test]
async fn create_key_defaults_to_owner_permissions_when_omitted() {
    let (state, _admin, write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "write-user",
        "writer",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/keys",
            Some(&write),
            r#"{"name":"default"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let perms: Vec<String> = body["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        perms,
        vec!["repo:read".to_string(), "repo:write".to_string()]
    );
}

#[tokio::test]
async fn create_key_for_other_user_requires_admin() {
    let (state, _admin, write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "write-user",
        "writer",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    register_role_user(
        &state,
        "victim2",
        "victim2",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/keys",
            Some(&write),
            r#"{"name":"x","user_id":"victim2"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

// ---- DELETE /auth/keys/{id}: ownership-scoped for non-admins ----

#[tokio::test]
async fn revoke_key_own_key_allowed_for_write_role() {
    let (state, _admin, write) = test_state_with_tokens().await;
    let auth_layer = state.auth().unwrap();
    let (_plaintext, api_key) = auth_layer
        .api_key_auth()
        .generate_key("write-user".to_string(), "mine".to_string(), vec![])
        .await
        .unwrap();
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(delete_req(
            &format!("/auth/keys/{}", api_key.id),
            Some(&write),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
}

// ---- PATCH /auth/users/{id}/role ----

#[tokio::test]
async fn set_role_403_for_write_role() {
    let (state, _admin, write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "target",
        "target",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(patch_json(
            "/auth/users/target/role",
            Some(&write),
            r#"{"role":"Admin"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn set_role_last_admin_demotion_refused() {
    // AU-2: the shared helper registers `admin-user` as an Admin (its token
    // must name a real account), so this test walks the count down to one
    // rather than assuming it starts there. That exercises the invariant more
    // thoroughly than the original: the *first* demotion must succeed, and
    // only the one that would leave zero admins is refused.
    let (state, admin, _write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "second-admin",
        "second",
        takewhale_security::auth::user::Role::Admin,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    // Two admins exist — demoting one is allowed.
    let resp = app
        .clone()
        .oneshot(patch_json(
            "/auth/users/second-admin/role",
            Some(&admin),
            r#"{"role":"Write"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // `admin-user` is now the only admin — demoting it must be refused.
    let resp = app
        .oneshot(patch_json(
            "/auth/users/admin-user/role",
            Some(&admin),
            r#"{"role":"Write"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);

    // Role must be unchanged after the refusal.
    assert_eq!(
        state
            .auth_service()
            .unwrap()
            .credentials_store
            .get_user("admin-user")
            .await
            .unwrap()
            .role,
        takewhale_security::auth::user::Role::Admin
    );
}

#[tokio::test]
async fn set_role_demotion_allowed_when_multiple_admins() {
    let (state, admin, _write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "admin1",
        "admin1",
        takewhale_security::auth::user::Role::Admin,
    )
    .await;
    register_role_user(
        &state,
        "admin2",
        "admin2",
        takewhale_security::auth::user::Role::Admin,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(patch_json(
            "/auth/users/admin1/role",
            Some(&admin),
            r#"{"role":"Write"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        state
            .auth_service()
            .unwrap()
            .credentials_store
            .get_user("admin1")
            .await
            .unwrap()
            .role,
        takewhale_security::auth::user::Role::Write
    );
}

// ---- POST /auth/password (self-service) ----

#[tokio::test]
async fn change_password_rejects_wrong_current_password() {
    let (state, _admin, write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "write-user",
        "writer",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/password",
            Some(&write),
            r#"{"current_password":"wrongpw","new_password":"newrender farm quiet hum"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn change_password_succeeds_with_correct_current_password() {
    let (state, _admin, write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "write-user",
        "writer",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/password",
            Some(&write),
            r#"{"current_password":"render farm quiet hum","new_password":"newrender farm quiet hum"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Old password no longer authenticates; new one does.
    let auth_service = state.auth_service().unwrap();
    assert!(
        auth_service
            .credentials_store
            .authenticate("writer", "render farm quiet hum")
            .await
            .is_err()
    );
    assert!(
        auth_service
            .credentials_store
            .authenticate("writer", "newrender farm quiet hum")
            .await
            .is_ok()
    );
}

// ---- Write-role authorization negatives on the remaining admin-only routes ----

#[tokio::test]
async fn write_user_cannot_reset_others_password() {
    let (state, _admin, write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "victim3",
        "victim3",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(patch_json(
            "/auth/users/victim3/password",
            Some(&write),
            r#"{"new_password":"newrender farm quiet hum"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn write_user_cannot_create_users() {
    let (state, _admin, write) = test_state_with_tokens().await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/users",
            Some(&write),
            r#"{"username":"newu","email":"newu@example.com","password":"render farm quiet hum","role":"Write"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

// ---- Admin happy paths for the new §E routes ----

#[tokio::test]
async fn admin_create_user_succeeds() {
    let (state, admin, _write) = test_state_with_tokens().await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/users",
            Some(&admin),
            r#"{"username":"created","email":"created@example.com","password":"render farm quiet hum","role":"Read"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["username"], "created");
    assert_eq!(body["role"], "Read");
}

#[tokio::test]
async fn admin_reset_password_recovers_forgotten_password() {
    let (state, admin, _write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "forgetful",
        "forgetful",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(patch_json(
            "/auth/users/forgetful/password",
            Some(&admin),
            r#"{"new_password":"recoveredpw123"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    assert!(
        state
            .auth_service()
            .unwrap()
            .credentials_store
            .authenticate("forgetful", "recoveredpw123")
            .await
            .is_ok()
    );
}

// ---- GET /auth/whoami ----

#[tokio::test]
async fn whoami_returns_role_and_grants() {
    let (state, _admin, write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "write-user",
        "writer",
        takewhale_security::auth::user::Role::Write,
    )
    .await;
    state
        .grants
        .grant(
            "write-user",
            "repoA",
            takewhale_security::auth::GrantLevel::Read,
        )
        .await
        .unwrap();
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(get("/auth/whoami", Some(&write)))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["username"], "writer");
    assert_eq!(body["role"], "Write");
    assert_eq!(body["grants"][0]["repo"], "repoA");
    assert_eq!(body["grants"][0]["level"], "read");
}

#[tokio::test]
async fn whoami_401_unauthenticated() {
    let (state, _admin, _write) = test_state_with_tokens().await;
    let app = create_router(state);
    let resp = app.oneshot(get("/auth/whoami", None)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

/// AU-1: deleting a user must revoke their API keys.
///
/// `delete_user` cleared credentials and grants but never touched the key
/// store — and `ApiKey` carries no expiry, so those keys authenticated
/// indefinitely. Deletion is often *how* a compromised or offboarded account
/// is handled, which made this the gap most likely to be relied upon.
///
/// Note the sibling test `delete_user_cascades_grants` asserts the grant
/// cascade and stops there. The absence of this assertion is why the gap
/// shipped.
#[tokio::test]
async fn delete_user_revokes_api_keys() {
    let (state, admin, _write) = test_state_with_tokens().await;

    let user = takewhale_security::auth::User::new(
        "keyholder".to_string(),
        "keyholder".to_string(),
        "keyholder@example.com".to_string(),
        takewhale_security::auth::user::Role::Write,
    );
    state
        .auth_service()
        .unwrap()
        .credentials_store
        .register_user(user, "render farm quiet hum")
        .await
        .unwrap();

    let keys = state.auth_layer.as_ref().unwrap().api_key_auth();
    keys.generate_key(
        "keyholder".to_string(),
        "ci-token".to_string(),
        vec!["repo:write".to_string()],
    )
    .await
    .unwrap();
    assert_eq!(
        keys.list_user_keys("keyholder").await.len(),
        1,
        "precondition: the user should own one key"
    );

    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(delete_req("/auth/users/keyholder", Some(&admin), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    assert!(
        keys.list_user_keys("keyholder").await.is_empty(),
        "deleted user still owns API keys — they never expire, so this is \
         permanent authenticated access for an account that no longer exists"
    );
}

/// AU-2: a deleted user's token must stop working immediately.
///
/// Permissions came from the token's claims and were never re-checked, so a
/// deleted account kept its access until the JWT expired — up to 24 h. Since
/// deletion is typically how a compromised account is contained, the
/// containment did not actually contain anything.
#[tokio::test]
async fn deleted_user_token_is_rejected_immediately() {
    let (state, admin, write) = test_state_with_tokens().await;

    // The write user's token works while the account exists.
    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(get("/auth/whoami", Some(&write)))
        .await
        .unwrap();
    assert_ne!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "precondition: a live user's token should authenticate"
    );

    // Admin deletes them.
    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(delete_req("/auth/users/write-user", Some(&admin), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // The same, still-unexpired token must now be refused.
    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(get("/auth/whoami", Some(&write)))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "a deleted user's unexpired token still authenticated — deletion does \
         not revoke access until the token expires"
    );
}

/// AU-2 corollary: demotion takes effect at once, not at token expiry.
#[tokio::test]
async fn demoted_user_loses_admin_rights_immediately() {
    let (state, admin, _write) = test_state_with_tokens().await;
    register_role_user(
        &state,
        "second-admin",
        "second",
        takewhale_security::auth::user::Role::Admin,
    )
    .await;

    // Demote the *token holder* while two admins exist, so the last-admin
    // guard does not intervene.
    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(patch_json(
            "/auth/users/admin-user/role",
            Some(&admin),
            r#"{"role":"Read"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Their existing admin token must no longer carry admin rights.
    let app = create_router(Arc::clone(&state));
    let resp = app.oneshot(get("/auth/users", Some(&admin))).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "demoted admin retained admin access via a stale token"
    );
}

/// AU-6: a grant naming a user who does not exist must be refused.
///
/// It was accepted, which reads as "access granted" in every listing while the
/// real user still has none — a mistyped id surfaces only when someone is
/// unexpectedly refused, long after the admin moved on.
#[tokio::test]
async fn grant_for_unknown_user_is_refused() {
    let (state, admin, _write) = test_state_with_tokens().await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/users/no-such-user/grants",
            Some(&admin),
            r#"{"repo":"repoA","level":"write"}"#,
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        state.grants.get("no-such-user", "repoA"),
        None,
        "a refused request must not have recorded anything"
    );
}

/// AU-6: likewise for a repository that does not exist — dead config that can
/// silently become live if a repo is later created under that name.
#[tokio::test]
async fn grant_for_unknown_repo_is_refused() {
    let (state, admin, _write) = test_state_with_tokens().await;
    let app = create_router(Arc::clone(&state));

    let resp = app
        .oneshot(post_json(
            "/auth/users/target-user/grants",
            Some(&admin),
            r#"{"repo":"no-such-repo","level":"write"}"#,
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert_eq!(state.grants.get("target-user", "no-such-repo"), None);
}

/// AU-17: deleting a user must release their file locks.
///
/// Locks record an owner id and nothing released them on deletion, so the
/// paths stayed locked by an account that no longer existed: nobody else could
/// take the lock, and the only party entitled to release it was gone.
#[tokio::test]
async fn deleting_a_user_releases_their_locks() {
    let (state, admin, _write) = test_state_with_tokens().await;
    let repo_path = state.repos_dir.join("repoA");

    let created = takewhale_server::locks::create_lock(
        &state,
        "repoA",
        &repo_path,
        "art/hero.psd".to_string(),
        "target-user".to_string(),
    )
    .await
    .expect("lock creation should succeed");
    assert!(matches!(
        created,
        takewhale_server::locks::CreateLockOutcome::Created(_)
    ));

    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(delete_req("/auth/users/target-user", Some(&admin), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // The path must be lockable again — the practical consequence, rather
    // than merely checking an internal map.
    let relock = takewhale_server::locks::create_lock(
        &state,
        "repoA",
        &repo_path,
        "art/hero.psd".to_string(),
        "someone-else".to_string(),
    )
    .await
    .expect("re-lock should succeed");
    assert!(
        matches!(
            relock,
            takewhale_server::locks::CreateLockOutcome::Created(_)
        ),
        "the deleted user's lock must be gone, otherwise the path is held \
         forever by an account that no longer exists"
    );
}

/// With auth on, unlock must compare the authenticated user, never the
/// client-supplied `owner` query parameter (that is trusted only on a no-auth
/// server). Otherwise any writer could release anyone's lock by naming them.
#[tokio::test]
async fn supplied_owner_is_ignored_with_auth() {
    let (state, _admin, write) = test_state_with_tokens().await;
    let repo_path = state.repos_dir.join("repoA");
    let takewhale_server::locks::CreateLockOutcome::Created(record) =
        takewhale_server::locks::create_lock(
            &state,
            "repoA",
            &repo_path,
            "art/hero.psd".to_string(),
            "admin-user".to_string(),
        )
        .await
        .unwrap()
    else {
        panic!("lock should be created");
    };

    let app = create_router(Arc::clone(&state));
    let uri = format!("/repoA/locks/{}?owner=admin-user", record.lock_id);
    let resp = app
        .oneshot(delete_req(&uri, Some(&write), None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

/// AU-16: `logout` must end the token, not just the client's copy of it.
///
/// It previously returned 204 and did nothing, so a token captured before
/// logout kept authenticating for the rest of its 24h life and "signed out"
/// was a claim about the client rather than the server.
#[tokio::test]
async fn logout_revokes_the_presented_token() {
    let (state, admin, _write) = test_state_with_tokens().await;
    let app = create_router(Arc::clone(&state));

    // The token works before logout.
    let resp = app
        .clone()
        .oneshot(get("/auth/users", Some(&admin)))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .clone()
        .oneshot(post_json("/auth/logout", Some(&admin), "{}"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // ...and must not afterwards.
    let resp = app.oneshot(get("/auth/users", Some(&admin))).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "a logged-out token must stop working; returning 204 and leaving it \
         valid makes logout a claim about the client, not the server"
    );
}

/// Logging out of one machine must not sign the user out everywhere else,
/// which is why revocation is per-token rather than a per-user watermark.
#[tokio::test]
async fn logout_does_not_affect_other_sessions() {
    let (state, admin, _write) = test_state_with_tokens().await;

    // A second, independent session for the same user.
    let jwt = JwtAuth::new("test-secret-key-for-admin-tests");
    let other = jwt
        .generate_token(
            "admin-user",
            vec![
                "repo:read".to_string(),
                "repo:write".to_string(),
                "repo:admin".to_string(),
                "user:manage".to_string(),
            ],
        )
        .unwrap();

    let app = create_router(Arc::clone(&state));
    let resp = app
        .clone()
        .oneshot(post_json("/auth/logout", Some(&admin), "{}"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let resp = app.oneshot(get("/auth/users", Some(&other))).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "the other session must survive; logging out one machine cannot sign \
         the user out of the rest"
    );
}

#[tokio::test]
async fn grant_rejects_traversal_repo_name() {
    let (state, admin, _write) = test_state_with_tokens().await;
    let app = create_router(Arc::clone(&state));

    // `..` joins to an existing directory, so without validation this would
    // be accepted and recorded as a grant.
    let resp = app
        .oneshot(post_json(
            "/auth/users/target-user/grants",
            Some(&admin),
            r#"{"repo":"..","level":"write"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(state.grants.get("target-user", ".."), None);
}

/// BUG-031: a refused 400/409 says why, in a JSON `{code, message}` body.
#[tokio::test]
async fn user_admin_refusals_carry_a_reason_code_and_text() {
    let (state, admin, _write) = test_state_with_tokens().await;
    let app = create_router(Arc::clone(&state));
    let good = r#"{"username":"dup","email":"dup@example.com","password":"render farm quiet hum","role":"Read"}"#;
    // (body, status, code, text the sentence must mention)
    let table = [
        (
            r#"{"username":"weak","email":"weak@example.com","password":"abc","role":"Read"}"#,
            StatusCode::BAD_REQUEST,
            "registration_invalid",
            "at least 8 characters",
        ),
        (good, StatusCode::CREATED, "", ""),
        (good, StatusCode::CONFLICT, "user_exists", "already in use"),
    ];
    for (body, status, code, text) in table {
        let resp = app
            .clone()
            .oneshot(post_json("/auth/users", Some(&admin), body))
            .await
            .unwrap();
        assert_eq!(resp.status(), status, "{body}");
        if code.is_empty() {
            continue;
        }
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["code"], code, "{v}");
        assert!(v["message"].as_str().unwrap().contains(text), "{v}");
        assert!(!v.to_string().contains("abc\""), "password echoed: {v}");
    }
}
