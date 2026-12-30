//! Client for the internal payment service. Charging is idempotent per booking_id on the
//! server side, so retrying after a timeout is safe.
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

#[derive(Serialize)]
struct ChargeReq<'a> {
    booking_id: i64,
    amount_cents: i64,
    currency: &'a str,
    card_token: &'a str,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Payment {
    pub payment_id: String,
    pub status: String,
    pub decline_code: Option<String>,
}

pub enum Outcome {
    Authorized(Payment),
    Declined(Payment),
    /// Timeout or 5xx: we don't know whether the card was charged. The booking stays
    /// pending_payment and the reconciler asks the payment service later.
    Unknown(String),
}

impl Client {
    pub fn new(base: String, token: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .connect_timeout(Duration::from_secs(2))
            .pool_max_idle_per_host(64)
            .build()
            .expect("http client");
        Self { http, base: base.trim_end_matches('/').to_string(), token }
    }

    pub async fn charge(&self, booking_id: i64, amount_cents: i64, card_token: &str) -> Outcome {
        let body = ChargeReq { booking_id, amount_cents, currency: "EUR", card_token };
        let mut last = String::new();
        for attempt in 0..3 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(100 * 2u64.pow(attempt))).await; // 200, 400 ms
            }
            let res = self
                .http
                .post(format!("{}/v1/payments", self.base))
                .header("x-internal-token", &self.token)
                .json(&body)
                .send()
                .await;
            match res {
                Ok(r) if r.status().is_success() => match r.json::<Payment>().await {
                    Ok(p) if p.status == "authorized" => return Outcome::Authorized(p),
                    Ok(p) => return Outcome::Declined(p),
                    Err(e) => last = e.to_string(),
                },
                Ok(r) if r.status().is_client_error() => {
                    return Outcome::Unknown(format!("payment rejected request: {}", r.status()));
                }
                Ok(r) => last = format!("status {}", r.status()),
                Err(e) => last = e.to_string(),
            }
        }
        Outcome::Unknown(last)
    }

    pub async fn lookup(&self, booking_id: i64) -> anyhow::Result<Option<Payment>> {
        let r = self
            .http
            .get(format!("{}/v1/payments/by-booking/{booking_id}", self.base))
            .header("x-internal-token", &self.token)
            .send()
            .await?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(r.error_for_status()?.json().await?))
    }
}
