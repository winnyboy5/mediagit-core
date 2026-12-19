// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Minimal admin surface (H3): user, grant, and API-key management.
//!
//! Every handler here is gated on the flat `user:manage` permission (only
//! `Role::Admin` carries it — see `User::permissions`). The `repo` argument
//! `check_permission` normally uses for per-repo grant lookups is irrelevant
//! for `user:manage`: that permission string isn't repo-scoped, so
//! `check_permission` always falls back to the flat role check for it
//! regardless of what `repo` is passed (see `handlers::check_permission`
//! doc comment) — these handlers pass `""`.
//!
//! Grant mutations go through `state.grants`, which is now the only
//! `GrantsStore` in the process — the same instance `check_permission` reads
//! for repo-level enforcement. `AuthService` previously carried a second,
//! never-read instance that agreed with this one only at boot; writing
//! through it would have left a granted user without access until a restart.
//! It was deleted rather than documented (AU-9), so there is no longer a
//! wrong instance to pick.

use super::*;
use serde::{Deserialize, Serialize};
use takewhale_security::auth::{
    ApiKey, User, user::Role, validate_password_strength, validate_registration_input,
};

/// User info for the admin listing — deliberately excludes the password
/// hash (which isn't even on `User`; it lives on `UserCredentials`) and
/// email, matching exactly what was asked: id, username, role.
#[derive(Serialize)]
pub struct AdminUserInfo {
    pub id: String,
    pub username: String,
    pub role: Role,
    pub disabled: bool,
}

impl From<User> for AdminUserInfo {
    fn from(u: User) -> Self {
        Self {
            id: u.id,
            username: u.username,
            role: u.role,
            disabled: u.disabled,
        }
    }
}

/// API key info for the admin listing — metadata only, never the plaintext
/// key (which isn't stored anywhere after generation) or its hash.
#[derive(Serialize)]
pub struct AdminKeyInfo {
    pub id: String,
    pub name: String,
    pub user_id: String,
    pub created_at: i64,
}

impl From<ApiKey> for AdminKeyInfo {
    fn from(k: ApiKey) -> Self {
        Self {
            id: k.id,
            name: k.name,
            user_id: k.user_id,
            created_at: k.created_at,
        }
    }
}

#[derive(Deserialize)]
pub struct GrantRequest {
    pub repo: String,
    pub level: GrantLevel,
}

#[derive(Deserialize)]
pub struct GrantRepoRequest {
    pub repo: String,
}

/// GET /auth/users — list all users (id, username, role only).
pub async fn list_users(
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<Json<Vec<AdminUserInfo>>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;
    let users = auth_service.credentials_store.list_users().await;
    Ok(Json(users.into_iter().map(AdminUserInfo::from).collect()))
}

#[derive(Serialize)]
pub struct UserGrantInfo {
    pub repo: String,
    pub level: GrantLevel,
}

