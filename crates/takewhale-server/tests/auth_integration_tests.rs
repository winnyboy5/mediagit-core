// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Integration tests for authentication system
//!
//! Tests JWT and API key authentication, permission enforcement,
//! and proper error handling for unauthorized/forbidden requests.

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use std::sync::Arc;
use takewhale_security::auth::{ApiKeyAuth, JwtAuth};
use takewhale_server::{AppState, create_router};
use tempfile::TempDir;
use tower::util::ServiceExt;

/// Helper to create test app state with authentication enabled
/// AU-2: permissions are re-derived from the live user store per request, so
/// the accounts these tokens name must actually exist — a token for an
/// unregistered user is now rejected, exactly as one for a deleted user is.
async fn create_test_state_with_auth() -> (Arc<AppState>, String, String) {
    let temp_dir = TempDir::new().unwrap();
    let repos_dir = temp_dir.path().to_path_buf();

    // Create API key auth
    let api_key_auth = Arc::new(ApiKeyAuth::new());

    // JWT secret
    let jwt_secret = "test-secret-key-for-integration-tests";

    // Create state with authentication
    let state = Arc::new(AppState::new_with_auth(
        repos_dir,
        jwt_secret,
        api_key_auth.clone(),
    ));

    for (id, role) in [
        ("test-user-read", takewhale_security::auth::user::Role::Read),
        (
            "test-user-write",
            takewhale_security::auth::user::Role::Write,
        ),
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

    // Generate a test JWT token for user with read permissions
    let jwt_auth = JwtAuth::new(jwt_secret);
    let read_token = jwt_auth
        .generate_token("test-user-read", vec!["repo:read".to_string()])
        .unwrap();

    // Generate a test JWT token for user with write permissions
    let write_token = jwt_auth
        .generate_token(
            "test-user-write",
            vec!["repo:read".to_string(), "repo:write".to_string()],
        )
        .unwrap();

    (state, read_token, write_token)
}

/// Helper to create test app state without authentication
fn create_test_state_without_auth() -> Arc<AppState> {
    let temp_dir = TempDir::new().unwrap();
    let repos_dir = temp_dir.path().to_path_buf();
    Arc::new(AppState::new(repos_dir))
}

#[tokio::test]
async fn test_unauthenticated_request_fails_when_auth_enabled() {
    let (state, _read_token, _write_token) = create_test_state_with_auth().await;
    let app = create_router(state);

    // Request without authentication header
    let request = Request::builder()
        .uri("/test-repo/info/refs")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 401 Unauthorized
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_authenticated_request_with_jwt_succeeds() {
    let (state, read_token, _write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // Request with valid JWT token
    let request = Request::builder()
        .uri("/test-repo/info/refs")
        .header("Authorization", format!("Bearer {}", read_token))
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 200 OK
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_authenticated_request_with_api_key_succeeds() {
    let (state, _read_token, _write_token) = create_test_state_with_auth().await;

    // Generate API key
    let api_key_auth = state.auth().unwrap();
    let (api_key, _api_key_info) = api_key_auth
        .api_key_auth()
        .generate_key(
            "test-user".to_string(),
            "test-key".to_string(),
            vec!["repo:read".to_string()],
        )
        .await
        .unwrap();

    // AU-2: an API key is only honoured while its owner exists.
    state
        .auth_service()
        .unwrap()
        .credentials_store
        .register_user(
            takewhale_security::auth::User::new(
                "test-user".to_string(),
                "test-user".to_string(),
                "test-user@example.com".to_string(),
                takewhale_security::auth::user::Role::Read,
            ),
            "render farm quiet hum",
        )
        .await
        .unwrap();

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // Request with valid API key
    let request = Request::builder()
        .uri("/test-repo/info/refs")
        .header("X-API-Key", api_key)
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 200 OK
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_insufficient_permissions_returns_forbidden() {
    let (state, read_token, _write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // Request requiring write permission with only read permission token
    let request = Request::builder()
        .uri("/test-repo/refs/update")
        .method("POST")
        .header("Authorization", format!("Bearer {}", read_token))
        .header("Content-Type", "application/json")
        .body(Body::from(r#"{"updates":[],"force":false}"#))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 403 Forbidden
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_write_permission_allows_write_operations() {
    let (state, _read_token, write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // Request requiring write permission with write permission token
    let request = Request::builder()
        .uri("/test-repo/refs/update")
        .method("POST")
        .header("Authorization", format!("Bearer {}", write_token))
        .header("Content-Type", "application/json")
        .body(Body::from(r#"{"updates":[],"force":false}"#))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 200 OK (empty updates succeed)
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_no_auth_mode_allows_all_requests() {
    let state = create_test_state_without_auth();

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // Request without authentication header (auth disabled)
    let request = Request::builder()
        .uri("/test-repo/info/refs")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 200 OK even without auth
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_invalid_jwt_token_returns_unauthorized() {
    let (state, _read_token, _write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // Request with invalid JWT token
    let request = Request::builder()
        .uri("/test-repo/info/refs")
        .header("Authorization", "Bearer invalid-token-here")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 401 Unauthorized
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_invalid_api_key_returns_unauthorized() {
    let (state, _read_token, _write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // Request with invalid API key
    let request = Request::builder()
        .uri("/test-repo/info/refs")
        .header("X-API-Key", "invalid-api-key")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 401 Unauthorized
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_read_permission_allows_get_refs() {
    let (state, read_token, _write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // GET /info/refs with read permission
    let request = Request::builder()
        .uri("/test-repo/info/refs")
        .header("Authorization", format!("Bearer {}", read_token))
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_read_permission_allows_download_pack() {
    let (state, read_token, _write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    // Pre-populate want cache for this test (new format: request_id -> WantEntry)
    let test_request_id = "test-request-123";
    {
        let mut want_cache = state.want_cache.lock().await;
        want_cache.insert(
            test_request_id.to_string(),
            "test-repo".to_string(),
            vec![],
            vec![],
        );
    }

    let app = create_router(state);

    // GET /objects/pack with read permission and request ID header
    let request = Request::builder()
        .uri("/test-repo/objects/pack")
        .header("Authorization", format!("Bearer {}", read_token))
        .header("X-Request-ID", test_request_id)
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 200 OK (empty pack is valid)
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_read_permission_denies_upload_pack() {
    let (state, read_token, _write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // POST /objects/pack with only read permission
    let request = Request::builder()
        .uri("/test-repo/objects/pack")
        .method("POST")
        .header("Authorization", format!("Bearer {}", read_token))
        .body(Body::from(vec![]))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 403 Forbidden
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_write_permission_allows_upload_pack() {
    let (state, _read_token, write_token) = create_test_state_with_auth().await;

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // POST /objects/pack with write permission
    let request = Request::builder()
        .uri("/test-repo/objects/pack")
        .method("POST")
        .header("Authorization", format!("Bearer {}", write_token))
        .body(Body::from(vec![]))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should return 500 or 400 (invalid pack data, but auth passed)
    // The important part is it's NOT 401 or 403
    assert_ne!(response.status(), StatusCode::UNAUTHORIZED);
    assert_ne!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_mixed_auth_methods_jwt_preferred() {
    let (state, read_token, _write_token) = create_test_state_with_auth().await;

    // Generate API key with different permissions
    let api_key_auth = state.auth().unwrap();
    let (api_key, _api_key_info) = api_key_auth
        .api_key_auth()
        .generate_key(
            "test-user-2".to_string(),
            "test-key-2".to_string(),
            vec!["repo:admin".to_string()],
        )
        .await
        .unwrap();

    // AU-2: an API key is only honoured while its owner exists.
    state
        .auth_service()
        .unwrap()
        .credentials_store
        .register_user(
            takewhale_security::auth::User::new(
                "test-user-2".to_string(),
                "test-user-2".to_string(),
                "test-user-2@example.com".to_string(),
                takewhale_security::auth::user::Role::Admin,
            ),
            "render farm quiet hum",
        )
        .await
        .unwrap();

    // Create test repository directory
    let repo_path = state.repos_dir.join("test-repo");
    std::fs::create_dir_all(&repo_path).unwrap();

    let app = create_router(state);

    // Request with both JWT and API key (JWT should be checked first)
    let request = Request::builder()
        .uri("/test-repo/info/refs")
        .header("Authorization", format!("Bearer {}", read_token))
        .header("X-API-Key", api_key)
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    // Should succeed (JWT is valid)
    assert_eq!(response.status(), StatusCode::OK);
}

/// AU-4: grant enforcement must be per-repo, not global.
///
/// `check_permission` gated per-repo authorization on `!grants.is_empty()` —
/// *any* grant anywhere flipped enforcement on for *every* repository. So the
/// first grant an operator recorded to onboard one tenant silently revoked
/// flat-role access for every other user on every other repo. The blast radius
/// was the whole server, triggered by a routine onboarding step.
#[tokio::test]
async fn grant_on_one_repo_does_not_lock_users_out_of_others() {
    let (state, _read_token, write_token) = create_test_state_with_auth().await;

    // Two repos; a grant will be recorded on `granted-repo` only.
    for name in ["granted-repo", "ungranted-repo"] {
        std::fs::create_dir_all(state.repos_dir.join(name)).unwrap();
    }

    // Someone else is granted access to one repo. This is the routine
    // onboarding action that used to break everyone.
    state
        .grants
        .grant(
            "some-other-user",
            "granted-repo",
            takewhale_security::auth::GrantLevel::Read,
        )
        .await
        .unwrap();

    // `test-user-write` holds a flat Write role and no grants at all.
    // The repo with NO grants must still honour the flat role.
    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/ungranted-repo/info/refs")
                .header("Authorization", format!("Bearer {}", write_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "a grant recorded on an unrelated repo revoked flat-role access here"
    );

    // The repo that DOES have grants is enforced: no grant, no access.
    let app = create_router(Arc::clone(&state));
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/granted-repo/info/refs")
                .header("Authorization", format!("Bearer {}", write_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "a repo with grants recorded must enforce them"
    );
}

/// A pushed ref name is attacker-controlled JSON: `refs/update` must reject
/// traversal names without creating any file outside `.takewhale`.
#[tokio::test]
async fn test_refs_update_rejects_traversal_ref_name() {
    let outer = TempDir::new().unwrap();
    let repos_dir = outer.path().join("repos");
    std::fs::create_dir_all(repos_dir.join("test-repo")).unwrap();
    let app = create_router(Arc::new(AppState::new(repos_dir.clone())));

    let oid = "a".repeat(64);
    for (name, escaped) in [
        ("../evil", repos_dir.join("test-repo").join("evil")),
        ("../../evil", repos_dir.join("evil")),
    ] {
        let body = format!(
            r#"{{"updates":[{{"name":"{name}","old_oid":null,"new_oid":"{oid}"}}],"force":false}}"#
        );
        let request = Request::builder()
            .uri("/test-repo/refs/update")
            .method("POST")
            .header("Content-Type", "application/json")
            .body(Body::from(body))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(!escaped.exists(), "{name}: ref file escaped .takewhale");
        assert_eq!(json["results"][0]["success"], false, "{name}: {json}");
    }
}
