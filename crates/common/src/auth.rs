//! JWT (HS256) issued by the identity service and verified by every service that needs a user.
use std::sync::OnceLock;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};

use crate::AppError;

static KEYS: OnceLock<(EncodingKey, DecodingKey)> = OnceLock::new();

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: i64,
    pub email: String,
    pub iat: i64,
    pub exp: i64,
    pub iss: String,
}

const ISSUER: &str = "skyfare-identity";

/// Call once at startup with `JWT_SECRET` (at least 32 bytes).
pub fn init(secret: &str) -> anyhow::Result<()> {
    anyhow::ensure!(secret.len() >= 32, "JWT_SECRET must be at least 32 characters");
    let _ = KEYS.set((EncodingKey::from_secret(secret.as_bytes())?, DecodingKey::from_secret(secret.as_bytes())?));
    Ok(())
}

fn keys() -> &'static (EncodingKey, DecodingKey) {
    KEYS.get().expect("auth::init not called")
}

pub fn issue(user_id: i64, email: &str, ttl_secs: i64) -> anyhow::Result<String> {
    let now = chrono::Utc::now().timestamp();
    let claims = Claims { sub: user_id, email: email.to_string(), iat: now, exp: now + ttl_secs, iss: ISSUER.into() };
    Ok(encode(&Header::new(Algorithm::HS256), &claims, &keys().0)?)
}

pub fn verify(token: &str) -> Result<Claims, AppError> {
    let mut v = Validation::new(Algorithm::HS256);
    v.set_issuer(&[ISSUER]);
    decode::<Claims>(token, &keys().1, &v).map(|d| d.claims).map_err(|_| AppError::Unauthorized)
}

/// Extractor: `async fn handler(AuthUser(user_id): AuthUser, ...)` rejects requests without a valid token.
#[derive(Debug, Clone, Copy)]
pub struct AuthUser(pub i64);

impl<S: Send + Sync> FromRequestParts<S> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let header = parts.headers.get(axum::http::header::AUTHORIZATION).and_then(|h| h.to_str().ok());
        let token = header.and_then(|h| h.strip_prefix("Bearer ")).ok_or(AppError::Unauthorized)?;
        Ok(AuthUser(verify(token)?.sub))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_and_verify() {
        init("test-secret-test-secret-test-secret!").unwrap();
        let t = issue(42, "a@example.com", 60).unwrap();
        assert_eq!(verify(&t).unwrap().sub, 42);
        assert!(verify(&(t + "x")).is_err());
        assert!(verify(&issue(1, "a@example.com", -120).unwrap()).is_err(), "expired token accepted");
    }
}
