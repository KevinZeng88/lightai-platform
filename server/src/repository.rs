use std::collections::HashSet;

use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::auth;
use crate::models::{
    AgentRuntimeConfig, AgentRuntimeConfigPatch, AgentRuntimeConfigPoliciesResponse,
    AgentRuntimeConfigUpdate, AgentRuntimeConfigView, AuditEventView, AuditListResponse,
    AuditQuery, AuthUser, CollectorRegistryEntry, EffectiveRuntimeConfig, GpuMetricSample,
    GpuMetricSamplesResponse, GpuMetrics, GpuView, HeartbeatRequest, NodeListResponse,
    NodeMetricSample, NodeMetricSamplesResponse, NodeMetrics, NodeView, RegisterCollectorRequest,
    RegisterRequest, RegisterResponse, RuntimeConfigMetadata, UserCreateRequest,
    UserGroupCreateRequest, UserGroupMembersRequest, UserGroupUpdateRequest, UserGroupView,
    UserUpdateRequest,
};
use crate::platform_log;
use crate::platform_log::LogPolicy;

const HEARTBEAT_INTERVAL_SECS: u64 = 5;
pub const ONLINE_THRESHOLD_SECS: i64 = 60;
const AGENT_CONFIG_VERSION: i64 = 1;
const SESSION_TTL_SECS: i64 = 12 * 60 * 60;

#[derive(Debug, Clone)]
pub struct PasswordPolicy {
    pub min_length: usize,
    pub complexity_required: bool,
    pub expires_days: Option<i64>,
    pub force_change_after_reset: bool,
}

