//! Identity service: sign-up, login (JWT), profile. Users live in a hash-partitioned table.
use std::sync::{Arc, LazyLock};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use common::auth::{self, AuthUser};
use common::config::{env_parse, env_required};
use common::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

struct AppState {
    db: PgPool,
    token_ttl: i64,
}

type St = State<Arc<AppState>>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::telemetry::init("identity");
    let metrics = common::http::install_metrics();
    auth::init(&env_required("JWT_SECRET")?)?;
    let db = common::db::connect(&env_required("DATABASE_URL")?, env_parse("DB_MAX_CONNECTIONS", 20)).await?;
    sqlx::migrate!("../../db/identity").run(&db).await?;

    let state = Arc::new(AppState { db, token_ttl: env_parse("JWT_TTL_SECS", 3600) });
    let app = Router::new()
        .route("/v1/auth/signup", post(signup))
        .route("/v1/auth/login", post(login))
        .route("/v1/users/me", get(me))
        .route("/readyz", get(ready))
        .with_state(state);
    common::http::serve(common::http::with_common_layers(app, metrics), env_parse("PORT", 8081)).await
}

async fn ready(State(s): St) -> AppResult<&'static str> {
    sqlx::query("SELECT 1").execute(&s.db).await?;
    Ok("ready")
}

#[derive(Deserialize)]
struct SignupReq {
    email: String,
    password: String,
    full_name: String,
}

#[derive(Deserialize)]
struct LoginReq {
    email: String,
    password: String,
}

#[derive(Serialize)]
struct TokenResp {
    access_token: String,
    token_type: &'static str,
    expires_in: i64,
    user_id: i64,
}

#[derive(Serialize, sqlx::FromRow)]
struct User {
    user_id: i64,
    email: String,
    full_name: String,
    created_at: chrono::DateTime<chrono::Utc>,
}

fn normalize_email(e: &str) -> String {
    e.trim().to_lowercase()
}

fn validate(req: &SignupReq) -> AppResult<()> {
    let email = normalize_email(&req.email);
    let at = email.find('@');
    if email.len() > 254 || at.is_none_or(|i| i == 0 || i == email.len() - 1) {
        return Err(AppError::BadRequest("invalid email".into()));
    }
    if req.password.len() < 8 || req.password.len() > 128 {
        return Err(AppError::BadRequest("password must be 8-128 characters".into()));
    }
    let name = req.full_name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(AppError::BadRequest("full_name must be 1-100 characters".into()));
    }
    Ok(())
}

/// Argon2id with the crate defaults (19 MiB, 2 iterations: OWASP's recommendation).
/// CPU-heavy on purpose, so it runs on the blocking thread pool, not the async workers.
async fn hash_password(pw: String) -> AppResult<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default().hash_password(pw.as_bytes()).map(|h| h.to_string()).map_err(|e| anyhow::anyhow!("hash: {e}"))
    })
    .await
    .map_err(|e| anyhow::anyhow!(e))?
    .map_err(AppError::Other)
}

async fn verify_password(pw: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash).map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok()).unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

/// Used when the email doesn't exist, so "unknown email" and "wrong password" take the same time
/// (otherwise response timing reveals which emails are registered).
static DUMMY_HASH: LazyLock<String> =
    LazyLock::new(|| Argon2::default().hash_password(b"not-a-real-password").expect("hash").to_string());

async fn signup(State(s): St, Json(req): Json<SignupReq>) -> AppResult<(StatusCode, Json<TokenResp>)> {
    validate(&req)?;
    let email = normalize_email(&req.email);
    let hash = hash_password(req.password).await?;

    let mut tx = s.db.begin().await?;
    let user_id: i64 = sqlx::query_scalar("SELECT nextval('users_id_seq')").fetch_one(&mut *tx).await?;
    // The email table's primary key is the uniqueness check (see db/identity/0001_identity.sql).
    let inserted = sqlx::query("INSERT INTO user_emails (email, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(&email)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    if inserted.rows_affected() == 0 {
        return Err(AppError::Conflict("email already registered".into()));
    }
    sqlx::query("INSERT INTO users (user_id, email, full_name, password_hash) VALUES ($1, $2, $3, $4)")
        .bind(user_id)
        .bind(&email)
        .bind(req.full_name.trim())
        .bind(&hash)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    tracing::info!(user_id, "user signed up");
    Ok((StatusCode::CREATED, Json(token(&s, user_id, &email)?)))
}

async fn login(State(s): St, Json(req): Json<LoginReq>) -> AppResult<Json<TokenResp>> {
    let email = normalize_email(&req.email);
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT u.user_id, u.password_hash FROM user_emails e JOIN users u ON u.user_id = e.user_id WHERE e.email = $1",
    )
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;
    let (user_id, hash) = row.unwrap_or((0, DUMMY_HASH.clone()));
    if !verify_password(req.password, hash).await || user_id == 0 {
        return Err(AppError::Unauthorized);
    }
    Ok(Json(token(&s, user_id, &email)?))
}

fn token(s: &AppState, user_id: i64, email: &str) -> AppResult<TokenResp> {
    Ok(TokenResp {
        access_token: auth::issue(user_id, email, s.token_ttl)?,
        token_type: "Bearer",
        expires_in: s.token_ttl,
        user_id,
    })
}

async fn me(State(s): St, AuthUser(user_id): AuthUser) -> AppResult<Json<User>> {
    sqlx::query_as::<_, User>("SELECT user_id, email, full_name, created_at FROM users WHERE user_id = $1")
        .bind(user_id)
        .fetch_optional(&s.db)
        .await?
        .map(Json)
        .ok_or_else(|| AppError::NotFound("user".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(email: &str, pw: &str, name: &str) -> SignupReq {
        SignupReq { email: email.into(), password: pw.into(), full_name: name.into() }
    }

    #[test]
    fn validation() {
        assert!(validate(&req("a@b.co", "longenough", "Alex")).is_ok());
        assert!(validate(&req("not-an-email", "longenough", "Alex")).is_err());
        assert!(validate(&req("@b.co", "longenough", "Alex")).is_err());
        assert!(validate(&req("a@b.co", "short", "Alex")).is_err());
        assert!(validate(&req("a@b.co", "longenough", "  ")).is_err());
    }

    #[tokio::test]
    async fn password_roundtrip() {
        let h = hash_password("correct horse".into()).await.unwrap();
        assert!(verify_password("correct horse".into(), h.clone()).await);
        assert!(!verify_password("wrong".into(), h).await);
    }
}