/// GET /auth/users/{id}/grants - that user's per-repo grants, sorted by repo.
pub async fn list_user_grants(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<Json<Vec<UserGrantInfo>>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;
    if auth_service.credentials_store.get_user(&id).await.is_err() {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut out: Vec<_> = state
        .grants
        .list_for_user(&id)
        .into_iter()
        .map(|(repo, level)| UserGrantInfo { repo, level })
        .collect();
    out.sort_by(|a, b| a.repo.cmp(&b.repo));
    Ok(Json(out))
}

/// DELETE /auth/users/{id} — remove a user account and any grants they held.
pub async fn delete_user(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<StatusCode, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;
    auth_service
        .credentials_store
        .delete_user(&id)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    state
        .grants
        .remove_user(&id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    // AU-1: revoke the user's API keys as part of deletion.
    //
    // Credentials and grants were cleared but keys were not, and `ApiKey` has
    // no expiry — so a deleted user's keys kept authenticating indefinitely.
    // Deletion is frequently *how* a compromised or offboarded account is
    // handled, which made this the gap most likely to be relied upon.
    if let Some(layer) = state.auth_layer.as_ref() {
        let revoked = layer
            .api_key_auth()
            .revoke_user_keys(&id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if revoked > 0 {
            tracing::info!(user_id = %id, revoked, "revoked API keys for deleted user");
        }
    }

    // AU-17: release the user's file locks. Without this, deleting a user
    // leaves every path they had locked held forever by an account that no
    // longer exists — nobody else can take the lock, and the only party
    // entitled to release it is gone.
    let released = crate::locks::release_user_locks(&state, &id).await;
    if released > 0 {
        tracing::info!(user_id = %id, released, "released file locks for deleted user");
    }

    Ok(StatusCode::NO_CONTENT)
}

/// POST /auth/users/{id}/grants — upsert a per-repo grant for the user.
pub async fn upsert_grant(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<GrantRequest>,
) -> Result<StatusCode, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    // AU-6: refuse grants that reference something which does not exist.
    //
    // Both were previously accepted. A mistyped user id recorded a grant for
    // nobody, which reads as "access granted" in every listing while the real
    // user still has none — the failure only surfaces when they are refused,
    // and the admin has already moved on. A mistyped repo name is dead config
    // that can silently become live if a repo is later created with that name.
    //
    // Checked before any mutation so a rejected request changes nothing.
    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;
    if auth_service.credentials_store.get_user(&id).await.is_err() {
        tracing::warn!(user_id = %id, "grant refused: no such user");
        return Err(StatusCode::NOT_FOUND);
    }

    crate::security::validate_repo_name(&req.repo).map_err(|e| {
        tracing::warn!(repo = %req.repo, "grant refused: invalid repository name: {}", e);
        StatusCode::BAD_REQUEST
    })?;
    let repo_path = state.repos_dir.join(&req.repo);
    if !repo_path.is_dir() {
        tracing::warn!(repo = %req.repo, "grant refused: no such repository");
        return Err(StatusCode::NOT_FOUND);
    }

    // AU-5: bind the grant to the repo's durable identity, so it stops
    // applying if this repo is later deleted and another created under the
    // same name.
    let repo_id = match takewhale_config::Config::load(&repo_path).await {
        Ok(cfg) => cfg.repo_id.clone(),
        Err(_) => None,
    };

    state
        .grants
        .grant_bound(&id, &req.repo, repo_id.as_deref(), req.level)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}

/// DELETE /auth/users/{id}/grants — remove a per-repo grant for the user.
pub async fn remove_grant(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<GrantRepoRequest>,
) -> Result<StatusCode, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    state
        .grants
        .revoke(&id, &req.repo)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}

/// GET /auth/keys — list all API keys (metadata only, never the secret).
pub async fn list_keys(
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<Json<Vec<AdminKeyInfo>>, StatusCode> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    let auth_layer = state.auth().ok_or(StatusCode::NOT_FOUND)?;
    let keys = auth_layer.api_key_auth().list_all_keys().await;
    Ok(Json(keys.into_iter().map(AdminKeyInfo::from).collect()))
}

/// DELETE /auth/keys/{id} — revoke an API key. An admin (`user:manage`) may
/// revoke any key; any other authenticated user may only revoke a key they
/// own themselves.
pub async fn revoke_key(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<StatusCode, StatusCode> {
    let caller = auth_user.as_deref().ok_or(StatusCode::UNAUTHORIZED)?;
    let auth_layer = state.auth().ok_or(StatusCode::NOT_FOUND)?;

    let is_admin = caller.permissions.contains(&"user:manage".to_string());
    if !is_admin {
        let owns_key = auth_layer
            .api_key_auth()
            .list_user_keys(&caller.user_id)
            .await
            .iter()
            .any(|k| k.id == id);
        if !owns_key {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    auth_layer
        .api_key_auth()
        .revoke_key(&id)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct CreateKeyRequest {
    pub name: String,
    /// Requested permissions; capped to the key owner's own permission set
    /// (see below) so a key can never grant more than its owner already
    /// has. Defaults to the owner's full permission set when omitted.
    #[serde(default)]
    pub permissions: Option<Vec<String>>,
    /// Admin-only: mint the key for this user instead of the caller.
    #[serde(default)]
    pub user_id: Option<String>,
}

#[derive(Serialize)]
pub struct CreateKeyResponse {
    pub id: String,
    /// Plaintext key — returned exactly once; it is never stored or
    /// retrievable again after this response.
    pub key: String,
    pub name: String,
    pub permissions: Vec<String>,
}

/// POST /auth/keys — mint a new API key for the caller, or (admin only, via
/// `user_id`) for another user. Requested permissions are always capped to
/// the key owner's own role permissions, so a non-admin caller cannot mint a
/// key with broader access than their own account has, and an admin cannot
/// mint a key for someone else that exceeds that other user's role either.
pub async fn create_key(
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<CreateKeyRequest>,
) -> Result<(StatusCode, Json<CreateKeyResponse>), StatusCode> {
    let caller = auth_user.as_deref().ok_or(StatusCode::UNAUTHORIZED)?;

    let owner_id = match &req.user_id {
        Some(uid) if uid != &caller.user_id => {
            check_permission(
                Some(caller),
                "user:manage",
                state.is_auth_enabled(),
                &state.grants,
                "",
            )?;
            uid.clone()
        }
        _ => caller.user_id.clone(),
    };

    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;
    let owner = auth_service
        .credentials_store
        .get_user(&owner_id)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let owner_permissions = owner.permissions();

    let requested = req.permissions.unwrap_or_else(|| owner_permissions.clone());
    let granted: Vec<String> = requested
        .into_iter()
        .filter(|p| owner_permissions.contains(p))
        .collect();

    let auth_layer = state.auth().ok_or(StatusCode::NOT_FOUND)?;
    let (plaintext_key, api_key) = auth_layer
        .api_key_auth()
        .generate_key(owner_id, req.name, granted)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok((
        StatusCode::CREATED,
        Json(CreateKeyResponse {
            id: api_key.id,
            key: plaintext_key,
            name: api_key.name,
            permissions: api_key.permissions,
        }),
    ))
}

/// GET /auth/keys/mine — list the caller's own API keys (metadata only).
pub async fn list_my_keys(
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<Json<Vec<AdminKeyInfo>>, StatusCode> {
    let caller = auth_user.as_deref().ok_or(StatusCode::UNAUTHORIZED)?;
    let auth_layer = state.auth().ok_or(StatusCode::NOT_FOUND)?;
    let keys = auth_layer
        .api_key_auth()
        .list_user_keys(&caller.user_id)
        .await;
    Ok(Json(keys.into_iter().map(AdminKeyInfo::from).collect()))
}

/// Response note appended wherever a role or password change won't take
/// effect on already-issued tokens: JWT claims embed permissions with a 24h
/// TTL and are never revoked (see `jwt.rs`), so a stolen or stale token
/// keeps working until it naturally expires.
// AU-2 made the auth layer re-derive permissions from the live user store on
// every request, so a role change now takes effect on the target's next call
// rather than whenever their JWT expires. This note said the opposite, which
// was true when written and became false when that landed.
const ROLE_CHANGE_NOTE: &str = "Takes effect on the user's next request - permissions are re-read from the user store per request, not taken from the token.";

#[derive(Deserialize)]
pub struct SetRoleRequest {
    pub role: Role,
}

#[derive(Deserialize)]
pub struct SetDisabledRequest {
    /// `true` suspends the account, `false` restores it.
    pub disabled: bool,
}

#[derive(Serialize)]
pub struct SetDisabledResponse {
    pub id: String,
    pub disabled: bool,
    pub note: String,
}

#[derive(Serialize)]
pub struct SetRoleResponse {
    pub id: String,
    pub role: Role,
    pub note: String,
}

/// PATCH /auth/users/{id}/role — change a user's role. Refuses to demote the
/// last remaining Admin, since that would lock the server out of its own
/// admin surface with no HTTP-reachable way back in.
pub async fn set_role(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<SetRoleRequest>,
) -> Result<Json<SetRoleResponse>, ApiError> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;

    let target = auth_service
        .credentials_store
        .get_user(&id)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if target.role == Role::Admin && req.role != Role::Admin {
        let admin_count = auth_service
            .credentials_store
            .count_by_role(Role::Admin)
            .await;
        if admin_count <= 1 {
            return Err(ApiError::conflict(
                "last_admin",
                "There must be at least one admin. Make someone else an admin first.",
            ));
        }
    }

    auth_service
        .credentials_store
        .set_role(&id, req.role)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;

    Ok(Json(SetRoleResponse {
        id,
        role: req.role,
        note: ROLE_CHANGE_NOTE.to_string(),
    }))
}

/// AU-11: suspend or restore an account without deleting it.
///
/// Deletion was the only lever available, which forces a choice between
/// leaving a departed or compromised account able to sign in and destroying
/// the record of what it did. A disabled account keeps its id, grants and
/// history and simply cannot authenticate.
///
/// Refuses to disable the last remaining admin, for the same reason `set_role`
/// refuses to demote them: it would leave the server unadministrable, which is
/// the state `main.rs` already warns about at startup.
pub async fn set_disabled(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<SetDisabledRequest>,
) -> Result<Json<SetDisabledResponse>, ApiError> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;

    let target = auth_service
        .credentials_store
        .get_user(&id)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;

    if req.disabled && target.role == Role::Admin {
        let admin_count = auth_service
            .credentials_store
            .count_by_role(Role::Admin)
            .await;
        if admin_count <= 1 {
            return Err(ApiError::conflict(
                "last_admin",
                "There must be at least one admin. Make someone else an admin first.",
            ));
        }
    }

    auth_service
        .credentials_store
        .set_disabled(&id, req.disabled)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;

    Ok(Json(SetDisabledResponse {
        id,
        disabled: req.disabled,
        note: if req.disabled {
            "Account suspended. Existing sessions stop working on their next \
                request - the user store is consulted per request, not the token."
                .to_string()
        } else {
            "Account restored.".to_string()
        },
    }))
}

#[derive(Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Serialize)]
pub struct ChangePasswordResponse {
    pub note: String,
}

/// POST /auth/password — self-service password change. Requires the
/// caller's current password before accepting the new one.
pub async fn change_password(
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<ChangePasswordRequest>,
) -> Result<Json<ChangePasswordResponse>, ApiError> {
    let caller = auth_user.as_deref().ok_or(StatusCode::UNAUTHORIZED)?;
    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;

    validate_password_strength(&req.new_password)
        .map_err(|m| ApiError::bad_request("password_invalid", m))?;

    let verified = auth_service
        .credentials_store
        .verify_password(&caller.user_id, &req.current_password)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if !verified {
        return Err(StatusCode::UNAUTHORIZED.into());
    }

    auth_service
        .credentials_store
        .update_password(&caller.user_id, &req.new_password)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(ChangePasswordResponse {
        note: ROLE_CHANGE_NOTE.to_string(),
    }))
}

#[derive(Deserialize)]
pub struct ResetPasswordRequest {
    pub new_password: String,
}

/// PATCH /auth/users/{id}/password — admin password reset. No current
/// password required (this is the forgot-password recovery path).
pub async fn reset_password(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<ResetPasswordRequest>,
) -> Result<StatusCode, ApiError> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    validate_password_strength(&req.new_password)
        .map_err(|m| ApiError::bad_request("password_invalid", m))?;

    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;
    auth_service
        .credentials_store
        .update_password(&id, &req.new_password)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub email: String,
    pub password: String,
    pub role: Role,
}

/// POST /auth/users — admin creates a user with an explicit role. This is
/// what makes closed registration (`allow_open_registration = false`)
/// usable: accounts come from an admin instead of self-service register.
pub async fn create_user(
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
    Json(req): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<AdminUserInfo>), ApiError> {
    check_permission(
        auth_user.as_deref(),
        "user:manage",
        state.is_auth_enabled(),
        &state.grants,
        "",
    )?;
    validate_registration_input(&req.username, &req.email, &req.password)
        .map_err(|m| ApiError::bad_request("registration_invalid", m))?;

    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;
    let user_id = uuid::Uuid::new_v4().to_string();
    let creds = auth_service
        .credentials_store
        .create_user_with_role(user_id, req.username, req.email, &req.password, req.role)
        .await
        .map_err(|_| {
            ApiError::conflict(
                "user_exists",
                "That username or email is already in use. Choose another.",
            )
        })?;

    Ok((StatusCode::CREATED, Json(AdminUserInfo::from(creds.user))))
}

#[derive(Serialize)]
pub struct GrantInfo {
    pub repo: String,
    pub level: GrantLevel,
}

#[derive(Serialize)]
pub struct WhoAmIResponse {
    pub id: String,
    pub username: String,
    pub email: String,
    pub role: Role,
    pub permissions: Vec<String>,
    /// The caller's own per-repo grants, read from the live `GrantsStore`
    /// (`state.grants` — the instance `check_permission` actually enforces
    /// against, not `AuthService::grants_store`, which only agrees with it
    /// at boot). Without this, a 403 is unexplainable from the client side.
    pub grants: Vec<GrantInfo>,
}

/// GET /auth/whoami — the caller's own identity, role, and per-repo grants.
pub async fn whoami(
    State(state): State<Arc<AppState>>,
    auth_user: Option<Extension<AuthUser>>,
) -> Result<Json<WhoAmIResponse>, StatusCode> {
    let caller = auth_user.as_deref().ok_or(StatusCode::UNAUTHORIZED)?;
    let auth_service = state.auth_service().ok_or(StatusCode::NOT_FOUND)?;
    let user = auth_service
        .credentials_store
        .get_user(&caller.user_id)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;

    let grants = state
        .grants
        .list_for_user(&caller.user_id)
        .into_iter()
        .map(|(repo, level)| GrantInfo { repo, level })
        .collect();
    let permissions = user.permissions();

    Ok(Json(WhoAmIResponse {
        id: user.id,
        username: user.username,
        email: user.email,
        role: user.role,
        permissions,
        grants,
    }))
}