impl Default for PasswordPolicy {
    fn default() -> Self {
        Self {
            min_length: 12,
            complexity_required: false,
            expires_days: None,
            force_change_after_reset: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionPolicy {
    pub ttl_secs: i64,
    pub idle_timeout_secs: Option<i64>,
    pub secure_cookie: bool,
}

impl Default for SessionPolicy {
    fn default() -> Self {
        Self {
            ttl_secs: SESSION_TTL_SECS,
            idle_timeout_secs: Some(2 * 60 * 60),
            secure_cookie: true,
        }
    }
}

pub async fn user_count(pool: &SqlitePool) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await?)
}

pub async fn setup_initial_admin(
    pool: &SqlitePool,
    username: &str,
    password: &str,
    policy: &PasswordPolicy,
) -> anyhow::Result<AuthUser> {
    validate_username(username)?;
    validate_password(password, policy)?;
    let mut tx = pool.begin().await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    if count > 0 {
        anyhow::bail!("setup already completed");
    }
    let now = now_unix_secs();
    let id = Uuid::new_v4().to_string();
    let password_hash = auth::hash_password(password)?;
    sqlx::query(
        r#"
        INSERT INTO users (
            id, username, password_hash, role, enabled, password_changed_at,
            must_change_password, created_at, updated_at
        )
        VALUES (?, ?, ?, 'admin', 1, ?, 0, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(username.trim())
    .bind(password_hash)
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    user_by_id(pool, &id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("created admin not found"))
}

pub async fn create_user(
    pool: &SqlitePool,
    request: UserCreateRequest,
) -> anyhow::Result<AuthUser> {
    create_user_with_policy(pool, request, &PasswordPolicy::default()).await
}

pub async fn create_user_with_policy(
    pool: &SqlitePool,
    request: UserCreateRequest,
    policy: &PasswordPolicy,
) -> anyhow::Result<AuthUser> {
    validate_username(&request.username)?;
    validate_password(&request.password, policy)?;
    validate_role(&request.role)?;
    let now = now_unix_secs();
    let id = Uuid::new_v4().to_string();
    let password_hash = auth::hash_password(&request.password)?;
    sqlx::query(
        r#"
        INSERT INTO users (
            id, username, password_hash, role, enabled, password_changed_at,
            must_change_password, created_at, updated_at
        )
        VALUES (?, ?, ?, ?, 1, ?, 0, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(request.username.trim())
    .bind(password_hash)
    .bind(request.role.as_str())
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    user_by_id(pool, &id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("created user not found"))
}

pub async fn list_users(pool: &SqlitePool) -> anyhow::Result<Vec<AuthUser>> {
    let rows = sqlx::query(
        r#"
        SELECT id, username, role, enabled, must_change_password
        FROM users
        ORDER BY username ASC
        "#,
    )
    .fetch_all(pool)
    .await?;
    let mut users = Vec::with_capacity(rows.len());
    for row in rows {
        users.push(enrich_effective_role(pool, user_from_row(row)).await?);
    }
    Ok(users)
}

pub async fn update_user(
    pool: &SqlitePool,
    id: &str,
    request: UserUpdateRequest,
) -> anyhow::Result<AuthUser> {
    update_user_with_policy(pool, id, request, &PasswordPolicy::default()).await
}

pub async fn update_user_with_policy(
    pool: &SqlitePool,
    id: &str,
    request: UserUpdateRequest,
    policy: &PasswordPolicy,
) -> anyhow::Result<AuthUser> {
    if let Some(role) = request.role.as_deref() {
        validate_role(role)?;
    }
    if let Some(password) = request.password.as_deref() {
        validate_password(password, policy)?;
    }
    let Some(existing) = user_by_id(pool, id).await? else {
        anyhow::bail!("user not found");
    };
    let role = request.role.as_deref().unwrap_or(&existing.role);
    let enabled = request.enabled.unwrap_or(existing.enabled);
    if existing.role == "admin" && (!enabled || role != "admin") {
        let other_admins: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM users WHERE id != ? AND role = 'admin' AND enabled = 1",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        if other_admins == 0 {
            anyhow::bail!("cannot disable or demote the last enabled admin");
        }
    }
    let now = now_unix_secs();
    if let Some(password) = request.password.as_deref() {
        let password_hash = auth::hash_password(password)?;
        sqlx::query(
            r#"
            UPDATE users
            SET password_hash = ?, role = ?, enabled = ?, password_changed_at = ?, must_change_password = 1, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(password_hash)
        .bind(role)
        .bind(enabled)
        .bind(now)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query(
            r#"
            UPDATE users
            SET role = ?, enabled = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(role)
        .bind(enabled)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
    }
    if !enabled {
        sqlx::query(
            "UPDATE user_sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL",
        )
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
    }
    user_by_id(pool, id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("updated user not found"))
}

pub async fn login_user(
    pool: &SqlitePool,
    username: &str,
    password: &str,
    session_policy: &SessionPolicy,
    password_policy: &PasswordPolicy,
) -> anyhow::Result<Option<(AuthUser, String)>> {
    let Some(row) = sqlx::query(
        r#"
        SELECT id, username, password_hash, role, enabled, password_changed_at, must_change_password
        FROM users
        WHERE username = ?
        "#,
    )
    .bind(username.trim())
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };

    let password_hash: String = row.get("password_hash");
    let enabled = row.get::<i64, _>("enabled") != 0;
    if !enabled || !auth::verify_password(password, &password_hash) {
        return Ok(None);
    }
    if let Some(days) = password_policy.expires_days {
        let changed_at: i64 = row.get("password_changed_at");
        if changed_at > 0 && now_unix_secs() - changed_at > days * 86_400 {
            return Ok(None);
        }
    }

    let user = enrich_effective_role(
        pool,
        AuthUser {
            id: row.get("id"),
            username: row.get("username"),
            role: row.get("role"),
            effective_role: "viewer".to_string(),
            enabled,
            must_change_password: row.get::<i64, _>("must_change_password") != 0,
        },
    )
    .await?;
    let session_token = auth::generate_agent_token();
    let session_hash = auth::hash_token(&session_token);
    let now = now_unix_secs();
    sqlx::query(
        r#"
        INSERT INTO user_sessions (id, user_id, token_hash, created_at, last_seen_at, expires_at, revoked_at)
        VALUES (?, ?, ?, ?, ?, ?, NULL)
        "#,
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&user.id)
    .bind(session_hash)
    .bind(now)
    .bind(now)
    .bind(now + session_policy.ttl_secs)
    .execute(pool)
    .await?;
    Ok(Some((user, session_token)))
}

pub async fn authenticate_session(
    pool: &SqlitePool,
    session_token: &str,
    session_policy: &SessionPolicy,
) -> anyhow::Result<Option<AuthUser>> {
    let session_hash = auth::hash_token(session_token);
    let now = now_unix_secs();
    let row = sqlx::query(
        r#"
        SELECT users.id, users.username, users.role, users.enabled, users.password_changed_at, users.must_change_password,
               user_sessions.last_seen_at
        FROM user_sessions
        JOIN users ON users.id = user_sessions.user_id
        WHERE user_sessions.token_hash = ?
          AND user_sessions.revoked_at IS NULL
          AND user_sessions.expires_at > ?
          AND users.enabled = 1
        "#,
    )
    .bind(&session_hash)
    .bind(now)
    .fetch_optional(pool)
    .await?;
    if let Some(row) = &row {
        if let Some(idle) = session_policy.idle_timeout_secs {
            let last_seen_at: i64 = row.get("last_seen_at");
            if now - last_seen_at > idle {
                sqlx::query("UPDATE user_sessions SET revoked_at = ? WHERE token_hash = ?")
                    .bind(now)
                    .bind(&session_hash)
                    .execute(pool)
                    .await?;
                return Ok(None);
            }
        }
        sqlx::query("UPDATE user_sessions SET last_seen_at = ? WHERE token_hash = ?")
            .bind(now)
            .bind(session_hash)
            .execute(pool)
            .await?;
    }
    match row {
        Some(row) => Ok(Some(enrich_effective_role(pool, user_from_row(row)).await?)),
        None => Ok(None),
    }
}

pub async fn reset_user_password(
    pool: &SqlitePool,
    username: &str,
    password: &str,
    policy: PasswordPolicy,
) -> anyhow::Result<AuthUser> {
    validate_password(password, &policy)?;
    let Some(user) = sqlx::query("SELECT id FROM users WHERE username = ?")
        .bind(username.trim())
        .fetch_optional(pool)
        .await?
    else {
        anyhow::bail!("user not found");
    };
    let user_id: String = user.get("id");
    let now = now_unix_secs();
    sqlx::query(
        r#"
        UPDATE users
        SET password_hash = ?, password_changed_at = ?, must_change_password = ?, updated_at = ?
        WHERE id = ?
        "#,
    )
    .bind(auth::hash_password(password)?)
    .bind(now)
    .bind(policy.force_change_after_reset)
    .bind(now)
    .bind(&user_id)
    .execute(pool)
    .await?;
    sqlx::query("UPDATE user_sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL")
        .bind(now)
        .bind(&user_id)
        .execute(pool)
        .await?;
    user_by_id(pool, &user_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("updated user not found"))
}

pub async fn change_user_password(
    pool: &SqlitePool,
    user_id: &str,
    current_password: &str,
    new_password: &str,
    policy: &PasswordPolicy,
) -> anyhow::Result<()> {
    validate_password(new_password, policy)?;
    let Some(row) = sqlx::query("SELECT password_hash FROM users WHERE id = ? AND enabled = 1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?
    else {
        anyhow::bail!("user not found");
    };
    let password_hash: String = row.get("password_hash");
    if !auth::verify_password(current_password, &password_hash) {
        anyhow::bail!("current password is incorrect");
    }
    let now = now_unix_secs();
    sqlx::query(
        r#"
        UPDATE users
        SET password_hash = ?, password_changed_at = ?, must_change_password = 0, updated_at = ?
        WHERE id = ?
        "#,
    )
    .bind(auth::hash_password(new_password)?)
    .bind(now)
    .bind(now)
    .bind(user_id)
    .execute(pool)
    .await?;
    sqlx::query("UPDATE user_sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL")
        .bind(now)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn revoke_session(pool: &SqlitePool, session_token: &str) -> anyhow::Result<()> {
    sqlx::query("UPDATE user_sessions SET revoked_at = ? WHERE token_hash = ?")
        .bind(now_unix_secs())
        .bind(auth::hash_token(session_token))
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_user_groups(pool: &SqlitePool) -> anyhow::Result<Vec<UserGroupView>> {
    let rows = sqlx::query(
        r#"
        SELECT id, name, role, enabled
        FROM user_groups
        ORDER BY name ASC
        "#,
    )
    .fetch_all(pool)
    .await?;
    let mut groups = Vec::with_capacity(rows.len());
    for row in rows {
        groups.push(group_view_from_row(pool, row).await?);
    }
    Ok(groups)
}

pub async fn create_user_group(
    pool: &SqlitePool,
    request: UserGroupCreateRequest,
) -> anyhow::Result<UserGroupView> {
    validate_group_name(&request.name)?;
    validate_role(&request.role)?;
    let now = now_unix_secs();
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        r#"
        INSERT INTO user_groups (id, name, role, enabled, created_at, updated_at)
        VALUES (?, ?, ?, 1, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(request.name.trim())
    .bind(request.role.as_str())
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    user_group_by_id(pool, &id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("created group not found"))
}

pub async fn update_user_group(
    pool: &SqlitePool,
    id: &str,
    request: UserGroupUpdateRequest,
) -> anyhow::Result<UserGroupView> {
    let Some(existing) = user_group_by_id(pool, id).await? else {
        anyhow::bail!("group not found");
    };
    let name = request.name.as_deref().unwrap_or(&existing.name);
    validate_group_name(name)?;
    let role = request.role.as_deref().unwrap_or(&existing.role);
    validate_role(role)?;
    let enabled = request.enabled.unwrap_or(existing.enabled);
    sqlx::query(
        r#"
        UPDATE user_groups
        SET name = ?, role = ?, enabled = ?, updated_at = ?
        WHERE id = ?
        "#,
    )
    .bind(name.trim())
    .bind(role)
    .bind(enabled)
    .bind(now_unix_secs())
    .bind(id)
    .execute(pool)
    .await?;
    user_group_by_id(pool, id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("updated group not found"))
}

pub async fn replace_user_group_members(
    pool: &SqlitePool,
    group_id: &str,
    request: UserGroupMembersRequest,
) -> anyhow::Result<UserGroupView> {
    if user_group_by_id(pool, group_id).await?.is_none() {
        anyhow::bail!("group not found");
    }
    let mut seen = HashSet::new();
    for user_id in &request.user_ids {
        if !seen.insert(user_id.clone()) {
            continue;
        }
        if user_by_id(pool, user_id).await?.is_none() {
            anyhow::bail!("user not found");
        }
    }
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM user_group_members WHERE group_id = ?")
        .bind(group_id)
        .execute(&mut *tx)
        .await?;
    let now = now_unix_secs();
    for user_id in seen {
        sqlx::query(
            "INSERT INTO user_group_members (group_id, user_id, created_at) VALUES (?, ?, ?)",
        )
        .bind(group_id)
        .bind(user_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    user_group_by_id(pool, group_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("updated group not found"))
}

pub async fn delete_user_group(pool: &SqlitePool, group_id: &str) -> anyhow::Result<()> {
    let member_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_group_members WHERE group_id = ?")
            .bind(group_id)
            .fetch_one(pool)
            .await?;
    if member_count > 0 {
        anyhow::bail!("group has members; remove members before deleting");
    }
    let result = sqlx::query("DELETE FROM user_groups WHERE id = ?")
        .bind(group_id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        anyhow::bail!("group not found");
    }
    Ok(())
}

async fn user_group_by_id(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<UserGroupView>> {
    let Some(row) = sqlx::query("SELECT id, name, role, enabled FROM user_groups WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(group_view_from_row(pool, row).await?))
}

async fn group_view_from_row(
    pool: &SqlitePool,
    row: sqlx::sqlite::SqliteRow,
) -> anyhow::Result<UserGroupView> {
    let id: String = row.get("id");
    let members = group_members(pool, &id).await?;
    Ok(UserGroupView {
        id,
        name: row.get("name"),
        role: row.get("role"),
        enabled: row.get::<i64, _>("enabled") != 0,
        member_count: members.len() as i64,
        members,
    })
}

async fn group_members(pool: &SqlitePool, group_id: &str) -> anyhow::Result<Vec<AuthUser>> {
    let rows = sqlx::query(
        r#"
        SELECT users.id, users.username, users.role, users.enabled, users.must_change_password
        FROM user_group_members
        JOIN users ON users.id = user_group_members.user_id
        WHERE user_group_members.group_id = ?
        ORDER BY users.username ASC
        "#,
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    let mut users = Vec::with_capacity(rows.len());
    for row in rows {
        users.push(enrich_effective_role(pool, user_from_row(row)).await?);
    }
    Ok(users)
}

async fn user_by_id(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<AuthUser>> {
    let Some(row) = sqlx::query(
        "SELECT id, username, role, enabled, must_change_password FROM users WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    Ok(Some(enrich_effective_role(pool, user_from_row(row)).await?))
}

fn user_from_row(row: sqlx::sqlite::SqliteRow) -> AuthUser {
    let role: String = row.get("role");
    AuthUser {
        id: row.get("id"),
        username: row.get("username"),
        effective_role: role.clone(),
        role,
        enabled: row.get::<i64, _>("enabled") != 0,
        must_change_password: row.get::<i64, _>("must_change_password") != 0,
    }
}

async fn enrich_effective_role(pool: &SqlitePool, mut user: AuthUser) -> anyhow::Result<AuthUser> {
    let group_roles: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT user_groups.role
        FROM user_group_members
        JOIN user_groups ON user_groups.id = user_group_members.group_id
        WHERE user_group_members.user_id = ?
          AND user_groups.enabled = 1
        "#,
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await?;
    let mut effective = user.role.as_str();
    for role in &group_roles {
        if role_rank(role) > role_rank(effective) {
            effective = role;
        }
    }
    user.effective_role = effective.to_string();
    Ok(user)
}

pub fn role_rank(role: &str) -> i32 {
    match role {
        "admin" => 3,
        "operator" => 2,
        "viewer" => 1,
        _ => 0,
    }
}

fn validate_username(username: &str) -> anyhow::Result<()> {
    let username = username.trim();
    if username.len() < 3 || username.len() > 64 {
        anyhow::bail!("username must be 3-64 characters");
    }
    if !username
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        anyhow::bail!("username may only contain letters, numbers, '.', '-' and '_'");
    }
    Ok(())
}

fn validate_group_name(name: &str) -> anyhow::Result<()> {
    let name = name.trim();
    if name.len() < 2 || name.len() > 80 {
        anyhow::bail!("group name must be 2-80 characters");
    }
    if name.chars().any(char::is_control) {
        anyhow::bail!("group name must not contain control characters");
    }
    Ok(())
}

fn validate_password(password: &str, policy: &PasswordPolicy) -> anyhow::Result<()> {
    if password.len() < policy.min_length {
        anyhow::bail!("password does not meet the configured password policy");
    }
    if policy.complexity_required {
        let has_lower = password.chars().any(|ch| ch.is_ascii_lowercase());
        let has_upper = password.chars().any(|ch| ch.is_ascii_uppercase());
        let has_digit = password.chars().any(|ch| ch.is_ascii_digit());
        if !(has_lower && has_upper && has_digit) {
            anyhow::bail!("password does not meet the configured password policy");
        }
    }
    Ok(())
}

fn validate_role(role: &str) -> anyhow::Result<()> {
    if !matches!(role, "admin" | "operator" | "viewer") {
        anyhow::bail!("role must be admin, operator or viewer");
    }
    Ok(())
}

pub struct AuditRecord<'a> {
    pub operation_type: &'a str,
    pub target_type: &'a str,
    pub target_id: Option<&'a str>,
    pub node_id: Option<&'a str>,
    pub instance_id: Option<&'a str>,
    pub result: &'a str,
    pub error_message: Option<&'a str>,
    pub detail_json: Option<String>,
    pub actor_type: Option<&'a str>,
    pub actor_id: Option<&'a str>,
    pub source: Option<&'a str>,
}

pub async fn record_audit(pool: &SqlitePool, record: AuditRecord<'_>) -> anyhow::Result<()> {
    let now = now_unix_secs();
    let actor_type = record.actor_type.unwrap_or("system");
    let source = record.source.unwrap_or("local");
    sqlx::query(
        r#"
        INSERT INTO audit_events (
            id, occurred_at, actor_type, actor_id, actor_group_id, operation_type,
            target_type, target_id, node_id, instance_id, result, error_message, source, detail_json
        )
        VALUES (?, ?, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(Uuid::new_v4().to_string())
    .bind(now)
    .bind(actor_type)
    .bind(record.actor_id.unwrap_or("local"))
    .bind(record.operation_type)
    .bind(record.target_type)
    .bind(record.target_id)
    .bind(record.node_id)
    .bind(record.instance_id)
    .bind(record.result)
    .bind(record.error_message.map(crate::platform_log::sanitize))
    .bind(source)
    .bind(
        record
            .detail_json
            .map(|value| crate::platform_log::sanitize(&value)),
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn record_frontend_error(
    pool: &SqlitePool,
    message: &str,
    stack: Option<&str>,
    url: Option<&str>,
    occurred_at: i64,
    user: Option<&AuthUser>,
) -> anyhow::Result<()> {
    let detail = serde_json::json!({
        "message": crate::platform_log::sanitize(message),
        "stack": stack.map(|s| s.chars().take(1024).collect::<String>()),
        "url": url.map(|u| u.chars().take(512).collect::<String>()),
        "client_ts": occurred_at,
        "user": user.map(|u| u.username.clone()),
    });
    record_audit(
        pool,
        AuditRecord {
            operation_type: "frontend_error",
            target_type: "frontend",
            target_id: None,
            node_id: None,
            instance_id: None,
            result: "failed",
            error_message: Some(message),
            detail_json: Some(detail.to_string()),
            actor_type: Some(user.map(|_| "user").unwrap_or("frontend")),
            actor_id: user.map(|user| user.id.as_str()),
            source: Some("frontend"),
        },
    )
    .await
}

pub async fn list_audit_events(
    pool: &SqlitePool,
    query: AuditQuery,
) -> anyhow::Result<AuditListResponse> {
    let from = query.from.unwrap_or(0);
    let to = query.to.unwrap_or_else(now_unix_secs);
    let limit = query.limit.unwrap_or(500).clamp(1, 1000);
    let offset = query.offset.unwrap_or(0).max(0);
    let rows = sqlx::query(
        r#"
        SELECT *
        FROM audit_events
        WHERE occurred_at >= ? AND occurred_at <= ?
          AND (? IS NULL OR operation_type = ?)
          AND (? IS NULL OR target_type = ?)
          AND (? IS NULL OR target_id = ?)
          AND (? IS NULL OR node_id = ?)
          AND (? IS NULL OR instance_id = ?)
          AND (? IS NULL OR actor_type = ?)
          AND (? IS NULL OR result = ?)
        ORDER BY occurred_at DESC
        LIMIT ? OFFSET ?
        "#,
    )
    .bind(from)
    .bind(to)
    .bind(query.operation_type.as_deref())
    .bind(query.operation_type.as_deref())
    .bind(query.target_type.as_deref())
    .bind(query.target_type.as_deref())
    .bind(query.target_id.as_deref())
    .bind(query.target_id.as_deref())
    .bind(query.node_id.as_deref())
    .bind(query.node_id.as_deref())
    .bind(query.instance_id.as_deref())
    .bind(query.instance_id.as_deref())
    .bind(query.actor_type.as_deref())
    .bind(query.actor_type.as_deref())
    .bind(query.result.as_deref())
    .bind(query.result.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok(AuditListResponse {
        events: rows
            .into_iter()
            .map(|row| AuditEventView {
                id: row.get("id"),
                occurred_at: row.get("occurred_at"),
                actor_type: row.get("actor_type"),
                actor_id: row.get("actor_id"),
                actor_group_id: row.get("actor_group_id"),
                operation_type: row.get("operation_type"),
                target_type: row.get("target_type"),
                target_id: row.get("target_id"),
                node_id: row.get("node_id"),
                instance_id: row.get("instance_id"),
                result: row.get("result"),
                error_message: row.get("error_message"),
                source: row.get("source"),
                detail_json: row.get("detail_json"),
            })
            .collect(),
    })
}

pub async fn server_log_policy(pool: &SqlitePool) -> anyhow::Result<LogPolicy> {
    let configured = crate::platform_log::global();
    let value: Option<String> = sqlx::query_scalar(
        "SELECT value_json FROM platform_settings WHERE key = 'server_log_policy'",
    )
    .fetch_optional(pool)
    .await?;
    let mut policy = value
        .as_deref()
        .and_then(|json| serde_json::from_str::<LogPolicy>(json).ok())
        .unwrap_or_else(|| configured.clone());
    policy.log_dir = configured.log_dir;
    policy.log_file = configured.log_file;
    Ok(policy)
}

pub async fn update_server_log_policy(
    pool: &SqlitePool,
    policy: LogPolicy,
) -> anyhow::Result<LogPolicy> {
    crate::platform_log::validate_policy(&policy)?;
    let now = now_unix_secs();
    sqlx::query(
        r#"
        INSERT INTO platform_settings (key, value_json, updated_at)
        VALUES ('server_log_policy', ?, ?)
        ON CONFLICT(key) DO UPDATE SET
            value_json = excluded.value_json,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(serde_json::to_string(&policy)?)
    .bind(now)
    .execute(pool)
    .await?;
    crate::platform_log::set_global(policy.clone());
    Ok(policy)
}

pub async fn register_node(
    pool: &SqlitePool,
    request: RegisterRequest,
) -> anyhow::Result<RegisterResponse> {
    let now = now_unix_secs();
    let token = auth::generate_agent_token();
    let token_hash = auth::hash_token(&token);
    let token_prefix = auth::token_prefix(&token);

    // Retry once for same name + same hostname concurrent registration UNIQUE conflicts.
    // First attempt hits UNIQUE(name) or UNIQUE(hostname), retry finds
    // finds existing record, reuses node_id path.
    for attempt in 0..2 {
        match try_register(pool, &request, now, &token, &token_hash, &token_prefix).await {
            Ok(response) => return Ok(response),
            Err(error) if attempt == 0 && is_unique_violation(&error) => {
                continue; // concurrent conflict → retry once
            }
            Err(error) => return Err(error),
        }
    }
    // Normally unreachable: all loop branches return.
    // Kept as Err instead of unreachable!() to avoid production panic.
    anyhow::bail!("register_node: unexpected retry exhaustion")
}

async fn try_register(
    pool: &SqlitePool,
    request: &RegisterRequest,
    now: i64,
    token: &str,
    token_hash: &str,
    token_prefix: &str,
) -> anyhow::Result<RegisterResponse> {
    // Agent identity rules (current phase):
    // 1. Different agents must not use the same name — enforced by UNIQUE(name)
    // 2. Different agents must not use the same hostname — enforced by UNIQUE(hostname)
    // 3. same name + same hostname → reuse node_id, update token
    // 4. same name + different hostname → reject
    // 5. different name + same hostname → reject
    // 6. different name + different hostname → create new node
    //
    // Transaction ensures atomic check+write; UNIQUE(name), UNIQUE(hostname) as concurrency safety net.
    // ON CONFLICT(id) only for same-node re-registration (id unchanged, token updated).
    let mut tx = pool.begin().await?;

    let name_conflict: Option<String> =
        sqlx::query_scalar("SELECT hostname FROM nodes WHERE name = ? AND hostname != ? LIMIT 1")
            .bind(&request.name)
            .bind(&request.hostname)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(conflict_host) = name_conflict {
        anyhow::bail!(
            "Node name '{}' is already in use by host '{}'; same name cannot be used for different hosts. Change node_name in Agent config",
            request.name,
            conflict_host
        );
    }

    let hostname_conflict: Option<String> =
        sqlx::query_scalar("SELECT name FROM nodes WHERE hostname = ? AND name != ? LIMIT 1")
            .bind(&request.hostname)
            .bind(&request.name)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(conflict_name) = hostname_conflict {
        anyhow::bail!(
            "Host '{}' is already in use by node '{}'; same host cannot be used for different names. Change hostname or node_name in Agent config",
            request.hostname,
            conflict_name
        );
    }

    let node_id: String =
        sqlx::query_scalar("SELECT id FROM nodes WHERE name = ? AND hostname = ? LIMIT 1")
            .bind(&request.name)
            .bind(&request.hostname)
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or_else(|| Uuid::new_v4().to_string());

    sqlx::query(
        r#"
        INSERT INTO nodes (
            id, name, hostname, agent_version, os, arch,
            token_hash, token_prefix, registered_at, updated_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            hostname = excluded.hostname,
            agent_version = excluded.agent_version,
            os = excluded.os,
            arch = excluded.arch,
            token_hash = excluded.token_hash,
            token_prefix = excluded.token_prefix,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(&node_id)
    .bind(request.name.as_str())
    .bind(request.hostname.as_str())
    .bind(request.agent_version.as_deref())
    .bind(request.os.as_deref())
    .bind(request.arch.as_deref())
    .bind(token_hash)
    .bind(token_prefix)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(RegisterResponse {
        node_id: node_id.clone(),
        agent_token: token.to_string(),
        runtime_config: runtime_config_metadata(pool, &node_id).await?,
    })
}

/// Check whether the error is a SQLite UNIQUE constraint violation.
/// Used by register_node concurrent retry: when same name + same hostname register concurrently,
/// the first INSERT succeeds, the second triggers a UNIQUE conflict; retry reuses the existing record.
fn is_unique_violation(error: &anyhow::Error) -> bool {
    error.to_string().contains("UNIQUE constraint failed")
}

pub async fn authenticate_node(
    pool: &SqlitePool,
    node_id: &str,
    token: &str,
) -> anyhow::Result<bool> {
    let hash: Option<String> = sqlx::query_scalar("SELECT token_hash FROM nodes WHERE id = ?")
        .bind(node_id)
        .fetch_optional(pool)
        .await?;

    Ok(hash
        .as_deref()
        .is_some_and(|expected| auth::verify_token(token, expected)))
}

/// Check whether any registered node holds the given token.
/// Used by the agent collector-registry endpoint (no node_id in request).
pub async fn any_node_with_token(pool: &SqlitePool, token: &str) -> anyhow::Result<bool> {
    let hashes: Vec<String> = sqlx::query_scalar("SELECT token_hash FROM nodes")
        .fetch_all(pool)
        .await?;
    Ok(hashes.iter().any(|hash| auth::verify_token(token, hash)))
}

pub async fn record_heartbeat(pool: &SqlitePool, request: HeartbeatRequest) -> anyhow::Result<()> {
    let now = now_unix_secs();
    let errors_json = serde_json::to_string(&request.collector_errors)?;
    let diagnostics_json = serde_json::to_string(&request.collector_diagnostics)?;
    let effective_runtime_config = request.effective_runtime_config.clone();
    let managed_instances = request.managed_instances.clone();
    let mut tx = pool.begin().await?;

    sqlx::query(
        r#"
        UPDATE nodes
        SET updated_at = ?, last_heartbeat_at = ?
        WHERE id = ?
        "#,
    )
    .bind(now)
    .bind(request.sampled_at)
    .bind(&request.node_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO node_status (
            node_id, cpu_usage_percent, memory_total_bytes, memory_used_bytes,
            disk_total_bytes, disk_used_bytes, collector_errors_json, collector_status,
            updated_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(node_id) DO UPDATE SET
            cpu_usage_percent = excluded.cpu_usage_percent,
            memory_total_bytes = excluded.memory_total_bytes,
            memory_used_bytes = excluded.memory_used_bytes,
            disk_total_bytes = excluded.disk_total_bytes,
            disk_used_bytes = excluded.disk_used_bytes,
            collector_errors_json = excluded.collector_errors_json,
            collector_status = excluded.collector_status,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(&request.node_id)
    .bind(request.metrics.cpu_usage_percent)
    .bind(request.metrics.memory_total_bytes)
    .bind(request.metrics.memory_used_bytes)
    .bind(request.metrics.disk_total_bytes)
    .bind(request.metrics.disk_used_bytes)
    .bind(errors_json)
    .bind(&request.collector_status)
    .bind(request.sampled_at)
    .execute(&mut *tx)
    .await?;

    if let Some(config) = &effective_runtime_config {
        sqlx::query(
            r#"
            INSERT INTO node_runtime_config_status (
                node_id, effective_runtime_config_json, applied_status,
                requires_restart_fields_json, last_apply_error,
                runtime_config_source, runtime_config_reported_at,
                collector_diagnostics_json
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(node_id) DO UPDATE SET
                effective_runtime_config_json = excluded.effective_runtime_config_json,
                applied_status = excluded.applied_status,
                requires_restart_fields_json = excluded.requires_restart_fields_json,
                last_apply_error = excluded.last_apply_error,
                runtime_config_source = excluded.runtime_config_source,
                runtime_config_reported_at = excluded.runtime_config_reported_at,
                collector_diagnostics_json = excluded.collector_diagnostics_json
            "#,
        )
        .bind(&request.node_id)
        .bind(serde_json::to_string(config)?)
        .bind(&config.applied_status)
        .bind(serde_json::to_string(&config.requires_restart_fields)?)
        .bind(config.last_apply_error.as_deref())
        .bind(&config.source)
        .bind(request.sampled_at)
        .bind(diagnostics_json)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        r#"
        INSERT INTO node_metric_samples (
            node_id, sampled_at, cpu_usage_percent, memory_total_bytes, memory_used_bytes,
            disk_total_bytes, disk_used_bytes
        )
        VALUES (?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&request.node_id)
    .bind(request.sampled_at)
    .bind(request.metrics.cpu_usage_percent)
    .bind(request.metrics.memory_total_bytes)
    .bind(request.metrics.memory_used_bytes)
    .bind(request.metrics.disk_total_bytes)
    .bind(request.metrics.disk_used_bytes)
    .execute(&mut *tx)
    .await?;

    for gpu in &request.gpus {
        upsert_gpu_status(&mut tx, &request.node_id, request.sampled_at, gpu).await?;
        insert_gpu_sample(&mut tx, &request.node_id, request.sampled_at, gpu).await?;
    }

    // ── Device disappearance detection ──
    // Only run when collectors succeeded (no errors) AND heartbeat actually reported
    // GPU devices.  An empty GPU list with no errors means the collector ran
    // successfully but found nothing (e.g. not_available on this host).  In that
    // case we must NOT mark previously-seen GPUs as missing — a single empty
    // sample is not evidence of device removal.
    //
    // Future: continuous N successful-but-empty cycles may justify marking
    // devices missing, but that requires a persistent counter.
    if request.collector_errors.is_empty() && !request.gpus.is_empty() {
        mark_missing_gpus(&mut tx, &request.node_id, request.sampled_at).await?;
    }

    if request.collector_errors.is_empty() && request.gpus.is_empty() {
        let _ = platform_log::append(
            &platform_log::global(),
            crate::platform_log::SERVER_SERVICE_LOG_FILE,
            "info",
            &format!(
                "skipped marking missing GPUs because heartbeat reported no GPU devices node_id={} collector_status={} sampled_at={} diagnostics={}",
                request.node_id,
                request.collector_status,
                request.sampled_at,
                request.collector_diagnostics.first().map(|s| s.as_str()).unwrap_or("none"),
            ),
        )
        .await;
    }

    reconcile_managed_instances(&mut tx, &request.node_id, &managed_instances, now).await?;

    tx.commit().await?;
    Ok(())
}

async fn reconcile_managed_instances(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    node_id: &str,
    reports: &[crate::models::ManagedInstanceReport],
    now: i64,
) -> anyhow::Result<()> {
    let mut reported_ids = HashSet::new();
    for report in reports {
        reported_ids.insert(report.instance_id.clone());
        let status = match report.status.as_str() {
            "running" => "running",
            "stopped" => "stopped",
            "failed" => "failed",
            _ => "failed",
        };
        let log_tail = report
            .log_path
            .as_deref()
            .map(|path| format!("log file: {path}"));
        // last_error only written for failure/error reasons; running instances write nothing (clear old errors)
        let last_error: Option<&str> = if status == "running" {
            None
        } else {
            Some(&report.message)
        };
        sqlx::query(
            r#"
            UPDATE model_instances
            SET status = ?, process_id = ?, process_ref = ?, base_url = COALESCE(?, base_url),
                endpoint_url = COALESCE(?, endpoint_url), command = COALESCE(?, command),
                log_tail = COALESCE(?, log_tail), last_checked_at = ?, last_error = ?, updated_at = ?
            WHERE id = ? AND node_id = ? AND deploy_type = 'local'
            "#,
        )
        .bind(status)
        .bind(if status == "running" { report.process_id } else { None })
        .bind(if status == "running" {
            report.process_ref.as_deref()
        } else {
            None
        })
        .bind(report.base_url.as_deref())
        .bind(report.endpoint_url.as_deref())
        .bind(report.command.as_deref())
        .bind(log_tail.as_deref())
        .bind(now)
        .bind(last_error)
        .bind(now)
        .bind(&report.instance_id)
        .bind(node_id)
        .execute(&mut **tx)
        .await?;

        if status == "failed" {
            let _ = platform_log::append(
                &platform_log::global(),
                crate::platform_log::SERVER_SERVICE_LOG_FILE,
                "warn",
                &format!(
                    "heartbeat reconcile: instance={instance_id} node={node_id} running→failed: {reason}",
                    instance_id = report.instance_id,
                    node_id = node_id,
                    reason = report.message,
                ),
            )
            .await;
        }
    }

    let rows = sqlx::query(
        r#"
        SELECT mi.id
        FROM model_instances mi
        LEFT JOIN runtime_environments re ON re.id = mi.runtime_environment_id
        WHERE mi.node_id = ? AND mi.deploy_type = 'local'
          AND mi.status IN ('starting', 'running', 'stopping')
          AND (re.backend IS NULL OR re.backend != 'ollama')
        "#,
    )
    .bind(node_id)
    .fetch_all(&mut **tx)
    .await?;
    for row in rows {
        let id: String = row.get("id");
        if reported_ids.contains(&id) {
            continue;
        }
        sqlx::query(
            r#"
            UPDATE model_instances
            SET status = 'failed', process_id = NULL, process_ref = NULL, last_checked_at = ?,
                last_error = 'Agent did not report managed process status; process may have exited or been terminated externally',
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(now)
        .bind(now)
        .bind(&id)
        .execute(&mut **tx)
        .await?;

        let _ = platform_log::append(
            &platform_log::global(),
            crate::platform_log::SERVER_SERVICE_LOG_FILE,
            "warn",
            &format!(
                "heartbeat reconcile: instance={id} node={node_id} running→failed: Agent did not report managed process status",
            ),
        )
        .await;
    }

    Ok(())
}

async fn upsert_gpu_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    node_id: &str,
    sampled_at: i64,
    gpu: &GpuMetrics,
) -> anyhow::Result<()> {
    sqlx::query(
        r#"
        INSERT INTO gpu_status (
            node_id, gpu_key, gpu_index, vendor, name, uuid, driver_version,
            memory_total_bytes, memory_used_bytes, utilization_percent,
            temperature_celsius, power_watts, collector, raw_json, updated_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(node_id, gpu_key) DO UPDATE SET
            gpu_index = excluded.gpu_index,
            vendor = excluded.vendor,
            name = excluded.name,
            uuid = excluded.uuid,
            driver_version = excluded.driver_version,
            memory_total_bytes = excluded.memory_total_bytes,
            memory_used_bytes = excluded.memory_used_bytes,
            utilization_percent = excluded.utilization_percent,
            temperature_celsius = excluded.temperature_celsius,
            power_watts = excluded.power_watts,
            collector = excluded.collector,
            raw_json = excluded.raw_json,
            status = NULL,
            last_error = NULL,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(node_id)
    .bind(&gpu.gpu_key)
    .bind(gpu.gpu_index)
    .bind(&gpu.vendor)
    .bind(&gpu.name)
    .bind(&gpu.uuid)
    .bind(&gpu.driver_version)
    .bind(gpu.memory_total_bytes)
    .bind(gpu.memory_used_bytes)
    .bind(gpu.utilization_percent)
    .bind(gpu.temperature_celsius)
    .bind(gpu.power_watts)
    .bind(&gpu.collector)
    .bind(&gpu.raw_json)
    .bind(sampled_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Mark GPUs for a node that were not present in the current heartbeat as missing.
///
/// Only call when `collector_errors` is empty — a failed collector should not
/// cause its devices to be marked disappeared.
async fn mark_missing_gpus(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    node_id: &str,
    sampled_at: i64,
) -> anyhow::Result<()> {
    sqlx::query(
        r#"
        UPDATE gpu_status
        SET status = 'missing',
            last_error = 'device not found in latest discovery',
            updated_at = ?
        WHERE node_id = ? AND updated_at < ?
        "#,
    )
    .bind(sampled_at)
    .bind(node_id)
    .bind(sampled_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn insert_gpu_sample(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    node_id: &str,
    sampled_at: i64,
    gpu: &GpuMetrics,
) -> anyhow::Result<()> {
    sqlx::query(
        r#"
        INSERT INTO gpu_metric_samples (
            node_id, gpu_key, sampled_at, vendor, memory_total_bytes,
            memory_used_bytes, utilization_percent, temperature_celsius, power_watts
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(node_id)
    .bind(&gpu.gpu_key)
    .bind(sampled_at)
    .bind(&gpu.vendor)
    .bind(gpu.memory_total_bytes)
    .bind(gpu.memory_used_bytes)
    .bind(gpu.utilization_percent)
    .bind(gpu.temperature_celsius)
    .bind(gpu.power_watts)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn list_nodes(pool: &SqlitePool) -> anyhow::Result<NodeListResponse> {
    let node_rows = sqlx::query(
        r#"
        SELECT n.id, n.name, n.hostname, n.agent_version, n.os, n.arch,
               n.registered_at, n.updated_at, n.last_heartbeat_at,
               s.cpu_usage_percent, s.memory_total_bytes, s.memory_used_bytes,
               s.disk_total_bytes, s.disk_used_bytes,
               s.collector_errors_json, s.collector_status,
               r.effective_runtime_config_json, r.applied_status,
               r.requires_restart_fields_json, r.last_apply_error,
               r.runtime_config_reported_at, r.collector_diagnostics_json
        FROM nodes n
        LEFT JOIN node_status s ON s.node_id = n.id
        LEFT JOIN node_runtime_config_status r ON r.node_id = n.id
        ORDER BY n.name
        "#,
    )
    .fetch_all(pool)
    .await?;

    let now = now_unix_secs();
    let mut nodes = Vec::with_capacity(node_rows.len());
    for row in node_rows {
        let node_id: String = row.get("id");
        let last_heartbeat_at: Option<i64> = row.get("last_heartbeat_at");
        let gpus = list_gpus(pool, &node_id).await?;
        let metrics = row
            .try_get::<Option<f64>, _>("cpu_usage_percent")
            .ok()
            .flatten()
            .map(|cpu_usage_percent| NodeMetrics {
                cpu_usage_percent: Some(cpu_usage_percent),
                memory_total_bytes: row.get("memory_total_bytes"),
                memory_used_bytes: row.get("memory_used_bytes"),
                disk_total_bytes: row.get("disk_total_bytes"),
                disk_used_bytes: row.get("disk_used_bytes"),
            });
        let effective_runtime_config = row
            .try_get::<Option<String>, _>("effective_runtime_config_json")
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<EffectiveRuntimeConfig>(&json).ok());
        let desired_runtime_config = desired_runtime_config(pool, &node_id).await?;
        let config_sync_status = match &effective_runtime_config {
            Some(current) if current.config_version == desired_runtime_config.config_version => {
                "synced"
            }
            Some(_) => "out_of_sync",
            None => "pending",
        }
        .to_string();

        let status = match last_heartbeat_at {
            Some(last_seen) if now - last_seen <= ONLINE_THRESHOLD_SECS => "online",
            Some(_) => "offline",
            None => "registered",
        }
        .to_string();

        let collector_errors_json: Option<String> = row.get("collector_errors_json");
        let collector_errors: Vec<String> = collector_errors_json
            .as_deref()
            .and_then(|val| serde_json::from_str(val).ok())
            .unwrap_or_default();
        let collector_diagnostics: Vec<String> = row
            .try_get::<Option<String>, _>("collector_diagnostics_json")
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default();
        let collector_status: String =
            row.try_get::<String, _>("collector_status")
                .unwrap_or_else(|_| {
                    if gpus.is_empty() && collector_errors.is_empty() {
                        "no_collector_configured".to_string()
                    } else if !gpus.is_empty() {
                        "collector_ok_devices_found".to_string()
                    } else if !collector_errors.is_empty() {
                        "collector_configured_but_failed".to_string()
                    } else {
                        "collector_ok_no_devices".to_string()
                    }
                });

        nodes.push(NodeView {
            id: node_id,
            name: row.get("name"),
            hostname: row.get("hostname"),
            agent_version: row.get("agent_version"),
            os: row.get("os"),
            arch: row.get("arch"),
            status,
            registered_at: row.get("registered_at"),
            updated_at: row.get("updated_at"),
            last_heartbeat_at,
            metrics,
            effective_runtime_config,
            desired_runtime_config: redact_runtime_config(desired_runtime_config),
            applied_status: row
                .try_get::<Option<String>, _>("applied_status")
                .ok()
                .flatten()
                .unwrap_or_else(|| "pending".to_string()),
            requires_restart_fields: row
                .try_get::<Option<String>, _>("requires_restart_fields_json")
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default(),
            last_apply_error: row
                .try_get::<Option<String>, _>("last_apply_error")
                .ok()
                .flatten(),
            runtime_config_reported_at: row
                .try_get::<Option<i64>, _>("runtime_config_reported_at")
                .ok()
                .flatten(),
            config_sync_status,
            gpus,
            collector_status,
            collector_errors,
            collector_diagnostics,
        });
    }

    Ok(NodeListResponse { nodes })
}

async fn list_gpus(pool: &SqlitePool, node_id: &str) -> anyhow::Result<Vec<GpuView>> {
    let rows = sqlx::query(
        r#"
        SELECT gpu_key, gpu_index, vendor, name, uuid, driver_version,
               memory_total_bytes, memory_used_bytes, utilization_percent,
               temperature_celsius, power_watts, collector, status, last_error, updated_at
        FROM gpu_status
        WHERE node_id = ?
        ORDER BY gpu_index, gpu_key
        "#,
    )
    .bind(node_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| GpuView {
            gpu_key: row.get("gpu_key"),
            gpu_index: row.get("gpu_index"),
            vendor: row.get("vendor"),
            name: row.get("name"),
            uuid: row.get("uuid"),
            driver_version: row.get("driver_version"),
            memory_total_bytes: row.get("memory_total_bytes"),
            memory_used_bytes: row.get("memory_used_bytes"),
            utilization_percent: row.get("utilization_percent"),
            temperature_celsius: row.get("temperature_celsius"),
            power_watts: row.get("power_watts"),
            collector: row.get("collector"),
            status: row.get("status"),
            last_error: row.get("last_error"),
            updated_at: row.get("updated_at"),
        })
        .collect())
}

pub async fn node_metric_samples(
    pool: &SqlitePool,
    node_id: &str,
    from: i64,
    to: i64,
) -> anyhow::Result<NodeMetricSamplesResponse> {
    let rows = sqlx::query(
        r#"
        SELECT sampled_at, cpu_usage_percent, memory_total_bytes, memory_used_bytes,
               disk_total_bytes, disk_used_bytes
        FROM node_metric_samples
        WHERE node_id = ? AND sampled_at >= ? AND sampled_at <= ?
        ORDER BY sampled_at
        "#,
    )
    .bind(node_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await?;

    let samples: Vec<NodeMetricSample> = rows
        .into_iter()
        .map(|row| NodeMetricSample {
            sampled_at: row.get("sampled_at"),
            cpu_usage_percent: row.get("cpu_usage_percent"),
            memory_total_bytes: row.get("memory_total_bytes"),
            memory_used_bytes: row.get("memory_used_bytes"),
            disk_total_bytes: row.get("disk_total_bytes"),
            disk_used_bytes: row.get("disk_used_bytes"),
        })
        .collect();
    let (actual_from, actual_to) = actual_range(samples.iter().map(|sample| sample.sampled_at));

    Ok(NodeMetricSamplesResponse {
        node_id: node_id.to_string(),
        requested_from: from,
        requested_to: to,
        actual_from,
        actual_to,
        sample_count: samples.len(),
        samples,
    })
}

pub async fn gpu_metric_samples(
    pool: &SqlitePool,
    node_id: &str,
    gpu_key: &str,
    from: i64,
    to: i64,
) -> anyhow::Result<GpuMetricSamplesResponse> {
    let rows = sqlx::query(
        r#"
        SELECT sampled_at, vendor, memory_total_bytes, memory_used_bytes,
               utilization_percent, temperature_celsius, power_watts
        FROM gpu_metric_samples
        WHERE node_id = ? AND gpu_key = ? AND sampled_at >= ? AND sampled_at <= ?
        ORDER BY sampled_at
        "#,
    )
    .bind(node_id)
    .bind(gpu_key)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await?;

    let samples: Vec<GpuMetricSample> = rows
        .into_iter()
        .map(|row| GpuMetricSample {
            sampled_at: row.get("sampled_at"),
            vendor: row.get("vendor"),
            memory_total_bytes: row.get("memory_total_bytes"),
            memory_used_bytes: row.get("memory_used_bytes"),
            utilization_percent: row.get("utilization_percent"),
            temperature_celsius: row.get("temperature_celsius"),
            power_watts: row.get("power_watts"),
        })
        .collect();
    let (actual_from, actual_to) = actual_range(samples.iter().map(|sample| sample.sampled_at));

    Ok(GpuMetricSamplesResponse {
        node_id: node_id.to_string(),
        gpu_key: gpu_key.to_string(),
        requested_from: from,
        requested_to: to,
        actual_from,
        actual_to,
        sample_count: samples.len(),
        samples,
    })
}

fn actual_range(mut sampled_at_values: impl Iterator<Item = i64>) -> (Option<i64>, Option<i64>) {
    let Some(first) = sampled_at_values.next() else {
        return (None, None);
    };

    let mut min = first;
    let mut max = first;
    for sampled_at in sampled_at_values {
        min = min.min(sampled_at);
        max = max.max(sampled_at);
    }

    (Some(min), Some(max))
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub async fn list_agent_config_policies(
    pool: &SqlitePool,
) -> anyhow::Result<AgentRuntimeConfigPoliciesResponse> {
    let global = agent_config_policy_view(pool, "global", None).await?;
    let rows = sqlx::query("SELECT id FROM nodes ORDER BY name")
        .fetch_all(pool)
        .await?;
    let mut nodes = Vec::new();
    for row in rows {
        let node_id: String = row.get("id");
        nodes.push(agent_config_policy_view(pool, "node", Some(&node_id)).await?);
    }
    Ok(AgentRuntimeConfigPoliciesResponse { global, nodes })
}

pub async fn global_agent_config_policy(
    pool: &SqlitePool,
) -> anyhow::Result<AgentRuntimeConfigView> {
    agent_config_policy_view(pool, "global", None).await
}

pub async fn node_agent_config_policy(
    pool: &SqlitePool,
    node_id: &str,
) -> anyhow::Result<AgentRuntimeConfigView> {
    agent_config_policy_view(pool, "node", Some(node_id)).await
}

pub async fn update_global_agent_config_policy(
    pool: &SqlitePool,
    patch: AgentRuntimeConfigPatch,
) -> anyhow::Result<AgentRuntimeConfigView> {
    let mut policy = read_policy(pool, "global", "").await?.unwrap_or_default();
    merge_runtime_patch(&mut policy, patch);
    save_agent_config_policy(pool, "global", "", policy).await?;
    global_agent_config_policy(pool).await
}

pub async fn update_node_agent_config_policy(
    pool: &SqlitePool,
    node_id: &str,
    patch: AgentRuntimeConfigPatch,
) -> anyhow::Result<AgentRuntimeConfigView> {
    let mut policy = read_policy(pool, "node", node_id)
        .await?
        .unwrap_or_default();
    merge_runtime_patch(&mut policy, patch);
    save_agent_config_policy(pool, "node", node_id, policy).await?;
    node_agent_config_policy(pool, node_id).await
}

fn merge_runtime_patch(current: &mut AgentRuntimeConfigPatch, patch: AgentRuntimeConfigPatch) {
    macro_rules! replace_some {
        ($field:ident) => {
            if patch.$field.is_some() {
                current.$field = patch.$field;
            }
        };
    }
    replace_some!(heartbeat_interval_secs);
    replace_some!(task_poll_interval_secs);
    replace_some!(config_refresh_interval_secs);
    replace_some!(metrics_sample_interval_secs);
    replace_some!(command_timeout_secs);
    replace_some!(environment_check_timeout_secs);
    replace_some!(allowed_model_dirs);
    replace_some!(collector_timeout_secs);
    replace_some!(collector_max_output_bytes);
    if let Some(logging) = patch.logging {
        let current_logging = current.logging.get_or_insert_with(Default::default);
        if logging.level.is_some() {
            current_logging.level = logging.level;
        }
        if logging.max_size_mb.is_some() {
            current_logging.max_size_mb = logging.max_size_mb;
        }
        if logging.retention_days.is_some() {
            current_logging.retention_days = logging.retention_days;
        }
        if logging.max_files.is_some() {
            current_logging.max_files = logging.max_files;
        }
    }
    if let Some(gpu) = patch.gpu_collectors {
        let current_gpu = current.gpu_collectors.get_or_insert_with(Default::default);
        if gpu.mode.is_some() {
            current_gpu.mode = gpu.mode;
        }
        if gpu.enabled.is_some() {
            current_gpu.enabled = gpu.enabled;
        }
        if gpu.disabled.is_some() {
            current_gpu.disabled = gpu.disabled;
        }
        if let Some(env_patch) = gpu.env {
            let current_env = current_gpu.env.get_or_insert_with(Default::default);
            merge_collector_env(current_env, env_patch);
        }
    }
}

fn merge_collector_env(
    current: &mut std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    patch: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
) {
    for (collector_id, variables) in patch {
        let current_variables = current.entry(collector_id).or_default();
        for (key, value) in variables {
            if !value.is_empty() {
                current_variables.insert(key, value);
            }
        }
    }
}

fn redact_runtime_config(mut config: AgentRuntimeConfig) -> AgentRuntimeConfig {
    for variables in config.gpu_collectors.env.values_mut() {
        for value in variables.values_mut() {
            value.clear();
        }
    }
    config
}

fn redact_runtime_patch(patch: &mut AgentRuntimeConfigPatch) {
    let Some(gpu_collectors) = patch.gpu_collectors.as_mut() else {
        return;
    };
    let Some(env) = gpu_collectors.env.as_mut() else {
        return;
    };
    for variables in env.values_mut() {
        for value in variables.values_mut() {
            value.clear();
        }
    }
}

pub async fn desired_runtime_config(
    pool: &SqlitePool,
    node_id: &str,
) -> anyhow::Result<AgentRuntimeConfig> {
    let now = now_unix_secs();
    let global = read_policy(pool, "global", "").await?.unwrap_or_default();
    let node = read_policy(pool, "node", node_id)
        .await?
        .unwrap_or_default();
    let global_version = policy_version(pool, "global", "")
        .await?
        .unwrap_or(AGENT_CONFIG_VERSION);
    let node_version = policy_version(pool, "node", node_id).await?.unwrap_or(0);
    Ok(apply_policy(
        default_agent_config(now),
        global,
        node,
        global_version.max(node_version).max(AGENT_CONFIG_VERSION),
        now,
    ))
}

pub async fn desired_runtime_config_update(
    pool: &SqlitePool,
    node_id: &str,
) -> anyhow::Result<AgentRuntimeConfigUpdate> {
    let mut patch = read_policy(pool, "global", "").await?.unwrap_or_default();
    let node_patch = read_policy(pool, "node", node_id)
        .await?
        .unwrap_or_default();
    merge_runtime_patch(&mut patch, node_patch);
    normalize_runtime_patch(&mut patch);
    let global_version = policy_version(pool, "global", "")
        .await?
        .unwrap_or(AGENT_CONFIG_VERSION);
    let node_version = policy_version(pool, "node", node_id).await?.unwrap_or(0);
    let updated_at = policy_updated_at(pool, "global", "")
        .await?
        .into_iter()
        .chain(policy_updated_at(pool, "node", node_id).await?)
        .max();
    Ok(AgentRuntimeConfigUpdate {
        config_version: global_version.max(node_version).max(AGENT_CONFIG_VERSION),
        patch,
        last_config_updated_at: updated_at,
    })
}

pub async fn runtime_config_metadata(
    pool: &SqlitePool,
    node_id: &str,
) -> anyhow::Result<RuntimeConfigMetadata> {
    let update = desired_runtime_config_update(pool, node_id).await?;
    Ok(RuntimeConfigMetadata {
        config_version: update.config_version,
        config_updated_at: update.last_config_updated_at,
        config_hash: runtime_config_hash(&update)?,
    })
}

pub fn runtime_config_hash(update: &AgentRuntimeConfigUpdate) -> anyhow::Result<String> {
    let bytes = serde_json::to_vec(update)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

async fn save_agent_config_policy(
    pool: &SqlitePool,
    scope: &str,
    node_id: &str,
    policy: AgentRuntimeConfigPatch,
) -> anyhow::Result<()> {
    let mut policy = policy;
    normalize_runtime_patch(&mut policy);
    validate_policy(&policy)?;
    let now = now_unix_secs();
    let version = next_policy_version(pool).await?;
    sqlx::query(
        r#"
        INSERT INTO agent_config_policies (scope, node_id, policy_json, version, updated_at)
        VALUES (?, ?, ?, ?, ?)
        ON CONFLICT(scope, node_id) DO UPDATE SET
            policy_json = excluded.policy_json,
            version = excluded.version,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(scope)
    .bind(node_id)
    .bind(serde_json::to_string(&policy)?)
    .bind(version)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

fn normalize_runtime_patch(patch: &mut AgentRuntimeConfigPatch) {
    if patch.logging.as_ref().is_some_and(|logging| {
        logging.level.is_none()
            && logging.max_size_mb.is_none()
            && logging.retention_days.is_none()
            && logging.max_files.is_none()
    }) {
        patch.logging = None;
    }
    if patch.gpu_collectors.as_ref().is_some_and(|gpu| {
        gpu.mode.is_none() && gpu.enabled.is_none() && gpu.disabled.is_none() && gpu.env.is_none()
    }) {
        patch.gpu_collectors = None;
    }
}

async fn agent_config_policy_view(
    pool: &SqlitePool,
    scope: &str,
    node_id: Option<&str>,
) -> anyhow::Result<AgentRuntimeConfigView> {
    let node_key = node_id.unwrap_or("");
    let policy = read_policy(pool, scope, node_key)
        .await?
        .unwrap_or_default();
    let version = policy_version(pool, scope, node_key)
        .await?
        .unwrap_or(AGENT_CONFIG_VERSION);
    let updated_at = policy_updated_at(pool, scope, node_key)
        .await?
        .unwrap_or_else(now_unix_secs);
    let desired_runtime_config = match node_id {
        Some(node_id) => desired_runtime_config(pool, node_id).await?,
        None => apply_policy(
            default_agent_config(updated_at),
            policy.clone(),
            AgentRuntimeConfigPatch::default(),
            version,
            updated_at,
        ),
    };
    let status = match node_id {
        Some(node_id) => read_effective_runtime_status(pool, node_id).await?,
        None => None,
    };
    let mut public_policy = policy;
    redact_runtime_patch(&mut public_policy);
    Ok(AgentRuntimeConfigView {
        scope: scope.to_string(),
        node_id: node_id.map(str::to_string),
        version,
        updated_at,
        policy: public_policy,
        desired_runtime_config: redact_runtime_config(desired_runtime_config),
        effective_runtime_config: status.as_ref().and_then(|value| value.0.clone()),
        applied_status: status
            .as_ref()
            .map(|value| value.1.clone())
            .unwrap_or_else(|| "pending".to_string()),
        requires_restart_fields: status
            .as_ref()
            .map(|value| value.2.clone())
            .unwrap_or_default(),
        last_apply_error: status.as_ref().and_then(|value| value.3.clone()),
        last_reported_at: status.and_then(|value| value.4),
        restart_required_fields: vec![
            "server_url",
            "node_name",
            "state_path",
            "listen_addr",
            "logging.dir",
            "logging.file",
            "logging.append",
            "gpu_collectors.root",
        ],
        online_reload_fields: vec![
            "heartbeat_interval_secs",
            "metrics_sample_interval_secs",
            "command_timeout_secs",
            "environment_check_timeout_secs",
            "allowed_model_dirs",
            "collector_timeout_secs",
            "collector_max_output_bytes",
            "task_poll_interval_secs",
            "config_refresh_interval_secs",
            "logging.level",
            "logging.max_size_mb",
            "logging.retention_days",
            "logging.max_files",
            "gpu_collectors.mode",
            "gpu_collectors.enabled",
            "gpu_collectors.disabled",
            "gpu_collectors.env",
        ],
    })
}

async fn read_policy(
    pool: &SqlitePool,
    scope: &str,
    node_id: &str,
) -> anyhow::Result<Option<AgentRuntimeConfigPatch>> {
    let json: Option<String> = sqlx::query_scalar(
        "SELECT policy_json FROM agent_config_policies WHERE scope = ? AND node_id = ?",
    )
    .bind(scope)
    .bind(node_id)
    .fetch_optional(pool)
    .await?;
    json.map(|value| serde_json::from_str(&value))
        .transpose()
        .map_err(Into::into)
}

async fn policy_version(
    pool: &SqlitePool,
    scope: &str,
    node_id: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT version FROM agent_config_policies WHERE scope = ? AND node_id = ?",
    )
    .bind(scope)
    .bind(node_id)
    .fetch_optional(pool)
    .await?)
}

async fn policy_updated_at(
    pool: &SqlitePool,
    scope: &str,
    node_id: &str,
) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT updated_at FROM agent_config_policies WHERE scope = ? AND node_id = ?",
    )
    .bind(scope)
    .bind(node_id)
    .fetch_optional(pool)
    .await?)
}

async fn read_effective_runtime_status(
    pool: &SqlitePool,
    node_id: &str,
) -> anyhow::Result<
    Option<(
        Option<EffectiveRuntimeConfig>,
        String,
        Vec<String>,
        Option<String>,
        Option<i64>,
    )>,
> {
    let row = sqlx::query(
        r#"
        SELECT effective_runtime_config_json, applied_status,
               requires_restart_fields_json, last_apply_error,
               runtime_config_reported_at
        FROM node_runtime_config_status
        WHERE node_id = ?
        "#,
    )
    .bind(node_id)
    .fetch_optional(pool)
    .await?;
    row.map(|row| {
        let config_json: Option<String> = row.get("effective_runtime_config_json");
        let restart_json: String = row.get("requires_restart_fields_json");
        Ok((
            config_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
            row.get("applied_status"),
            serde_json::from_str(&restart_json).unwrap_or_default(),
            row.get("last_apply_error"),
            row.get("runtime_config_reported_at"),
        ))
    })
    .transpose()
}

async fn next_policy_version(pool: &SqlitePool) -> anyhow::Result<i64> {
    let current: Option<i64> = sqlx::query_scalar("SELECT MAX(version) FROM agent_config_policies")
        .fetch_one(pool)
        .await?;
    Ok(current.unwrap_or(AGENT_CONFIG_VERSION) + 1)
}

fn apply_policy(
    mut config: AgentRuntimeConfig,
    global: AgentRuntimeConfigPatch,
    node: AgentRuntimeConfigPatch,
    version: i64,
    updated_at: i64,
) -> AgentRuntimeConfig {
    apply_policy_layer(&mut config, global);
    apply_policy_layer(&mut config, node);
    config.config_version = version;
    config.last_config_updated_at = Some(updated_at);
    config
}

fn apply_policy_layer(config: &mut AgentRuntimeConfig, policy: AgentRuntimeConfigPatch) {
    if let Some(value) = policy.heartbeat_interval_secs {
        config.heartbeat_interval_secs = value;
    }
    if let Some(value) = policy.task_poll_interval_secs {
        config.task_poll_interval_secs = value;
    }
    if let Some(value) = policy.config_refresh_interval_secs {
        config.config_refresh_interval_secs = value;
    }
    if let Some(value) = policy.metrics_sample_interval_secs {
        config.metrics_sample_interval_secs = value;
    }
    if let Some(value) = policy.command_timeout_secs {
        config.command_timeout_secs = value;
    }
    if let Some(value) = policy.environment_check_timeout_secs {
        config.environment_check_timeout_secs = value;
    }
    if let Some(value) = policy.allowed_model_dirs {
        config.allowed_model_dirs = value;
    }
    if let Some(value) = policy.collector_timeout_secs {
        config.collector_timeout_secs = value;
    }
    if let Some(value) = policy.collector_max_output_bytes {
        config.collector_max_output_bytes = value;
    }
    if let Some(logging) = policy.logging {
        if let Some(value) = logging.level {
            config.logging.level = value;
        }
        if let Some(value) = logging.max_size_mb {
            config.logging.max_size_mb = value;
        }
        if let Some(value) = logging.retention_days {
            config.logging.retention_days = value;
        }
        if let Some(value) = logging.max_files {
            config.logging.max_files = value;
        }
    }
    if let Some(gpu) = policy.gpu_collectors {
        if let Some(value) = gpu.mode {
            config.gpu_collectors.mode = value;
        }
        if let Some(value) = gpu.enabled {
            config.gpu_collectors.enabled = value;
        }
        if let Some(value) = gpu.disabled {
            config.gpu_collectors.disabled = value;
        }
        if let Some(value) = gpu.env {
            config.gpu_collectors.env = value;
        }
    }
}

fn validate_policy(policy: &AgentRuntimeConfigPatch) -> anyhow::Result<()> {
    for (name, value) in [
        ("heartbeat_interval_secs", policy.heartbeat_interval_secs),
        ("task_poll_interval_secs", policy.task_poll_interval_secs),
        (
            "config_refresh_interval_secs",
            policy.config_refresh_interval_secs,
        ),
        (
            "metrics_sample_interval_secs",
            policy.metrics_sample_interval_secs,
        ),
        ("command_timeout_secs", policy.command_timeout_secs),
        (
            "environment_check_timeout_secs",
            policy.environment_check_timeout_secs,
        ),
        ("collector_timeout_secs", policy.collector_timeout_secs),
    ] {
        let (minimum, maximum) = match name {
            "heartbeat_interval_secs" => (2, 3600),
            "config_refresh_interval_secs" => (5, 3600),
            "environment_check_timeout_secs" => (3, 120),
            _ => (1, 3600),
        };
        if value.is_some_and(|value| value < minimum || value > maximum) {
            anyhow::bail!("{name} must be between {minimum} and {maximum}");
        }
    }
    if policy
        .collector_max_output_bytes
        .is_some_and(|value| value == 0 || value > 16 * 1024 * 1024)
    {
        anyhow::bail!("collector_max_output_bytes must be between 1 and 16777216");
    }
    if let Some(dirs) = &policy.allowed_model_dirs {
        for dir in dirs {
            if dir.trim().is_empty() || dir.contains("..") {
                anyhow::bail!("allowed_model_dirs contains invalid path");
            }
        }
    }
    if let Some(logging) = &policy.logging {
        if logging
            .level
            .as_deref()
            .is_some_and(|level| !matches!(level, "error" | "warn" | "info" | "debug"))
        {
            anyhow::bail!("logging.level must be error, warn, info, or debug");
        }
        if logging
            .max_size_mb
            .is_some_and(|value| !(10..=2048).contains(&value))
        {
            anyhow::bail!("logging.max_size_mb must be between 10 and 2048");
        }
        if logging
            .retention_days
            .is_some_and(|value| !(1..=365).contains(&value))
        {
            anyhow::bail!("logging.retention_days must be between 1 and 365");
        }
        if logging
            .max_files
            .is_some_and(|value| !(1..=200).contains(&value))
        {
            anyhow::bail!("logging.max_files must be between 1 and 200");
        }
    }
    if let Some(gpu) = &policy.gpu_collectors {
        if gpu
            .mode
            .as_deref()
            .is_some_and(|mode| !matches!(mode, "explicit" | "auto"))
        {
            anyhow::bail!("gpu_collectors.mode must be explicit or auto");
        }
        if let (Some(enabled), Some(disabled)) = (&gpu.enabled, &gpu.disabled) {
            if enabled.iter().any(|id| disabled.contains(id)) {
                anyhow::bail!("gpu_collectors enabled and disabled lists must not overlap");
            }
        }
    }
    Ok(())
}

pub fn default_agent_config(updated_at: i64) -> AgentRuntimeConfig {
    AgentRuntimeConfig {
        config_version: AGENT_CONFIG_VERSION,
        heartbeat_interval_secs: HEARTBEAT_INTERVAL_SECS,
        metrics_sample_interval_secs: 10,
        command_timeout_secs: 5,
        environment_check_timeout_secs: 5,
        last_config_updated_at: Some(updated_at),
        ..AgentRuntimeConfig::default()
    }
}

// ── Collector registry ──

pub async fn list_collector_registry(
    pool: &SqlitePool,
) -> anyhow::Result<Vec<CollectorRegistryEntry>> {
    let rows = sqlx::query(
        "SELECT id, vendor, name, version, description, discover_sha256, metrics_sha256, enabled, created_at, updated_at FROM collector_registry ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|row| CollectorRegistryEntry {
            id: row.get("id"),
            vendor: row.get("vendor"),
            name: row.get("name"),
            version: row.get("version"),
            description: row.get("description"),
            discover_sha256: row.get("discover_sha256"),
            metrics_sha256: row.get("metrics_sha256"),
            enabled: row.get::<i64, _>("enabled") != 0,
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
        .collect())
}

pub async fn register_collector(
    pool: &SqlitePool,
    req: &RegisterCollectorRequest,
) -> anyhow::Result<CollectorRegistryEntry> {
    let now = now_unix_secs();
    sqlx::query(
        r#"
        INSERT INTO collector_registry (id, version, vendor, name, description, discover_sha256, metrics_sha256, enabled, created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id, version) DO UPDATE SET
            vendor = excluded.vendor,
            name = excluded.name,
            description = excluded.description,
            discover_sha256 = excluded.discover_sha256,
            metrics_sha256 = excluded.metrics_sha256,
            enabled = excluded.enabled,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(&req.id)
    .bind(&req.version)
    .bind(&req.vendor)
    .bind(&req.name)
    .bind(&req.description)
    .bind(&req.discover_sha256)
    .bind(&req.metrics_sha256)
    .bind(req.enabled as i64)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(CollectorRegistryEntry {
        id: req.id.clone(),
        vendor: req.vendor.clone(),
        name: req.name.clone(),
        version: req.version.clone(),
        description: req.description.clone(),
        discover_sha256: req.discover_sha256.clone(),
        metrics_sha256: req.metrics_sha256.clone(),
        enabled: req.enabled,
        created_at: now,
        updated_at: now,
    })
}

pub async fn delete_collector_registry_entry(
    pool: &SqlitePool,
    id: &str,
    version: &str,
) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM collector_registry WHERE id = ? AND version = ?")
        .bind(id)
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn update_collector_enabled(
    pool: &SqlitePool,
    id: &str,
    version: &str,
    enabled: bool,
) -> anyhow::Result<Option<CollectorRegistryEntry>> {
    let now = now_unix_secs();
    let result = sqlx::query(
        "UPDATE collector_registry SET enabled = ?, updated_at = ? WHERE id = ? AND version = ?",
    )
    .bind(enabled as i64)
    .bind(now)
    .bind(id)
    .bind(version)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Ok(None);
    }
    let row = sqlx::query("SELECT * FROM collector_registry WHERE id = ? AND version = ?")
        .bind(id)
        .bind(version)
        .fetch_one(pool)
        .await?;
    Ok(Some(CollectorRegistryEntry {
        id: row.get("id"),
        vendor: row.get("vendor"),
        name: row.get("name"),
        version: row.get("version"),
        description: row.get("description"),
        discover_sha256: row.get("discover_sha256"),
        metrics_sha256: row.get("metrics_sha256"),
        enabled: row.get::<i64, _>("enabled") != 0,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }))
}
